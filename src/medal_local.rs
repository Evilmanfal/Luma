//! Sharing clips with the Medal app on this PC.
//!
//! Medal keeps its clip library in `%APPDATA%\Medal\medal-<userId>.db`
//! (SQLite; the `contents` table, `metadata` stored as SQLite JSONB).
//!
//! - Reading: Luma lists the clips in that table (read-only) and shows them
//!   in its own library. The files stay where Medal put them.
//! - Writing: Luma adds a row for each of its own clips, shaped like the
//!   rows Medal's own "Import" makes (`isImport: true`), pointing at Luma's
//!   file — nothing is copied. Rows Luma adds carry `reelClip: true` so they
//!   can be told apart and removed.
//! - Medal's own rows are only changed to follow what the user did in Luma:
//!   a rename sets the title, and an upload (or taking it off Medal) links
//!   the clip's row to the upload (or unlinks it), so Medal doesn't show the
//!   uploaded clip twice. Tagging people sets the row's `userTags` (see
//!   `tag_object`), as Medal's app does.
//!   Medal's database is backed up once before Luma writes to it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};

use crate::library::Clip;

/// Medal's "Imported" category, used when a game can't be matched.
const IMPORTED_CATEGORY: &str = "bvOYu0GmuA";

/// Cached Medal library DB path: avoids `read_dir(%APPDATA%\Medal)` on every 3 s poll.
static DB_CACHE: Mutex<Option<(Instant, Option<PathBuf>)>> = Mutex::new(None);
const DB_CACHE_TTL: Duration = Duration::from_secs(30);

/// Clears the cached Medal DB path (e.g. after an open failure).
pub fn invalidate_db_path() {
    *DB_CACHE.lock() = None;
}

/// The signed-in user's Medal library database (the most recently used one).
pub fn db_path() -> Option<PathBuf> {
    // Tests point Luma at a copy instead.
    if let Some(p) = std::env::var_os("LUMA_MEDAL_DB") {
        return Some(PathBuf::from(p));
    }
    if let Some((at, ref p)) = *DB_CACHE.lock() {
        if at.elapsed() < DB_CACHE_TTL && p.as_ref().is_none_or(|p| p.exists()) {
            return p.clone();
        }
    }
    let found = find_db_path();
    *DB_CACHE.lock() = Some((Instant::now(), found.clone()));
    found
}

fn find_db_path() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("Medal");
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for e in std::fs::read_dir(&dir).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("medal-") || !name.ends_with(".db") || name == "medal-guest.db" {
            continue;
        }
        let modified = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().map(|(t, _)| modified > *t).unwrap_or(true) {
            best = Some((modified, e.path()));
        }
    }
    best.map(|(_, p)| p)
}

pub fn installed() -> bool {
    db_path().is_some()
}

/// When Medal's library last changed (its file or its write-ahead log), to
/// re-read it only when Medal saved something.
pub fn db_stamp() -> Option<std::time::SystemTime> {
    let p = db_path()?;
    let wal = PathBuf::from(format!("{}-wal", p.display()));
    [p, wal].iter().filter_map(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok()).max()
}

fn open(read_only: bool) -> Result<Connection> {
    let path = db_path().ok_or_else(|| anyhow!("Medal's library wasn't found on this PC"))?;
    let flags = if read_only { OpenFlags::SQLITE_OPEN_READ_ONLY } else { OpenFlags::SQLITE_OPEN_READ_WRITE } | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let c = Connection::open_with_flags(&path, flags).map_err(|e| {
        invalidate_db_path();
        e
    }).with_context(|| format!("open {}", path.display()))?;
    // Medal may be writing at the same time: wait for it rather than fail.
    c.busy_timeout(Duration::from_secs(5))?;
    Ok(c)
}

/// A clip from Medal's library.
#[derive(Clone, Debug)]
pub struct MedalClip {
    pub path: PathBuf,
    pub screenshot: bool,
    pub thumbnail: Option<PathBuf>,
    pub created: i64,
    pub game: String,
    pub title: String,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub favorite: bool,
    pub remote_id: Option<String>,
    /// Medal's highlights (kills, deaths, multi-kills...): seconds into the clip, name.
    pub events: Vec<(f64, String)>,
    /// People tagged in it; `None` when the row has no tag list.
    pub tagged: Option<Vec<crate::library::Tagged>>,
    /// A row Luma added for one of its own clips: read only for its tags.
    pub luma_row: bool,
}

