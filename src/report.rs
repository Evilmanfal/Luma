//! Bug reports and logs: what Settings → Bug Reports & Logs saves to a file
//! or sends. A report is plain text, shown before it goes: the version, the
//! PC, Luma's settings, the newest clips (what's in them, never the clips
//! themselves) and the log. Names and folders that say who someone is are
//! taken out (`Scrub`).
//!
//! Sent reports go to a small relay (relay/worker.js), which files them in a
//! private GitHub repository: the key for that can't be in a public app.

use std::fmt::Write;
use std::sync::Arc;

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use crate::library::Clip;

/// The relay's address. Empty: not set up, and reports are saved to a file.
const RELAY: &str = "https://luma-reports.luma-clips.workers.dev/report";

/// The relay to send to, if there is one (a test build can be given one).
pub fn relay() -> Option<String> {
    let test = std::env::var("LUMA_TEST_RELAY").ok().filter(|_| crate::updater::is_test_build());
    test.or_else(|| Some(RELAY.to_string())).filter(|r| !r.is_empty())
}

/// The most of a report that's sent; a longer log loses its oldest part.
const MOST_SENT: usize = 300_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Bug,
    Logs,
}

/// What goes in a report, taken from the app to put together on another thread.
pub struct Input {
    pub settings: Value,
    /// The newest clips Luma recorded, newest first.
    pub clips: Vec<Clip>,
    /// Recording or not right now, and the game.
    pub now: String,
    /// The Medal names to take out.
    pub names: Vec<String>,
}

/// A report, put together.
#[derive(Clone)]
pub struct Report {
    /// Said to whoever helps, to find this report: "K7F2M".
    pub code: String,
    /// The PC, settings, clips and log.
    pub details: String,
    scrub: Arc<Scrub>,
}

/// Letters and digits that can't be mistaken for each other.
const CODE: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";

fn new_code() -> String {
    uuid::Uuid::new_v4().as_bytes()[..5].iter().map(|b| CODE[*b as usize % CODE.len()] as char).collect()
}

