//! Automatic updates from Luma's GitHub releases.
//!
//! - `check()` looks for a release newer than this build (pre-releases count).
//! - `download()` fetches its `luma.exe` into
//!   `%LOCALAPPDATA%\Luma\update\<version>` and checks each file's Ed25519
//!   signature (`<file>.sig`) against the public keys below. Only releases
//!   signed with one of the release keys (each private key stays on its
//!   maintainer's PC, never in the repo) are accepted, so a swapped or
//!   tampered file is refused.
//! - `apply()` swaps the files in next to the running exe (a running exe or
//!   DLL can be renamed, so the old ones become `*.old` and are deleted on the
//!   next start) and starts the new Luma.
//!
//! Nothing restarts on its own while you play: a ready update waits for the
//! "Restart to update" button or the next time Luma starts.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;

/// Where releases are published.
pub const REPO: &str = "Evilmanfal/Luma";

/// The files an update replaces (each comes with `<name>.sig`). Since 0.2.2
/// the overlay DLL is inside luma.exe; releases still attach luma_hook.dll
/// (and its .sig) because 0.2.1's updater won't take a release without it.
const FILES: &[&str] = &["luma.exe"];

/// The maintainers who can release updates, and their release-signing
/// public keys (Ed25519). Each signs with their own private key
/// (`luma --sign-release`); a release signed by any of them is accepted.
/// A maintainer's releases are only taken by builds that list their key, so
/// a new key starts working once a release with it in has gone out. To stop
/// accepting someone's releases, take their key out in the next release.
const PUBLIC_KEYS: &[(&str, [u8; 32])] = &[
    ("Evilmanfal", include!("release_key.pub.in")),
    // Cloody (GitHub kycloudy), added 2026-12-08.
    ("kycloudy", include!("release_key_kycloudy.pub.in")),
];

pub fn current() -> (u32, u32, u32) {
    parse_version(env!("CARGO_PKG_VERSION")).unwrap_or((0, 0, 0))
}

/// "v0.2.1" / "0.2.1" → (0, 2, 1).
pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u32>().ok());
    Some((it.next()??, it.next()??, it.next().flatten().unwrap_or(0)))
}

pub fn version_string(v: (u32, u32, u32)) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

/// A newer release, and where to download each file and its signature.
#[derive(Clone, Debug)]
pub struct Available {
    pub version: (u32, u32, u32),
    /// (file name, file URL, signature URL)
    files: Vec<(String, String, String)>,
}

fn http() -> &'static reqwest::blocking::Client {
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .user_agent(concat!("Luma/", env!("CARGO_PKG_VERSION"), " (updater)"))
            .build()
            .expect("updater http client")
    })
}

/// The newest release that's newer than this build, if any.
/// A build run from the source tree (`target\\...`): it never looks for,
/// shows or installs updates, which would put a public release over the
/// build being tested.
pub fn is_test_build() -> bool {
    static TEST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TEST.get_or_init(|| std::env::current_exe().map(|p| p.components().any(|c| c.as_os_str().eq_ignore_ascii_case("target"))).unwrap_or(false))
}

pub fn check() -> Result<Option<Available>> {
    if is_test_build() {
        return Ok(None);
    }
    let v: Value = http()
        .get(format!("https://api.github.com/repos/{REPO}/releases?per_page=15"))
        .timeout(Duration::from_secs(20))
        .header("accept", "application/vnd.github+json")
        .send()
        .context("couldn't reach GitHub")?
        .error_for_status()?
        .json()?;
    let mut best: Option<Available> = None;
    for r in v.as_array().into_iter().flatten() {
        if r["draft"].as_bool().unwrap_or(false) {
            continue;
        }
        let Some(ver) = r["tag_name"].as_str().and_then(parse_version) else { continue };
        if ver <= current() || best.as_ref().map(|b| ver <= b.version).unwrap_or(false) {
            continue;
        }
        let assets = r["assets"].as_array().cloned().unwrap_or_default();
        let url_of = |name: &str| assets.iter().find(|a| a["name"].as_str() == Some(name)).and_then(|a| a["browser_download_url"].as_str()).map(String::from);
        // Only releases that carry every file and its signature (older releases had none).
        let files: Option<Vec<_>> = FILES.iter().map(|f| Some((f.to_string(), url_of(f)?, url_of(&format!("{f}.sig"))?))).collect();
        let Some(files) = files else { continue };
        best = Some(Available { version: ver, files });
    }
    Ok(best)
}

