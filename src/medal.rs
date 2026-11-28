//! Client for Medal's (unofficial, undocumented) API at api-v2.medal.tv,
//! using the signed-in user's own account.
//!
//! Mapped from the Medal desktop app installed on this PC:
//! - Sign in: `POST authentication` with `{email|userName, password}` →
//!   `{userId, key}`, or `{mfaRequired, challengeToken, allowedFactors}`.
//!   2FA: `POST authentication/mfa/verify/totp {challengeToken, code}`, then
//!   `POST authentication/complete {challengeToken}` → `{userId, key}`.
//! - Every call after that sends `X-Authentication: <userId>,<key>`.
//! - Sign out: `DELETE users/@me/sessions/@current`.
//!
//! This can break whenever Medal changes their API, and using it is against
//! Medal's terms; the session key stays in Windows Credential Manager.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const BASE: &str = "https://api-v2.medal.tv";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Session {
    #[serde(rename = "userId", deserialize_with = "id_string")]
    pub user_id: String,
    pub key: String,
}

fn id_string<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(match v {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    })
}

pub enum LoginResult {
    Ok(Session),
    /// 2FA needed: pass the token and the code to `verify_totp`.
    /// `callback` is set for browser sign-ins (Google, Discord...).
    NeedsCode { challenge: String, factors: Vec<String>, callback: Option<String> },
}

/// A browser sign-in that was started: open `url`, then poll with `callback_id`.
pub struct BrowserLogin {
    pub callback_id: String,
    pub url: String,
}

/// Sign-in providers Medal offers when its list can't be fetched.
pub const DEFAULT_PROVIDERS: &[&str] = &["google", "discord", "steam", "twitch", "twitter", "apple", "riot", "xbox"];

