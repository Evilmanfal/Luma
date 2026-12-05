//! Auto-clipping: game events (kills, deaths, aces, round wins,
//! objectives) from each game's own API or from reading the screen, turned
//! into clips. Events close together become one clip. In round-based games
//! that report rounds (Valorant), a round's kills become one clip, saved
//! when the round ends.

pub mod gsi;
pub mod lol;
pub mod riot;
pub mod valorant;
pub mod valorant_log;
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
    /// A round just ended (rounds reported by the game).
    RoundEnd { won: bool },
    /// The game started (true) or stopped (false) reporting rounds.
    RoundTracking(bool),
    /// You were brought back to life mid-round (Sage, Clove).
    Revive,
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
            EventKind::RoundEnd { .. } => "Round end".into(),
            EventKind::RoundTracking(_) => String::new(),
            EventKind::Revive => "Revive".into(),
        }
    }

    pub fn trigger(&self) -> &'static str {
        match self {
            EventKind::Kill => "kill",
            EventKind::MultiKill(_) => "multikill",
            EventKind::Ace => "ace",
            EventKind::Death => "death",
            EventKind::Assist => "assist",
            EventKind::RoundWin | EventKind::RoundEnd { .. } | EventKind::RoundTracking(_) => "round",
            EventKind::Revive => "revive",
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

/// Seconds kept after a round ends (the round's result on screen).
pub const ROUND_END_AFTER: u32 = 3;

/// Replay buffer length for games that clip whole rounds: from a round's
/// first kill (minus "seconds before") to its end. About 375 MB of memory at
/// the "high" preset's 25 Mbps.
pub const ROUND_BUFFER_SECS: u32 = 120;

/// Groups events and decides when a clip should be saved.
pub struct AutoClipper {
    pending: Option<Pending>,
    /// The game reports rounds: a group waits for its round to end.
    rounds: bool,
    kills_in_round: u32,
    /// The round ended: save the pending group now.
    round_over: bool,
    /// When you died this round. Until the round ends you're watching a
    /// teammate, and the kills you see are theirs.
    dead_at: Option<Instant>,
}

/// A kill banner this soon after your death is still yours (a trade: your
/// shot and theirs landed together, and the banner shows a moment later).
const TRADE_GRACE: std::time::Duration = std::time::Duration::from_millis(1500);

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
    /// Seconds after "now" to keep recording.
    pub after: u32,
    pub trigger: String,
    pub events: Vec<(f64, String)>,
}

impl AutoClipper {
    pub fn new() -> Self {
        AutoClipper { pending: None, rounds: false, kills_in_round: 0, round_over: false, dead_at: None }
    }

    pub fn wanted(cfg: &AutoClip, kind: &EventKind) -> bool {
        match kind {
            // Every kill joins its group; `min_kills` is checked when the group is saved.
            EventKind::Kill | EventKind::MultiKill(_) | EventKind::Ace => cfg.kills,
            EventKind::Death => cfg.deaths,
            EventKind::Assist => cfg.assists,
            EventKind::RoundWin => cfg.round_wins,
            EventKind::Objective(_) => cfg.objectives,
            EventKind::RoundEnd { .. } | EventKind::RoundTracking(_) | EventKind::Revive => false,
        }
    }

    pub fn push(&mut self, cfg: &AutoClip, mut ev: GameEvent) {
        match ev.kind {
            EventKind::RoundTracking(on) => {
                self.rounds = on;
                self.kills_in_round = 0;
                self.dead_at = None;
                // Rounds stopped (match over, game closed): a waiting group
                // is saved now instead of being forgotten.
                if !on && self.pending.is_some() {
                    self.round_over = true;
                }
                return;
            }
            EventKind::RoundEnd { won } => {
                self.kills_in_round = 0;
                self.dead_at = None;
                if won && cfg.enabled && Self::wanted(cfg, &EventKind::RoundWin) {
                    self.add(GameEvent { kind: EventKind::RoundWin, ..ev });
                }
                if self.pending.is_some() {
                    self.round_over = true;
                }
                return;
            }
            EventKind::Death if self.rounds => {
                self.dead_at.get_or_insert(ev.at);
            }
            EventKind::Revive => {
                // Back in the fight: kills are yours again (and a second
                // death is counted from scratch).
                self.dead_at = None;
                return;
            }
            EventKind::Kill if self.rounds && self.dead_at.is_some_and(|d| ev.at > d + TRADE_GRACE) => {
                // Spectating after your death: a teammate's kill, not yours.
                return;
            }
            EventKind::Kill if self.rounds => {
                // Count the round's kills: the 2nd is a double kill, the 5th an ace.
                self.kills_in_round += 1;
                ev.kind = match self.kills_in_round {
                    1 => EventKind::Kill,
                    n if n >= 5 => EventKind::Ace,
                    n => EventKind::MultiKill(n),
                };
            }
            _ => {}
        }
        if !cfg.enabled {
            return;
        }
        if Self::wanted(cfg, &ev.kind) {
            self.add(ev);
        }
    }