/// Medal keeps a clip's highlights in two places: `bookmarks` (seconds into
/// the clip, from the recorder) and, once uploaded, bookmark "layers" placed
/// as a fraction of the uploaded (possibly cloud-trimmed) video.
fn medal_events(bookmarks: Option<&str>, layers: Option<&str>, trim_a: Option<f64>, trim_b: Option<f64>, duration: f64) -> Vec<(f64, String)> {
    let mut out: Vec<(f64, String)> = Vec::new();
    let inside = |t: f64| t >= 0.0 && (duration <= 0.0 || t <= duration + 0.5);
    if let Some(v) = bookmarks.and_then(|b| serde_json::from_str::<Vec<serde_json::Value>>(b).ok()) {
        for b in v {
            let (Some(t), Some(name)) = (b["time"].as_f64(), b["name"].as_str()) else { continue };
            if inside(t) {
                out.push((t, name.to_string()));
            }
        }
    }
    if let Some(v) = layers.and_then(|l| serde_json::from_str::<Vec<serde_json::Value>>(l).ok()) {
        let (a, b) = match (trim_a, trim_b) {
            (Some(a), Some(b)) if b > a => (a, b),
            _ => (0.0, duration),
        };
        for l in v {
            if l["type"].as_str() != Some("bookmark") {
                continue;
            }
            let (Some(p), Some(name)) = (l["startTimePercentage"].as_f64(), l["data"]["bookmarkName"].as_str()) else { continue };
            let t = a + p * (b - a);
            // The same highlight is usually in both places.
            if inside(t) && !out.iter().any(|(u, n)| n == name && (u - t).abs() < 1.5) {
                out.push((t, name.to_string()));
            }
        }
    }
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    out
}

/// One tagged person as Medal's library keeps them in a row's
/// `metadata.userTags` (an array of these): `{userId, userName, displayName,
/// thumbnail}`, all strings. Mapped from Medal's desktop app, which builds
/// this object when it tags someone (`addMention`), and checked against
/// real rows. Its library search and "tagged" filter read `userId` and
/// `userName` from it.
pub fn tag_object(t: &crate::library::Tagged) -> serde_json::Value {
    let user_name = if t.user_name.is_empty() { &t.name } else { &t.user_name };
    serde_json::json!({ "thumbnail": t.avatar, "userId": t.id, "userName": user_name, "displayName": t.name })
}

/// The row's new `userTags` for `tagged`: the object already in the row
/// (`own`) for each person it has, else a new `tag_object`.
fn merged_tags(own: &[serde_json::Value], tagged: &[crate::library::Tagged]) -> Vec<serde_json::Value> {
    tagged.iter().map(|t| own.iter().find(|o| o["userId"].as_str() == Some(t.id.as_str())).cloned().unwrap_or_else(|| tag_object(t))).collect()
}

/// A row's tag list: its own (`$.userTags`, what Medal's app and Luma set),
/// else the uploaded clip's (`$.remoteContent.userTags`, full user objects
/// from Medal's servers, which Medal keeps in step with its own list).
fn row_tags(own: Option<&str>, remote: Option<&str>) -> Option<Vec<crate::library::Tagged>> {
    [own, remote].into_iter().flatten().find_map(|j| serde_json::from_str::<serde_json::Value>(j).ok().filter(|v| v.is_array())).map(|v| crate::medal::parse_tagged(&v))
}