pub fn provider_label(p: &str) -> String {
    match p {
        "google" => "Google".into(),
        "discord" => "Discord".into(),
        "steam" => "Steam".into(),
        "twitch" => "Twitch".into(),
        "twitter" => "X (Twitter)".into(),
        "apple" => "Apple".into(),
        "riot" => "Riot Games".into(),
        "xbox" => "Xbox".into(),
        "microsoft" => "Microsoft".into(),
        "playstation" | "psn" => "PlayStation".into(),
        "epic" | "epicgames" => "Epic Games".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::blocking::Client,
    pub session: Option<Session>,
    device_id: String,
}

fn device_id() -> String {
    let p = crate::paths::data_dir().join("device-id");
    if let Ok(s) = std::fs::read_to_string(&p) {
        if !s.trim().is_empty() {
            return s.trim().to_string();
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let _ = std::fs::write(&p, &id);
    id
}

/// What Medal says went wrong (`{"errorMessage": "..."}`), or the HTTP status.
fn error_of(status: reqwest::StatusCode, body: &str) -> anyhow::Error {
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["errorMessage"].as_str().or(v["message"].as_str()).map(String::from))
        .unwrap_or_else(|| format!("Medal answered {status}"));
    anyhow!(msg)
}

impl Client {
    pub fn new() -> Client {
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("Luma/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("http client");
        Client { http, session: credentials::load(), device_id: device_id() }
    }

    pub fn signed_in(&self) -> bool {
        self.session.is_some()
    }

    fn req(&self, method: reqwest::Method, path: &str) -> reqwest::blocking::RequestBuilder {
        let url = if path.starts_with("http") { path.to_string() } else { format!("{BASE}/{}", path.trim_start_matches('/')) };
        let mut r = self.http.request(method, url).header("content-type", "application/json").header("X-Medal-Client-ID", &self.device_id);
        if let Some(s) = &self.session {
            r = r.header("X-Authentication", format!("{},{}", s.user_id, s.key));
        }
        r
    }

    fn send(&self, r: reqwest::blocking::RequestBuilder) -> Result<Value> {
        let resp = r.send().context("couldn't reach Medal")?;
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            bail!("Medal signed you out; please sign in again");
        }
        if !status.is_success() {
            return Err(error_of(status, &body));
        }
        if body.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&body).context("Medal sent something unexpected")
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        self.send(self.req(reqwest::Method::GET, path))
    }

    pub fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.send(self.req(reqwest::Method::POST, path).body(body.to_string()))
    }

    pub fn delete(&self, path: &str) -> Result<Value> {
        self.send(self.req(reqwest::Method::DELETE, path))
    }

    // ---- signing in ----

    pub fn login(&mut self, user: &str, password: &str) -> Result<LoginResult> {
        let body = if user.contains('@') { json!({"email": user, "password": password}) } else { json!({"userName": user, "password": password}) };
        let v = self.send(self.http.post(format!("{BASE}/authentication")).header("content-type", "application/json").header("X-Medal-Client-ID", &self.device_id).body(body.to_string()))?;
        self.finish_login(v)
    }

    /// `callback`: the browser sign-in this code belongs to, if any.
    pub fn verify_totp(&mut self, challenge: &str, code: &str, callback: Option<&str>) -> Result<LoginResult> {
        let v = self.post("authentication/mfa/verify/totp", json!({"challengeToken": challenge, "code": code.trim()}))?;
        if v.get("userId").is_some() && (v.get("key").is_some() || v.get("token").is_some()) {
            return self.finish_login(v);
        }
        let v = match callback {
            Some(cb) => self.post(&format!("connections/callback/{cb}/complete"), json!({"challengeToken": challenge}))?,
            None => self.post("authentication/complete", json!({"challengeToken": challenge}))?,
        };
        self.finish_login(v)
    }

    fn finish_login(&mut self, v: Value) -> Result<LoginResult> {
        if v["mfaRequired"].as_bool() == Some(true) || v["status"].as_str() == Some("mfa_required") {
            let challenge = v["challengeToken"].as_str().unwrap_or_default().to_string();
            let factors = v["allowedFactors"].as_array().map(|a| a.iter().filter_map(|f| f.as_str().map(String::from)).collect()).unwrap_or_default();
            return Ok(LoginResult::NeedsCode { challenge, factors, callback: None });
        }
        // Password sign-in answers {userId, key}; browser sign-in answers {userId, token}.
        let user_id = s(&v, &["userId"]);
        let key = s(&v, &["key", "token"]);
        if user_id.is_empty() || key.is_empty() {
            bail!("sign-in answer had no session");
        }
        let session = Session { user_id, key };
        credentials::save(&session);
        self.session = Some(session.clone());
        Ok(LoginResult::Ok(session))
    }

    /// Providers Medal offers for sign-in ("google", "discord", ...).
    pub fn auth_providers(&self) -> Vec<String> {
        let names: Vec<String> = self
            .get("auth-providers")
            .map(|v| list(&v).iter().filter_map(|p| p["name"].as_str().or(p.as_str()).map(|s| s.to_ascii_lowercase())).collect())
            .unwrap_or_default();
        if names.is_empty() { DEFAULT_PROVIDERS.iter().map(|s| s.to_string()).collect() } else { names }
    }

    /// Starts a sign-in in the browser (Medal's "continue with Google/Discord/..." flow).
    pub fn start_browser_login(&self, provider: &str) -> Result<BrowserLogin> {
        let v = self.post("connections", json!({"provider": provider}))?;
        let callback_id = s(&v, &["callbackId"]);
        let url = s(&v, &["loginUrl"]);
        // Only ever open a real https page.
        if callback_id.is_empty() || !url.starts_with("https://") {
            bail!("Medal didn't give a sign-in page for {}", provider_label(provider));
        }
        Ok(BrowserLogin { callback_id, url })
    }

    /// Checks on a browser sign-in. `Ok(None)` = still waiting for the user.
    pub fn poll_browser_login(&mut self, callback_id: &str) -> Result<Option<LoginResult>> {
        // Medal answers 404 until the browser part is finished: keep waiting.
        let resp = match self.req(reqwest::Method::GET, &format!("connections/{callback_id}")).send() {
            Ok(r) => r,
            Err(_) => return Ok(None), // network hiccup: try again next time
        };
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        if status == reqwest::StatusCode::NOT_FOUND || status.is_server_error() {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(error_of(status, &body));
        }
        let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        match v["status"].as_str().unwrap_or("") {
            "success" => self.finish_login(v).map(Some),
            "mfa_required" => {
                let challenge = v["challengeToken"].as_str().unwrap_or_default().to_string();
                let factors = v["allowedFactors"].as_array().map(|a| a.iter().filter_map(|f| f.as_str().map(String::from)).collect()).unwrap_or_default();
                Ok(Some(LoginResult::NeedsCode { challenge, factors, callback: Some(callback_id.to_string()) }))
            }
            "failure" => bail!("{}", v["errorMessage"].as_str().unwrap_or("The sign-in didn't work")),
            _ => Ok(None),
        }
    }

    pub fn logout(&mut self) {
        let _ = self.delete("users/@me/sessions/@current");
        self.session = None;
        credentials::clear();
    }

    // ---- reading ----

    pub fn me(&self) -> Result<User> {
        Ok(User::from(&self.get("users/@me")?))
    }

    pub fn user(&self, id: &str) -> Result<User> {
        Ok(User::from(&self.get(&format!("users/{id}"))?))
    }

    /// The signed-in user's uploaded clips, newest first.
    pub fn my_clips(&self, limit: u32, offset: u32) -> Result<Vec<Content>> {
        let id = self.session.as_ref().map(|s| s.user_id.clone()).ok_or_else(|| anyhow!("not signed in"))?;
        let v = self.get(&format!("content?userId={id}&limit={limit}&offset={offset}&sortDirection=DESC"))?;
        Ok(list(&v).iter().map(Content::from).collect())
    }

    /// Clips from people the user follows ("Following" feed). Medal groups
    /// them per person: each item has the person and their recent clips.
    pub fn following_feed(&self, limit: u32) -> Result<Vec<Content>> {
        let v = self.get(&format!("feeds/content/now?includeTypes=FOLLOWED_USER&limit={limit}"))?;
        let mut out: Vec<Content> = Vec::new();
        for item in list(&v) {
            let author = s(&item["author"], &["name"]);
            let mut clips: Vec<&Value> = item["initialContents"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
            if clips.is_empty() && item["latestContent"].is_object() {
                clips.push(&item["latestContent"]);
            }
            for c in clips {
                let mut content = Content::from(c);
                if content.author.is_empty() {
                    content.author = author.clone();
                }
                if !content.id.is_empty() && !out.iter().any(|o| o.id == content.id) {
                    out.push(content);
                }
            }
        }
        out.sort_by(|a, b| b.created.cmp(&a.created));
        Ok(out)
    }

    pub fn friends(&self) -> Result<Vec<User>> {
        let id = self.session.as_ref().map(|s| s.user_id.clone()).ok_or_else(|| anyhow!("not signed in"))?;
        let v = self.get(&format!("users/{id}/friends?limit=200"))?;
        Ok(list(&v).iter().map(User::from).collect())
    }

    /// Accounts linked to the profile: (provider, name).
    pub fn connections(&self) -> Result<Vec<(String, String)>> {
        let id = self.session.as_ref().map(|s| s.user_id.clone()).ok_or_else(|| anyhow!("not signed in"))?;
        let v = self.get(&format!("users/{id}/connections"))?;
        Ok(list(&v)
            .iter()
            .map(|c| {
                let provider = s(c, &["provider", "type", "connectionType", "platform"]);
                let name = s(c, &["displayName", "name", "username", "userName", "externalUserName"]);
                (if provider.is_empty() { "Account".into() } else { provider }, name)
            })
            .collect())
    }

    pub fn notifications(&self) -> Result<Vec<Notification>> {
        let v = self.get("notifications?limit=50")?;
        Ok(list(&v).iter().map(Notification::from).collect())
    }

    pub fn mark_notifications_read(&self) -> Result<()> {
        self.send(self.req(reqwest::Method::PATCH, "notifications/all").body(json!({"state": "read"}).to_string()))?;
        Ok(())
    }

    pub fn like(&self, content_id: &str, on: bool) -> Result<()> {
        let path = format!("content/{content_id}/likes");
        if on {
            self.post(&path, json!({}))?;
        } else {
            self.delete(&path)?;
        }
        Ok(())
    }

    pub fn comments(&self, content_id: &str) -> Result<Vec<Comment>> {
        let v = self.get(&format!("content/{content_id}/comments?limit=50"))?;
        Ok(list(&v).iter().map(Comment::from).collect())
    }

    pub fn comment(&self, content_id: &str, text: &str) -> Result<()> {
        self.post(&format!("content/{content_id}/comments"), json!({"content": text}))?;
        Ok(())
    }

    pub fn follow(&self, user_id: &str, on: bool) -> Result<()> {
        let me = self.session.as_ref().map(|s| s.user_id.clone()).ok_or_else(|| anyhow!("not signed in"))?;
        if on {
            self.post(&format!("users/{me}/following"), json!({"userId": user_id}))?;
        } else {
            self.delete(&format!("users/{me}/following/{user_id}"))?;
        }
        Ok(())
    }

    pub fn delete_content(&self, content_id: &str) -> Result<()> {
        self.delete(&format!("content/{content_id}"))?;
        Ok(())
    }

    /// Sets a clip's title / privacy on Medal (`POST content/:id`).
    pub fn update_content(&self, content_id: &str, title: Option<&str>, privacy: Option<&str>) -> Result<()> {
        let mut body = json!({});
        if let Some(t) = title {
            body["contentTitle"] = json!(t);
        }
        if let Some(p) = privacy {
            body["privacy"] = json!(privacy_code(p));
        }
        self.post(&format!("content/{content_id}"), body)?;
        Ok(())
    }

    // ---- uploading ----

    /// Uploads a clip. Flow seen in Medal's app: create the content entry,
    /// ask `POST uploads/<kind>?contentId=` for a signed Google Cloud Storage
    /// URL, PUT the file there, then publish. NOT YET VERIFIED against live
    /// traffic; errors are reported as they come.
    pub fn upload(&self, path: &std::path::Path, title: &str, game: &str, privacy: &str, comments: &str, progress: std::sync::Arc<std::sync::atomic::AtomicU32>) -> Result<Content> {
        use std::sync::atomic::Ordering;
        let size = std::fs::metadata(path)?.len();
        let created = self.post(
            "content",
            json!({
                "contentTitle": title,
                "privacy": privacy_code(privacy),
                "commentPermissions": comments,
                "categoryName": game,
                "contentType": 15,
                "fileSize": size,
                "source": "desktop",
            }),
        )?;
        let id = created["contentId"].as_str().map(String::from).or_else(|| created["contentId"].as_i64().map(|n| n.to_string())).ok_or_else(|| anyhow!("Medal didn't create the clip"))?;
        progress.store(50, Ordering::Relaxed);
        let res = self.post(
            &format!("uploads/video?contentId={id}"),
            json!({"resumable": false, "contentLength": size, "contentType": "video/mp4"}),
        )?;
        let url = res["signedUrl"].as_str().ok_or_else(|| anyhow!("no upload URL from Medal"))?;
        let file = std::fs::File::open(path)?;
        let body = reqwest::blocking::Body::sized(ProgressReader { inner: file, done: 0, total: size, progress: progress.clone() }, size);
        let up = reqwest::blocking::Client::builder().timeout(None).build()?.put(url).header("content-type", "video/mp4").body(body).send()?;
        if !up.status().is_success() {
            bail!("upload failed ({})", up.status());
        }
        progress.store(990, Ordering::Relaxed);
        let _ = self.post("content/batchUpload", json!({"contentIds": [id]}));
        let _ = self.post(&format!("content/{id}"), json!({"commentPermissions": comments}));
        let v = self.get(&format!("content/{id}")).unwrap_or(json!({"contentId": id}));
        progress.store(1000, Ordering::Relaxed);
        Ok(Content::from(&v))
    }
}

struct ProgressReader {
    inner: std::fs::File,
    done: u64,
    total: u64,
    progress: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

impl std::io::Read for ProgressReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        let p = 50 + (self.done as f64 / self.total.max(1) as f64 * 930.0) as u32;
        self.progress.store(p, std::sync::atomic::Ordering::Relaxed);
        Ok(n)
    }
}