fn update_root() -> PathBuf {
    crate::paths::data_dir().join("update")
}

fn stage_dir(v: (u32, u32, u32)) -> PathBuf {
    update_root().join(version_string(v))
}

/// Downloads and checks an update; `progress` goes 0..=1000. Returns the
/// folder it's ready in.
pub fn download(av: &Available, progress: &AtomicU32) -> Result<PathBuf> {
    let dir = stage_dir(av.version);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let client = http();
    let n = av.files.len() as u32;
    for (i, (name, url, sig_url)) in av.files.iter().enumerate() {
        let bytes = client.get(url).timeout(Duration::from_secs(900)).send()?.error_for_status()?.bytes()?.to_vec();
        let sig = client.get(sig_url).timeout(Duration::from_secs(900)).send()?.error_for_status()?.bytes()?.to_vec();
        let who = verify(&bytes, &sig).with_context(|| format!("{name} isn't signed by Luma; not installing it"))?;
        crate::paths::log(format!("update: {name} signed by {who}"));
        std::fs::write(dir.join(name), &bytes)?;
        std::fs::write(dir.join(format!("{name}.sig")), &sig)?;
        progress.store((i as u32 + 1) * 1000 / n, Ordering::Relaxed);
    }
    // Written last: the folder is only used once everything in it checked out.
    std::fs::write(dir.join("ready"), version_string(av.version))?;
    Ok(dir)
}

/// Who signed `data` (one of [`PUBLIC_KEYS`]), or an error if none did.
fn verify(data: &[u8], sig: &[u8]) -> Result<&'static str> {
    verify_with(PUBLIC_KEYS, data, sig)
}

fn verify_with<'a>(keys: &[(&'a str, [u8; 32])], data: &[u8], sig: &[u8]) -> Result<&'a str> {
    use ring::signature::{UnparsedPublicKey, ED25519};
    keys.iter()
        .find(|(_, key)| UnparsedPublicKey::new(&ED25519, key).verify(data, sig).is_ok())
        .map(|(who, _)| *who)
        .ok_or_else(|| anyhow!("bad signature"))
}

/// A downloaded, checked update newer than this build, if one is waiting.
pub fn staged() -> Option<((u32, u32, u32), PathBuf)> {
    if is_test_build() {
        return None;
    }
    let mut best: Option<((u32, u32, u32), PathBuf)> = None;
    for e in std::fs::read_dir(update_root()).ok()?.flatten() {
        let dir = e.path();
        let Some(v) = std::fs::read_to_string(dir.join("ready")).ok().and_then(|s| parse_version(&s)) else { continue };
        if v > current() && best.as_ref().map(|b| v > b.0).unwrap_or(true) && complete(&dir) {
            best = Some((v, dir));
        }
    }
    best
}

/// Whether every file and its signature is there.
fn complete(dir: &Path) -> bool {
    dir.join("ready").exists() && FILES.iter().all(|f| dir.join(f).exists() && dir.join(format!("{f}.sig")).exists())
}

