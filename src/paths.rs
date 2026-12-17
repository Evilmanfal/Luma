//! Where Luma keeps its files.
//!
//! - `%LOCALAPPDATA%\Luma`: settings, the clip index, thumbnails, logs.
//! - `%USERPROFILE%\Videos\Luma` (changeable in Settings): the clips themselves.

use std::path::PathBuf;

/// A test build's `--first-start <folder>` (see main.rs).
pub fn first_start_dir() -> Option<PathBuf> {
    let mut args = std::env::args_os().skip_while(|a| a != "--first-start").skip(1);
    args.next().map(PathBuf::from).filter(|_| crate::updater::is_test_build())
}

pub fn data_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(dir) = first_start_dir() {
            let _ = std::fs::create_dir_all(&dir);
            return dir;
        }
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        let dir = base.join("Luma");
        // Luma used to be called Reel: bring its settings, library and sign-in
        // data over the first time. If the old folder can't be moved (Reel
        // still running), keep using it so nothing is lost.
        let old = base.join("Reel");
        if !dir.exists() && old.join("settings.json").exists() && std::fs::rename(&old, &dir).is_err() {
            return old;
        }
        let _ = std::fs::create_dir_all(&dir);
        dir
    })
    .clone()
}

pub fn thumbs_dir() -> PathBuf {
    let dir = data_dir().join("thumbs");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn cache_dir() -> PathBuf {
    let dir = data_dir().join("cache");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn default_clips_dir() -> PathBuf {
    if let Some(dir) = first_start_dir() {
        return dir.join("Clips");
    }
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    home.join("Videos").join("Luma")
}

/// Luma's log, and the one before it.
pub const LOG: &str = "luma.log";
pub const OLD_LOG: &str = "luma.old.log";

/// Appends a line to `%LOCALAPPDATA%\Luma\luma.log` (release builds have no console).
pub fn log(msg: impl AsRef<str>) {
    use std::io::Write;
    let msg = msg.as_ref();
    eprintln!("{msg}");
    let path = data_dir().join(LOG);
    // Keep the log small: start over past 1 MB. The full one is kept until
    // the next is: a problem is often only noticed days later.
    if std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&path, data_dir().join(OLD_LOG));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[{}] {msg}", unix_now());
    }
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Makes a string safe to use as a file or folder name.
pub fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
        .collect();
    let s = s.trim().trim_end_matches('.').to_string();
    if s.is_empty() { "Clip".into() } else { s }
}
