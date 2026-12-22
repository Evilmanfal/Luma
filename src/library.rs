//! The clip library: every clip and screenshot in the clips folder, with
//! Luma's own details (game, title, favorite, events, Medal upload) kept in
//! %LOCALAPPDATA%\Luma\library.json. Files added by hand are picked up too.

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
    /// On your Medal profile (public). Off = only people with the link can see it.
    pub medal_public: bool,
    /// Edited copies point back at their source.
    pub edited_from: Option<PathBuf>,
    /// "" for Luma's own clips, "medal" for clips from the Medal app's
    /// library, "folder" for ones in a folder added in Settings (folders.rs).
    pub source: String,
    /// A ready-made thumbnail (Medal's), used instead of making one.
    pub thumb: Option<PathBuf>,
    /// The title still comes from Medal (not renamed in Luma).
    pub title_from_medal: bool,
    /// Trim saved in the editor (start, end, seconds). Playback keeps to it;
    /// the file itself stays whole until the clip is exported.
    pub trim: Option<(f64, f64)>,
    /// Sections cut out in the editor; playback skips them.
    pub cuts: Vec<(f64, f64)>,
    /// The Medal library (its file name, "medal-<user>.db") this clip was
    /// added to. Its row leaving that library later means it was deleted in
    /// Medal, and Luma deletes it too.
    pub in_medal: Option<String>,
    /// Medal users tagged in the clip.
    pub tagged: Vec<Tagged>,
    /// The groups it's in (their ids, see `Group`).
    pub groups: Vec<String>,
    /// What's said in it, made and edited in the editor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captions: Option<crate::captions::Captions>,
}

/// A group of clips made by the user, like "Aces" or "Funny". A clip can
/// be in any number of them; the Clips page shows one group at a time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// 0xRRGGBB, one of GROUP_COLORS.
    pub color: u32,
}

/// The colours a group can have: bright enough for every theme's dark
/// background, and none of them a theme colour (those change with the theme).
pub const GROUP_COLORS: [u32; 8] = [0xff8a4c, 0xf5c84a, 0x52d68a, 0x3fd0d4, 0x5c9dff, 0xa983ff, 0xff74b8, 0xff5f6d];

/// A Medal user tagged in a clip. Medal knows the user by `id`; the rest is
/// for showing the tag, and for writing it to Medal's library the way Medal
/// does (see `medal_local::tag_object`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tagged {
    pub id: String,
    /// Display name (falls back to the handle).
    pub name: String,
    /// Medal handle (`userName`), when known.
    pub user_name: String,
    pub avatar: String,
}

impl Tagged {
    /// The ids, in order, to send to Medal.
    pub fn ids(list: &[Tagged]) -> Vec<String> {
        list.iter().map(|t| t.id.clone()).collect()
    }

    /// `fresh` (from Medal) with names and pictures filled in from `known`
    /// where Medal sent only ids.
    pub fn merge_names(fresh: Vec<Tagged>, known: &[Tagged]) -> Vec<Tagged> {
        fresh
            .into_iter()
            .map(|mut t| {
                if let Some(k) = known.iter().find(|k| k.id == t.id) {
                    if t.name.is_empty() {
                        t.name = k.name.clone();
                    }
                    if t.user_name.is_empty() {
                        t.user_name = k.user_name.clone();
                    }
                    if t.avatar.is_empty() {
                        t.avatar = k.avatar.clone();
                    }
                }
                t
            })
            .collect()
    }
}

impl Clip {
    /// Luma's own clip, to count towards the storage limit, tidy up and add
    /// to Medal's library; not one that another program keeps.
    pub fn own(&self) -> bool {
        self.source.is_empty()
    }

