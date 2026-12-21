//! Discord Rich Presence, like Medal's: your Discord status shows the game
//! Luma is clipping, how long you've played and how many clips you saved.
//!
//! It talks to the Discord app on this PC over its local pipe
//! (`\\.\pipe\discord-ipc-N`); nothing goes over the internet from Luma. A
//! thread keeps the connection (retrying while Discord is closed) and sends
//! the status only when it changes.

use std::fs::File;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use serde_json::{json, Value};

/// Luma's Discord application (its name is what Discord shows: "Playing Luma").
/// Empty: Rich Presence is off.
pub const APP_ID: &str = "1578554634153230386";

/// Luma's icon, as Discord shows it. Discord keeps its copy of a picture by
/// address, so the version is in it: each release's is fetched again (GitHub
/// ignores it), and a new logo shows.
const ICON: &str = concat!("https://raw.githubusercontent.com/Evilmanfal/Luma/main/assets/luma.png?v=", env!("CARGO_PKG_VERSION"));
/// The "Get Luma" button: Luma's website.
const DOWNLOAD: &str = "https://evilmanfal.github.io/Luma/";

/// What the status says.
#[derive(Clone, PartialEq, Debug)]
pub struct Presence {
    /// First line, e.g. "VALORANT with Luma". It's also what shows
    /// under your name in member lists (instead of just "Luma").
    pub details: String,
    /// Second line, e.g. "3 clips saved" (empty: none).
    pub state: String,
    /// Unix time it started (Discord counts up from it), if any.
    pub start: Option<i64>,
}

/// The Settings switch and the status Luma wants shown (None: show nothing).
static STATE: Mutex<(bool, Option<Presence>)> = Mutex::new((false, None));
static WAKE: Condvar = Condvar::new();

/// Sets what the status should say.
pub fn set(p: Option<Presence>) {
    let mut s = STATE.lock();
    if s.1 != p {
        s.1 = p;
        WAKE.notify_one();
    }
}

pub fn set_enabled(on: bool) {
    let mut s = STATE.lock();
    if s.0 != on {
        s.0 = on;
        WAKE.notify_one();
    }
}

/// Starts the thread that keeps Discord up to date.
pub fn start() {
    if APP_ID.is_empty() {
        return;
    }
    std::thread::Builder::new()
        .name("discord".into())
        .spawn(run)
        .ok();
}

struct Conn {
    pipe: File,
}

impl Conn {
    /// Connects to the running Discord app (None: it isn't running).
    fn open() -> Option<Conn> {
        for i in 0..10 {
            let path = format!(r"\\.\pipe\discord-ipc-{i}");
            let Ok(pipe) = std::fs::OpenOptions::new().read(true).write(true).open(&path) else { continue };
            let mut c = Conn { pipe };
            if c.send(0, &json!({ "v": 1, "client_id": APP_ID })).is_ok() {
                // Discord answers with READY (or an error, e.g. a wrong app id).
                if let Ok((op, v)) = c.recv() {
                    if op == 1 && v.get("evt").and_then(|e| e.as_str()) == Some("READY") {
                        return Some(c);
                    }
                    crate::paths::log(format!("discord: refused: {v}"));
                }
            }
        }
        None
    }

    fn send(&mut self, op: u32, v: &Value) -> std::io::Result<()> {
        let body = serde_json::to_vec(v)?;
        let mut frame = Vec::with_capacity(8 + body.len());
        frame.extend_from_slice(&op.to_le_bytes());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(&body);
        self.pipe.write_all(&frame)
    }

    fn recv(&mut self) -> std::io::Result<(u32, Value)> {
        let mut head = [0u8; 8];
        self.pipe.read_exact(&mut head)?;
        let op = u32::from_le_bytes(head[..4].try_into().unwrap());
        let len = u32::from_le_bytes(head[4..].try_into().unwrap()) as usize;
        if len > 1 << 20 {
            return Err(std::io::Error::other("discord: reply too big"));
        }
        let mut body = vec![0u8; len];
        self.pipe.read_exact(&mut body)?;
        Ok((op, serde_json::from_slice(&body).unwrap_or(Value::Null)))
    }

    /// Shows `p` (None: clears the status). Waits for Discord's answer.
    fn set_activity(&mut self, p: Option<&Presence>) -> std::io::Result<()> {
        let activity = p.map(|p| {
            let mut a = json!({
                "details": p.details,
                // Member lists show the first line, not the app's name.
                "status_display_type": 2,
                "assets": { "large_image": ICON, "large_text": "Luma" },
                "buttons": [{ "label": "Get Luma", "url": DOWNLOAD }],
            });
            if p.state.chars().count() >= 2 {
                a["state"] = json!(p.state);
            }
            if let Some(s) = p.start {
                a["timestamps"] = json!({ "start": s });
            }
            a
        });
        let msg = json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": activity },
            "nonce": uuid::Uuid::new_v4().to_string(),
        });
        self.send(1, &msg)?;
        let (_, reply) = self.recv()?;
        if reply.get("evt").and_then(|e| e.as_str()) == Some("ERROR") {
            crate::paths::log(format!("discord: {reply}"));
        }
        Ok(())
    }
}

fn run() {
    let mut conn: Option<Conn> = None;
    // What Discord shows now (as far as Luma knows).
    let mut shown: Option<Presence> = None;
    let mut retry_at = Instant::now();
    loop {
        let (enabled, want) = {
            let mut s = STATE.lock();
            loop {
                let (en, w) = (s.0, if s.0 { s.1.clone() } else { None });
                if conn.is_none() {
                    if w.is_none() {
                        WAKE.wait(&mut s);
                        continue;
                    }
                    let now = Instant::now();
                    if now < retry_at {
                        WAKE.wait_until(&mut s, retry_at);
                        continue;
                    }
                } else if w == shown {
                    WAKE.wait(&mut s);
                    continue;
                }
                break (en, w);
            }
        };
        if conn.is_none() {
            conn = Conn::open();
            shown = None;
            if conn.is_none() {
                // Discord isn't running: look again in a while.
                retry_at = Instant::now() + Duration::from_secs(15);
                continue;
            }
        }
        if want == shown {
            continue;
        }
        let c = conn.as_mut().unwrap();
        if c.set_activity(want.as_ref()).is_ok() {
            shown = want;
        } else {
            // Discord closed (or restarted): reconnect.
            conn = None;
            retry_at = Instant::now() + Duration::from_secs(5);
        }
        // Switched off: let go of Discord once the status is cleared.
        if !enabled && shown.is_none() {
            conn = None;
        }
    }
}