/// Puts the update's files in place of the running ones and starts the new
/// Luma with `args`. The caller then quits.
pub fn apply(dir: &Path, args: &[String]) -> Result<()> {
    if is_test_build() {
        bail!("test builds don't install updates");
    }
    let exe = std::env::current_exe()?;
    let home = exe.parent().ok_or_else(|| anyhow!("no exe folder"))?.to_path_buf();
    if !complete(dir) {
        bail!("the update is incomplete");
    }
    // Copy into `<name>.new` in the destination folder and flush first, so a
    // power loss during the copy leaves the existing exe untouched.
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
    for f in FILES {
        let tmp = home.join(format!("{f}.new"));
        let copy = (|| -> Result<()> {
            // Checked again: it has been in a folder other programs can write
            // to, and Luma may be running as administrator. What was checked
            // is what gets written.
            let bytes = std::fs::read(dir.join(f))?;
            if let Err(e) = verify(&bytes, &std::fs::read(dir.join(format!("{f}.sig")))?) {
                // (It's downloaded again.)
                let _ = std::fs::remove_dir_all(dir);
                return Err(e);
            }
            let mut dst = std::fs::File::create(&tmp)?;
            std::io::Write::write_all(&mut dst, &bytes)?;
            dst.sync_all()?;
            Ok(())
        })();
        if let Err(e) = copy {
            let _ = std::fs::remove_file(&tmp);
            for (t, _) in &staged {
                let _ = std::fs::remove_file(t);
            }
            return Err(e.context(format!("couldn't prepare the new {f}")));
        }
        staged.push((tmp, home.join(f)));
    }
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (tmp, target) in &staged {
        let name = target.file_name().unwrap_or_default().to_string_lossy();
        let old = home.join(format!("{name}.old"));
        let _ = std::fs::remove_file(&old);
        if target.exists() {
            if let Err(e) = std::fs::rename(target, &old) {
                for (t, _) in &staged {
                    let _ = std::fs::remove_file(t);
                }
                for (o, t) in moved.iter().rev() {
                    let _ = std::fs::remove_file(t);
                    let _ = std::fs::rename(o, t);
                }
                return Err(anyhow::Error::from(e).context(format!("couldn't move the old {name} aside")));
            }
            moved.push((old, target.clone()));
        }
        if let Err(e) = std::fs::rename(tmp, target) {
            for (t, _) in &staged {
                let _ = std::fs::remove_file(t);
            }
            // Put everything back as it was.
            for (o, t) in moved.iter().rev() {
                let _ = std::fs::remove_file(t);
                let _ = std::fs::rename(o, t);
            }
            return Err(anyhow::Error::from(e).context(format!("couldn't install the new {name}")));
        }
    }
    let _ = std::fs::remove_dir_all(update_root());
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(args.iter().filter(|a| *a != "--updated")).arg("--updated");
    cmd.spawn().context("couldn't start the new Luma")?;
    crate::paths::log(format!("updated to {}", dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
    Ok(())
}

/// After an update: removes the old files it left behind, and stale downloads.
pub fn cleanup() {
    if let Some(home) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        for f in FILES {
            let _ = std::fs::remove_file(home.join(format!("{f}.old")));
            let _ = std::fs::remove_file(home.join(format!("{f}.new")));
        }
        // Up to 0.2.1 the overlay DLL sat next to luma.exe (and an update left
        // a .old copy). It's inside luma.exe now, so both can go. (If a game
        // still has the old one loaded, this fails quietly and tries next time.)
        let _ = std::fs::remove_file(home.join("luma_hook.dll.old"));
        let _ = std::fs::remove_file(home.join("luma_hook.dll"));
    }
    if let Ok(list) = std::fs::read_dir(update_root()) {
        for e in list.flatten() {
            let stale = std::fs::read_to_string(e.path().join("ready")).ok().and_then(|s| parse_version(&s)).map(|v| v <= current()).unwrap_or(true) || !complete(&e.path());
            if stale {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

// ---- release signing (for publishing; not used by the app itself) ----

/// Private signing keys are only ever stored encrypted with a passphrase:
/// `LUMAKEY1`, PBKDF2 rounds (u32), salt (16), nonce (12), then the PKCS#8
/// key sealed with AES-256-GCM under a key derived from the passphrase
/// (PBKDF2-HMAC-SHA256). Without the passphrase the file is useless.
const KEY_MAGIC: &[u8; 8] = b"LUMAKEY1";
const KEY_ROUNDS: u32 = 600_000;
/// Shortest passphrase accepted for a new or newly encrypted key.
const MIN_PASSPHRASE: usize = 12;

/// The passphrase, from `LUMA_KEY_PASSPHRASE` (release.ps1 asks for it and
/// hands it over that way: never on the command line, where other programs
/// can read it).
fn passphrase() -> Result<String> {
    std::env::var("LUMA_KEY_PASSPHRASE").ok().filter(|p| !p.is_empty()).ok_or_else(|| anyhow!("no passphrase given (run it through release.ps1, which asks for it)"))
}

fn derive(pass: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    let rounds = std::num::NonZeroU32::new(rounds.max(1)).unwrap();
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, rounds, salt, pass.as_bytes(), &mut key);
    key
}

fn seal_key(pkcs8: &[u8], pass: &str) -> Result<Vec<u8>> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
    use ring::rand::SecureRandom;
    if pass.chars().count() < MIN_PASSPHRASE {
        bail!("the passphrase must be at least {MIN_PASSPHRASE} characters");
    }
    let rng = ring::rand::SystemRandom::new();
    let (mut salt, mut nonce) = ([0u8; 16], [0u8; 12]);
    rng.fill(&mut salt).map_err(|_| anyhow!("no randomness"))?;
    rng.fill(&mut nonce).map_err(|_| anyhow!("no randomness"))?;
    let mut k = derive(pass, &salt, KEY_ROUNDS);
    let sealing = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &k).map_err(|_| anyhow!("bad key"))?);
    k.fill(0);
    let mut body = pkcs8.to_vec();
    sealing.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(KEY_MAGIC), &mut body).map_err(|_| anyhow!("couldn't encrypt the key"))?;
    let mut out = KEY_MAGIC.to_vec();
    out.extend_from_slice(&KEY_ROUNDS.to_le_bytes());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&body);
    Ok(out)
}

