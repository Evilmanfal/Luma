//! Counter-Strike 2 and Dota 2: Valve's Game State Integration. The game
//! POSTs its state as JSON to a local URL listed in a small .cfg file in its
//! folder; Luma writes that file and listens on 127.0.0.1:3271.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{EventKind, GameEvent};

const PORT: u16 = 3271;
const AUTH: &str = "luma-gsi";

fn cfg_body(name: &str) -> String {
    format!(
        "\"{name}\"\n{{\n \"uri\" \"http://127.0.0.1:{PORT}/\"\n \"timeout\" \"5.0\"\n \"buffer\" \"0.1\"\n \"throttle\" \"0.1\"\n \"heartbeat\" \"30.0\"\n \"auth\" {{ \"token\" \"{AUTH}\" }}\n \"data\"\n {{\n  \"provider\" \"1\"\n  \"map\" \"1\"\n  \"round\" \"1\"\n  \"player_id\" \"1\"\n  \"player_state\" \"1\"\n  \"player_match_stats\" \"1\"\n  \"player\" \"1\"\n  \"hero\" \"1\"\n }}\n}}\n"
    )
}

/// Steam library folders (from the registry and libraryfolders.vdf).
pub fn steam_libraries() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(steam) = steam_path() else { return out };
    out.push(steam.clone());
    if let Ok(vdf) = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")) {
        for line in vdf.lines() {
            let l = line.trim();
            if let Some(rest) = l.strip_prefix("\"path\"") {
                let p = rest.trim().trim_matches('"').replace("\\\\", "\\");
                let p = PathBuf::from(p);
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

fn steam_path() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let key = crate::win::wide("Software\\Valve\\Steam");
    let val = crate::win::wide("SteamPath");
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut size) };
    if r != 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len]).replace('/', "\\")))
}

/// Writes the GSI config into CS2 and Dota 2 if they're installed.
pub fn ensure_configs() {
    for lib in steam_libraries() {
        let common = lib.join("steamapps").join("common");
        let cs2 = common.join("Counter-Strike Global Offensive").join("game").join("csgo").join("cfg");
        // (The `_reel.cfg` files are from when Luma was called Reel.)
        if cs2.exists() {
            let _ = std::fs::write(cs2.join("gamestate_integration_luma.cfg"), cfg_body("Luma"));
            let _ = std::fs::remove_file(cs2.join("gamestate_integration_reel.cfg"));
        }
        let dota = common.join("dota 2 beta").join("game").join("dota").join("cfg");
        if dota.exists() {
            let dir = dota.join("gamestate_integration");
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("gamestate_integration_luma.cfg"), cfg_body("Luma"));
            let _ = std::fs::remove_file(dir.join("gamestate_integration_reel.cfg"));
        }
    }
}

static LISTENING: AtomicBool = AtomicBool::new(false);

/// Starts the local listener (once) and turns state changes into events.
pub fn listen(tx: async_channel::Sender<GameEvent>, stop: Arc<AtomicBool>, game: String) {
    if LISTENING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let server = match tiny_http::Server::http(("127.0.0.1", PORT)) {
            Ok(s) => s,
            Err(e) => {
                crate::paths::log(format!("GSI listener failed: {e}"));
                LISTENING.store(false, Ordering::SeqCst);
                return;
            }
        };
        let mut tracker = Tracker::default();
        while !stop.load(Ordering::Relaxed) {
            let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(500)) else { continue };
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let _ = req.respond(tiny_http::Response::empty(200));
            let Ok(v) = serde_json::from_str::<Value>(&body) else { continue };
            if v["auth"]["token"].as_str() != Some(AUTH) {
                continue;
            }
            for kind in tracker.update(&v) {
                let _ = tx.try_send(GameEvent { kind, at: Instant::now(), game: game.clone() });
            }
        }
        LISTENING.store(false, Ordering::SeqCst);
    });
}

use std::io::Read;

/// Remembers the last state to spot changes.
#[derive(Default)]
pub struct Tracker {
    round_kills: i64,
    kills: i64,
    deaths: i64,
    round: i64,
    last_round_phase: String,
    /// The first message only sets the starting point (joining mid-match isn't a kill).
    primed: bool,
}

impl Tracker {
    pub fn update(&mut self, v: &Value) -> Vec<EventKind> {
        let mut out = Vec::new();
        let app = v["provider"]["appid"].as_i64().unwrap_or(0);
        if !self.primed {
            self.primed = true;
            self.round_kills = v["player"]["state"]["round_kills"].as_i64().unwrap_or(0);
            self.kills = v["player"]["kills"].as_i64().unwrap_or(0);
            self.deaths = v["player"]["match_stats"]["deaths"].as_i64().or(v["player"]["deaths"].as_i64()).unwrap_or(0);
            self.last_round_phase = v["round"]["phase"].as_str().unwrap_or("").to_string();
            return out;
        }
        if app == 730 {
            // CS2: only count the local player (spectating shows others).
            let me = v["provider"]["steamid"].as_str();
            let player = &v["player"];
            if me.is_some() && player["steamid"].as_str() == me {
                let rk = player["state"]["round_kills"].as_i64().unwrap_or(0);
                if rk > self.round_kills {
                    out.push(match rk {
                        5 => EventKind::Ace,
                        n if n >= 2 => EventKind::MultiKill(n as u32),
                        _ => EventKind::Kill,
                    });
                }
                self.round_kills = rk;
                let d = player["match_stats"]["deaths"].as_i64().unwrap_or(self.deaths);
                if d > self.deaths {
                    out.push(EventKind::Death);
                }
                self.deaths = d;
                let phase = v["round"]["phase"].as_str().unwrap_or("").to_string();
                let win = v["round"]["win_team"].as_str();
                if phase == "over" && self.last_round_phase != "over" && win.is_some() && win == player["team"].as_str() {
                    out.push(EventKind::RoundWin);
                }
                self.last_round_phase = phase;
            }
        } else if app == 570 {
            // Dota 2
            let p = &v["player"];
            let k = p["kills"].as_i64().unwrap_or(self.kills);
            if k > self.kills {
                let streak = p["kill_streak"].as_i64().unwrap_or(0);
                out.push(if streak >= 2 { EventKind::MultiKill(streak.min(5) as u32) } else { EventKind::Kill });
            }
            self.kills = k;
            let d = p["deaths"].as_i64().unwrap_or(self.deaths);
            if d > self.deaths {
                out.push(EventKind::Death);
            }
            self.deaths = d;
            let _ = self.round;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cs2_kills() {
        let mut t = Tracker::default();
        let mk = |rk: i64| serde_json::json!({"provider":{"appid":730,"steamid":"1"},"player":{"steamid":"1","team":"CT","state":{"round_kills":rk},"match_stats":{"deaths":0}},"round":{"phase":"live"}});
        assert!(t.update(&mk(0)).is_empty());
        assert_eq!(t.update(&mk(1)), vec![EventKind::Kill]);
        assert_eq!(t.update(&mk(2)), vec![EventKind::MultiKill(2)]);
    }
}
