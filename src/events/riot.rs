//! Valorant rounds from the Riot Client's own local API.
//!
//! The Riot Client runs a local HTTPS server while it's open. Its port and
//! password are in a lockfile. Your own chat presence carries Valorant's
//! match state: whether you're in a match, and the score of each team. A
//! score that goes up means a round just ended, which tells the auto-clipper
//! when to stop waiting for more kills and save the round as one clip.
//!
//! It only reads the Riot Client's local API (the same one the client's own
//! UI uses). Nothing touches the game.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{EventKind, GameEvent};

/// Valorant modes without rounds: their scores are kills, not rounds.
const NO_ROUNDS: &[&str] = &["deathmatch", "hurm", "ggteam"];

/// What a presence says about the match.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchState {
    /// "MENUS", "PREGAME" or "INGAME".
    pub loop_state: String,
    pub queue: String,
    pub ally: Option<i64>,
    pub enemy: Option<i64>,
}

/// Reads the base64 JSON in a presence's `private` field. Riot has moved
/// these keys around between versions (flat, or nested under
/// `matchPresenceData` / `partyPresenceData`), so they're searched for anywhere.
pub fn parse_private(b64: &str) -> Option<MatchState> {
    let bytes = base64_decode(b64)?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    let s = |k: &str| find_key(&v, k).and_then(|x| x.as_str()).map(str::to_string);
    let n = |k: &str| find_key(&v, k).and_then(|x| x.as_i64().or_else(|| x.as_str().and_then(|s| s.parse().ok())));
    Some(MatchState {
        loop_state: s("sessionLoopState").or_else(|| s("partyOwnerSessionLoopState"))?,
        queue: s("queueId").unwrap_or_default(),
        ally: n("partyOwnerMatchScoreAllyTeam"),
        enemy: n("partyOwnerMatchScoreEnemyTeam"),
    })
}

fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m.get(key).or_else(|| m.values().find_map(|x| find_key(x, key))),
        Value::Array(a) => a.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Turns successive presences into round signals.
#[derive(Default)]
pub struct Rounds {
    tracking: bool,
    last: Option<(i64, i64)>,
}

impl Rounds {
    /// Feed the latest presence (None: not in Valorant / no presence).
    pub fn feed(&mut self, st: Option<&MatchState>) -> Vec<EventKind> {
        let mut out = Vec::new();
        let live = st.filter(|s| s.loop_state == "INGAME" && !NO_ROUNDS.contains(&s.queue.to_ascii_lowercase().as_str()));
        let score = live.and_then(|s| Some((s.ally?, s.enemy?)));
        if let Some((a, e)) = score {
            if !self.tracking {
                self.tracking = true;
                out.push(EventKind::RoundTracking(true));
            }
            if let Some((la, le)) = self.last {
                // One more round played. Anything else (a new match, a
                // glitch) just becomes the new baseline.
                if a + e == la + le + 1 {
                    out.push(EventKind::RoundEnd { won: a == la + 1 });
                }
            }
            self.last = Some((a, e));
        } else {
            if self.tracking {
                out.push(EventKind::RoundTracking(false));
            }
            self.tracking = false;
            self.last = None;
        }
        out
    }
}

struct Lockfile {
    port: u16,
    password: String,
}

fn read_lockfile() -> Option<Lockfile> {
    let dir = std::env::var_os("LOCALAPPDATA")?;
    let path = std::path::Path::new(&dir).join("Riot Games").join("Riot Client").join("Config").join("lockfile");
    // name:pid:port:password:protocol
    let text = std::fs::read_to_string(path).ok()?;
    let parts: Vec<&str> = text.trim().split(':').collect();
    Some(Lockfile { port: parts.get(2)?.parse().ok()?, password: parts.get(3)?.to_string() })
}

