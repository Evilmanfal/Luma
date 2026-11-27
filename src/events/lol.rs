//! League of Legends: Riot's Live Client Data API on 127.0.0.1:2999 lists
//! every event of the running game (kills, multikills, aces, objectives).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::{EventKind, GameEvent};

#[derive(Deserialize)]
struct Events {
    #[serde(rename = "Events", default)]
    events: Vec<Event>,
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "EventID")]
    id: u64,
    #[serde(rename = "EventName")]
    name: String,
    #[serde(rename = "KillerName", default)]
    killer: String,
    #[serde(rename = "VictimName", default)]
    victim: String,
    #[serde(rename = "Assisters", default)]
    assisters: Vec<String>,
    #[serde(rename = "KillStreak", default)]
    streak: u32,
    #[serde(rename = "Acer", default)]
    acer: String,
    #[serde(rename = "Stolen", default)]
    stolen: Option<String>,
    #[serde(rename = "DragonType", default)]
    dragon: String,
}

pub fn run(game: String, tx: async_channel::Sender<GameEvent>, stop: Arc<AtomicBool>) {
    let client = match reqwest::blocking::Client::builder()
        .danger_accept_invalid_certs(true) // the game serves a self-signed certificate
        .timeout(Duration::from_secs(2))
        .build()
    {
        Ok(c) => c,
        Err(_) => return,
    };
    let mut me = String::new();
    let mut seen = 0u64;
    let mut first = true;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(750));
        if me.is_empty() {
            if let Ok(r) = client.get("https://127.0.0.1:2999/liveclientdata/activeplayername").send() {
                if let Ok(s) = r.json::<String>() {
                    // "Name#TAG": events use the name, sometimes without the tag.
                    me = s;
                }
            }
            continue;
        }
        let Ok(r) = client.get("https://127.0.0.1:2999/liveclientdata/eventdata").send() else { continue };
        let Ok(list) = r.json::<Events>() else { continue };
        for e in list.events {
            if e.id < seen && !first {
                continue;
            }
            if e.id >= seen {
                seen = e.id + 1;
            }
            // Don't clip everything that happened before Reel started watching.
            if first {
                continue;
            }
            let is_me = |n: &str| !n.is_empty() && (n == me || me.split('#').next() == Some(n) || n.split('#').next() == me.split('#').next());
            let kind = match e.name.as_str() {
                "ChampionKill" if is_me(&e.killer) => Some(EventKind::Kill),
                "ChampionKill" if is_me(&e.victim) => Some(EventKind::Death),
                "ChampionKill" if e.assisters.iter().any(|a| is_me(a)) => Some(EventKind::Assist),
                "Multikill" if is_me(&e.killer) => Some(EventKind::MultiKill(e.streak)),
                "Ace" if is_me(&e.acer) => Some(EventKind::Ace),
                "DragonKill" if is_me(&e.killer) => Some(EventKind::Objective(format!("{} Dragon", e.dragon))),
                "BaronKill" if is_me(&e.killer) => Some(EventKind::Objective(if e.stolen.as_deref() == Some("True") { "Baron steal".into() } else { "Baron".into() })),
                "HeraldKill" if is_me(&e.killer) => Some(EventKind::Objective("Rift Herald".into())),
                "HordeKill" if is_me(&e.killer) => Some(EventKind::Objective("Voidgrubs".into())),
                "TurretKilled" if is_me(&e.killer) => Some(EventKind::Objective("Turret".into())),
                "InhibKilled" if is_me(&e.killer) => Some(EventKind::Objective("Inhibitor".into())),
                _ => None,
            };
            if let Some(kind) = kind {
                let _ = tx.try_send(GameEvent { kind, at: Instant::now(), game: game.clone() });
            }
        }
        first = false;
    }
}