/// Every clip in Medal's library whose file still exists. Rows Luma added
/// come with `luma_row` set, for their tags only.
pub fn read_clips() -> Result<Vec<MedalClip>> {
    let c = open(true)?;
    let mut st = c.prepare(
        "SELECT video_path, image_path, thumbnail_path, created_at,
                json_extract(metadata, '$.title'),
                json_extract(metadata, '$.clipDuration'),
                json_extract(metadata, '$.width'),
                json_extract(metadata, '$.height'),
                json_extract(metadata, '$.isFavorited'),
                remote_content_id,
                json_extract(metadata, '$.remoteContent.category.categoryName'),
                json_extract(metadata, '$.reelClip'),
                json_extract(metadata, '$.isPlaceholder'),
                json_extract(metadata, '$.bookmarks'),
                json_extract(metadata, '$.remoteContent.layers'),
                json_extract(metadata, '$.remoteContent.cloudTrim.startSeconds'),
                json_extract(metadata, '$.remoteContent.cloudTrim.endSeconds'),
                json_extract(metadata, '$.userTags'),
                json_extract(metadata, '$.remoteContent.userTags')
         FROM contents
         WHERE video_path IS NOT NULL OR image_path IS NOT NULL",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, Option<f64>>(5)?,
            r.get::<_, Option<f64>>(6)?,
            r.get::<_, Option<f64>>(7)?,
            r.get::<_, Option<i64>>(8)?,
            r.get::<_, Option<String>>(9)?,
            r.get::<_, Option<String>>(10)?,
            r.get::<_, Option<i64>>(11)?,
            r.get::<_, Option<i64>>(12)?,
            (r.get::<_, Option<String>>(13)?, r.get::<_, Option<String>>(14)?, r.get::<_, Option<f64>>(15)?, r.get::<_, Option<f64>>(16)?),
            (r.get::<_, Option<String>>(17)?, r.get::<_, Option<String>>(18)?),
        ))
    })?;
    let mut out = Vec::new();
    for row in rows.flatten() {
        let (video, image, thumb, created, title, dur, w, h, fav, remote, category, luma, placeholder, (bookmarks, layers, trim_a, trim_b), (tags, remote_tags)) = row;
        if placeholder == Some(1) {
            continue;
        }
        let screenshot = video.is_none();
        let Some(path) = video.or(image).map(PathBuf::from) else { continue };
        if !path.exists() {
            continue;
        }
        let game = game_name(&path, category.as_deref());
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        // No title of its own: "Valorant clip" reads better than Medal's file name.
        let title = title.filter(|t| !t.trim().is_empty() && *t != stem).unwrap_or_else(|| format!("{game} {}", if screenshot { "screenshot" } else { "clip" }));
        out.push(MedalClip {
            thumbnail: thumb.map(PathBuf::from).filter(|p| p.exists()),
            created: created.map(|t| if t > 10_000_000_000 { t / 1000 } else { t }).unwrap_or(0),
            title,
            duration: dur.unwrap_or(0.0),
            width: w.unwrap_or(0.0) as u32,
            height: h.unwrap_or(0.0) as u32,
            favorite: fav == Some(1),
            remote_id: remote,
            events: medal_events(bookmarks.as_deref(), layers.as_deref(), trim_a, trim_b, dur.unwrap_or(0.0)),
            tagged: row_tags(tags.as_deref(), remote_tags.as_deref()),
            luma_row: luma == Some(1),
            screenshot,
            game,
            path,
        });
    }
    Ok(out)
}

/// A clip's game: Medal's category name, else the folder it's in
/// (`C:\Medal\Clips\<Game>\...`), spelled the way Luma spells it.
fn game_name(path: &Path, category: Option<&str>) -> String {
    let from_folder = path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let raw = match category {
        Some(c) if !c.is_empty() && c != "Imported" => c.to_string(),
        _ => match from_folder.as_deref() {
            // Edits and renders keep the game in the file name: "MedalTVValorant2025…".
            Some("Edits") | Some("render") | Some("editor") | Some("Clips") | Some("Screenshots") | None => game_from_file(&stem).unwrap_or_else(|| "Imported".into()),
            Some("Imports") => game_from_file(&stem).unwrap_or_else(|| "Imported".into()),
            Some(f) => f.to_string(),
        },
    };
    crate::games::GAMES.iter().find(|g| g.name.eq_ignore_ascii_case(&raw)).map(|g| g.name.to_string()).unwrap_or(raw)
}

/// "MedalTVValorant20250123200953-tr-edit" → "Valorant";
/// "Apex-Legends__2025-03-02__21-30-23" → "Apex Legends".
pub fn game_from_file(stem: &str) -> Option<String> {
    if let Some(rest) = stem.strip_prefix("MedalTV") {
        let name: String = rest.chars().take_while(|c| !c.is_ascii_digit()).collect();
        if !name.is_empty() {
            // Split "CobblemonMinecraft" into words.
            let mut out = String::new();
            // Byte positions (char_indices): a name can have letters like "é".
            for (i, ch) in name.char_indices() {
                if i > 0 && ch.is_ascii_uppercase() && !name[..i].ends_with(|p: char| p.is_ascii_uppercase()) {
                    out.push(' ');
                }
                out.push(ch);
            }
            return Some(out);
        }
    }
    let (game, _) = stem.split_once("__")?;
    let g = game.replace('-', " ");
    (!g.trim().is_empty()).then_some(g)
}

/// Medal's id for a game, learned from clips already in its library.
/// Medal's category id for a game ("fW3AZxHf_c" for Valorant), learned from
/// Medal's own library on this PC. None if Medal hasn't seen the game.
pub fn category_id(game: &str) -> Option<String> {
    let c = open(true).ok()?;
    category_for(&c, game)
}