pub fn run(game: String, tx: async_channel::Sender<GameEvent>, stop: Arc<AtomicBool>) {
    let Ok(client) = reqwest::blocking::Client::builder()
        .danger_accept_invalid_certs(true) // the Riot Client serves a self-signed certificate on 127.0.0.1
        .timeout(Duration::from_secs(2))
        .build()
    else {
        return;
    };
    let mut rounds = Rounds::default();
    let mut me = String::new();
    let mut lock: Option<Lockfile> = None;
    let mut logged = false;
    let send = |kind: EventKind| {
        let _ = tx.try_send(GameEvent { kind, at: Instant::now(), game: game.clone() });
    };
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(1000));
        if lock.is_none() {
            lock = read_lockfile();
            me.clear();
        }
        let Some(l) = &lock else { continue };
        let get = |path: &str| -> Option<Value> {
            let r = client.get(format!("https://127.0.0.1:{}{path}", l.port)).basic_auth("riot", Some(&l.password)).send().ok()?;
            if !r.status().is_success() {
                return None;
            }
            r.json().ok()
        };
        if me.is_empty() {
            match get("/chat/v1/session").and_then(|v| v["puuid"].as_str().map(str::to_string)) {
                Some(p) => me = p,
                None => {
                    // The client restarted (new port/password) or chat isn't up yet.
                    lock = None;
                    continue;
                }
            }
        }
        let Some(list) = get("/chat/v4/presences") else {
            lock = None;
            continue;
        };
        let st = list["presences"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["puuid"].as_str() == Some(me.as_str()) && p["product"].as_str() == Some("valorant"))
            .and_then(|p| p["private"].as_str())
            .and_then(parse_private);
        if !logged {
            if let Some(s) = &st {
                logged = true;
                crate::paths::log(format!("valorant presence: {} queue={:?} score={:?}-{:?}", s.loop_state, s.queue, s.ally, s.enemy));
            }
        }
        for kind in rounds.feed(st.as_ref()) {
            if let EventKind::RoundEnd { won } = kind {
                crate::paths::log(format!("valorant round ended ({})", if won { "won" } else { "lost" }));
            }
            send(kind);
        }
    }
    if rounds.tracking {
        send(EventKind::RoundTracking(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in s.as_bytes().chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                out.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
            }
        }
        out
    }

    fn st(loop_state: &str, queue: &str, a: i64, e: i64) -> MatchState {
        MatchState { loop_state: loop_state.into(), queue: queue.into(), ally: Some(a), enemy: Some(e) }
    }

    #[test]
    fn reads_flat_presence() {
        let j = r#"{"isValid":true,"sessionLoopState":"INGAME","queueId":"competitive","partyOwnerMatchScoreAllyTeam":3,"partyOwnerMatchScoreEnemyTeam":2}"#;
        assert_eq!(parse_private(&b64(j)), Some(st("INGAME", "competitive", 3, 2)));
    }

    #[test]
    fn reads_nested_presence() {
        let j = r#"{"isValid":true,"matchPresenceData":{"sessionLoopState":"INGAME","queueId":"unrated"},"partyPresenceData":{"partyOwnerMatchScoreAllyTeam":"7","partyOwnerMatchScoreEnemyTeam":5}}"#;
        assert_eq!(parse_private(&b64(j)), Some(st("INGAME", "unrated", 7, 5)));
    }

    #[test]
    fn score_changes_are_rounds() {
        let mut r = Rounds::default();
        assert_eq!(r.feed(Some(&st("PREGAME", "competitive", 0, 0))), vec![]);
        assert_eq!(r.feed(Some(&st("INGAME", "competitive", 0, 0))), vec![EventKind::RoundTracking(true)]);
        assert_eq!(r.feed(Some(&st("INGAME", "competitive", 0, 0))), vec![]);
        assert_eq!(r.feed(Some(&st("INGAME", "competitive", 1, 0))), vec![EventKind::RoundEnd { won: true }]);
        assert_eq!(r.feed(Some(&st("INGAME", "competitive", 1, 1))), vec![EventKind::RoundEnd { won: false }]);
        // Missed updates or a new match: no round, just a new baseline.
        assert_eq!(r.feed(Some(&st("INGAME", "competitive", 4, 1))), vec![]);
        assert_eq!(r.feed(Some(&st("MENUS", "", 0, 0))), vec![EventKind::RoundTracking(false)]);
    }

    #[test]
    fn deathmatch_has_no_rounds() {
        let mut r = Rounds::default();
        assert_eq!(r.feed(Some(&st("INGAME", "deathmatch", 0, 0))), vec![]);
        assert_eq!(r.feed(Some(&st("INGAME", "deathmatch", 1, 0))), vec![]);
    }
}
