//! Valorant revives, from the game's own log file.
//!
//! After you die, Luma ignores kill banners until the round ends (you're
//! watching a teammate). A Sage revive or Clove's ultimate brings you back
//! mid-round, and your kills count again. The screen can't tell that apart
//! from spectating, but Valorant writes it to
//! `%LOCALAPPDATA%\VALORANT\Saved\Logs\ShooterGame.log`:
//!
//! - `[77476] AcknowledgePossession('Paprika_PC_C_2147393476')`: the agent
//!   you control this round.
//! - `InternalOnActiveGameplayEffectAdded Paprika_PC_C_2147393476
//!   Buff_Thorne_X_ResurrectingPlayer_Production_C`: Sage (Thorne) reviving it.
//! - `... Smonk_PC_C_<id> Buff_Smonk_X_ReactiveRes_Start_C`: Clove (Smonk)
//!   coming back with her ultimate.
//!
//! Reading a log file doesn't touch the game.

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{EventKind, GameEvent};

/// Buffs that mean the agent they land on is coming back to life.
const REVIVE_BUFFS: &[&str] = &["Buff_Thorne_X_ResurrectingPlayer_Production_C", "Buff_Smonk_X_ReactiveRes_Start_C"];

fn log_path() -> Option<PathBuf> {
    let dir = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(dir).join("VALORANT").join("Saved").join("Logs").join("ShooterGame.log"))
}

/// Follows the log line by line and knows which agent is yours.
#[derive(Default)]
pub struct LogReader {
    /// Your agent's actor name, like "Paprika_PC_C_2147393476".
    me: Option<String>,
}

impl LogReader {
    /// One log line; true when it says you were revived.
    pub fn line(&mut self, line: &str) -> bool {
        if let Some(pawn) = possessed(line) {
            // An agent body (not Sova's drone, a spectator pawn...).
            if is_agent(pawn) {
                self.me = Some(pawn.to_string());
            } else if pawn.contains("_PostDeath_PC_C_") {
                // Clove's ultimate puts you in a new body after death.
                return true;
            }
            return false;
        }
        if let (Some(me), true) = (&self.me, line.contains("InternalOnActiveGameplayEffectAdded")) {
            let mut words = line.split_whitespace().skip_while(|w| *w != "InternalOnActiveGameplayEffectAdded").skip(1);
            if let (Some(actor), Some(buff)) = (words.next(), words.next()) {
                return actor == me && REVIVE_BUFFS.contains(&buff);
            }
        }
        false
    }
}

/// The pawn in `[123] AcknowledgePossession('Name')`.
fn possessed(line: &str) -> Option<&str> {
    let rest = line.split("] AcknowledgePossession('").nth(1)?;
    rest.split('\'').next()
}

/// "Paprika_PC_C_2147393476": one word, then `_PC_C_` and digits.
fn is_agent(pawn: &str) -> bool {
    match pawn.split_once("_PC_C_") {
        Some((name, id)) => !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric()) && id.chars().all(|c| c.is_ascii_digit()),
        None => false,
    }
}

/// Follows a growing file: each call returns the whole lines added since the last.
#[derive(Default)]
struct Tail {
    pos: u64,
    partial: String,
}

impl Tail {
    fn read(&mut self, path: &std::path::Path) -> Option<String> {
        let mut f = std::fs::File::open(path).ok()?;
        let len = f.metadata().ok()?.len();
        if len < self.pos {
            // A new log (the game restarted): read it from the top.
            self.pos = 0;
            self.partial.clear();
        }
        if len == self.pos {
            return Some(String::new());
        }
        f.seek(SeekFrom::Start(self.pos)).ok()?;
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes).ok()?;
        self.pos += bytes.len() as u64;
        self.partial.push_str(&String::from_utf8_lossy(&bytes));
        // Keep a line that isn't finished yet for next time.
        let done = self.partial.rfind('\n').map(|i| i + 1).unwrap_or(0);
        Some(self.partial.drain(..done).collect())
    }
}