fn privacy_code(p: &str) -> u32 {
    match p {
        "public" => 0,
        "private" => 2,
        _ => 1, // unlisted
    }
}

/// Medal lists come either bare or wrapped (`{"items": [...]}`, `{"contentObjects": [...]}`...).
fn list(v: &Value) -> Vec<Value> {
    if let Some(a) = v.as_array() {
        return a.clone();
    }
    for key in ["items", "data", "contentObjects", "content", "results", "notifications", "users", "comments"] {
        if let Some(a) = v[key].as_array() {
            return a.clone();
        }
    }
    Vec::new()
}

fn s(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        match &v[*k] {
            Value::String(x) if !x.is_empty() => return x.clone(),
            Value::Number(n) => return n.to_string(),
            _ => {}
        }
    }
    String::new()
}

fn n(v: &Value, keys: &[&str]) -> i64 {
    keys.iter().find_map(|k| v[*k].as_i64().or_else(|| v[*k].as_f64().map(|f| f as i64))).unwrap_or(0)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct User {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub avatar: String,
    pub followers: i64,
    pub following: i64,
    pub clips: i64,
}

impl From<&Value> for User {
    fn from(v: &Value) -> Self {
        let v = if v["user"].is_object() { &v["user"] } else { v };
        User {
            id: s(v, &["userId", "id"]),
            name: s(v, &["userName", "username"]),
            display_name: s(v, &["displayName", "userName"]),
            avatar: s(v, &["thumbnail", "avatarUrl", "avatar"]),
            followers: n(v, &["followers", "followerCount"]),
            following: n(v, &["following", "followingCount"]),
            clips: n(v, &["contentCount", "clipCount"]),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Content {
    pub id: String,
    pub title: String,
    pub game: String,
    pub author: String,
    pub author_id: String,
    pub thumbnail: String,
    pub url: String,
    pub video_url: String,
    pub views: i64,
    pub likes: i64,
    pub comments: i64,
    pub liked: bool,
    pub created: i64,
    pub duration: f64,
}

impl From<&Value> for Content {
    fn from(v: &Value) -> Self {
        let v = if v["content"].is_object() { &v["content"] } else { v };
        let id = s(v, &["contentId", "id"]);
        let url = {
            let u = s(v, &["contentShareUrl", "directClipUrl", "shareUrl"]);
            if u.is_empty() && !id.is_empty() { format!("https://medal.tv/clips/{id}") } else { u }
        };
        Content {
            title: s(v, &["contentTitle", "title"]),
            game: {
                let g = s(v, &["categoryName", "gameName"]);
                if g.is_empty() { s(&v["category"], &["name", "categoryName", "alternativeName"]) } else { g }
            },
            author: {
                let a = s(&v["poster"], &["displayName", "userName"]);
                if a.is_empty() { s(v, &["posterName", "userName"]) } else { a }
            },
            author_id: s(v, &["posterId", "userId"]),
            thumbnail: s(v, &["thumbnail480p", "thumbnail360p", "thumbnail720p", "thumbnail", "thumbnail1080p"]),
            video_url: s(v, &["contentUrl1080p", "contentUrl720p", "contentUrl", "videoUrl"]),
            views: n(v, &["views", "viewCount"]),
            likes: n(v, &["likes", "likeCount"]),
            comments: n(v, &["comments", "commentCount"]),
            liked: v["userLiked"].as_bool().or(v["liked"].as_bool()).or(v["isLiked"].as_bool()).unwrap_or(false),
            created: n(v, &["created", "createdAt", "createdTimestamp"]) / if n(v, &["created"]) > 10_000_000_000 { 1000 } else { 1 },
            duration: v["videoLengthSeconds"].as_f64().or(v["duration"].as_f64()).unwrap_or(0.0),
            id,
            url,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notification {
    pub id: String,
    pub text: String,
    /// The text in pieces, `true` where Medal makes it bold (names, clip titles).
    pub parts: Vec<(String, bool)>,
    pub from: String,
    /// The person's picture.
    pub avatar: String,
    /// The clip it's about (a thumbnail), if any.
    pub image: String,
    /// A "Follow" button: (user id, already following).
    pub follow: Option<(String, bool)>,
    pub read: bool,
    pub created: i64,
    pub url: String,
}

/// Medal's `<b>name</b> did something` → [("name", true), (" did something", false)].
fn bold_parts(t: &str) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    let mut bold = false;
    let mut rest = t;
    while !rest.is_empty() {
        let next = rest.find('<').unwrap_or(rest.len());
        if next > 0 {
            out.push((strip_html(&rest[..next]), bold));
        }
        rest = &rest[next..];
        if rest.is_empty() {
            break;
        }
        let end = rest.find('>').map(|i| i + 1).unwrap_or(rest.len());
        match rest[..end].to_ascii_lowercase().as_str() {
            "<b>" | "<strong>" => bold = true,
            "</b>" | "</strong>" => bold = false,
            _ => {}
        }
        rest = &rest[end..];
    }
    out.retain(|(s, _)| !s.is_empty());
    out
}

/// Medal's notification text has <b> tags and HTML entities.
fn strip_html(t: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in t.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&nbsp;", " ")
}

impl From<&Value> for Notification {
    fn from(v: &Value) -> Self {
        let raw = s(v, &["message", "text", "body", "title"]);
        let user = if v["users"][0].is_object() { &v["users"][0] } else { &v["actor"] };
        let follow = v["actions"].as_array().and_then(|a| a.iter().find(|x| x["type"].as_str() == Some("follow"))).and_then(|a| {
            let u = &a["data"]["user"];
            let id = s(u, &["userId", "id"]);
            (!id.is_empty()).then(|| (id, u["isFollowing"].as_bool().unwrap_or(false)))
        });
        Notification {
            id: s(v, &["notificationId", "id"]),
            text: strip_html(&raw),
            parts: bold_parts(&raw),
            url: s(v, &["url"]),
            from: s(user, &["displayName", "userName"]),
            avatar: s(user, &["thumbnail", "avatar"]),
            image: s(v, &["imageUrl"]),
            follow,
            read: v["state"].as_str() == Some("read") || v["read"].as_bool() == Some(true),
            created: n(v, &["created", "createdAt"]) / 1000,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comment {
    pub id: String,
    pub author: String,
    pub text: String,
    pub likes: i64,
}

impl From<&Value> for Comment {
    fn from(v: &Value) -> Self {
        Comment {
            id: s(v, &["commentId", "id"]),
            author: s(&v["poster"], &["displayName", "userName"]),
            text: s(v, &["content", "text", "body"]),
            likes: n(v, &["likes", "likeCount"]),
        }
    }
}

/// The Medal session in Windows Credential Manager (target "Luma/Medal").
mod credentials {
    use super::Session;
    use windows_sys::Win32::Security::Credentials::*;

    fn target() -> Vec<u16> {
        crate::win::wide("Luma/Medal")
    }

    pub fn save(s: &Session) {
        let blob = serde_json::to_vec(s).unwrap_or_default();
        let t = target();
        let user = crate::win::wide(&s.user_id);
        let mut c: CREDENTIALW = unsafe { std::mem::zeroed() };
        c.Type = CRED_TYPE_GENERIC;
        c.TargetName = t.as_ptr() as *mut _;
        c.CredentialBlobSize = blob.len() as u32;
        c.CredentialBlob = blob.as_ptr() as *mut _;
        c.Persist = CRED_PERSIST_LOCAL_MACHINE;
        c.UserName = user.as_ptr() as *mut _;
        unsafe {
            CredWriteW(&c, 0);
        }
    }

    /// Where the session was kept when Luma was called Reel.
    const OLD_TARGET: &str = "Reel/Medal";

    pub fn load() -> Option<Session> {
        if let Some(s) = read(&target()) {
            return Some(s);
        }
        // Signed in under the old name: move the session over.
        let old = crate::win::wide(OLD_TARGET);
        let s = read(&old)?;
        save(&s);
        unsafe {
            CredDeleteW(old.as_ptr(), CRED_TYPE_GENERIC, 0);
        }
        Some(s)
    }

    fn read(t: &[u16]) -> Option<Session> {
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        unsafe {
            if CredReadW(t.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) == 0 || p.is_null() {
                return None;
            }
            let c = &*p;
            let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec();
            CredFree(p as *const _);
            serde_json::from_slice(&blob).ok()
        }
    }

    pub fn clear() {
        unsafe {
            CredDeleteW(target().as_ptr(), CRED_TYPE_GENERIC, 0);
            CredDeleteW(crate::win::wide(OLD_TARGET).as_ptr(), CRED_TYPE_GENERIC, 0);
        }
    }
}
