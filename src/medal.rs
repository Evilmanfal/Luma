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
    /// Signed in (the session is kept in the client).
    Ok,
    /// 2FA needed: pass the token and the code to `verify_totp`.
    /// `callback` is set for browser sign-ins (Google, Discord...).
    NeedsCode { challenge: String, factors: Vec<String>, callback: Option<String> },
}

/// A browser sign-in that was started: open `url`, then poll with `callback_id`.
pub struct BrowserLogin {
    pub callback_id: String,
    pub url: String,
}

/// What Medal can sign you in with, in the order shown (its list as of
/// 2026-12-16, for when it can't be fetched).
pub const PROVIDERS: &[&str] = &["discord", "google", "tiktok", "steam", "twitter", "riot", "roblox", "nexon", "facebook", "apple", "xbox"];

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
        "tiktok" => "TikTok".into(),
        "microsoft" => "Microsoft".into(),
        "playstation" | "psn" => "PlayStation".into(),
        "epic" | "epicgames" => "Epic Games".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

/// Medal's list also has accounts that can only be linked to a profile
/// (Twitch, Reddit...): it refuses a sign-in with those (403), and marks them
/// `displayOnLoginScreen: false`.
fn sign_in_providers(v: &Value) -> Vec<String> {
    let mut names: Vec<String> = list(v)
        .iter()
        .filter(|p| p["displayOnLoginScreen"].as_bool() != Some(false))
        .filter_map(|p| p["name"].as_str().map(|s| s.to_ascii_lowercase()))
        .collect();
    if names.is_empty() {
        return PROVIDERS.iter().map(|s| s.to_string()).collect();
    }
    // Ones new to Luma go last.
    names.sort_by_key(|n| PROVIDERS.iter().position(|p| p == n).unwrap_or(usize::MAX));
    names
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::blocking::Client,
    pub session: Option<Session>,
    /// Goes up whenever someone signs in or out (or a sign-in is given up on),
    /// so one that takes long can't undo what was done meanwhile.
    turn: u64,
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

fn gcs_http() -> &'static reqwest::blocking::Client {
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            // Each upload sets its own, by its size.
            .timeout(None)
            .connect_timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("gcs http client")
    })
}

/// An address Medal gave to upload to: only Google Cloud Storage, over https,
/// is sent the user's clips.
fn upload_address(url: &str) -> Result<reqwest::Url> {
    let u = reqwest::Url::parse(url).map_err(|_| anyhow!("Medal gave an upload address that isn't one"))?;
    let host = u.host_str().unwrap_or_default();
    if u.scheme() != "https" || !(host == "googleapis.com" || host.ends_with(".googleapis.com")) {
        bail!("Medal gave an upload address Luma doesn't know ({}://{host})", u.scheme());
    }
    Ok(u)
}

/// The longest an upload of `size` bytes may take: 10 minutes, and as long as
/// 50 kB/s takes. One that hangs ends then.
fn upload_time(size: u64) -> Duration {
    Duration::from_secs(600 + size / 50_000)
}

impl Client {
    pub fn new() -> Client {
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            // No User-Agent: requests don't name the app.
            // The sign-in goes along on a redirect too: only within Medal's API.
            .redirect(reqwest::redirect::Policy::custom(|a| {
                let home = a.url().scheme() == "https" && a.url().host_str() == Some("api-v2.medal.tv");
                if home && a.previous().len() < 5 { a.follow() } else { a.stop() }
            }))
            .build()
            .expect("http client");
        Client { http, session: credentials::load(), turn: 0, device_id: device_id() }
    }

    pub fn signed_in(&self) -> bool {
        self.session.is_some()
    }

    /// A copy of the shared client to make requests with. The lock is let go
    /// right away; `shared.lock().clone().request()` would instead hold it for
    /// the whole request (and freeze anything else waiting for it).
    pub fn snapshot(shared: &parking_lot::Mutex<Client>) -> Client {
        shared.lock().clone()
    }