fn open_key(file: &[u8], pass: &str) -> Result<Vec<u8>> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
    if !file.starts_with(KEY_MAGIC) {
        bail!("this key file isn't encrypted: encrypt it first (release.ps1 -EncryptKey, see RELEASING.md)");
    }
    let rest = &file[KEY_MAGIC.len()..];
    if rest.len() < 4 + 16 + 12 + 16 {
        bail!("the key file is damaged");
    }
    let rounds = u32::from_le_bytes(rest[..4].try_into().unwrap());
    let (salt, nonce, body) = (&rest[4..20], &rest[20..32], &rest[32..]);
    let mut k = derive(pass, salt, rounds);
    let opening = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &k).map_err(|_| anyhow!("bad key"))?);
    k.fill(0);
    let mut buf = body.to_vec();
    let plain = opening
        .open_in_place(Nonce::try_assume_unique_for_key(nonce).map_err(|_| anyhow!("the key file is damaged"))?, Aad::from(KEY_MAGIC), &mut buf)
        .map_err(|_| anyhow!("wrong passphrase (or the key file is damaged)"))?;
    Ok(plain.to_vec())
}

/// Writes `data` over `path` by way of a temporary file, so a failure never
/// leaves half a key.
fn write_key_file(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("key.new");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// `luma --new-release-key <key file>`: makes a signing key, stored
/// encrypted with the passphrase, and returns the public key to build into
/// Luma.
pub fn new_key(path: &Path) -> Result<String> {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    if path.exists() {
        bail!("{} already exists; not replacing a signing key", path.display());
    }
    let pass = passphrase()?;
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| anyhow!("couldn't make a key"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    write_key_file(path, &seal_key(pkcs8.as_ref(), &pass)?)?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| anyhow!("bad key"))?;
    Ok(pair.public_key().as_ref().iter().map(|b| format!("0x{b:02x}")).collect::<Vec<_>>().join(", "))
}

/// `luma --encrypt-release-key <key file>`: encrypts an older, unencrypted
/// key file in place with the passphrase. The plain bytes are overwritten
/// first (an SSD may still keep an old copy, and so does any backup).
pub fn encrypt_key(path: &Path) -> Result<()> {
    use ring::signature::Ed25519KeyPair;
    let plain = std::fs::read(path)?;
    if plain.starts_with(KEY_MAGIC) {
        bail!("{} is already encrypted", path.display());
    }
    Ed25519KeyPair::from_pkcs8(&plain).map_err(|_| anyhow!("{} isn't a signing key", path.display()))?;
    let sealed = seal_key(&plain, &passphrase()?)?;
    // Check it opens again before the plain key goes.
    if open_key(&sealed, &passphrase()?)? != plain {
        bail!("the encrypted key didn't check out; nothing changed");
    }
    std::fs::write(path, vec![0u8; plain.len()])?;
    write_key_file(path, &sealed)
}

/// `luma --sign-release <key file> <files…>`: writes `<file>.sig` next to each.
pub fn sign_files(key: &Path, files: &[PathBuf]) -> Result<()> {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let mut pkcs8 = open_key(&std::fs::read(key)?, &passphrase()?)?;
    let pair = Ed25519KeyPair::from_pkcs8(&pkcs8).map_err(|_| anyhow!("bad key file"));
    pkcs8.fill(0);
    let pair = pair?;
    if !PUBLIC_KEYS.iter().any(|(_, k)| pair.public_key().as_ref() == k) {
        bail!("this key isn't one of the release keys built into Luma (see RELEASING.md)");
    }
    for f in files {
        let data = std::fs::read(f)?;
        let sig = pair.sign(&data);
        verify(&data, sig.as_ref())?;
        std::fs::write(f.with_file_name(format!("{}.sig", f.file_name().unwrap_or_default().to_string_lossy())), sig.as_ref())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_encrypted() {
        use ring::signature::Ed25519KeyPair;
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pass = "correct horse battery";
        let sealed = seal_key(pkcs8.as_ref(), pass).unwrap();
        // The key's bytes don't appear in the file.
        assert!(!sealed.windows(16).any(|w| pkcs8.as_ref().windows(16).any(|p| p == w)));
        assert_eq!(open_key(&sealed, pass).unwrap(), pkcs8.as_ref());
        // Wrong passphrase, a changed byte, or a plain key file: refused.
        assert!(open_key(&sealed, "correct horse batterY").is_err());
        let mut bent = sealed.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert!(open_key(&bent, pass).is_err());
        assert!(open_key(pkcs8.as_ref(), pass).is_err());
        // Too short a passphrase.
        assert!(seal_key(pkcs8.as_ref(), "short").is_err());
    }

    #[test]
    fn any_listed_key_signs() {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let rng = ring::rand::SystemRandom::new();
        let pair = || Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&rng).unwrap().as_ref()).unwrap();
        let (a, b, outsider) = (pair(), pair(), pair());
        let public = |k: &Ed25519KeyPair| <[u8; 32]>::try_from(k.public_key().as_ref()).unwrap();
        let keys = [("a", public(&a)), ("b", public(&b))];
        let data = b"luma.exe";
        assert_eq!(verify_with(&keys, data, a.sign(data).as_ref()).unwrap(), "a");
        assert_eq!(verify_with(&keys, data, b.sign(data).as_ref()).unwrap(), "b");
        // A key that isn't listed, or a changed file, is refused.
        assert!(verify_with(&keys, data, outsider.sign(data).as_ref()).is_err());
        assert!(verify_with(&keys, b"tampered", a.sign(data).as_ref()).is_err());
        // The built-in list has Luma's own key.
        // The built-in list has both maintainers' keys, each a valid Ed25519 key.
        for who in ["Evilmanfal", "kycloudy"] {
            assert!(PUBLIC_KEYS.iter().any(|(w, _)| *w == who), "{who} missing");
        }
        for (who, key) in PUBLIC_KEYS {
            let sig = a.sign(data);
            // A real key just says "not mine"; a malformed one would too, so
            // also check it isn't all zeros or a repeat of another.
            assert!(verify_with(&[(*who, *key)], data, sig.as_ref()).is_err());
            assert!(key.iter().any(|b| *b != 0));
        }
        assert_ne!(PUBLIC_KEYS[0].1, PUBLIC_KEYS[1].1);
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.2.1"), Some((0, 2, 1)));
        assert_eq!(parse_version("0.3"), Some((0, 3, 0)));
        assert_eq!(parse_version("v1.0.0-beta"), Some((1, 0, 0)));
        assert_eq!(parse_version("latest"), None);
        assert!((0, 2, 10) > (0, 2, 9));
    }
}