    fn add(&mut self, ev: GameEvent) {
        match &mut self.pending {
            Some(p) => {
                p.last = ev.at;
                p.events.push(ev);
            }
            None => self.pending = Some(Pending { first: ev.at, last: ev.at, events: vec![ev] }),
        }
    }

    /// Call often. Returns a plan once the group is complete: its round
    /// ended, or (without rounds) `after_secs` passed since the last event.
    /// `buffer_secs` is how much the replay buffer holds: a group that would
    /// outgrow it is saved before its first moment falls out.
    pub fn poll(&mut self, cfg: &AutoClip, buffer_secs: u32) -> Option<ClipPlan> {
        let p = self.pending.as_ref()?;
        let now = Instant::now();
        let age = now.duration_since(p.first).as_secs() + cfg.before_secs as u64;
        let after = if std::mem::take(&mut self.round_over) {
            ROUND_END_AFTER
        } else if self.rounds {
            // Waiting for the round to end, unless the buffer is about to lose the start.
            if age + 5 < buffer_secs as u64 {
                return None;
            }
            0
        } else {
            // Keep a group from growing past 90 s.
            let too_long = now.duration_since(p.first).as_secs() > 90;
            if now.duration_since(p.last).as_secs() < cfg.after_secs as u64 && !too_long {
                return None;
            }
            0
        };
        let p = self.pending.take()?;
        let kills = group_kills(&p.events);
        // Too few kills for a clip, and nothing else worth one in the group.
        let other = p.events.iter().any(|e| !is_kill(&e.kind));
        if kills < cfg.min_kills && !other {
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
        Some(ClipPlan { game: p.events[0].game.clone(), before, after, trigger, events })
    }
}

fn is_kill(k: &EventKind) -> bool {
    matches!(k, EventKind::Kill | EventKind::MultiKill(_) | EventKind::Ace)
}

/// How many kills a group stands for. Valorant and CS2 send one event per
/// kill, already counted for the round (Kill, MultiKill(2), ... Ace).
/// League sends a Kill per kill plus separate Multikill and Ace events.
/// The larger of "plain kills" and "highest count reached" fits both.
fn group_kills(events: &[GameEvent]) -> u32 {
    let plain = events.iter().filter(|e| e.kind == EventKind::Kill).count() as u32;
    let reached = events
        .iter()
        .map(|e| match e.kind {
            EventKind::MultiKill(n) => n,
            EventKind::Ace => 5,
            _ => 0,
        })
        .max()
        .unwrap_or(0);
    plain.max(reached)
}

/// Starts the right event sources for a game. Events arrive on `tx`.
/// `screen`: sources that read the screen may run.
pub fn start_for(game: &crate::games::RunningGame, tx: async_channel::Sender<GameEvent>, stop: std::sync::Arc<std::sync::atomic::AtomicBool>, shared: std::sync::Arc<crate::capture::video::VideoShared>, screen: bool) {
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
        EventSource::Screen if screen => {
            std::thread::spawn(move || vision::run(name, tx, stop, shared));
        }
        EventSource::ValorantBanner => {
            // Kills and deaths from the screen, revives from the game's log,
            // rounds from the Riot Client.
            if screen {
                let (n, t, s) = (name.clone(), tx.clone(), stop.clone());
                std::thread::spawn(move || valorant::run(n, t, s, shared));
                let (n, t, s) = (name.clone(), tx.clone(), stop.clone());
                std::thread::spawn(move || valorant_log::run(n, t, s));
            }
            std::thread::spawn(move || riot::run(name, tx, stop));
        }
        EventSource::Screen | EventSource::None => {}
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
        let plan = a.poll(&cfg, 60).unwrap();
        assert_eq!(plan.trigger, "multikill");
        assert_eq!(plan.events.len(), 2);
        assert!(plan.before >= 24 && plan.before <= 26, "{}", plan.before);
    }