    fn req(&self, method: reqwest::Method, path: &str) -> reqwest::blocking::RequestBuilder {
        // Always Medal's own address: the sign-in goes along.
        let url = format!("{BASE}/{}", path.trim_start_matches('/'));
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

    pub fn put(&self, path: &str, body: Value) -> Result<Value> {
        self.send(self.req(reqwest::Method::PUT, path).body(body.to_string()))
    }

    // ---- signing in ----

    pub fn login(&mut self, user: &str, password: &str) -> Result<LoginResult> {
        let body = if user.contains('@') { json!({"email": user, "password": password}) } else { json!({"userName": user, "password": password}) };
        // (Not `send`: refused here means a wrong password, not signed out.)
        let resp = self.http.post(format!("{BASE}/authentication")).header("content-type", "application/json").header("X-Medal-Client-ID", &self.device_id).body(body.to_string()).send().context("couldn't reach Medal")?;
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        if !status.is_success() {
            let e = error_of(status, &body);
            bail!("{}", if e.to_string().starts_with("Medal answered 401") { "That email (or username) and password don't match".into() } else { e.to_string() });
        }
        self.finish_login(serde_json::from_str(&body).context("Medal sent something unexpected")?)
    }

    /// `callback`: the browser sign-in this code belongs to, if any.
    pub fn verify_totp(&mut self, challenge: &str, code: &str, callback: Option<&str>) -> Result<LoginResult> {
        let v = self.post("authentication/mfa/verify/totp", json!({"challengeToken": challenge, "code": code.trim()}))?;
        if v.get("userId").is_some() && (v.get("key").is_some() || v.get("token").is_some()) {
            return self.finish_login(v);
        }
        let v = match callback {
            Some(cb) => self.post(&format!("connections/callback/{}/complete", enc(cb)), json!({"challengeToken": challenge}))?,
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
        // (Saved once it's kept: see `sign_in`.)
        self.session = Some(Session { user_id, key });
        Ok(LoginResult::Ok)
    }

    /// Providers Medal takes for signing in ("google", "discord", ...).
    pub fn auth_providers(&self) -> Vec<String> {
        sign_in_providers(&self.get("auth-providers").unwrap_or(Value::Null))
    }

    /// Starts a sign-in in the browser (Medal's "continue with Google/Discord/..." flow).
    pub fn start_browser_login(&self, provider: &str) -> Result<BrowserLogin> {
        let v = self.post("connections", json!({"provider": provider}))?;
        let callback_id = s(&v, &["callbackId"]);
        let url = s(&v, &["loginUrl"]);
        // Only ever open a real https page.
        if callback_id.is_empty() || crate::win::https_url(&url).is_none() {
            bail!("Medal didn't give a sign-in page for {}", provider_label(provider));
        }
        Ok(BrowserLogin { callback_id, url })
    }

    /// Checks on a browser sign-in. `Ok(None)` = still waiting for the user.
    pub fn poll_browser_login(&mut self, callback_id: &str) -> Result<Option<LoginResult>> {
        // Medal answers 404 until the browser part is finished: keep waiting.
        let resp = match self.req(reqwest::Method::GET, &format!("connections/{}", enc(callback_id))).send() {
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

    /// Runs a call that may sign in, on a copy of the client (so the shared
    /// one is never locked during a request), and keeps the session it got.
    /// Not if someone signed in or out, or gave up on it, in the meantime.
    pub fn sign_in<T>(shared: &parking_lot::Mutex<Client>, f: impl FnOnce(&mut Client) -> Result<T>) -> Result<T> {
        let mut c = Client::snapshot(shared);
        let r = f(&mut c)?;
        let mut now = shared.lock();
        if now.turn != c.turn {
            bail!("The sign-in was cancelled");
        }
        if now.session != c.session {
            match &c.session {
                Some(s) => credentials::save(s),
                None => credentials::clear(),
            }
            now.session = c.session;
            now.turn += 1;
        }
        Ok(r)
    }

    /// Signs out: here at once, and with Medal in the background.
    pub fn sign_out(shared: &parking_lot::Mutex<Client>) {
        let old = {
            let mut now = shared.lock();
            let old = now.clone();
            now.session = None;
            now.turn += 1;
            credentials::clear();
            old
        };
        if old.signed_in() {
            std::thread::spawn(move || {
                let _ = old.delete("users/@me/sessions/@current");
            });
        }
    }

    /// A sign-in that's still going on (in the browser) isn't wanted any more.
    pub fn give_up_sign_in(&mut self) {
        self.turn += 1;
    }

    /// Which sign-in this is.
    pub fn turn(&self) -> u64 {
        self.turn
    }

    // ---- reading ----

    pub fn me(&self) -> Result<User> {
        self.user_with_stats("@me")
    }

    pub fn user(&self, id: &str) -> Result<User> {
        self.user_with_stats(id)
    }

    /// A profile with its counts (`include=user_stats`, as medal.tv asks for
    /// them). Without it Medal's reply may have no clip count. If Medal
    /// won't take the `include`, the plain profile.
    fn user_with_stats(&self, id: &str) -> Result<User> {
        let id = enc(id);
        let mut u = match self.get(&format!("users/{id}?include=user_stats")) {
            Ok(v) => User::from(&v),
            Err(_) => User::from(&self.get(&format!("users/{id}"))?),
        };
        // No count in the profile: ask for the profile's stats, then for
        // the per-game stats (added up).
        if u.clips == 0 && !u.id.is_empty() {
            if let Ok(v) = self.get(&format!("users/{}/profileStats", enc(&u.id))) {
                u.clips = clip_count(&v);
            }
        }
        if u.clips == 0 && !u.id.is_empty() {
            if let Ok(v) = self.get(&format!("users/{}/categoryStats?q=&includeHidden=true&limit=100", enc(&u.id))) {
                u.clips = list(&v).iter().map(clip_count).sum();
            }
        }
        Ok(u)
    }

    /// The signed-in user's uploaded clips, newest first. One page: see the
    /// warning on `PAGE`, never call this in a loop to get them all.
    pub fn my_clips(&self, limit: u32, offset: u32) -> Result<Vec<Content>> {
        let id = self.session.as_ref().map(|s| s.user_id.clone()).ok_or_else(|| anyhow!("not signed in"))?;
        self.user_clips(&id, limit, offset)
    }

    /// Anyone's posted clips (what their profile shows), newest first. One
    /// page: see the warning on `PAGE`, never call this in a loop to get
    /// them all.
    pub fn user_clips(&self, user_id: &str, limit: u32, offset: u32) -> Result<Vec<Content>> {
        let limit = limit.min(PAGE);
        let user_id = enc(user_id);
        let v = self.get(&format!("content?userId={user_id}&limit={limit}&offset={offset}&sortDirection=DESC"))?;
        Ok(list(&v).iter().map(Content::from).collect())
    }

    /// Clips other people posted with you tagged in them, newest first
    /// (what medal.tv's Tagged tab shows). `include` asks for the poster
    /// and the tag list with each clip. One page: see the warning on `PAGE`,
    /// never call this in a loop to get them all.
    pub fn tagged_clips(&self, limit: u32, offset: u32) -> Result<Vec<Content>> {
        let limit = limit.min(PAGE);
        let id = self.session.as_ref().map(|s| s.user_id.clone()).ok_or_else(|| anyhow!("not signed in"))?;
        let v = self.get(&format!("content?taggedUserIds={id}&limit={limit}&offset={offset}&include=content_poster%2Ccontent_category%2Ccontent_user_tags&sortDirection=DESC"))?;
        Ok(list(&v).iter().map(Content::from).collect())
    }

    pub fn my_id(&self) -> Option<String> {
        self.session.as_ref().map(|s| s.user_id.clone())
    }


    /// Clips from people the user follows ("Following" feed). Medal groups
    /// them per person: each item has the person and their recent clips.
    pub fn following_feed(&self, limit: u32) -> Result<Vec<Content>> {
        let v = self.get(&format!("feeds/content/now?includeTypes=FOLLOWED_USER&limit={limit}"))?;
        let mut out: Vec<Content> = Vec::new();
        for item in list(&v) {
            let author = s(&item["author"], &["displayName", "name", "userName"]);
            let mut clips: Vec<&Value> = item["initialContents"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
            if clips.is_empty() && item["latestContent"].is_object() {
                clips.push(&item["latestContent"]);
            }
            for c in clips {
                let mut content = Content::from(c);
                if content.author.is_empty() {
                    content.author = author.clone();
                }
                if content.author_id.is_empty() {
                    content.author_id = s(&item["author"], &["userId", "id"]);
                }
                if content.author_avatar.is_empty() {
                    content.author_avatar = s(&item["author"], &["thumbnail", "avatar", "avatarUrl"]);
                }
                if !content.id.is_empty() && !out.iter().any(|o| o.id == content.id) {
                    out.push(content);
                }
            }
        }
        out.sort_by(|a, b| b.created.cmp(&a.created));
        Ok(out)
    }

    /// The people the signed-in user follows.
    pub fn following(&self) -> Result<Vec<User>> {
        let id = self.session.as_ref().map(|s| s.user_id.clone()).ok_or_else(|| anyhow!("not signed in"))?;
        let v = self.get(&format!("users/{id}/following?limit=200"))?;
        Ok(list(&v).iter().map(User::from).collect())
    }

    pub fn friends(&self) -> Result<Vec<User>> {
        let id = self.session.as_ref().map(|s| s.user_id.clone()).ok_or_else(|| anyhow!("not signed in"))?;
        let v = self.get(&format!("users/{id}/friends?limit=200"))?;
        Ok(list(&v).iter().map(User::from).collect())
    }

    /// Medal users whose name matches `query`, for tagging people who
    /// aren't your friends. Medal doesn't document a user search, so this
    /// tries the requests its apps are known to make, in turn, and keeps
    /// the first that answers with users for later searches.
    pub fn search_users(&self, query: &str) -> Result<Vec<User>> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static WORKS: AtomicUsize = AtomicUsize::new(usize::MAX);
        let q = encode_query(query.trim());
        let tries = [
            format!("users/search?query={q}&limit=15"),
            format!("search?query={q}&type=users&limit=15"),
            format!("users?search={q}&limit=15"),
            format!("users?username={q}&limit=15"),
        ];
        let first = WORKS.load(Ordering::Relaxed);
        let order = std::iter::once(first).filter(|i| *i < tries.len()).chain((0..tries.len()).filter(|i| *i != first));
        let mut last_err = None;
        for i in order {
            match self.get(&tries[i]) {
                Ok(v) => {
                    // A request that ignores the query answers with anyone:
                    // only names that contain it count.
                    let needle = query.trim().to_lowercase();
                    let found: Vec<User> = users_in(&v).into_iter().filter(|u| u.name.to_lowercase().contains(&needle) || u.display_name.to_lowercase().contains(&needle)).collect();
                    // An empty answer from the request that worked before
                    // is a real "nobody": don't try the others.
                    if !found.is_empty() || i == first {
                        if i != first {
                            crate::paths::log(format!("Medal user search: request {i} works"));
                            WORKS.store(i, Ordering::Relaxed);
                        }
                        return Ok(found);
                    }
                }
                Err(e) => {
                    // Signed out: the other requests won't work either.
                    if e.to_string().contains("signed you out") {
                        return Err(e);
                    }
                    last_err = Some(e);
                }
            }
        }
        match last_err {
            Some(e) => {
                crate::paths::log(format!("Medal user search: no request worked ({e:#})"));
                Err(anyhow!("Medal didn't answer the search"))
            }
            None => Ok(Vec::new()),
        }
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
        self.mark_notifications(None, "read")
    }

    /// Sets notifications' state the way Medal's app does: `PATCH
    /// notifications?notificationIds=<ids or "all">` with `{state}`. Medal
    /// uses "read" (marked as read) and "clicked" (opened).
    pub fn mark_notifications(&self, ids: Option<&[String]>, state: &str) -> Result<()> {
        let which = ids.map(|i| i.join(",")).unwrap_or_else(|| "all".into());
        let path = format!("notifications?notificationIds={}", enc(&which));
        self.send(self.req(reqwest::Method::PATCH, &path).body(json!({ "state": state }).to_string()))?;
        Ok(())
    }

    pub fn like(&self, content_id: &str, on: bool) -> Result<()> {
        let content_id = enc(content_id);
        let path = format!("content/{content_id}/likes");
        if on {
            self.post(&path, json!({}))?;
        } else {
            self.delete(&path)?;
        }
        Ok(())
    }

    pub fn comments(&self, content_id: &str) -> Result<Vec<Comment>> {
        let content_id = enc(content_id);
        let v = self.get(&format!("content/{content_id}/comments?limit=50"))?;
        Ok(list(&v).iter().map(Comment::from).collect())
    }

    pub fn comment(&self, content_id: &str, text: &str) -> Result<()> {
        let content_id = enc(content_id);
        self.post(&format!("content/{content_id}/comments"), json!({"content": text}))?;
        Ok(())
    }

    pub fn follow(&self, user_id: &str, on: bool) -> Result<()> {
        let me = self.session.as_ref().map(|s| s.user_id.clone()).ok_or_else(|| anyhow!("not signed in"))?;
        if on {
            self.post(&format!("users/{me}/following"), json!({"userId": user_id}))?;
        } else {
            self.delete(&format!("users/{me}/following/{}", enc(user_id)))?;
        }
        Ok(())
    }

    pub fn delete_content(&self, content_id: &str) -> Result<()> {
        let content_id = enc(content_id);
        self.delete(&format!("content/{content_id}"))?;
        Ok(())
    }

    /// One clip, with its details (tags included).
    pub fn content(&self, content_id: &str) -> Result<Content> {
        let content_id = enc(content_id);
        Ok(Content::from(&self.get(&format!("content/{content_id}"))?))
    }

    /// Changes who is tagged in an uploaded clip, from `before` to `after`
    /// (user ids): one request per person added or removed.
    ///
    /// Mapped from Medal's desktop app (`addMention` / `removeMention` and
    /// the `setUserTag` endpoint in its renderer): `PUT` adds and `DELETE`
    /// removes `content/:contentId/userTags/:userId`, with an empty body.
    /// Before upload there is no request: the tags go along in `upload`.
    pub fn set_tagged(&self, content_id: &str, before: &[String], after: &[String]) -> Result<()> {
        let content_id = enc(content_id);
        for id in after.iter().filter(|id| !before.contains(id)) {
            let r = self.put(&format!("content/{content_id}/userTags/{}", enc(id)), json!({}))?;
            // Medal's app treats an `errorMessage` in the reply as a failure too.
            if let Some(e) = r["errorMessage"].as_str() {
                bail!("{e}");
            }
        }
        for id in before.iter().filter(|id| !after.contains(id)) {
            self.delete(&format!("content/{content_id}/userTags/{}", enc(id)))?;
        }
        Ok(())
    }

    /// Sets a clip's title / privacy on Medal (`POST content/:id`).
    pub fn update_content(&self, content_id: &str, title: Option<&str>, privacy: Option<&str>) -> Result<()> {
        let content_id = enc(content_id);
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

    /// Shows a clip on your Medal profile (public) or keeps it link-only
    /// (unlisted), like Medal's "Show on profile" / "Hide from profile".
    pub fn set_on_profile(&self, content_id: &str, on: bool) -> Result<()> {
        let content_id = enc(content_id);
        self.post(&format!("content/{content_id}"), json!({ "privacy": if on { 0 } else { 1 } }))?;
        Ok(())
    }

    // ---- uploading ----

    /// Uploads a clip the way Medal's own app does:
    /// 1. `POST users/@me/content` creates the clip (kept in the library at first);
    /// 2. `POST content/:id` sets how it was published and who can comment;
    /// 3. `POST uploads/content?contentId=` gives a Google Cloud Storage
    ///    address and a task id; a resumable session is started there and the
    ///    file is PUT;
    /// 4. `POST tasks/:taskId/checksum` hands Medal the file's CRC32C. Without
    ///    it Medal never processes the clip, and its link stays "not found";
    /// 5. `POST content/:id` sets the real privacy (unlisted = a share link
    ///    only, public = on your profile) and the clip's length;
    /// 6. the thumbnail goes up the same way (`uploads/contentThumbnail`).
    pub fn upload(&self, u: &UploadClip, progress: std::sync::Arc<std::sync::atomic::AtomicU32>) -> Result<Content> {
        use std::sync::atomic::Ordering;
        let size = std::fs::metadata(&u.path)?.len();
        // No localContentUrl: it's the full path, which shows the Windows user
        // name, and Luma never reads it back.
        let created = self.post(
            "users/@me/content",
            json!({
                "categoryId": if u.category_id.is_empty() { "3_6Tqqmcd" } else { u.category_id.as_str() },
                "videoLengthSeconds": u.duration,
                "contentTitle": if u.title.is_empty() { "Untitled" } else { u.title.as_str() },
                "contentType": 15,
                "clientId": self.device_id,
                "tags": [],
                "userTags": u.tagged,
                "userSaved": 0,
                "risk": 0,
                "metadata": { "triggerType": if u.auto { "Auto" } else { "Keyboard" } },
                "privacy": 3, // saved to library until the file is up
            }),
        )
        .context("creating the clip on Medal")?;
        let id = created["contentId"].as_str().map(String::from).or_else(|| created["contentId"].as_i64().map(|n| n.to_string())).map(|id| enc(&id)).ok_or_else(|| anyhow!("Medal didn't create the clip"))?;
        progress.store(30, Ordering::Relaxed);
        let _ = self.post(&format!("content/{id}"), json!({ "publishType": if u.auto { "auto" } else { "manual" }, "commentPermission": u.comments }));

        // The video: a resumable Google Cloud Storage upload, sent in one go.
        let res = self.post(&format!("uploads/content?contentId={id}"), json!({ "resumable": true, "contentLength": size, "contentType": "video/mp4" })).context("asking Medal for an upload address")?;
        let signed = res["signedUrl"].as_str().ok_or_else(|| anyhow!("Medal gave no upload address"))?;
        let task_id = s(&res, &["taskId"]);
        if task_id.is_empty() {
            bail!("Medal gave no upload task");
        }
        let gcs = gcs_http();
        let start = gcs
            .post(upload_address(signed)?)
            .timeout(Duration::from_secs(30))
            .header("content-length", "0")
            .header("content-type", "video/mp4")
            .header("x-goog-resumable", "start")
            .send()
            .context("couldn't start the upload")?;
        let session = start.headers().get("location").and_then(|v| v.to_str().ok()).map(String::from).ok_or_else(|| anyhow!("the upload didn't start ({})", start.status()))?;
        progress.store(50, Ordering::Relaxed);
        let file = std::fs::File::open(&u.path)?;
        let crc = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(!0));
        let body = reqwest::blocking::Body::sized(ProgressReader { inner: file, done: 0, total: size, progress: progress.clone(), window: std::time::Instant::now(), window_bytes: 0, crc: crc.clone() }, size);
        let up = gcs.put(upload_address(&session)?).timeout(upload_time(size)).header("content-length", size.to_string()).header("content-type", "video/mp4").body(body).send().context("the upload stopped")?;
        if !up.status().is_success() {
            bail!("the upload failed ({})", up.status());
        }
        // Tell Medal the file's checksum, once Google agrees it got the same file.
        let checksum = base64_4((!crc.load(Ordering::Relaxed)).to_be_bytes());
        let stored = up.headers().get_all("x-goog-hash").iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).find_map(|p| p.trim().strip_prefix("crc32c=").map(String::from));
        if stored.as_deref().is_some_and(|g| g != checksum) {
            bail!("the upload was damaged on the way (checksum mismatch)");
        }
        self.post(&format!("tasks/{}/checksum", enc(&task_id)), json!({ "crc32c": checksum })).context("Medal didn't accept the upload's checksum")?;
        progress.store(980, Ordering::Relaxed);

        // Now it's up: its real privacy and details.
        self.post(&format!("content/{id}"), json!({ "privacy": privacy_code(&u.privacy), "videoLengthSeconds": u.duration })).context("setting the clip's privacy on Medal")?;
        if let Some(thumb) = u.thumbnail.as_ref().filter(|t| t.exists()) {
            if let Err(e) = self.upload_thumbnail(&id, thumb) {
                crate::paths::log(format!("thumbnail upload failed: {e:#}"));
            }
        }
        let v = self.get(&format!("content/{id}")).unwrap_or(json!({ "contentId": id }));
        // A share link is only worth giving out once anyone can open it.
        // Medal can take a moment to process the clip, so wait for it.
        if u.privacy != "private" && !self.wait_until_viewable(&id) {
            crate::paths::log(format!("upload: Medal clip {id} isn't viewable after the upload"));
            bail!("Medal took the video, but the clip can't be opened yet. Try again later");
        }
        progress.store(1000, Ordering::Relaxed);
        Ok(Content::from(&v))
    }

    /// Whether someone who isn't signed in can open the clip, asked every few
    /// seconds for up to two minutes.
    fn wait_until_viewable(&self, id: &str) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        loop {
            let open = self.http.get(format!("{BASE}/content/{id}")).send().map(|r| r.status().is_success()).unwrap_or(false);
            if open {
                return true;
            }
            if std::time::Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    }

    /// The clip's picture: a simple (non-resumable) upload checked with CRC32C, like Medal's.
    fn upload_thumbnail(&self, id: &str, path: &std::path::Path) -> Result<()> {
        let bytes = std::fs::read(path)?;
        let crc = base64_4(crc32c(&bytes).to_be_bytes());
        let res = self.post(&format!("uploads/contentThumbnail?contentId={id}"), json!({ "resumable": false, "contentLength": bytes.len(), "contentType": "image/jpeg", "crc32c": crc }))?;
        let signed = res["signedUrl"].as_str().ok_or_else(|| anyhow!("no thumbnail upload address"))?;
        let up = gcs_http()
            .put(upload_address(signed)?)
            .timeout(Duration::from_secs(60))
            .header("content-type", "image/jpeg")
            .header("content-length", bytes.len().to_string())
            .header("x-goog-hash", format!("crc32c={crc}"))
            .body(bytes)
            .send()?;
        if !up.status().is_success() {
            bail!("thumbnail upload failed ({})", up.status());
        }
        Ok(())
    }
}

/// What to upload.
#[derive(Clone, Debug, Default)]
pub struct UploadClip {
    pub path: std::path::PathBuf,
    pub title: String,
    /// Medal's id for the game ("fW3AZxHf_c" is Valorant); empty = Medal's catch-all.
    pub category_id: String,
    pub duration: f64,
    /// "public" (on your profile), "unlisted" (share link only) or "private".
    pub privacy: String,
    pub comments: String,
    /// Saved by auto-clipping rather than the hotkey.
    pub auto: bool,
    pub thumbnail: Option<std::path::PathBuf>,
    /// Medal user ids of the people tagged in it. Medal's app sends the
    /// ids (not user objects) as `userTags` when it creates a clip.
    pub tagged: Vec<String>,
}

/// Upload speed limit in bytes per second (0 = none). Set lower while a game
/// is being played, so uploads don't eat the game's bandwidth (Medal does the same).
pub static UPLOAD_RATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct ProgressReader {
    inner: std::fs::File,
    done: u64,
    total: u64,
    progress: std::sync::Arc<std::sync::atomic::AtomicU32>,
    window: std::time::Instant,
    window_bytes: u64,
    /// The CRC32C of what was read so far (before the final inversion).
    crc: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

impl std::io::Read for ProgressReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // Keep to the speed limit (checked every chunk, so it can change mid-upload).
        let rate = UPLOAD_RATE.load(std::sync::atomic::Ordering::Relaxed);
        if rate > 0 {
            let allowed = self.window.elapsed().as_secs_f64() * rate as f64;
            if self.window_bytes as f64 > allowed {
                std::thread::sleep(Duration::from_secs_f64(((self.window_bytes as f64 - allowed) / rate as f64).min(1.0)));
            }
            if self.window.elapsed() > Duration::from_secs(5) {
                self.window = std::time::Instant::now();
                self.window_bytes = 0;
            }
        }
        let len = buf.len().min(256 * 1024);
        let n = self.inner.read(&mut buf[..len])?;
        self.done += n as u64;
        self.window_bytes += n as u64;
        let crc = crc32c_update(self.crc.load(std::sync::atomic::Ordering::Relaxed), &buf[..n]);
        self.crc.store(crc, std::sync::atomic::Ordering::Relaxed);
        let p = 50 + (self.done as f64 / self.total.max(1) as f64 * 930.0) as u32;
        self.progress.store(p, std::sync::atomic::Ordering::Relaxed);
        Ok(n)
    }
}

/// CRC-32C (Castagnoli), which Google Cloud Storage checks uploads with.
fn crc32c(data: &[u8]) -> u32 {
    !crc32c_update(!0, data)
}

/// Adds `data` to a running CRC32C (start at `!0`, invert at the end).
fn crc32c_update(mut crc: u32, data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0x82F6_3B78 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    for &b in data {
        crc = table[((crc ^ b as u32) & 0xff) as usize] ^ (crc >> 8);
    }
    crc
}

/// Base64 of four bytes (how the checksum is sent).
fn base64_4(b: [u8; 4]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let n = u32::from_be_bytes(b);
    let c = |shift: u32| A[((n >> shift) & 63) as usize] as char;
    // 32 bits → 6 characters plus "==" (the last one holds the final 2 bits).
    let last = A[((b[3] as u32 & 0x03) << 4) as usize] as char;
    format!("{}{}{}{}{}{}==", c(26), c(20), c(14), c(8), c(2), last)
}

#[cfg(test)]
mod tests {
    #[test]
    fn crc32c_and_base64() {
        // The standard check value for "123456789".
        assert_eq!(super::crc32c(b"123456789"), 0xE306_9283);
        // Base64 of bytes E3 06 92 83.
        assert_eq!(super::base64_4([0xE3, 0x06, 0x92, 0x83]), "4waSgw==");
    }

    #[test]
    fn dates_in_either_unit() {
        for v in [serde_json::json!({"created": 1_766_000_000_000i64}), serde_json::json!({"createdAt": 1_766_000_000_000i64}), serde_json::json!({"createdTimestamp": 1_766_000_000})] {
            assert_eq!(super::Content::from(&v).created, 1_766_000_000);
        }
    }

    #[test]
    fn ids_stay_one_part() {
        for (id, want) in [("@me", "@me"), ("abc-D_9", "abc-D_9"), ("../users", "..%2Fusers"), ("a?b#c", "a%3Fb%23c"), ("..", "_"), ("", "_")] {
            assert_eq!(super::enc(id), want);
        }
        let u = reqwest::Url::parse(&format!("{}/content/{}/likes", super::BASE, super::enc("../../x"))).unwrap();
        assert_eq!(u.path(), "/content/..%2F..%2Fx/likes");
    }

    #[test]
    fn uploads_only_to_google() {
        for ok in ["https://storage.googleapis.com/b/o?X-Goog-Signature=1", "https://b.storage.googleapis.com/o", "https://www.googleapis.com/upload/x"] {
            assert!(super::upload_address(ok).is_ok(), "{ok}");
        }
        for bad in ["http://storage.googleapis.com/b", "https://storage.googleapis.com.evil.net/b", "https://evilgoogleapis.com/b", "https://storage.googleapis.com@evil.net/", "file:///c:/x", "x"] {
            assert!(super::upload_address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn tagged_ids_or_users() {
        // Medal's shape: user objects with a string userId; ids also read.
        let v = serde_json::json!([
            {"userId": "56", "userName": "ana_1", "displayName": "Ana", "thumbnail": "a.png", "followers": 3},
            {"userId": "78", "userName": "bo", "displayName": "", "thumbnail": ""},
            "12", 34, {"userId": "56"}, null
        ]);
        let t = super::parse_tagged(&v);
        let ids: Vec<&str> = t.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["56", "78", "12", "34"]);
        assert_eq!((t[0].name.as_str(), t[0].user_name.as_str(), t[0].avatar.as_str()), ("Ana", "ana_1", "a.png"));
        assert_eq!(t[1].name, "bo");
    }
}


/// Clips asked for at once: lists load a page at a time.
///
/// WARNING: never fetch a whole clip list at once (no loop over every page,
/// no huge `limit`). Some accounts have thousands of clips: holding them all
/// uses a lot of memory (each one brings thumbnails and players with it),
/// and a burst of requests can get Luma rate-limited or the account flagged
/// by Medal. Fetch the next page only when it's about to be shown (see
/// `load_more` in ui/medal_page.rs). The clip calls below cap `limit` at this.
pub const PAGE: u32 = 50;

/// The clip count in a stats reply (`users/:id/profileStats`). Tries the
/// usual names first, then any number whose name says it counts clips or
/// content (not views, likes or the like), up to three levels down.
fn clip_count(v: &Value) -> i64 {
    const KEYS: &[&str] = &["contentCount", "clipCount", "clipsCount", "totalContent", "totalClips", "contentsCount", "clips", "content", "publicContentCount"];
    fn exact(v: &Value, depth: u32) -> Option<i64> {
        let o = v.as_object()?;
        KEYS.iter().find_map(|k| o.get(*k).and_then(|x| x.as_i64()).filter(|n| *n > 0)).or_else(|| if depth > 0 { o.values().find_map(|x| exact(x, depth - 1)) } else { None })
    }
    fn loose(v: &Value, depth: u32) -> Option<i64> {
        let o = v.as_object()?;
        o.iter()
            .find_map(|(k, x)| {
                let k = k.to_ascii_lowercase();
                let about = (k.contains("clip") || k.contains("content")) && !["view", "like", "comment", "share", "follow", "repost", "watch"].iter().any(|w| k.contains(w));
                x.as_i64().filter(|n| about && *n > 0)
            })
            .or_else(|| if depth > 0 { o.values().find_map(|x| loose(x, depth - 1)) } else { None })
    }
    exact(v, 3).or_else(|| loose(v, 3)).unwrap_or(0)
}

fn privacy_code(p: &str) -> u32 {
    match p {
        "public" => 0,
        "private" => 2,
        _ => 1, // unlisted
    }
}

/// Medal lists come either bare or wrapped (`{"items": [...]}`, `{"contentObjects": [...]}`...).
/// The users in a search answer: a list (in any of Medal's wrappers), or a
/// single profile for an exact name. Entries without an id are left out.
fn users_in(v: &Value) -> Vec<User> {
    let mut items = list(v);
    if items.is_empty() && (v["userId"].is_string() || v["userId"].is_number() || v["user"].is_object()) {
        items.push(v.clone());
    }
    items.iter().map(User::from).filter(|u| !u.id.is_empty()).collect()
}

/// An id made safe for a part of an address, so it stays one part: an odd one
/// can't lead a request (a delete, say) to somewhere else.
pub fn enc(id: &str) -> String {
    let e = encode_query(id).replace("%40", "@"); // ("@me")
    if e.trim_matches('.').is_empty() { "_".into() } else { e }
}

/// `text` made safe for a URL's query string.
fn encode_query(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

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

/// Saved in the Medal page's cache on disk (`serde`), so fields left out
/// of an older cache file come back empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct User {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub avatar: String,
    pub followers: i64,
    pub following: i64,
    pub clips: i64,
    /// You follow them.
    pub is_following: bool,
    /// Their profile's short bio.
    pub slogan: String,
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
            clips: {
                // At the top, or in a stats object, under one of a few names.
                const KEYS: &[&str] = &["contentCount", "clipCount", "clipsCount", "totalContent", "totalClips", "contentsCount", "publicContentCount"];
                std::iter::once(v)
                    .chain(["stats", "userStats", "user_stats", "statistics"].iter().map(|k| &v[*k]))
                    .flat_map(|o| KEYS.iter().map(move |k| n(o, &[*k])))
                    .find(|c| *c > 0)
                    .unwrap_or(0)
            },
            is_following: v["isFollowing"].as_bool().unwrap_or(false),
            slogan: s(v, &["slogan"]),
        }
    }
}

/// Saved in the Medal page's cache on disk (`serde`), so fields left out
/// of an older cache file come back empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Content {
    pub id: String,
    pub title: String,
    pub game: String,
    pub author: String,
    pub author_id: String,
    /// The poster's picture (a web address), "" if Medal didn't send it.
    pub author_avatar: String,
    pub thumbnail: String,
    pub url: String,
    pub video_url: String,
    /// A smaller version (720p, else 480p) for the feed: much less to load
    /// before it starts. The full `video_url` when Medal has no smaller one.
    pub video_url_small: String,
    pub views: i64,
    pub likes: i64,
    pub comments: i64,
    pub liked: bool,
    pub created: i64,
    pub duration: f64,
    /// People tagged in it; `None` when Medal's reply had no tag list.
    pub tagged: Option<Vec<Tagged>>,
    /// Who can see it: 0 public, 1 link only (unlisted), 2 private; `None`
    /// when Medal's reply didn't say.
    pub privacy: Option<u32>,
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
            author_id: {
                // Top level on some replies, inside "poster" on others (the feeds).
                let id = s(v, &["posterId", "userId"]);
                if id.is_empty() { s(&v["poster"], &["userId", "id"]) } else { id }
            },
            author_avatar: s(&v["poster"], &["thumbnail", "avatar", "avatarUrl"]),
            thumbnail: s(v, &["thumbnail480p", "thumbnail360p", "thumbnail720p", "thumbnail", "thumbnail1080p"]),
            video_url: s(v, &["contentUrl1080p", "contentUrl720p", "contentUrl", "videoUrl"]),
            video_url_small: {
                let small = s(v, &["contentUrl720p", "contentUrl480p", "contentUrl360p"]);
                if small.is_empty() { s(v, &["contentUrl1080p", "contentUrl", "videoUrl"]) } else { small }
            },
            views: n(v, &["views", "viewCount"]),
            likes: n(v, &["likes", "likeCount"]),
            comments: n(v, &["comments", "commentCount"]),
            liked: v["userLiked"].as_bool().or(v["liked"].as_bool()).or(v["isLiked"].as_bool()).unwrap_or(false),
            // Milliseconds, or seconds, whichever field it's in.
            created: {
                let t = n(v, &["created", "createdAt", "createdTimestamp"]);
                if t > 10_000_000_000 { t / 1000 } else { t }
            },
            duration: v["videoLengthSeconds"].as_f64().or(v["duration"].as_f64()).unwrap_or(0.0),
            tagged: TAG_KEYS.iter().find(|k| v[**k].is_array()).map(|k| parse_tagged(&v[*k])),
            privacy: ["privacy", "contentPrivacy"].iter().find_map(|k| match &v[*k] {
                Value::Number(n) => n.as_u64().map(|n| n as u32),
                Value::String(p) => Some(p.parse().unwrap_or_else(|_| privacy_code(&p.to_ascii_lowercase()))),
                _ => None,
            }),
            id,
            url,
        }
    }
}

