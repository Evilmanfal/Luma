//! Auto-clipping: game events (kills, deaths, aces, round wins,
//! objectives) from each game's own API or from reading the screen, turned
//! into clips. Events close together become one clip.

pub mod gsi;
pub mod lol;
pub mod valorant;
pub mod vision;

use std::time::Instant;

use crate::settings::AutoClip;

#[derive(Clone, Debug, PartialEq)]
pub enum EventKind {
    Kill,
    MultiKill(u32),
    Ace,
    Death,
    Assist,
    RoundWin,
    Objective(String),
}

impl EventKind {
    pub fn label(&self) -> String {
        match self {
            EventKind::Kill => "Kill".into(),
            EventKind::MultiKill(2) => "Double kill".into(),
            EventKind::MultiKill(3) => "Triple kill".into(),
            EventKind::MultiKill(4) => "Quadra kill".into(),
            EventKind::MultiKill(n) if *n >= 5 => "Penta kill".into(),
            EventKind::MultiKill(n) => format!("{n} kills"),
            EventKind::Ace => "Ace".into(),
            EventKind::Death => "Death".into(),
            EventKind::Assist => "Assist".into(),
            EventKind::RoundWin => "Round win".into(),
            EventKind::Objective(o) => o.clone(),
        }
    }

    pub fn trigger(&self) -> &'static str {
        match self {
            EventKind::Kill => "kill",
            EventKind::MultiKill(_) => "multikill",
            EventKind::Ace => "ace",
            EventKind::Death => "death",
            EventKind::Assist => "assist",
            EventKind::RoundWin => "round",
            EventKind::Objective(_) => "objective",
        }
    }
}

#[derive(Clone, Debug)]
pub struct GameEvent {
    pub kind: EventKind,
    pub at: Instant,
    pub game: String,
}

/// Groups events and decides when a clip should be saved.
pub struct AutoClipper {
    pending: Option<Pending>,
    kills_in_group: u32,
}

struct Pending {
    first: Instant,
    last: Instant,
    events: Vec<GameEvent>,
}

/// A finished group: save a clip covering `[first - before, last + after]`.
pub struct ClipPlan {
    pub game: String,
    /// Seconds before "now" the clip should start.
    pub before: u32,
    pub trigger: String,
    pub events: Vec<(f64, String)>,
}

impl AutoClipper {
    pub fn new() -> Self {
        AutoClipper { pending: None, kills_in_group: 0 }
    }

    pub fn wanted(cfg: &AutoClip, kind: &EventKind) -> bool {
        match kind {
            EventKind::Kill => cfg.kills && !cfg.multi_kills_only,
            EventKind::MultiKill(_) | EventKind::Ace => cfg.kills,
            EventKind::Death => cfg.deaths,
            EventKind::Assist => cfg.assists,
            EventKind::RoundWin => cfg.round_wins,
            EventKind::Objective(_) => cfg.objectives,
        }
    }

    pub fn push(&mut self, cfg: &AutoClip, ev: GameEvent) {
        if !cfg.enabled {
            return;
        }
        let counts = Self::wanted(cfg, &ev.kind) || (cfg.multi_kills_only && ev.kind == EventKind::Kill);
        if !counts {
            return;
        }
        if matches!(ev.kind, EventKind::Kill | EventKind::MultiKill(_)) {
            self.kills_in_group += 1;
        }
        match &mut self.pending {
            Some(p) => {
                p.last = ev.at;
                p.events.push(ev);
            }
            None => self.pending = Some(Pending { first: ev.at, last: ev.at, events: vec![ev] }),
        }
    }

    /// Call often. Returns a plan once `after_secs` passed since the last event.
    pub fn poll(&mut self, cfg: &AutoClip) -> Option<ClipPlan> {
        let p = self.pending.as_ref()?;
        let now = Instant::now();
        // Keep a group from growing past 90 s.
        let too_long = now.duration_since(p.first).as_secs() > 90;
        if now.duration_since(p.last).as_secs() < cfg.after_secs as u64 && !too_long {
            return None;
        }
        let p = self.pending.take()?;
        let kills = std::mem::take(&mut self.kills_in_group);
        // "Multi-kills only": a group of plain kills needs at least two.
        let only_single_kills = p.events.iter().all(|e| e.kind == EventKind::Kill);
        if cfg.multi_kills_only && only_single_kills && kills < 2 {
            return None;
        }
        let clip_start = p.first - std::time::Duration::from_secs(cfg.before_secs as u64);
        let before = now.saturating_duration_since(clip_start).as_secs() as u32;
        let best = p
            .events
            .iter()
            .max_by_key(|e| match e.kind {
                EventKind::Ace => 10,
                EventKind::MultiKill(n) => n,
                EventKind::Objective(_) => 2,
                _ => 1,
            })
            .map(|e| e.kind.clone())
            .unwrap_or(EventKind::Kill);
        let trigger = if kills >= 2 && !matches!(best, EventKind::Ace | EventKind::MultiKill(_)) {
            EventKind::MultiKill(kills).trigger().to_string()
        } else {
            best.trigger().to_string()
        };
        let events = p.events.iter().map(|e| (e.at.saturating_duration_since(clip_start).as_secs_f64(), e.kind.label())).collect();
        Some(ClipPlan { game: p.events[0].game.clone(), before, trigger, events })
    }
}

/// Starts the right event source for a game. Events arrive on `tx`.
pub fn start_for(game: &crate::games::RunningGame, tx: async_channel::Sender<GameEvent>, stop: std::sync::Arc<std::sync::atomic::AtomicBool>, shared: std::sync::Arc<crate::capture::video::VideoShared>) {
    use crate::games::EventSource;
    let name = game.name.clone();
    match game.events {
        EventSource::LolLive => {
            std::thread::spawn(move || lol::run(name, tx, stop));
        }
        EventSource::Cs2Gsi | EventSource::DotaGsi => {
            gsi::ensure_configs();
            gsi::listen(tx, stop, name);
        }
        EventSource::Screen => {
            std::thread::spawn(move || vision::run(name, tx, stop, shared));
        }
        EventSource::ValorantBanner => {
            std::thread::spawn(move || valorant::run(name, tx, stop, shared));
        }
        EventSource::None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn assists_follow_their_switch() {
        let on = AutoClip { assists: true, ..Default::default() };
        let off = AutoClip { assists: false, ..Default::default() };
        assert!(AutoClipper::wanted(&on, &EventKind::Assist));
        assert!(!AutoClipper::wanted(&off, &EventKind::Assist));
    }

    #[test]
    fn groups_close_events() {
        let cfg = AutoClip { after_secs: 0, ..Default::default() };
        let mut a = AutoClipper::new();
        let t = Instant::now() - Duration::from_secs(10);
        a.push(&cfg, GameEvent { kind: EventKind::Kill, at: t, game: "X".into() });
        a.push(&cfg, GameEvent { kind: EventKind::Kill, at: t + Duration::from_secs(3), game: "X".into() });
        let plan = a.poll(&cfg).unwrap();
        assert_eq!(plan.trigger, "multikill");
        assert_eq!(plan.events.len(), 2);
        assert!(plan.before >= 24 && plan.before <= 26, "{}", plan.before);
    }
}