pub fn run(game: String, tx: async_channel::Sender<GameEvent>, stop: Arc<AtomicBool>) {
    let Some(path) = log_path() else { return };
    let mut reader = LogReader::default();
    let mut tail = Tail::default();
    // The first read catches up on the match so far (to learn your agent);
    // only revives after that are news.
    let mut caught_up = false;
    while !stop.load(Ordering::Relaxed) {
        if let Some(text) = tail.read(&path) {
            for line in text.lines() {
                if reader.line(line) && caught_up {
                    crate::paths::log("valorant: you were revived");
                    let _ = tx.try_send(GameEvent { kind: EventKind::Revive, at: Instant::now(), game: game.clone() });
                }
            }
            caught_up = true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Lines from a real ShooterGame.log (Nov 30: Sage revived the player on Gekko, "Paprika").
    const POSSESS: &str = "[2026.11.30-18.32.00:959][506]LogPlayerController: Warning: [77476] AcknowledgePossession('Paprika_PC_C_2147393476')";
    const SAGE_ON_ME: &str =
        "[2026.11.30-18.43.54:299][714]LogAbilitySystem: Warning: InternalOnActiveGameplayEffectAdded Paprika_PC_C_2147393476 Buff_Thorne_X_ResurrectingPlayer_Production_C";
    const SAGE_ON_OTHER: &str =
        "[2026.11.30-18.49.37:895][766]LogAbilitySystem: Warning: InternalOnActiveGameplayEffectAdded Smonk_PC_C_2147393874 Buff_Thorne_X_ResurrectingPlayer_Production_C";
    const DRONE: &str = "[2026.12.04-01.38.48:742][640]LogPlayerController: Warning: [77476] AcknowledgePossession('Pawn_Hunter_E_Drone_C_2147300431')";

    #[test]
    fn sage_reviving_you() {
        let mut r = LogReader::default();
        assert!(!r.line(SAGE_ON_ME), "no agent known yet");
        assert!(!r.line(POSSESS));
        assert!(!r.line(SAGE_ON_OTHER), "a teammate's revive isn't yours");
        assert!(r.line(SAGE_ON_ME));
    }

    #[test]
    fn drone_is_not_your_agent() {
        let mut r = LogReader::default();
        r.line(POSSESS);
        r.line(DRONE);
        assert!(r.line(SAGE_ON_ME), "still on Gekko after flying Sova's drone");
    }

    #[test]
    fn clove_ult_after_death() {
        let mut r = LogReader::default();
        r.line("[x][1]LogPlayerController: Warning: [77476] AcknowledgePossession('Smonk_PC_C_2147393874')");
        assert!(!r.line("[x][1]LogAbilitySystem: Warning: InternalOnActiveGameplayEffectAdded Smonk_PC_C_2147393377 Buff_Smonk_X_ReactiveRes_Start_C"));
        assert!(r.line("[x][1]LogAbilitySystem: Warning: InternalOnActiveGameplayEffectAdded Smonk_PC_C_2147393874 Buff_Smonk_X_ReactiveRes_Start_C"));
        assert!(r.line("[x][1]LogPlayerController: Warning: [77476] AcknowledgePossession('Smonk_PostDeath_PC_C_2147331535')"));
    }

    /// Lists the revives found in real logs:
    /// `cargo test valorant_log::tests::scan_logs -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn scan_logs() {
        let dir = log_path().unwrap().parent().unwrap().to_path_buf();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with("ShooterGame") {
                continue;
            }
            let text = String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).to_string();
            let mut r = LogReader::default();
            let mut agents = std::collections::BTreeSet::new();
            for line in text.lines() {
                if r.line(line) {
                    println!("{name}: revive: {}", &line[..line.len().min(160)]);
                }
                if let Some(me) = &r.me {
                    agents.insert(me.split("_PC_C_").next().unwrap_or("").to_string());
                }
            }
            println!("{name}: your agents {agents:?}");
        }
    }

    #[test]
    fn agent_names() {
        assert!(is_agent("Hunter_PC_C_2147340664"));
        assert!(!is_agent("Pawn_Hunter_E_Drone_C_2147300431"));
        assert!(!is_agent("DefaultPawn_2147434597"));
        assert!(!is_agent("Smonk_PostDeath_PC_C_2147331535"));
    }
}