pub use crate::library::Tagged;

impl From<&User> for Tagged {
    fn from(u: &User) -> Self {
        Tagged {
            id: u.id.clone(),
            name: if u.display_name.is_empty() { u.name.clone() } else { u.display_name.clone() },
            user_name: u.name.clone(),
            avatar: u.avatar.clone(),
        }
    }
}

/// Where a clip's tagged people are in Medal's replies (`content/:id`).
pub const TAG_KEYS: &[&str] = &["userTags"];

/// A list of tagged people as Medal keeps it: user objects with `userId`
/// (a string), `userName`, `displayName` and `thumbnail`. Medal's servers
/// send the whole user; its library keeps just those four (see
/// `medal_local::tag_object`). Bare ids, which Medal only sends when it
/// creates a clip, are read too.
pub fn parse_tagged(v: &Value) -> Vec<Tagged> {
    let mut out: Vec<Tagged> = Vec::new();
    for item in v.as_array().map(|a| a.as_slice()).unwrap_or_default() {
        let t = match item {
            Value::String(id) => Tagged { id: id.clone(), ..Default::default() },
            Value::Number(n) => Tagged { id: n.to_string(), ..Default::default() },
            Value::Object(_) => Tagged {
                id: s(item, &["userId"]),
                name: s(item, &["displayName", "userName"]),
                user_name: s(item, &["userName"]),
                avatar: s(item, &["thumbnail"]),
            },
            _ => continue,
        };
        if !t.id.is_empty() && !out.iter().any(|o| o.id == t.id) {
            out.push(t);
        }
    }
    out
}