    pub fn file_name(&self) -> String {
        self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The parts its saved trim and cuts keep, or `None` when they keep the
    /// whole clip (nothing trimmed).
    pub fn trimmed_parts(&self) -> Option<Vec<(f64, f64)>> {
        if self.screenshot || (self.trim.is_none() && self.cuts.is_empty()) {
            return None;
        }
        let (a, b) = self.trim.unwrap_or((0.0, self.duration));
        let keep = keep_parts(a, b, &self.cuts);
        let whole = matches!(keep.as_slice(), [(x, y)] if *x <= 0.05 && (self.duration <= 0.0 || *y >= self.duration - 0.05));
        (!whole && !keep.is_empty()).then_some(keep)
    }

    /// Its captions, when there are some and they're turned on.
    pub fn captions_on(&self) -> Option<&crate::captions::Captions> {
        self.captions.as_ref().filter(|c| c.on && !c.lines.is_empty())
    }

    /// How long it plays: the saved trim, less the cut sections.
    pub fn play_length(&self) -> f64 {
        let (a, b) = self.trim.unwrap_or((0.0, self.duration));
        let cut: f64 = self.cuts.iter().map(|(x, y)| (y.min(b) - x.max(a)).max(0.0)).sum();
        (b - a - cut).max(0.0)
    }

    pub fn display_title(&self) -> String {
        if self.title.is_empty() { self.file_name() } else { self.title.clone() }
    }
}

/// The parts of a clip kept by a trim (`start`..`end`) with `cuts` taken
/// out, in order (seconds).
pub fn keep_parts(start: f64, end: f64, cuts: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut cuts = cuts.to_vec();
    cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let mut at = start;
    for (a, b) in cuts {
        if b <= at || a >= end {
            continue;
        }
        if a > at {
            out.push((at, a.min(end)));
        }
        at = at.max(b);
    }
    if at < end {
        out.push((at, end));
    }
    out
}

/// Where second `t` of the whole clip lands in a file made of only `keep`;
/// `None` when it was trimmed or cut away.
pub fn remap_time(t: f64, keep: &[(f64, f64)]) -> Option<f64> {
    let mut before = 0.0;
    for &(a, b) in keep {
        if t >= a && t <= b {
            return Some(before + t - a);
        }
        before += b - a;
    }
    None
}

#[derive(Default, Serialize, Deserialize)]
pub struct Library {
    pub clips: Vec<Clip>,
    /// Files deleted since the last `take_deleted`, so the app can take them
    /// out of the Medal app's library too.
    #[serde(skip)]
    pub deleted: Vec<PathBuf>,
    /// Clips deleted a moment ago, still on disk so the delete can be undone
    /// (see `stage_delete`). Saved with the others: if Luma closes before
    /// they're sent to the Recycle Bin, they come back.
    #[serde(skip)]
    pub staged: Vec<Clip>,
    /// Clips of added folders that aren't showing: the folder was removed,
    /// or is on a drive that isn't plugged in. What was set on them in Luma
    /// (title, favourite, trim) is kept for when they're back. On disk this
    /// holds every added folder's clip, showing or not: a Luma from before
    /// folders could be added would take them for its own in `clips`.
    #[serde(default, rename = "folder_clips")]
    pub away: Vec<Clip>,
    /// The user's groups, in the order they show.
    #[serde(default)]
    pub groups: Vec<Group>,
    /// Clips shown from elsewhere whose file is in an added folder too (see
    /// `sync_folders`): the External filter has them as well.
    #[serde(skip)]
    also_external: std::collections::HashSet<PathBuf>,
    /// Monotonic counter bumped whenever the library changes (for UI caches).
    #[serde(skip)]
    pub version: u64,
}

fn index_path() -> PathBuf {
    crate::paths::data_dir().join("library.json")
}

pub const VIDEO_EXT: &[&str] = &["mp4", "mkv", "mov", "webm"];
pub const IMAGE_EXT: &[&str] = &["png", "jpg", "jpeg"];

impl Library {
    pub fn load() -> Library {
        crate::paths::read_json(&index_path())
    }

    pub fn save(&mut self) {
        self.version = self.version.wrapping_add(1);
        #[derive(Serialize)]
        struct Saved<'a> {
            clips: Vec<&'a Clip>,
            folder_clips: Vec<&'a Clip>,
            groups: &'a [Group],
        }
        let (folder_clips, clips) = self.clips.iter().chain(&self.staged).chain(&self.away).partition(|c| c.source == crate::folders::SOURCE);
        let saved = Saved { clips, folder_clips, groups: &self.groups };
        if let Ok(json) = serde_json::to_vec(&saved) {
            let p = index_path();
            // A failed save (the file locked, the disk full) is logged, not silent.
            if let Err(e) = crate::paths::write_whole(&p, &json) {
                crate::paths::log(format!("library: couldn't save {}: {e}", p.display()));
            }
        }
    }