/// Takes out what says who someone is.
pub struct Scrub {
    /// (What, lowercase; what to put there.)
    words: Vec<(String, &'static str)>,
}

impl Scrub {
    pub fn new(user: &str, pc: &str, names: &[String]) -> Scrub {
        // Short or everyday names would take out half the log ("Al", "game").
        const EVERYDAY: [&str; 13] = ["luma", "game", "games", "user", "users", "admin", "test", "clip", "clips", "medal", "windows", "audio", "video"];
        let mut words: Vec<(String, &'static str)> = Vec::new();
        for (name, instead) in [(user, "<user>"), (pc, "<pc>")].into_iter().chain(names.iter().map(|n| (n.as_str(), "<name>"))) {
            let name = name.trim().to_lowercase();
            if name.chars().count() >= 4 && !EVERYDAY.contains(&name.as_str()) && !words.iter().any(|(w, _)| *w == name) {
                words.push((name, instead));
            }
        }
        // The longest first: one can be part of another.
        words.sort_by_key(|(w, _)| std::cmp::Reverse(w.len()));
        Scrub { words }
    }

    fn of_this_pc(names: &[String]) -> Scrub {
        let var = |n: &str| std::env::var(n).unwrap_or_default();
        Scrub::new(&var("USERNAME"), &var("COMPUTERNAME"), names)
    }

    pub fn clean(&self, text: &str) -> String {
        text.split_inclusive('\n').map(|l| self.line(l)).collect()
    }

    fn line(&self, line: &str) -> String {
        // The folder under Users, whoever's it is, and a OneDrive's
        // organization ("OneDrive - My School").
        let mut s = after_each(line, &["\\users\\\\", "\\users\\", "/users/"], "<user>");
        s = after_each(&s, &["onedrive - "], "<organization>");
        // Medal's library is named after the account: "medal-123456.db".
        s = after_each(&s, &["medal-"], "");
        for (word, instead) in &self.words {
            s = replace_word(&s, word, instead);
        }
        hide_emails(&s)
    }
}

/// `text` with the rest of the path part after each of `marks` replaced
/// (an empty `with`: just the digits there).
fn after_each(text: &str, marks: &[&str], with: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        // (The longest of the marks found first: "\users\\" over "\users\".)
        let found = marks.iter().filter_map(|m| lower[at..].find(m).map(|i| (i, m.len()))).min_by_key(|(i, len)| (*i, std::cmp::Reverse(*len)));
        let Some((i, len)) = found else { break };
        let from = at + i + len;
        out.push_str(&text[at..from]);
        let rest = &text[from..];
        let end = if with.is_empty() {
            rest.find(|c: char| !c.is_ascii_digit())
        } else {
            rest.find(['\\', '/', '"', '\n', '\r', '<', '>', '|', '*', '?'])
        };
        let end = end.unwrap_or(rest.len());
        if end > 0 {
            out.push_str(if with.is_empty() { "<id>" } else { with });
        }
        at = from + end;
    }
    out.push_str(&text[at..]);
    out
}

/// `text` without `word` (lowercase), in any case, where it's a word by itself.
fn replace_word(text: &str, word: &str, with: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let want: Vec<char> = word.chars().collect();
    let same = |a: char, b: char| a.to_lowercase().eq(b.to_lowercase());
    let part = |i: Option<usize>| i.and_then(|i| chars.get(i)).is_some_and(|c| c.is_alphanumeric());
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let end = i + want.len();
        let here = end <= chars.len() && want.iter().zip(&chars[i..]).all(|(w, c)| same(*w, *c)) && !part(i.checked_sub(1)) && !part(Some(end));
        if here {
            out.push_str(with);
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn hide_emails(text: &str) -> String {
    let ok = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('@') {
        let start = rest[..i].rfind(|c| !ok(c)).map_or(0, |k| k + rest[k..].chars().next().map_or(1, |c| c.len_utf8()));
        let end = i + 1 + rest[i + 1..].find(|c| !ok(c)).unwrap_or(rest.len() - i - 1);
        let email = start < i && rest[i + 1..end].contains('.');
        out.push_str(&rest[..if email { start } else { end }]);
        if email {
            out.push_str("<email>");
        }
        rest = &rest[end..];
    }
    out + rest
}

/// "2026-12-16 20:23:01", in local time.
fn time(unix: i64) -> String {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = ((unix.clamp(0, 253_402_300_799) + 11_644_473_600) as u64) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut t): (SYSTEMTIME, SYSTEMTIME) = unsafe { std::mem::zeroed() };
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut t) == 0 {
            return unix.to_string();
        }
    }
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// The log with readable times: its lines start with seconds since 1970.
fn readable(log: &str) -> String {
    log.lines()
        .map(|l| {
            let at = l.strip_prefix('[').and_then(|r| r.split_once(']')).and_then(|(n, rest)| Some((n.parse::<i64>().ok()?, rest)));
            match at {
                Some((n, rest)) => format!("[{}]{rest}\n", time(n)),
                None => format!("{l}\n"),
            }
        })
        .collect()
}

fn registry(path: &str, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::*;
    let (path, name) = (crate::win::wide(path), crate::win::wide(name));
    let mut buf = [0u16; 256];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, path.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut size) };
    let text = String::from_utf16_lossy(&buf[..(size as usize / 2).min(buf.len())]).trim_matches('\0').trim().to_string();
    (r == 0 && !text.is_empty()).then_some(text)
}