    fn ev(kind: EventKind, secs_ago: u64) -> GameEvent {
        GameEvent { kind, at: Instant::now() - Duration::from_secs(secs_ago), game: "VALORANT".into() }
    }

    #[test]
    fn round_kills_wait_for_round_end() {
        let cfg = AutoClip { after_secs: 0, ..Default::default() };
        let mut a = AutoClipper::new();
        a.push(&cfg, ev(EventKind::RoundTracking(true), 60));
        a.push(&cfg, ev(EventKind::Kill, 40));
        a.push(&cfg, ev(EventKind::Kill, 20));
        // Long after the kills, still no clip: the round isn't over.
        assert!(a.poll(&cfg, 120).is_none());
        a.push(&cfg, ev(EventKind::Kill, 5));
        a.push(&cfg, ev(EventKind::RoundEnd { won: true }, 0));
        let plan = a.poll(&cfg, 120).unwrap();
        let labels: Vec<&str> = plan.events.iter().map(|e| e.1.as_str()).collect();
        assert_eq!(labels, ["Kill", "Double kill", "Triple kill"]);
        assert_eq!(plan.trigger, "multikill");
        assert_eq!(plan.after, ROUND_END_AFTER);
        // From 15 s before the first kill.
        assert!(plan.before >= 54 && plan.before <= 56, "{}", plan.before);
        // The next round counts from one again.
        a.push(&cfg, ev(EventKind::Kill, 0));
        a.push(&cfg, ev(EventKind::RoundEnd { won: false }, 0));
        assert_eq!(a.poll(&cfg, 120).unwrap().events[0].1, "Kill");
    }

    #[test]
    fn fifth_kill_in_a_round_is_an_ace() {
        let cfg = AutoClip::default();
        let mut a = AutoClipper::new();
        a.push(&cfg, ev(EventKind::RoundTracking(true), 30));
        for s in [25, 20, 15, 10, 5] {
            a.push(&cfg, ev(EventKind::Kill, s));
        }
        a.push(&cfg, ev(EventKind::RoundEnd { won: true }, 0));
        let plan = a.poll(&cfg, 120).unwrap();
        assert_eq!(plan.trigger, "ace");
        assert_eq!(plan.events.last().unwrap().1, "Ace");
    }

    #[test]
    fn long_round_saves_before_buffer_runs_out() {
        let cfg = AutoClip::default();
        let mut a = AutoClipper::new();
        a.push(&cfg, ev(EventKind::RoundTracking(true), 120));
        a.push(&cfg, ev(EventKind::Kill, 100));
        // 100 s ago + 15 s before = 115 s, the buffer holds 120: save now.
        let plan = a.poll(&cfg, 120).unwrap();
        assert_eq!(plan.after, 0);
        assert!(a.poll(&cfg, 120).is_none());
    }

    #[test]
    fn match_end_saves_a_waiting_round() {
        let cfg = AutoClip::default();
        let mut a = AutoClipper::new();
        a.push(&cfg, ev(EventKind::RoundTracking(true), 30));
        a.push(&cfg, ev(EventKind::Kill, 10));
        assert!(a.poll(&cfg, 120).is_none());
        a.push(&cfg, ev(EventKind::RoundTracking(false), 0));
        assert!(a.poll(&cfg, 120).is_some());
    }

    #[test]
    fn rounds_below_the_kill_minimum_are_skipped() {
        let cfg = AutoClip { min_kills: 3, ..Default::default() };
        let mut a = AutoClipper::new();
        a.push(&cfg, ev(EventKind::RoundTracking(true), 60));
        a.push(&cfg, ev(EventKind::Kill, 20));
        a.push(&cfg, ev(EventKind::Kill, 10));
        a.push(&cfg, ev(EventKind::RoundEnd { won: true }, 0));
        assert!(a.poll(&cfg, 120).is_none(), "a 2K is under 3+");
        for s in [30, 20, 10] {
            a.push(&cfg, ev(EventKind::Kill, s));
        }
        a.push(&cfg, ev(EventKind::RoundEnd { won: false }, 0));
        assert_eq!(a.poll(&cfg, 120).unwrap().events.len(), 3, "a 3K makes it");
    }

    #[test]
    fn aces_only() {
        let cfg = AutoClip { min_kills: 5, ..Default::default() };
        let mut a = AutoClipper::new();
        a.push(&cfg, ev(EventKind::RoundTracking(true), 60));
        for s in [40, 30, 20, 10] {
            a.push(&cfg, ev(EventKind::Kill, s));
        }
        a.push(&cfg, ev(EventKind::RoundEnd { won: true }, 0));
        assert!(a.poll(&cfg, 120).is_none(), "a 4K is not an ace");
        for s in [50, 40, 30, 20, 10] {
            a.push(&cfg, ev(EventKind::Kill, s));
        }
        a.push(&cfg, ev(EventKind::RoundEnd { won: true }, 0));
        assert_eq!(a.poll(&cfg, 120).unwrap().trigger, "ace");
    }