fn category_for(c: &Connection, game: &str) -> Option<String> {
    let by_name: Option<String> = c
        .query_row(
            "SELECT category_id FROM contents
             WHERE lower(json_extract(metadata, '$.remoteContent.category.categoryName')) = lower(?1)
               AND category_id IS NOT NULL LIMIT 1",
            params![game],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    if by_name.is_some() {
        return by_name;
    }
    // Clips Medal recorded sit in C:\Medal\Clips\<Game>\.
    let pattern = format!("%\\Clips\\{game}\\%");
    c.query_row("SELECT category_id FROM contents WHERE video_path LIKE ?1 AND category_id IS NOT NULL LIMIT 1", params![pattern], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
}

/// Copies Medal's database next to Luma's data the first time Luma writes to it.
fn backup_once() -> Result<()> {
    let src = db_path().ok_or_else(|| anyhow!("no Medal library"))?;
    let dir = crate::paths::data_dir().join("medal-db-backup");
    let dst = dir.join(src.file_name().unwrap_or_default());
    if dst.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    // VACUUM INTO makes a consistent copy even while Medal has it open.
    let c = open(true)?;
    c.execute("VACUUM INTO ?1", params![dst.to_string_lossy()])?;
    crate::paths::log(format!("backed up Medal's library to {}", dst.display()));
    Ok(())
}

/// Adds Luma clips to Medal's library (skipping ones already there).
/// Returns how many were added, and the files now in the library (added or
/// already there).
pub fn add_clips(clips: &[Clip]) -> Result<(usize, Vec<PathBuf>)> {
    let mine: Vec<&Clip> = clips.iter().filter(|c| c.own() && c.path.exists()).collect();
    if mine.is_empty() {
        return Ok((0, Vec::new()));
    }
    let mut present = Vec::new();
    backup_once()?;
    let mut c = open(false)?;
    let tx = c.transaction()?;
    let mut added = 0;
    for clip in mine {
        let p = clip.path.to_string_lossy().to_string();
        let row: Option<(Option<i64>, Option<String>)> = tx
            .query_row(
                "SELECT json_extract(metadata, '$.reelClip'), json_extract(metadata, '$.codecName') FROM contents WHERE video_path = ?1 OR image_path = ?1 LIMIT 1",
                params![p],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        present.push(clip.path.clone());
        if let Some((reel_clip, codec_name)) = row {
            // Rows from older Luma versions said every clip was H.264, so Medal
            // tried to play AV1/HEVC clips as H.264 and couldn't: correct them.
            // Skip `media::info` for screenshots, non-Luma rows, and rows already
            // known to be AV1/HEVC.
            if !clip.screenshot && reel_clip == Some(1) && !matches!(codec_name.as_deref(), Some("av1" | "hevc")) {
                let codec = crate::media::info(&clip.path).ok().map(|i| medal_codec(&i.codec)).unwrap_or("h264");
                if codec_name.as_deref() != Some(codec) {
                    tx.execute(
                        "UPDATE contents SET metadata = jsonb_set(metadata, '$.codecName', ?2) WHERE video_path = ?1 AND json_extract(metadata, '$.reelClip') = 1 AND json_extract(metadata, '$.codecName') IS NOT ?2",
                        params![p, codec],
                    )?;
                }
            }
            continue;
        }
        let info = if clip.screenshot { None } else { crate::media::info(&clip.path).ok() };
        let codec = info.as_ref().map(|i| medal_codec(&i.codec)).unwrap_or("h264");
        let category = category_for(&tx, &clip.game).unwrap_or_else(|| IMPORTED_CATEGORY.to_string());
        let title = if clip.title.is_empty() { clip.file_name() } else { clip.title.clone() };
        let size = std::fs::metadata(&clip.path).map(|m| m.len()).unwrap_or(0);
        let meta = serde_json::json!({
            "title": title,
            "isImport": true,
            "reelClip": true,
            // From the file when Luma's list doesn't have them (clips it found in the folder).
            "clipDuration": if clip.duration > 0.0 { clip.duration } else { info.as_ref().map(|i| i.duration).unwrap_or(0.0) },
            "tags": [],
            "userTags": clip.tagged.iter().map(tag_object).collect::<Vec<_>>(),
            "width": if clip.width > 0 { clip.width } else { info.as_ref().map(|i| i.width).unwrap_or(0) },
            "height": if clip.height > 0 { clip.height } else { info.as_ref().map(|i| i.height).unwrap_or(0) },
            "codecName": codec,
            "colorSpace": "yuv420p",
            // One entry per audio track, like Medal's own imports.
            "audioStreams": (1..=info.as_ref().map(|i| i.audio_tracks).unwrap_or(0))
                .map(|i| serde_json::json!({ "index": i, "codecName": "aac", "sampleRate": 48000 }))
                .collect::<Vec<_>>(),
            "contentSize": size,
            "isFavorited": clip.favorite,
        });
        let thumb = crate::media::thumbnail(&clip.path, clip.screenshot).ok().map(|t| t.to_string_lossy().to_string());
        let (video, image) = if clip.screenshot { (None, Some(p.clone())) } else { (Some(p.clone()), None) };
        tx.execute(
            "INSERT INTO contents (created_at, category_id, video_path, image_path, thumbnail_path, metadata, remote_content_id, local_content_id, parent_id)
             VALUES (?1, ?2, ?3, ?4, ?5, jsonb(?6), NULL, ?7, NULL)",
            params![clip.created, category, video, image, thumb, meta.to_string(), uuid::Uuid::new_v4().to_string()],
        )?;
        added += 1;
    }
    tx.commit()?;
    Ok((added, present))
}

/// Medal's name for a video codec (ffprobe's): "h264", "hevc" or "av1".
fn medal_codec(codec: &str) -> &'static str {
    match codec {
        "AV1" => "av1",
        "HEVC" => "hevc",
        _ => "h264",
    }
}

/// Links a clip Luma uploaded to the clip's row in Medal's library, the way
/// Medal links its own uploads (`remote_content_id` on the row with the file).
///
/// Otherwise Medal shows the clip twice: once for the file, and once as a
/// cloud-only row (no file) it adds when it syncs the upload down. That
/// cloud-only row is removed; its details (`remoteContent`) move to the row
/// with the file. If Medal hasn't synced it yet, the id is set anyway, so its
/// sync finds the clip it already has. Returns true if a row was changed.
pub fn link_upload(path: &Path, remote_id: &str) -> Result<bool> {
    link_uploads(&[(path.to_path_buf(), remote_id.to_string())]).map(|n| n > 0)
}

/// Links every uploaded clip that isn't linked yet (see `link_upload`) in a
/// single connection and transaction. Returns how many were linked.
pub fn link_uploads(clips: &[(PathBuf, String)]) -> Result<usize> {
    if clips.is_empty() {
        return Ok(0);
    }
    let c = open(true)?;
    let mut st = c.prepare("SELECT remote_content_id FROM contents WHERE video_path = ?1 OR image_path = ?1 LIMIT 1")?;
    let mut todo: Vec<(String, &str)> = Vec::new();
    for (path, id) in clips {
        let p = path.to_string_lossy().to_string();
        let local: Option<Option<String>> = st.query_row(params![p], |r| r.get(0)).optional()?;
        if let Some(None) = local {
            todo.push((p, id.as_str()));
        }
    }
    drop(st);
    drop(c);
    if todo.is_empty() {
        return Ok(0);
    }
    backup_once()?;
    let mut c = open(false)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut n = 0;
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    for (p, remote_id) in &todo {
        // Medal may have changed it since: then its cloud-only row stays too.
        let waiting: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM contents WHERE (video_path = ?1 OR image_path = ?1) AND remote_content_id IS NULL)", params![p], |r| r.get(0))?;
        if !waiting {
            continue;
        }
        n += 1;
        let cloud: Option<(Option<Vec<u8>>, Option<i64>)> = tx
            .query_row(
                "SELECT jsonb_extract(metadata, '$.remoteContent'), json_extract(metadata, '$.remoteSyncedAt')
                 FROM contents WHERE remote_content_id = ?1 AND video_path IS NULL AND image_path IS NULL",
                params![remote_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        tx.execute("DELETE FROM contents WHERE remote_content_id = ?1 AND video_path IS NULL AND image_path IS NULL", params![remote_id])?;
        tx.execute(
            "UPDATE contents SET remote_content_id = ?2 WHERE (video_path = ?1 OR image_path = ?1) AND remote_content_id IS NULL",
            params![p, remote_id],
        )?;
        if let Some((Some(remote), synced)) = cloud {
            tx.execute(
                "UPDATE contents SET metadata = jsonb_set(metadata, '$.remoteContent', ?2, '$.remoteSyncedAt', ?3) WHERE remote_content_id = ?1",
                params![remote_id, remote, synced.unwrap_or(now_ms)],
            )?;
        }
        tx.execute(
            "UPDATE contents SET metadata = jsonb_set(metadata, '$.uploadedAt', ?2) WHERE remote_content_id = ?1 AND coalesce(json_extract(metadata, '$.uploadedAt'), 0) = 0",
            params![remote_id, now_ms],
        )?;
    }
    tx.commit()?;
    Ok(n)
}

/// A clip was taken off Medal: its row keeps the file but no longer points
/// at the upload, and a cloud-only row for it (no file) goes.
pub fn unlink_upload(remote_id: &str) -> Result<()> {
    let c = open(true)?;
    let any: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM contents WHERE remote_content_id = ?1)", params![remote_id], |r| r.get(0))?;
    drop(c);
    if !any {
        return Ok(());
    }
    backup_once()?;
    let mut c = open(false)?;
    let tx = c.transaction()?;
    tx.execute("DELETE FROM contents WHERE remote_content_id = ?1 AND video_path IS NULL AND image_path IS NULL", params![remote_id])?;
    tx.execute(
        "UPDATE contents SET remote_content_id = NULL, metadata = jsonb_remove(metadata, '$.remoteContent', '$.remoteSyncedAt', '$.uploadedAt') WHERE remote_content_id = ?1",
        params![remote_id],
    )?;
    tx.commit()?;
    Ok(())
}

/// Renames a clip in Medal's library: the row for its file and, once
/// uploaded, the row for the upload. Returns how many rows changed.
pub fn set_title(path: &Path, remote_id: Option<&str>, title: &str) -> Result<usize> {
    let p = path.to_string_lossy().to_string();
    let c = open(true)?;
    let any: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM contents WHERE video_path = ?1 OR image_path = ?1 OR remote_content_id = ?2)",
        params![p, remote_id],
        |r| r.get(0),
    )?;
    drop(c);
    if !any {
        return Ok(0);
    }
    backup_once()?;
    let c = open(false)?;
    let n = c.execute(
        "UPDATE contents SET metadata = CASE
                WHEN json_extract(metadata, '$.remoteContent') IS NOT NULL
                THEN jsonb_set(metadata, '$.title', ?3, '$.remoteContent.contentTitle', ?3)
                ELSE jsonb_set(metadata, '$.title', ?3) END
         WHERE video_path = ?1 OR image_path = ?1 OR remote_content_id = ?2",
        params![p, remote_id, title],
    )?;
    Ok(n)
}

