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

/// Reads one of Luma's own JSON files; the defaults if there's none yet. One
/// that can't be read is put aside (`<name>.corrupt-<time>`), not written over.
pub fn read_json<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path) -> T {
    let mut read = std::fs::read(path);
    // (A virus scanner or a backup can have it open for a moment.)
    for _ in 0..10 {
        match &read {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                std::thread::sleep(std::time::Duration::from_millis(100));
                read = std::fs::read(path);
            }
            _ => break,
        }
    }
    let why = match read {
        Ok(b) => match serde_json::from_slice(&b) {
            Ok(v) => return v,
            Err(e) => e.to_string(),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(e) => e.to_string(),
    };
    let aside = path.with_extension(format!("corrupt-{}", unix_now()));
    let kept = std::fs::rename(path, &aside);
    log(format!("{} can't be read ({why}): starting over, {}", path.display(), if kept.is_ok() { format!("it's kept as {}", aside.display()) } else { "and it couldn't be put aside".into() }));
    T::default()
}

/// Writes a file whole: under another name first, and onto the disk before it
/// takes the old one's place, so there's always one or the other.
pub fn write_whole(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let tmp = path.with_extension(format!("{}-{}.tmp", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let r = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_files_are_kept() {
        let dir = std::env::temp_dir().join(format!("luma-json-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.json");
        assert!(read_json::<Vec<u32>>(&p).is_empty());
        write_whole(&p, b"[1,2]").unwrap();
        write_whole(&p, b"[1,2,3]").unwrap();
        assert_eq!(read_json::<Vec<u32>>(&p), [1, 2, 3]);
        std::fs::write(&p, b"[1,2").unwrap();
        assert!(read_json::<Vec<u32>>(&p).is_empty());
        // Only what couldn't be read is left, with all that was in it.
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(left.len(), 1);
        assert!(left[0].to_string_lossy().contains("corrupt-"));
        assert_eq!(std::fs::read(&left[0]).unwrap(), b"[1,2");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