    #[test]
    fn league_style_kills_count_once() {
        // League sends a Kill per kill and a separate Multikill event.
        let cfg = AutoClip { min_kills: 2, after_secs: 0, ..Default::default() };
        let mut a = AutoClipper::new();
        a.push(&cfg, ev(EventKind::Kill, 10));
        assert!(a.poll(&cfg, 60).is_none(), "one kill is under 2+");
        a.push(&cfg, ev(EventKind::Kill, 10));
        a.push(&cfg, ev(EventKind::Kill, 8));
        a.push(&cfg, ev(EventKind::MultiKill(2), 8));
        assert_eq!(group_kills(&a.pending.as_ref().unwrap().events), 2);
        assert!(a.poll(&cfg, 60).is_some());
    }

    #[test]
    fn other_moments_still_clip_under_the_minimum() {
        let cfg = AutoClip { min_kills: 3, after_secs: 0, ..Default::default() };
        let mut a = AutoClipper::new();
        a.push(&cfg, ev(EventKind::Kill, 10));
        a.push(&cfg, ev(EventKind::Objective("Baron".into()), 8));
        assert!(a.poll(&cfg, 60).is_some());
    }

    #[test]
    fn kills_while_spectating_are_not_yours() {
        let cfg = AutoClip::default();
        let mut a = AutoClipper::new();
        a.push(&cfg, ev(EventKind::RoundTracking(true), 60));
        a.push(&cfg, ev(EventKind::Kill, 40));
        a.push(&cfg, ev(EventKind::Death, 30));
        // A trade: your banner shows just after your death.
        a.push(&cfg, GameEvent { at: Instant::now() - Duration::from_millis(29_500), ..ev(EventKind::Kill, 0) });
        // A teammate's kills while you watch them.
        a.push(&cfg, ev(EventKind::Kill, 20));
        a.push(&cfg, ev(EventKind::Kill, 10));
        a.push(&cfg, ev(EventKind::RoundEnd { won: true }, 0));
        let labels: Vec<String> = a.poll(&cfg, 120).unwrap().events.into_iter().map(|e| e.1).collect();
        assert_eq!(labels, ["Kill", "Double kill"]);
        // Alive again next round.
        a.push(&cfg, ev(EventKind::Kill, 0));
        a.push(&cfg, ev(EventKind::RoundEnd { won: false }, 0));
        assert_eq!(a.poll(&cfg, 120).unwrap().events[0].1, "Kill");
    }

    #[test]
    fn kills_after_a_revive_are_yours() {
        let cfg = AutoClip::default();
        let mut a = AutoClipper::new();
        a.push(&cfg, ev(EventKind::RoundTracking(true), 90));
        a.push(&cfg, ev(EventKind::Kill, 80));
        a.push(&cfg, ev(EventKind::Death, 60));
        a.push(&cfg, ev(EventKind::Kill, 50)); // a teammate's, while you watch
        a.push(&cfg, ev(EventKind::Revive, 40)); // Sage brings you back
        a.push(&cfg, ev(EventKind::Kill, 30));
        a.push(&cfg, ev(EventKind::Death, 20)); // and you die again
        a.push(&cfg, ev(EventKind::Kill, 10)); // a teammate's again
        a.push(&cfg, ev(EventKind::RoundEnd { won: true }, 0));
        let labels: Vec<String> = a.poll(&cfg, 120).unwrap().events.into_iter().map(|e| e.1).collect();
        assert_eq!(labels, ["Kill", "Double kill"]);
    }

    #[test]
    fn round_win_alone_is_a_clip_when_wanted() {
        let mut a = AutoClipper::new();
        let off = AutoClip::default();
        a.push(&off, ev(EventKind::RoundTracking(true), 30));
        a.push(&off, ev(EventKind::RoundEnd { won: true }, 0));
        assert!(a.poll(&off, 120).is_none());
        let on = AutoClip { round_wins: true, ..Default::default() };
        a.push(&on, ev(EventKind::RoundEnd { won: true }, 0));
        assert_eq!(a.poll(&on, 120).unwrap().events[0].1, "Round win");
    }
}