/// Saved in the Medal page's cache on disk (`serde`), so fields left out
/// of an older cache file come back empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
            // Medal's states: "unread", "read", "clicked" (opened). Only "unread" is unread.
            read: match v["state"].as_str() {
                Some(st) => st != "unread",
                None => v["read"].as_bool() == Some(true),
            },
            created: n(v, &["created", "createdAt"]) / 1000,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comment {
    pub id: String,
    pub author: String,
    pub author_id: String,
    /// The poster's picture (a web address), "" if none.
    pub avatar: String,
    pub text: String,
    pub likes: i64,
    /// When it was posted (Unix seconds), 0 if unknown.
    pub created: i64,
}

impl From<&Value> for Comment {
    fn from(v: &Value) -> Self {
        Comment {
            id: s(v, &["commentId", "id"]),
            author: s(&v["poster"], &["displayName", "userName"]),
            author_id: {
                let id = s(&v["poster"], &["userId", "id"]);
                if id.is_empty() { s(v, &["posterId", "userId"]) } else { id }
            },
            avatar: s(&v["poster"], &["thumbnail", "avatar", "avatarUrl"]),
            text: s(v, &["comment", "rawComment", "content", "text", "body"]),
            likes: n(v, &["likes", "likeCount"]),
            // Medal gives milliseconds; older replies gave seconds.
            created: {
                let t = n(v, &["timestamp", "created", "createdAt", "createdTimestamp"]);
                if t > 10_000_000_000 { t / 1000 } else { t }
            },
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
        // A test build opened for a look (see main.rs), without signing out.
        if crate::LOOK.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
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
            let blob = if c.CredentialBlob.is_null() { Vec::new() } else { std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec() };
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

#[cfg(test)]
mod sign_in_tests {
    use super::*;

    #[test]
    fn only_what_medal_signs_in_with() {
        let v = json!([
            {"name": "apple", "displayOnLoginScreen": true},
            {"name": "twitch", "displayOnLoginScreen": false},
            {"name": "newthing", "displayOnLoginScreen": true},
            {"name": "discord", "displayOnLoginScreen": true},
        ]);
        assert_eq!(sign_in_providers(&v), ["discord", "apple", "newthing"]);
        assert_eq!(sign_in_providers(&Value::Null), PROVIDERS);
    }
}