fn this_pc() -> String {
    const NT: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let mut s = String::new();
    let build = registry(NT, "CurrentBuild").unwrap_or_default();
    let eleven = build.parse::<u32>().is_ok_and(|b| b >= 22000);
    let _ = writeln!(s, "Windows {} {} (build {build})", if eleven { "11" } else { "10" }, registry(NT, "DisplayVersion").unwrap_or_default());
    let _ = writeln!(s, "Processor: {}", registry(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").unwrap_or_default());
    let _ = writeln!(s, "Graphics: {}", crate::capture::d3d::adapters().join(", "));
    if let Some(gb) = crate::system::memory_gb() {
        let _ = writeln!(s, "Memory: {gb} GB");
    }
    use crate::capture::audio::{devices, AudioSource};
    for (what, source) in [("Outputs", AudioSource::System), ("Mics", AudioSource::Mic)] {
        let names: Vec<String> = devices(source).into_iter().map(|(_, n)| n).collect();
        let _ = writeln!(s, "{what}: {}", if names.is_empty() { "none".into() } else { names.join(", ") });
    }
    let _ = writeln!(s, "Luma runs as administrator: {}", if crate::system::is_elevated() { "yes" } else { "no" });
    s
}

/// The newest clips: their size, and how loud each sound track gets, which
/// shows a missing mic at a glance.
fn clips(list: &[Clip]) -> String {
    let mut s = String::new();
    // Listened to: only a few, and not long ones.
    let mut listen = 5;
    for c in list {
        let how = if c.screenshot { "screenshot" } else { &c.trigger };
        let _ = write!(s, "{}  {}  {:.1} s  {}x{}  {:.1} MB  {how}", time(c.created), c.game, c.duration, c.width, c.height, c.size_bytes as f64 / 1e6);
        if !c.path.exists() {
            s.push_str("  (the file is gone)");
        } else if !c.screenshot && c.duration < 300. && listen > 0 {
            listen -= 1;
            let names = crate::media::audio_track_names(&c.path);
            match crate::media::read_audio(&c.path) {
                Ok(t) if t.is_empty() => s.push_str("  NO SOUND TRACKS"),
                Ok(t) => {
                    for (k, t) in t.iter().enumerate() {
                        let peak = t.iter().flatten().map(|v| v.unsigned_abs()).max().unwrap_or(0) as u32;
                        let name = names.get(k).filter(|n| !n.is_empty()).map_or("unnamed", |n| n.as_str());
                        let loud = if peak < 30 { "SILENT".to_string() } else { format!("loudest {}%", (peak * 100 / 32_768).max(1)) };
                        let _ = write!(s, "  [{name}: {:.0} s, {loud}]", t.len() as f64 / 48_000.);
                    }
                }
                Err(e) => {
                    let _ = write!(s, "  sound can't be read: {e:#}");
                }
            }
        }
        s.push('\n');
    }
    if s.is_empty() { "None yet\n".into() } else { s }
}

/// Luma's settings, without what doesn't help or says too much.
fn settings(mut v: Value) -> String {
    if let Some(app) = v.get_mut("app").and_then(|a| a.as_object_mut()) {
        app.remove("custom_theme");
    }
    if let Some(st) = v.get_mut("storage").and_then(|a| a.as_object_mut()) {
        let n = st.get("folders").and_then(|f| f.as_array()).map_or(0, |f| f.len());
        st.insert("folders".into(), json!(format!("{n} added")));
    }
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}

const LOG_TITLE: &str = "\n== Log ==\n";

/// Puts a report together. Takes a few seconds: it listens to the newest clips.
pub fn collect(input: Input) -> Report {
    crate::capture::mf::init_thread();
    let dir = crate::paths::data_dir();
    let read = |n: &str| std::fs::read(dir.join(n)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let log = read(crate::paths::OLD_LOG) + &read(crate::paths::LOG);
    let scrub = Scrub::of_this_pc(&input.names);
    let test = if crate::updater::is_test_build() { " (test build)" } else { "" };
    let mut s = format!("Luma {}{test}\n{}\nMade {}\n", env!("CARGO_PKG_VERSION"), input.now, time(crate::paths::unix_now()));
    for (title, text) in [("This PC", this_pc()), ("Newest clips", clips(&input.clips)), ("Settings", settings(input.settings))] {
        let _ = write!(s, "\n== {title} ==\n{text}");
    }
    s += LOG_TITLE;
    s += &readable(&log);
    Report { code: new_code(), details: scrub.clean(&s), scrub: Arc::new(scrub) }
}

impl Report {
    /// What the person wrote, without folders that name them.
    fn written(&self, kind: Kind, what: &str) -> String {
        if kind == Kind::Bug { self.scrub.clean(what.trim()) } else { String::new() }
    }

    /// The whole report as text, for a file.
    pub fn file(&self, kind: Kind, what: &str, contact: &str) -> String {
        let mut s = format!("{} {}\n", if kind == Kind::Bug { "Luma bug report" } else { "Luma logs" }, self.code);
        if kind == Kind::Bug {
            let _ = write!(s, "\n== What went wrong ==\n{}\n", self.written(kind, what));
        }
        if !contact.trim().is_empty() {
            let _ = write!(s, "\nFrom: {}\n", contact.trim());
        }
        (s + "\n" + &self.details).replace('\n', "\r\n")
    }

    /// What's sent: the details cut to size, without the oldest of the log.
    pub fn sent(&self) -> String {
        let d = &self.details;
        if d.len() <= MOST_SENT {
            return d.clone();
        }
        // (Settings with a great many games could be long too.)
        let mut head = d.find(LOG_TITLE).map_or(0, |i| i + LOG_TITLE.len()).min(MOST_SENT / 2);
        while !d.is_char_boundary(head) {
            head -= 1;
        }
        let mut from = d.len() - (MOST_SENT - head);
        while !d.is_char_boundary(from) {
            from += 1;
        }
        // From the start of a line.
        from += d[from..].find('\n').map_or(0, |i| i + 1);
        format!("{}(the oldest part is left out)\n{}", &d[..head], &d[from..])
    }

    /// Sends it to the relay.
    pub fn send(&self, kind: Kind, what: &str, contact: &str) -> Result<()> {
        let to = relay().ok_or_else(|| anyhow!("sending isn't set up yet"))?;
        let body = json!({
            "kind": if kind == Kind::Bug { "bug" } else { "logs" },
            "code": self.code,
            "version": env!("CARGO_PKG_VERSION"),
            "what": self.written(kind, what),
            "contact": contact.trim(),
            "details": self.sent(),
        });
        let r = reqwest::blocking::Client::builder()
            .user_agent(concat!("Luma/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(40))
            .build()?
            .post(to)
            .json(&body)
            .send()
            .map_err(|e| {
                crate::paths::log(format!("sending a report: {}", e.without_url()));
                anyhow!("no connection. Try Save to a file")
            })?;
        match r.status().as_u16() {
            200..=299 => Ok(()),
            429 => Err(anyhow!("try again in a minute")),
            n => {
                crate::paths::log(format!("sending a report: the relay answered {n}"));
                Err(anyhow!("something's down. Try Save to a file"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_out_who_it_is() {
        let s = Scrub::new("Jamie", "JAMIES-PC", &["Jamie Doe".into(), "al".into()]);
        let c = |t: &str| s.clean(t);
        assert_eq!(c(r"C:\Users\jamie\AppData\x.mp4"), r"C:\Users\<user>\AppData\x.mp4");
        assert_eq!(c(r#""C:\\Users\\Someone Else\\Videos""#), r#""C:\\Users\\<user>\\Videos""#);
        assert_eq!(c(r"D:\OneDrive - North High\Clips"), r"D:\OneDrive - <organization>\Clips");
        assert_eq!(c(r"C:\Users\jamie"), r"C:\Users\<user>");
        assert_eq!(c("hi JAMIE, JAMIES-PC and Jamie Doe"), "hi <user>, <pc> and <name>");
        assert_eq!(c("jamiesson also said all"), "jamiesson also said all", "only whole words, no short names");
        assert_eq!(c("medal-320775009.db and medal-backup"), "medal-<id>.db and medal-backup");
        assert_eq!(c("mail a.b@example.com or 5 @ 60, x@y"), "mail <email> or 5 @ 60, x@y");
        assert_eq!(c("é1@b.co, recording 1280x720@60\nnext"), "é<email>, recording 1280x720@60\nnext");
    }

    #[test]
    fn keeps_the_newest_of_a_long_log() {
        let log: String = (0..60_000).map(|i| format!("line {i}\n")).collect();
        let r = Report { code: new_code(), details: format!("Luma\n{LOG_TITLE}{log}"), scrub: Arc::new(Scrub::new("", "", &[])) };
        let sent = r.sent();
        assert!(sent.len() <= MOST_SENT + 100 && sent.starts_with("Luma\n") && sent.ends_with("line 59999\n"));
        assert!(sent.contains("left out)\nline "), "from the start of a line");
        assert_eq!(r.code.len(), 5);
    }

    #[test]
    fn log_times() {
        let r = readable("[1797470609] backed up\nno time\n");
        assert!(r.starts_with("[2026-12-1") && r.contains("] backed up\nno time\n"), "{r}");
    }
}
