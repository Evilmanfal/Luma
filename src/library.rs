//! The clip library: every clip and screenshot in the clips folder, with
//! Reel's own details (game, title, favorite, events, Medal upload) kept in
//! %LOCALAPPDATA%\Reel\library.json. Files added by hand are picked up too.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clip {
    pub path: PathBuf,
    pub title: String,
    pub game: String,
    /// Unix seconds.
    pub created: i64,
    pub duration: f64,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub favorite: bool,
    pub screenshot: bool,
    /// "hotkey", "bookmark", "kill"...
    pub trigger: String,
    /// Moments inside the clip: (seconds, label).
    pub events: Vec<(f64, String)>,
    /// Medal content id once uploaded, and its share link.
    pub medal_id: Option<String>,
    pub medal_url: Option<String>,
    /// Edited copies point back at their source.
    pub edited_from: Option<PathBuf>,
}

impl Clip {
    pub fn file_name(&self) -> String {
        self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn display_title(&self) -> String {
        if self.title.is_empty() { self.file_name() } else { self.title.clone() }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Library {
    pub clips: Vec<Clip>,
}

fn index_path() -> PathBuf {
    crate::paths::data_dir().join("library.json")
}

const VIDEO_EXT: &[&str] = &["mp4", "mkv", "mov", "webm"];
const IMAGE_EXT: &[&str] = &["png", "jpg", "jpeg"];

impl Library {
    pub fn load() -> Library {
        std::fs::read(index_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_vec(self) {
            let p = index_path();
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
    }

    /// Syncs with the clips folder: drops entries whose file is gone, adds new
    /// files (game = their folder's name). Newest first.
    pub fn rescan(&mut self, dir: &Path) {
        let mut known: HashMap<PathBuf, Clip> = self.clips.drain(..).filter(|c| c.path.exists()).map(|c| (c.path.clone(), c)).collect();
        let mut files = Vec::new();
        collect(dir, 0, &mut files);
        for f in files {
            if known.contains_key(&f) {
                continue;
            }
            let ext = f.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if f.to_string_lossy().ends_with(".part.mp4") {
                continue;
            }
            let meta = std::fs::metadata(&f).ok();
            let created = meta
                .as_ref()
                .and_then(|m| m.created().or_else(|_| m.modified()).ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let game = f.parent().filter(|p| p != &dir).and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Other".into());
            known.insert(
                f.clone(),
                Clip {
                    path: f,
                    game,
                    created,
                    size_bytes: meta.map(|m| m.len()).unwrap_or(0),
                    screenshot: IMAGE_EXT.contains(&ext.as_str()),
                    trigger: "file".into(),
                    ..Default::default()
                },
            );
        }
        self.clips = known.into_values().collect();
        self.clips.sort_by(|a, b| b.created.cmp(&a.created));
    }

    pub fn add(&mut self, clip: Clip) {
        self.clips.retain(|c| c.path != clip.path);
        self.clips.insert(0, clip);
        self.save();
    }

    pub fn get_mut(&mut self, path: &Path) -> Option<&mut Clip> {
        self.clips.iter_mut().find(|c| c.path == path)
    }

    /// Sends a clip to the Recycle Bin and forgets it.
    pub fn delete(&mut self, path: &Path) -> bool {
        let ok = recycle(path);
        if ok {
            self.clips.retain(|c| c.path != path);
            let _ = std::fs::remove_file(crate::media::thumb_path(path));
            self.save();
        }
        ok
    }

    pub fn games(&self) -> Vec<(String, usize)> {
        let mut m: HashMap<&str, usize> = HashMap::new();
        for c in &self.clips {
            *m.entry(c.game.as_str()).or_default() += 1;
        }
        let mut v: Vec<(String, usize)> = m.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    }

    /// Medal's storage limit: deletes the oldest clips (never favorites) until
    /// the library fits in `limit_gb`. `only_long`: only full-length recordings.
    /// Returns how many were deleted.
    pub fn enforce_limit(&mut self, limit_gb: u32, only_long: bool) -> usize {
        if limit_gb == 0 {
            return 0;
        }
        let limit = limit_gb as u64 * 1_000_000_000;
        let mut deleted = 0;
        while self.total_bytes() > limit {
            let victim = self
                .clips
                .iter()
                .filter(|c| !c.favorite && (!only_long || c.trigger == "session"))
                .min_by_key(|c| c.created)
                .map(|c| c.path.clone());
            let Some(v) = victim else { break };
            if !self.delete(&v) {
                // Can't delete it (in use?): forget it for this pass.
                self.clips.retain(|c| c.path != v);
            }
            deleted += 1;
        }
        deleted
    }

    pub fn total_bytes(&self) -> u64 {
        self.clips.iter().map(|c| c.size_bytes).sum()
    }
}

fn collect(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth < 2 {
                collect(&p, depth + 1, out);
            }
            continue;
        }
        let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        if VIDEO_EXT.contains(&ext.as_str()) || IMAGE_EXT.contains(&ext.as_str()) {
            out.push(p);
        }
    }
}

/// Moves a file to the Recycle Bin (so a delete can be undone in Explorer).
pub fn recycle(path: &Path) -> bool {
    use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW};
    let mut from: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().collect();
    from.extend([0, 0]);
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16;
    unsafe { SHFileOperationW(&mut op) == 0 && op.fAnyOperationsAborted == 0 }
}

pub fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", b / 1e3)
    }
}