/// The clip's file was replaced by its trim (only `keep` of it is left, now
/// `duration` long and `size` bytes): updates the rows for the file to
/// match, moving the highlights (`bookmarks`) to their new times and
/// dropping the ones trimmed away. Returns how many rows changed.
pub fn set_trimmed(path: &Path, keep: &[(f64, f64)], duration: f64, size: u64) -> Result<usize> {
    let p = path.to_string_lossy().to_string();
    let any: bool = open(true)?.query_row("SELECT EXISTS(SELECT 1 FROM contents WHERE video_path = ?1)", params![p], |r| r.get(0))?;
    if !any {
        return Ok(0);
    }
    backup_once()?;
    // Read and written in one go: Medal can't change them in between.
    let mut w = open(false)?;
    let w = w.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rows: Vec<(i64, Option<String>)> = {
        let mut st = w.prepare("SELECT rowid, json_extract(metadata, '$.bookmarks') FROM contents WHERE video_path = ?1")?;
        let rows = st.query_map(params![p], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        rows
    };
    let mut n = 0;
    for (rowid, bookmarks) in rows {
        let marks: Vec<serde_json::Value> = bookmarks.and_then(|b| serde_json::from_str(&b).ok()).unwrap_or_default();
        let marks: Vec<serde_json::Value> = marks
            .into_iter()
            .filter_map(|mut m| {
                let t = crate::library::remap_time(m["time"].as_f64()?, keep)?;
                m["time"] = serde_json::json!(t);
                Some(m)
            })
            .collect();
        n += w.execute(
            "UPDATE contents SET metadata = jsonb_set(metadata, '$.clipDuration', ?2, '$.contentSize', ?3, '$.bookmarks', jsonb(?4)) WHERE rowid = ?1",
            params![rowid, duration, size as i64, serde_json::to_string(&marks)?],
        )?;
    }
    w.commit()?;
    Ok(n)
}

/// Sets who is tagged in a clip in Medal's library: the row for its file
/// and, once uploaded, the row for the upload. People already tagged keep
/// the object Medal wrote for them; new ones get `tag_object`. Returns how
/// many rows changed.
pub fn set_tagged(path: &Path, remote_id: Option<&str>, tagged: &[crate::library::Tagged]) -> Result<usize> {
    let p = path.to_string_lossy().to_string();
    let any: bool = open(true)?.query_row("SELECT EXISTS(SELECT 1 FROM contents WHERE video_path = ?1 OR image_path = ?1 OR remote_content_id = ?2)", params![p, remote_id], |r| r.get(0))?;
    if !any {
        return Ok(0);
    }
    backup_once()?;
    // Read and written in one go: Medal can't change them in between.
    let mut w = open(false)?;
    let w = w.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rows: Vec<(i64, Option<String>)> = {
        let mut st = w.prepare(
            "SELECT rowid, json_extract(metadata, '$.userTags') FROM contents
             WHERE video_path = ?1 OR image_path = ?1 OR remote_content_id = ?2",
        )?;
        let rows = st.query_map(params![p, remote_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        rows
    };
    let mut n = 0;
    for (rowid, own) in rows {
        let own: Vec<serde_json::Value> = own.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        let list = merged_tags(&own, tagged);
        n += w.execute(
            "UPDATE contents SET metadata = jsonb_set(metadata, '$.userTags', jsonb(?2)) WHERE rowid = ?1",
            params![rowid, serde_json::to_string(&list)?],
        )?;
    }
    w.commit()?;
    Ok(n)
}

/// Every non-empty field with "tag" in its name in Medal's library, top
/// level and under `remoteContent`: one line per field, for checking where
/// and how Medal keeps tagged people (`luma --medal-tags`).
pub fn tag_fields() -> Result<Vec<String>> {
    let c = open(true)?;
    let mut st = c.prepare(
        "SELECT coalesce(video_path, image_path, '') || ' [remote ' || coalesce(remote_content_id, '-') || ']', f.fullkey, f.value
         FROM contents, json_tree(json(contents.metadata)) AS f
         WHERE lower(f.key) LIKE '%tag%' AND f.type = 'array' AND f.value <> '[]'
         ORDER BY contents.created_at DESC
         LIMIT 2000",
    )?;
    let rows = st.query_map([], |r| Ok(format!("{} | {} | {}", r.get::<_, Option<String>>(0)?.unwrap_or_default(), r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?.unwrap_or_default())))?;
    Ok(rows.flatten().collect())
}

/// Clips deleted in Luma: takes their rows out of Medal's library, so Medal
/// doesn't keep showing a card with no file. Any row for the file goes (Luma's
/// or Medal's own), but only once the file is really gone. An upload stays
/// on Medal: Medal shows it as a cloud-only clip, as when a file is deleted
/// in Explorer. Returns how many rows were removed.
pub fn remove_files(paths: &[PathBuf]) -> Result<usize> {
    let gone: Vec<String> = paths.iter().filter(|p| !p.exists()).map(|p| p.to_string_lossy().to_string()).collect();
    if gone.is_empty() {
        return Ok(0);
    }
    let c = open(true)?;
    let mut any = false;
    for p in &gone {
        any |= c.query_row("SELECT EXISTS(SELECT 1 FROM contents WHERE video_path = ?1 OR image_path = ?1)", params![p], |r| r.get::<_, bool>(0))?;
    }
    drop(c);
    if !any {
        return Ok(0);
    }
    backup_once()?;
    let mut c = open(false)?;
    let tx = c.transaction()?;
    let mut n = 0;
    for p in &gone {
        n += tx.execute("DELETE FROM contents WHERE video_path = ?1 OR image_path = ?1", params![p])?;
    }
    tx.commit()?;
    Ok(n)
}

/// Rows Luma added whose file is gone (deleted before Luma took them out of
/// Medal too). Two kinds:
/// - the row still names the file, which no longer exists. A file on a drive
///   that isn't plugged in is left alone: its folder is missing as well.
/// - Medal noticed first and cleared the row's file path. If it was never
///   uploaded, nothing is left to show; an uploaded one stays, as Medal's
///   cloud-only card for the upload.
/// Returns how many rows were removed.
pub fn prune_missing() -> Result<usize> {
    let gone: Vec<PathBuf> = luma_clip_paths()?.into_iter().filter(|p| !p.exists() && p.parent().map(|d| d.is_dir()).unwrap_or(false)).collect();
    let mut n = remove_files(&gone)?;
    const EMPTY: &str = "json_extract(metadata, '$.reelClip') = 1 AND video_path IS NULL AND image_path IS NULL AND remote_content_id IS NULL";
    let c = open(true)?;
    let empty: i64 = c.query_row(&format!("SELECT count(*) FROM contents WHERE {EMPTY}"), [], |r| r.get(0))?;
    drop(c);
    if empty > 0 {
        backup_once()?;
        n += open(false)?.execute(&format!("DELETE FROM contents WHERE {EMPTY}"), [])?;
    }
    Ok(n)
}

/// Of these files, the ones with no row in Medal's library any more (deleted
/// in Medal), and how many files its library has a row for. Fetches existing
/// paths in one query instead of N+1 scans.
pub fn not_in_library(paths: &[PathBuf]) -> Result<(Vec<PathBuf>, usize)> {
    if paths.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let c = open(true)?;
    let mut st = c.prepare("SELECT video_path, image_path FROM contents WHERE video_path IS NOT NULL OR image_path IS NOT NULL")?;
    let mut existing = std::collections::HashSet::new();
    let rows = st.query_map([], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)))?;
    for row in rows {
        // A row that can't be read ends the check: skipped, its clip would look
        // deleted in Medal, and Luma would delete it too.
        let row = row?;
        if let Some(v) = row.0 {
            existing.insert(crate::folders::key(Path::new(&v)));
        }
        if let Some(i) = row.1 {
            existing.insert(crate::folders::key(Path::new(&i)));
        }
    }
    // (Windows doesn't tell C:\Clips from c:\clips.)
    Ok((paths.iter().filter(|p| !existing.contains(&crate::folders::key(p))).cloned().collect(), existing.len()))
}

/// The file name of Medal's library ("medal-<user>.db"): which Medal
/// account's library Luma is looking at.
pub fn db_name() -> Option<String> {
    db_path().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
}

/// The files of the clips Luma added to Medal's library.
pub fn luma_clip_paths() -> Result<Vec<PathBuf>> {
    let c = open(true)?;
    let mut st = c.prepare("SELECT coalesce(video_path, image_path) FROM contents WHERE json_extract(metadata, '$.reelClip') = 1")?;
    let paths = st.query_map([], |r| r.get::<_, Option<String>>(0))?.flatten().flatten().map(PathBuf::from).collect();
    Ok(paths)
}

/// Takes back every clip Luma added to Medal's library.
pub fn remove_luma_clips() -> Result<usize> {
    let c = open(false)?;
    Ok(c.execute("DELETE FROM contents WHERE json_extract(metadata, '$.reelClip') = 1", [])?)
}

/// How many of Luma's clips are in Medal's library.
pub fn luma_clip_count() -> usize {
    open(true)
        .and_then(|c| Ok(c.query_row("SELECT count(*) FROM contents WHERE json_extract(metadata, '$.reelClip') = 1", [], |r| r.get::<_, i64>(0))?))
        .map(|n| n as usize)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use crate::library::Tagged;
    use serde_json::json;

    /// Game names from Medal's file names, accented letters included.
    #[test]
    fn game_names_from_files() {
        assert_eq!(super::game_from_file("MedalTVValorant20250123200953-tr-edit").as_deref(), Some("Valorant"));
        assert_eq!(super::game_from_file("MedalTVCobblemonMinecraft20250101").as_deref(), Some("Cobblemon Minecraft"));
        assert_eq!(super::game_from_file("MedalTVPokémonLegends20250101").as_deref(), Some("Pokémon Legends"));
    }

    #[test]
    fn tags_keep_medal_objects() {
        let own = vec![json!({"userId": "1", "userName": "a_1", "displayName": "A", "thumbnail": "a.png", "extra": true})];
        let tagged = [
            Tagged { id: "1".into(), name: "changed".into(), ..Default::default() },
            Tagged { id: "2".into(), name: "Bee".into(), user_name: "bee".into(), avatar: "b.png".into() },
            Tagged { id: "3".into(), name: "Cee".into(), ..Default::default() },
        ];
        let out = super::merged_tags(&own, &tagged);
        assert_eq!(out[0], own[0]);
        assert_eq!(out[1], json!({"userId": "2", "userName": "bee", "displayName": "Bee", "thumbnail": "b.png"}));
        assert_eq!(out[2]["userName"], "Cee");
        // Read back the same way Medal's rows are read.
        let back = super::row_tags(Some(&serde_json::to_string(&out).unwrap()), None).unwrap();
        assert_eq!(Tagged::ids(&back), ["1", "2", "3"]);
        assert_eq!((back[1].name.as_str(), back[1].user_name.as_str(), back[1].avatar.as_str()), ("Bee", "bee", "b.png"));
    }
}