    /// Syncs with the clips folder: drops entries whose file is gone, adds new
    /// files (game = their folder's name). Newest first. Clips on a drive (or
    /// in a clips folder) that isn't there right now are put `away`, with their
    /// titles and all, until it's back.
    pub fn rescan(&mut self, dir: &Path) {
        let (mine, mut away): (Vec<Clip>, Vec<Clip>) = std::mem::take(&mut self.away).into_iter().partition(|c| c.source != crate::folders::SOURCE);
        let mut known: HashMap<PathBuf, Clip> = HashMap::new();
        for c in mine.into_iter().chain(self.clips.drain(..)) {
            if c.source == crate::folders::SOURCE || c.path.exists() {
                known.insert(c.path.clone(), c);
            } else if out_of_reach(&c.path, dir) {
                away.push(c);
            }
        }
        self.away = away;
        let mut files = Vec::new();
        collect(dir, 0, &mut files);
        for f in files {
            if let Some(c) = known.get_mut(&f) {
                // An added folder that's now the clips folder: Luma's clips.
                if c.source == crate::folders::SOURCE {
                    c.source.clear();
                }
                continue;
            }
            if self.is_staged(&f) {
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
        self.version = self.version.wrapping_add(1);
    }

    /// Shows the clips kept for the added folders `dirs` straight away (Luma
    /// starting, or a folder added back); `sync_folders` checks them after.
    pub fn show_folders(&mut self, dirs: &[String]) {
        let (shown, away): (Vec<Clip>, Vec<Clip>) = std::mem::take(&mut self.away).into_iter().partition(|c| dirs.iter().any(|d| crate::folders::inside(&c.path, Path::new(d))));
        self.away = away;
        self.clips.extend(shown);
        self.clips.sort_by(|a, b| b.created.cmp(&a.created));
        self.version = self.version.wrapping_add(1);
    }

    /// Whether the clip's file is in an added folder: shown from there, or
    /// from elsewhere as the same file.
    pub fn is_external(&self, c: &Clip) -> bool {
        c.source == crate::folders::SOURCE || self.also_external.contains(&c.path)
    }

    /// Merges a look through the added folders in: new files are added, gone
    /// ones dropped, and the clips of a folder that was removed or can't be
    /// read are put `away`. Returns true if anything on the page changed.
    pub fn sync_folders(&mut self, dirs: &[String], scans: Vec<crate::folders::Scan>) -> bool {
        use crate::folders::{inside, key, SOURCE};
        use std::collections::HashSet;
        let found: HashSet<String> = scans.iter().flat_map(|s| &s.clips).map(|c| key(&c.path)).collect();
        let in_folders: HashSet<u64> = scans.iter().flat_map(|s| &s.clips).filter(|c| !c.screenshot && c.size_bytes >= 1_000_000).map(|c| c.size_bytes).collect();
        self.also_external = self.clips.iter().filter(|c| c.source != SOURCE && (found.contains(&key(&c.path)) || (!c.screenshot && in_folders.contains(&c.size_bytes)))).map(|c| c.path.clone()).collect();
        let online: Vec<&Path> = scans.iter().filter(|s| s.online).map(|s| Path::new(&s.dir)).collect();
        // A video Luma already shows from elsewhere (Medal's Import copies the
        // file): the same one, going by its exact size, isn't shown twice.
        let sizes: HashSet<u64> = self.clips.iter().filter(|c| c.source != SOURCE && !c.screenshot && c.size_bytes >= 1_000_000).map(|c| c.size_bytes).collect();
        let copy = |c: &Clip| !c.screenshot && sizes.contains(&c.size_bytes);
        let mut changed = false;
        let mut keep = Vec::with_capacity(self.clips.len());
        for c in std::mem::take(&mut self.clips) {
            if c.source == SOURCE && copy(&c) {
                changed = true;
                self.away.push(c);
                continue;
            }
            if c.source != SOURCE || found.contains(&key(&c.path)) {
                keep.push(c);
                continue;
            }
            changed = true;
            let added = dirs.iter().any(|d| inside(&c.path, Path::new(d)));
            // Its folder was read and it's not there: the file is gone.
            if !(added && online.iter().any(|d| inside(&c.path, d))) {
                self.away.push(c);
            }
        }
        self.clips = keep;
        let mut known: HashSet<String> = self.clips.iter().chain(&self.staged).map(|c| key(&c.path)).collect();
        for c in scans.into_iter().flat_map(|s| s.clips) {
            let k = key(&c.path);
            // (Deleted since the look: not added again.)
            if known.contains(&k) || copy(&c) || !c.path.exists() {
                continue;
            }
            let kept = self.away.iter().position(|a| key(&a.path) == k).map(|i| self.away.swap_remove(i));
            self.clips.push(kept.unwrap_or(c));
            known.insert(k);
            changed = true;
        }
        if changed {
            self.clips.sort_by(|a, b| b.created.cmp(&a.created));
            self.version = self.version.wrapping_add(1);
        }
        changed
    }

    /// Adds a clip in date order (newest first).
    pub fn add(&mut self, clip: Clip) {
        self.clips.retain(|c| c.path != clip.path);
        let at = self.clips.iter().position(|c| c.created <= clip.created).unwrap_or(self.clips.len());
        self.clips.insert(at, clip);
        self.save();
    }

    pub fn get_mut(&mut self, path: &Path) -> Option<&mut Clip> {
        self.clips.iter_mut().find(|c| c.path == path)
    }

    /// Makes a group (named `name`, trimmed) and returns its id. It gets
    /// the first colour no group has yet.
    pub fn add_group(&mut self, name: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let color = GROUP_COLORS.iter().copied().find(|c| !self.groups.iter().any(|g| g.color == *c)).unwrap_or(GROUP_COLORS[self.groups.len() % GROUP_COLORS.len()]);
        self.groups.push(Group { id: id.clone(), name: name.trim().to_string(), color });
        self.save();
        id
    }

    pub fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn rename_group(&mut self, id: &str, name: &str) {
        if let Some(g) = self.groups.iter_mut().find(|g| g.id == id) {
            g.name = name.trim().to_string();
            self.save();
        }
    }

    pub fn set_group_color(&mut self, id: &str, color: u32) {
        if let Some(g) = self.groups.iter_mut().find(|g| g.id == id) {
            g.color = color;
            self.save();
        }
    }

    /// Deletes a group. Its clips stay; they're just not in it any more.
    pub fn delete_group(&mut self, id: &str) {
        self.delete_group_unsaved(id);
        self.save();
    }

    fn delete_group_unsaved(&mut self, id: &str) {
        self.groups.retain(|g| g.id != id);
        for c in self.clips.iter_mut().chain(&mut self.staged).chain(&mut self.away) {
            c.groups.retain(|g| g != id);
        }
    }

    /// Puts clips in a group (`on`) or takes them out. Returns how many changed.
    pub fn set_in_group(&mut self, paths: &[PathBuf], id: &str, on: bool) -> usize {
        let n = self.set_in_group_unsaved(paths, id, on);
        if n > 0 {
            self.save();
        }
        n
    }

    fn set_in_group_unsaved(&mut self, paths: &[PathBuf], id: &str, on: bool) -> usize {
        if self.group(id).is_none() {
            return 0;
        }
        let mut n = 0;
        for c in self.clips.iter_mut().filter(|c| paths.contains(&c.path)) {
            let has = c.groups.iter().any(|g| g == id);
            if on && !has {
                c.groups.push(id.to_string());
                n += 1;
            } else if !on && has {
                c.groups.retain(|g| g != id);
                n += 1;
            }
        }
        n
    }

    /// How many clips are in a group.
    pub fn group_count(&self, id: &str) -> usize {
        self.clips.iter().filter(|c| c.groups.iter().any(|g| g == id)).count()
    }

    /// Takes clips out of the library without touching their files yet:
    /// `commit_staged` sends them to the Recycle Bin, `undo_staged` puts them
    /// back. Clips already waiting are sent first. Returns how many were taken.
    pub fn stage_delete(&mut self, paths: &[PathBuf]) -> usize {
        self.commit_staged();
        let before = self.clips.len();
        let (gone, kept): (Vec<Clip>, Vec<Clip>) = self.clips.drain(..).partition(|c| paths.contains(&c.path));
        self.clips = kept;
        self.staged = gone;
        let n = before - self.clips.len();
        if n > 0 {
            self.save();
        }
        n
    }

    /// Puts the clips waiting to be deleted back. Returns how many.
    pub fn undo_staged(&mut self) -> usize {
        let n = self.staged.len();
        if n == 0 {
            return 0;
        }
        self.clips.append(&mut self.staged);
        self.clips.sort_by(|a, b| b.created.cmp(&a.created));
        self.save();
        n
    }

    /// Sends the clips waiting to be deleted to the Recycle Bin. A file that
    /// can't be deleted (in use) stays in the library. Returns (deleted, failed).
    pub fn commit_staged(&mut self) -> (usize, usize) {
        if self.staged.is_empty() {
            return (0, 0);
        }
        let (mut ok, mut failed) = (0, 0);
        for c in std::mem::take(&mut self.staged) {
            if self.delete_unsaved(&c.path) {
                ok += 1;
            } else {
                failed += 1;
                self.clips.push(c);
            }
        }
        if failed > 0 {
            self.clips.sort_by(|a, b| b.created.cmp(&a.created));
        }
        self.save();
        (ok, failed)
    }

    pub fn is_staged(&self, path: &Path) -> bool {
        self.staged.iter().any(|c| c.path == path)
    }

    /// `delete` without writing library.json, for deleting many at once.
    fn delete_unsaved(&mut self, path: &Path) -> bool {
        let ok = recycle(path);
        if ok {
            self.clips.retain(|c| c.path != path);
            let _ = std::fs::remove_file(crate::media::thumb_path(path));
            self.deleted.push(path.to_path_buf());
        }
        ok
    }

    /// Clips deleted in the Medal app: sends their files to the Recycle Bin
    /// too. A file that's already gone is left to the folder rescan.
    /// Returns how many were deleted.
    pub fn deleted_in_medal(&mut self, gone: &[PathBuf]) -> usize {
        let mut n = 0;
        for p in gone {
            if self.clips.iter().any(|c| &c.path == p && c.in_medal.is_some()) && p.exists() && self.delete_unsaved(p) {
                n += 1;
            }
        }
        if n > 0 {
            self.save();
        }
        n
    }

    /// The files deleted since the last call.
    pub fn take_deleted(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.deleted)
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
        let mut total = self.total_bytes();
        if total <= limit {
            return 0;
        }
        // Oldest first: one sort instead of a search per deleted clip.
        let mut victims: Vec<(i64, PathBuf, u64)> = self
            .clips
            .iter()
            .filter(|c| !c.favorite && c.own() && (!only_long || c.trigger == "session"))
            .map(|c| (c.created, c.path.clone(), c.size_bytes))
            .collect();
        victims.sort_by_key(|v| v.0);
        let mut deleted = 0;
        for (_, v, size) in victims {
            if total <= limit {
                break;
            }
            if !self.delete_unsaved(&v) {
                // Can't delete it (in use?): it stays, and still counts.
                continue;
            }
            total = total.saturating_sub(size);
            deleted += 1;
        }
        // library.json written once, not once per clip.
        self.save();
        deleted
    }

    /// Merges the Medal app's clips in: adds new ones, refreshes the details of
    /// known ones (keeping Luma-side favourites and titles), and drops Medal
    /// clips that are gone. Returns true if anything changed.
    pub fn sync_medal(&mut self, medal: Vec<crate::medal_local::MedalClip>) -> bool {
        let mut changed = self.apply_medal_tags(&medal);
        // Rows for Luma's own clips only carry their tags.
        let medal: Vec<_> = medal.into_iter().filter(|m| !m.luma_row).collect();
        let before = self.clips.len();
        let keep: std::collections::HashSet<PathBuf> = medal.iter().map(|m| m.path.clone()).collect();
        self.clips.retain(|c| c.source != "medal" || keep.contains(&c.path));
        changed |= self.clips.len() != before;
        for m in medal {
            // Deleted a moment ago (it can still be undone): not added again.
            if self.is_staged(&m.path) {
                continue;
            }
            // A file Luma already knows (e.g. Luma's own clip) stays Luma's.
            if let Some(c) = self.clips.iter_mut().find(|c| c.path == m.path) {
                // Found in an added folder first: Medal knows more about it.
                if c.source == crate::folders::SOURCE {
                    c.source = "medal".into();
                    changed = true;
                }
                if c.source == "medal" && (c.thumb != m.thumbnail || c.medal_id != m.remote_id || c.game != m.game || c.events != m.events || (c.title != m.title && (c.title_from_medal || c.title.is_empty()))) {
                    c.events = m.events.clone();
                    c.thumb = m.thumbnail.clone();
                    c.game = m.game.clone();
                    if c.title_from_medal || c.title.is_empty() {
                        c.title = m.title.clone();
                        c.title_from_medal = true;
                    }
                    c.medal_url = m.remote_id.as_ref().map(|id| format!("https://medal.tv/clips/{id}"));
                    c.medal_id = m.remote_id.clone();
                    changed = true;
                }
                continue;
            }
            let size = std::fs::metadata(&m.path).map(|x| x.len()).unwrap_or(0);
            self.clips.push(Clip {
                title: m.title,
                game: m.game,
                created: m.created,
                duration: m.duration,
                size_bytes: size,
                width: m.width,
                height: m.height,
                favorite: m.favorite,
                screenshot: m.screenshot,
                trigger: "medal".into(),
                events: m.events,
                medal_url: m.remote_id.as_ref().map(|id| format!("https://medal.tv/clips/{id}")),
                medal_id: m.remote_id,
                source: "medal".into(),
                title_from_medal: true,
                thumb: m.thumbnail,
                tagged: m.tagged.unwrap_or_default(),
                path: m.path,
                ..Default::default()
            });
            changed = true;
        }
        if changed {
            self.clips.sort_by(|a, b| b.created.cmp(&a.created));
            self.version = self.version.wrapping_add(1);
        }
        changed
    }

    /// Takes the tags from Medal's rows, for the clips whose row has any:
    /// Medal's library is where both apps keep them. Returns true if any changed.
    pub fn apply_medal_tags(&mut self, medal: &[crate::medal_local::MedalClip]) -> bool {
        let mut changed = false;
        for m in medal {
            let Some(tags) = &m.tagged else { continue };
            if let Some(c) = self.clips.iter_mut().find(|c| c.path == m.path) {
                if Tagged::ids(tags) != Tagged::ids(&c.tagged) {
                    c.tagged = Tagged::merge_names(tags.clone(), &c.tagged);
                    changed = true;
                }
            }
        }
        changed
    }

    /// Hides the Medal app's clips again (the setting was turned off).
    pub fn drop_medal(&mut self) -> bool {
        let n = self.clips.len();
        self.clips.retain(|c| c.source != "medal");
        let changed = n != self.clips.len();
        if changed {
            self.version = self.version.wrapping_add(1);
        }
        changed
    }

    /// Space used by Luma's own clips (not the Medal app's or an added folder's).
    pub fn total_bytes(&self) -> u64 {
        self.clips.iter().filter(|c| c.own()).map(|c| c.size_bytes).sum()
    }
}

/// Whether a missing file may just be on a drive that's unplugged (or in a
/// clips folder that is), rather than deleted.
fn out_of_reach(path: &Path, clips_dir: &Path) -> bool {
    (path.starts_with(clips_dir) && !clips_dir.is_dir()) || path.ancestors().last().is_some_and(|root| !root.as_os_str().is_empty() && !root.exists())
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
    // Only one file, by its full path: Windows takes `*` and `?` for more.
    let name = path.to_string_lossy();
    if !path.is_absolute() || !path.is_file() || name.contains(['*', '?', '\0']) {
        return false;
    }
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

/// Whether the clips folder has files `known` doesn't list, or `known` lists
/// files that are gone: one walk of the folder and a check per known clip,
/// done in the background every few seconds instead of a full rescan.
pub fn folder_changed(dir: &Path, known: &[PathBuf]) -> bool {
    let mut files = Vec::new();
    collect(dir, 0, &mut files);
    let known_set: std::collections::HashSet<&PathBuf> = known.iter().collect();
    if files.iter().any(|f| !f.to_string_lossy().ends_with(".part.mp4") && !known_set.contains(f)) {
        return true;
    }
    // The walk just saw these: only files it didn't see (the Medal app's,
    // outside the clips folder) need a check of their own.
    let found: std::collections::HashSet<&PathBuf> = files.iter().collect();
    known.iter().any(|p| !found.contains(p) && !p.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unplugged_clips_are_kept() {
        let base = std::env::temp_dir().join(format!("luma-away-{}", std::process::id()));
        let (dir, gone) = (base.join("Clips"), base.join("Unplugged"));
        std::fs::create_dir_all(dir.join("Game")).unwrap();
        let (here, deleted) = (dir.join("Game").join("a.mp4"), dir.join("Game").join("b.mp4"));
        std::fs::write(&here, b"x").unwrap();
        let clip = |p: &Path| Clip { path: p.to_path_buf(), title: "Mine".into(), favorite: true, ..Default::default() };
        let mut lib = Library { clips: vec![clip(&here), clip(&deleted)], ..Default::default() };
        // The folder goes away with its drive: nothing is forgotten.
        std::fs::rename(&dir, &gone).unwrap();
        lib.rescan(&dir);
        assert_eq!((lib.clips.len(), lib.away.len()), (0, 2));
        assert!(!folder_changed(&dir, &[]));
        // And it's back: one of them was deleted meanwhile.
        std::fs::rename(&gone, &dir).unwrap();
        lib.rescan(&dir);
        assert_eq!((lib.clips.len(), lib.away.len()), (1, 0));
        assert!(lib.clips[0].path == here && lib.clips[0].title == "Mine" && lib.clips[0].favorite);
        // One that can't be deleted (a folder isn't) stays in the library.
        assert!(!recycle(&dir) && !recycle(Path::new("a.mp4")) && !recycle(&dir.join("*.mp4")));
        assert!(here.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn groups() {
        // Built by hand and never saved: tests don't touch the real library file.
        let mut lib = Library::default();
        for n in 0..3 {
            lib.clips.push(Clip { path: PathBuf::from(format!("c{n}.mp4")), ..Default::default() });
        }
        lib.groups.push(Group { id: "aces".into(), name: "Aces".into(), color: GROUP_COLORS[0] });
        lib.groups.push(Group { id: "funny".into(), name: "Funny".into(), color: GROUP_COLORS[1] });
        let two = [PathBuf::from("c0.mp4"), PathBuf::from("c2.mp4")];
        assert_eq!(lib.set_in_group_unsaved(&two, "aces", true), 2);
        assert_eq!(lib.set_in_group_unsaved(&two, "aces", true), 0);
        assert_eq!(lib.set_in_group_unsaved(&two, "nope", true), 0);
        assert_eq!(lib.set_in_group_unsaved(&two[..1], "funny", true), 1);
        assert_eq!((lib.group_count("aces"), lib.group_count("funny")), (2, 1));
        assert_eq!(lib.set_in_group_unsaved(&two[..1], "aces", false), 1);
        assert_eq!(lib.group_count("aces"), 1);
        lib.delete_group_unsaved("funny");
        assert_eq!(lib.groups.len(), 1);
        assert!(lib.clips.iter().all(|c| !c.groups.iter().any(|g| g == "funny")));
        // Groups load from the library file; older files without them still load.
        let back: Library = serde_json::from_value(serde_json::json!({ "clips": [], "groups": [{ "id": "a", "name": "Aces", "color": 1 }] })).unwrap();
        assert_eq!(back.groups[0].name, "Aces");
        let old: Library = serde_json::from_value(serde_json::json!({ "clips": [] })).unwrap();
        assert!(old.groups.is_empty());
    }

    #[test]
    fn trim_parts_and_times() {
        let keep = keep_parts(2.0, 20.0, &[(5.0, 8.0), (25.0, 30.0)]);
        assert_eq!(keep, [(2.0, 5.0), (8.0, 20.0)]);
        assert_eq!(remap_time(1.0, &keep), None);
        assert_eq!(remap_time(3.0, &keep), Some(1.0));
        assert_eq!(remap_time(6.0, &keep), None);
        assert_eq!(remap_time(10.0, &keep), Some(5.0));

        let mut c = Clip { duration: 30.0, ..Default::default() };
        assert_eq!(c.trimmed_parts(), None);
        c.trim = Some((0.0, 30.0));
        assert_eq!(c.trimmed_parts(), None);
        c.trim = Some((2.0, 20.0));
        assert_eq!(c.trimmed_parts(), Some(vec![(2.0, 20.0)]));
        c.trim = None;
        c.cuts = vec![(10.0, 12.0)];
        assert_eq!(c.trimmed_parts(), Some(vec![(0.0, 10.0), (12.0, 30.0)]));
    }
}
