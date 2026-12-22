//! Hearing a clip's words. The speech model runs in a helper process
//! (`luma --hear`) that ends when it's done: its memory goes
//! straight back to Windows, it runs below everything else on the PC, and
//! whatever happens in it can't touch a recording.

use std::io::{BufRead, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

/// The model: whisper's "small" for all languages (MIT licence). The one below
/// it ("base", 57 MB) got a lot of plain talking wrong; the biggest ("large
/// turbo", 547 MB) is hardly better on clips and takes four times as long.
const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q5_1.bin";
const MODEL_SHA256: &str = "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb";
const MODEL_BYTES: u64 = 190_085_487;
pub const MODEL_MB: u32 = 181;

const RATE: usize = 16_000;

/// A word heard. `start` and `end` are seconds into the clip.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Word {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// How sure the model is of it (0 to 1).
    pub sure: f32,
}

/// A stretch of talking on one audio track.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Part {
    pub track: usize,
    /// How long there was a voice in it, seconds.
    pub voiced: f64,
    pub words: Vec<Word>,
}

/// What the helper says, one JSON line at a time.
#[derive(Serialize, Deserialize)]
enum Said {
    /// How far along (0 to 1000).
    Progress(u32),
    Part(Part),
    Done,
    Failed(String),
}

pub fn supported() -> bool {
    whisper::supported()
}

fn model_path() -> PathBuf {
    crate::paths::data_dir().join("speech").join("ggml-small-q5_1.bin")
}

/// Whether the speech model has been downloaded.
pub fn have_model() -> bool {
    std::fs::metadata(model_path()).is_ok_and(|m| m.len() == MODEL_BYTES)
}

/// Downloads the model and checks it's the right file, byte for byte.
pub fn get_model(progress: &AtomicU32, cancel: &AtomicBool) -> Result<()> {
    if have_model() {
        return Ok(());
    }
    let path = model_path();
    std::fs::create_dir_all(path.parent().context("no folder")?)?;
    let part = path.with_extension("part");
    let got = download(&part, progress, cancel);
    if let Err(e) = got {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(&part);
        bail!("cancelled");
    }
    std::fs::rename(&part, &path)?;
    // The model test builds used first.
    let _ = std::fs::remove_file(path.with_file_name("ggml-base-q5_1.bin"));
    Ok(())
}

/// Deletes the model. Making captions downloads it again.
pub fn remove_model() -> std::io::Result<()> {
    match std::fs::remove_file(model_path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    // (Goes only when it's empty.)
    let _ = model_path().parent().map(std::fs::remove_dir);
    Ok(())
}

fn download(to: &Path, progress: &AtomicU32, cancel: &AtomicBool) -> Result<()> {
    let http = reqwest::blocking::Client::builder().connect_timeout(std::time::Duration::from_secs(15)).timeout(std::time::Duration::from_secs(1800)).build()?;
    let mut r = http.get(MODEL_URL).send()?.error_for_status()?;
    let mut f = std::fs::File::create(to)?;
    let mut sum = ring::digest::Context::new(&ring::digest::SHA256);
    let (mut buf, mut have) = (vec![0u8; 256 * 1024], 0u64);
    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        have += n as u64;
        if have > MODEL_BYTES {
            bail!("the download isn't the speech model");
        }
        sum.update(&buf[..n]);
        f.write_all(&buf[..n])?;
        progress.store((have * 1000 / MODEL_BYTES) as u32, Ordering::Relaxed);
    }
    f.sync_all()?;
    let hex: String = sum.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect();
    if hex != MODEL_SHA256 {
        bail!("the download was cut short or changed on the way");
    }
    Ok(())
}

/// 48 kHz stereo to the 16 kHz mono the model takes, with what's above
/// 8 kHz filtered out first (it would fold back into the voice).
fn to_16k(s: &[[i16; 2]]) -> Vec<f32> {
    const N: usize = 31;
    const PI: f32 = std::f32::consts::PI;
    let mut taps = [0f32; N];
    for (k, t) in taps.iter_mut().enumerate() {
        let x = k as f32 - (N / 2) as f32;
        let sinc = if x == 0.0 { 1.0 } else { (PI * x * 0.3).sin() / (PI * x * 0.3) };
        *t = sinc * (0.54 + 0.46 * (2.0 * PI * x / (N - 1) as f32).cos());
    }
    let sum: f32 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t /= sum * 65536.0);
    (0..s.len() / 3)
        .map(|i| {
            let at = (i * 3) as isize - (N / 2) as isize;
            taps.iter().enumerate().map(|(k, t)| usize::try_from(at + k as isize).ok().and_then(|j| s.get(j)).map_or(0.0, |f| (f[0] as f32 + f[1] as f32) * t)).sum()
        })
        .collect()
}

/// Only the voices of a track with a game on it (friends are often recorded
/// together with it): noise taken out, and silence where there's no voice.
fn voices_only(track: &mut [[i16; 2]]) {
    const N: usize = nnnoiseless::DenoiseState::FRAME_SIZE;
    /// How far around a voice is kept (10 ms steps), and how sure it has to be one.
    const AROUND: (usize, usize) = (15, 20);
    const VOICE: f32 = 0.7;
    let mut state = nnnoiseless::DenoiseState::new();
    let (mut sound, mut clean) = ([0f32; N], [0f32; N]);
    let mut voice = Vec::with_capacity(track.len() / N + 1);
    for c in track.chunks_mut(N) {
        sound.fill(0.0);
        for (s, f) in sound.iter_mut().zip(c.iter()) {
            *s = (f[0] as f32 + f[1] as f32) / 2.0;
        }
        voice.push(state.process_frame(&mut clean, &sound));
        for (f, v) in c.iter_mut().zip(&clean) {
            *f = [v.clamp(-32768.0, 32767.0) as i16; 2];
        }
    }
    for (k, c) in track.chunks_mut(N).enumerate() {
        let near = &voice[k.saturating_sub(AROUND.0)..(k + AROUND.1).min(voice.len())];
        if near.iter().all(|v| *v < VOICE) {
            c.fill([0, 0]);
        }
    }
}

/// Words the model may come across, so it writes "Raze" and not "Ryze". Full
/// sentences: it copies their style. Only for English.
fn hint(game: &str, lang: &str) -> String {
    if lang != "en" {
        return String::new();
    }
    let known = match game.to_lowercase() {
        g if g.contains("valorant") => "Raze is B main, Jett is heaven. I'm flashed! He ulted me. Spike is planted, rotate A. Sova, Omen, Reyna, Sage, Killjoy, Cypher, Viper, Chamber, Clove, Neon, Breach, Skye, Yoru, Iso, Phoenix, Brimstone, Fade, Gekko, Deadlock, Vyse, Tejo, Waylay. Vandal, Phantom, Op, Sheriff, eco, mid, garage, market, hookah.",
        g if g.contains("league of legends") => "He's top, flash is down. Go Baron! I ulted. Their jungler is bot side, ward the river. Gank mid, dragon is up, Nashor, Ahri, Yasuo, Lee Sin, Jinx, Thresh, turret, inhib, smite, ignite, teleport, recall, minions, ADC.",
        g if g.contains("counter-strike") || g == "cs2" => "He's B site, one in mid. I'm flashed! Bomb is planted, rotate A. AWP, AK, Deagle, smoke, molly, long, short, banana, connector, palace, ramp, CT, eco, defuse.",
        g if g.contains("marathon") => "He's one shot, there's a UESC bot. Exfil is open! Loot this, I need shields. Processing is taken, flight control, dorm, orientation. Runner, exfil, implants, contract, keycard.",
        g if g.contains("fortnite") => "He's one shot, box him! I'm cracked. Storm is closing, shield, mats, pump, med mist, rotate, reboot van, Victory Royale.",
        g if g.contains("roblox") => "Wait, how did you do that? Bro, I fell off. Roblox, Robux, lag, obby, server, join me.",
        _ => "Bro, where are you? He's one shot! Okay, I'm coming. Wait, what was that?",
    };
    format!("Friends talking while they play {}. {known}", if game.is_empty() { "a game" } else { game })
}

/// What to listen to in a clip.
pub struct Ask<'a> {
    pub clip: &'a Path,
    /// Audio tracks, as `read_audio` numbers them. Each is heard by itself, so
    /// people talking at once don't garble each other.
    pub tracks: &'a [usize],
    /// "en", or "auto".
    pub lang: &'a str,
    pub game: &'a str,
    /// A game is running.
    pub gently: bool,
}

/// The words in a clip.
pub fn hear(ask: &Ask, progress: &AtomicU32, cancel: &AtomicBool) -> Result<Vec<Part>> {
    let names = crate::media::audio_track_names(ask.clip);
    let mut audio = crate::media::read_audio(ask.clip)?;
    let mut sound: Vec<(usize, Vec<f32>)> = Vec::new();
    for &k in ask.tracks {
        let Some(mut track) = audio.get_mut(k).map(std::mem::take) else { continue };
        if !names.get(k).is_some_and(|n| super::only_voices(n)) {
            voices_only(&mut track);
        }
        if !track.is_empty() {
            sound.push((k, to_16k(&track)));
        }
    }
    drop(audio);
    if sound.is_empty() {
        bail!("there's no sound in it");
    }
    // The graphics card is ten times as fast, and leaves the processor to a
    // running game. Whatever goes wrong there, the processor can do it.
    let begun = std::time::Instant::now();
    match run(ask, &sound, true, progress, cancel) {
        Err(e) if !cancel.load(Ordering::Relaxed) => {
            crate::paths::log(format!("captions: not on the graphics card ({e:#}), using the processor"));
            progress.store(0, Ordering::Relaxed);
            run(ask, &sound, false, progress, cancel)
        }
        Err(e) => Err(e),
        Ok(parts) => {
            crate::paths::log(format!("captions: heard on the graphics card in {:.1} s", begun.elapsed().as_secs_f32()));
            Ok(parts)
        }
    }
}

/// Has the helper listen, on the graphics card or on the processor.
fn run(ask: &Ask, sound: &[(usize, Vec<f32>)], gpu: bool, progress: &AtomicU32, cancel: &AtomicBool) -> Result<Vec<Part>> {
    let (lang, gently) = (ask.lang, ask.gently);
    const BELOW_NORMAL: u32 = 0x4000;
    const IDLE: u32 = 0x40;
    const NO_WINDOW: u32 = 0x0800_0000;
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let threads = if gently || gpu { 2 } else { (cores / 2).clamp(2, 6) };
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--hear")
        .arg(model_path())
        .arg(lang)
        .arg(threads.to_string())
        .arg(hint(ask.game, lang))
        .arg(if gpu { "gpu" } else { "cpu" })
        .creation_flags(NO_WINDOW | if gently && !gpu { IDLE } else { BELOW_NORMAL })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("couldn't start the speech helper")?;
    let mut input = child.stdin.take().context("no pipe")?;
    let output = child.stdout.take().context("no pipe")?;
    // It reads everything before it starts. `input` stays open after that:
    // the helper ends by itself when it closes (Luma went away).
    let mut send = || -> std::io::Result<()> {
        for (k, s) in sound {
            input.write_all(&(*k as u32).to_le_bytes())?;
            input.write_all(&(s.len() as u32).to_le_bytes())?;
            // Windows is always little-endian: write the f32 slice directly with no duplicate Vec<u8>.
            let bytes = unsafe { std::slice::from_raw_parts(s.as_ptr() as *const u8, s.len() * std::mem::size_of::<f32>()) };
            input.write_all(bytes)?;
        }
        input.write_all(&u32::MAX.to_le_bytes())?;
        input.flush()
    };
    let mut sent = Ok(());
    let child = parking_lot::Mutex::new(child);
    let over = AtomicBool::new(false);
    let mut parts = Vec::new();
    let mut end = Err(anyhow!("the speech helper stopped early"));
    std::thread::scope(|s| {
        // Cancel ends the helper, which ends the reading below.
        s.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.lock().kill();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });
        // (With the above running: a helper that's stuck can be cancelled too.)
        sent = send();
        for line in std::io::BufReader::new(output).lines().map_while(|l| l.ok()) {
            match serde_json::from_str(&line) {
                Ok(Said::Progress(p)) => progress.store(p, Ordering::Relaxed),
                Ok(Said::Part(p)) => parts.push(p),
                Ok(Said::Done) => end = Ok(()),
                Ok(Said::Failed(e)) => end = Err(anyhow!(e)),
                Err(_) => {}
            }
        }
        over.store(true, Ordering::Relaxed);
    });
    drop(input);
    let _ = child.lock().wait();
    if cancel.load(Ordering::Relaxed) {
        bail!("cancelled");
    }
    if end.is_err() {
        sent.context("the speech helper didn't take the sound")?;
    }
    end.map(|_| parts)
}

/// The helper's side (`luma --hear <model> <language> <threads> <hint> <gpu|cpu>`).
pub fn helper(args: &[String]) {
    let say = |s: &Said| {
        let mut o = std::io::stdout().lock();
        if serde_json::to_writer(&mut o, s).is_err() || o.write_all(b"\n").and_then(|_| o.flush()).is_err() {
            std::process::exit(1); // nobody's listening any more
        }
    };
    match help(args, &say) {
        Ok(()) => say(&Said::Done),
        Err(e) => say(&Said::Failed(format!("{e:#}"))),
    }
    // (Not a plain return: a thread is still waiting on the input.)
    std::process::exit(0);
}

fn help(args: &[String], say: &dyn Fn(&Said)) -> Result<()> {
    let [model, lang, threads, hint, on] = args else { bail!("usage: --hear <model> <language> <threads> <hint> <gpu|cpu>") };
    let gpu = on == "gpu";
    if gpu {
        after_games();
    }
    let mut input = std::io::stdin().lock();
    let mut tracks: Vec<(usize, Vec<f32>)> = Vec::new();
    let mut number = [0u8; 4];
    loop {
        input.read_exact(&mut number)?;
        let k = u32::from_le_bytes(number);
        if k == u32::MAX {
            break;
        }
        input.read_exact(&mut number)?;
        let n = u32::from_le_bytes(number) as usize;
        if n > 1 << 30 {
            bail!("too much sound"); // (18 hours of it)
        }
        let mut bytes = vec![0u8; n * 4];
        input.read_exact(&mut bytes)?;
        tracks.push((k as usize, bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()));
    }
    drop(input);
    std::thread::spawn(|| {
        let _ = std::io::stdin().read(&mut [0u8; 1]);
        std::process::exit(1);
    });
    let mut m = {
        let bytes = std::fs::read(model).context("the speech model is missing")?;
        whisper::Model::open(&bytes, gpu).context(if gpu { "there's none it can use" } else { "the speech model can't run on this PC" })?
    };
    let todo: Vec<Vec<(usize, usize, f64)>> = tracks.iter().map(|(_, s)| voices(s)).collect();
    let total: usize = todo.iter().flatten().map(|(a, b, _)| b - a).sum::<usize>().max(1);
    let threads: usize = threads.parse().unwrap_or(2);
    // "auto": the language of the longest stretch, for all of them. Guessing
    // again for every grunt would mix languages.
    let mut lang = lang.clone();
    if lang == "auto" {
        let longest = todo.iter().enumerate().flat_map(|(i, v)| v.iter().map(move |p| (i, p.0, p.1))).max_by_key(|(_, a, b)| b - a);
        lang = longest.and_then(|(i, a, b)| listen(&mut m, &tracks[i].1, &[(a, b, 0.0)], "auto", threads, "")).map_or_else(|| "en".into(), |(_, l)| l);
    }
    let mut done = 0;
    for ((track, s), stretches) in tracks.iter().zip(todo) {
        for pack in packs(&stretches) {
            let Some((heard, _)) = listen(&mut m, s, pack, &lang, threads, hint) else {
                if gpu {
                    bail!("it gave up");
                }
                continue;
            };
            for ((a, b, voiced), words) in pack.iter().zip(heard) {
                say(&Said::Part(Part { track: *track, voiced: *voiced, words }));
                done += b - a;
            }
            say(&Said::Progress((done * 1000 / total) as u32));
        }
    }
    Ok(())
}

/// Lets games have the graphics card before this process.
fn after_games() {
    #[link(name = "gdi32")]
    extern "system" {
        fn D3DKMTSetProcessSchedulingPriorityClass(process: isize, class: i32) -> i32;
    }
    const THIS_PROCESS: isize = -1;
    const BELOW_NORMAL: i32 = 1;
    let _ = unsafe { D3DKMTSetProcessSchedulingPriorityClass(THIS_PROCESS, BELOW_NORMAL) };
}

/// The silence put between two stretches, samples.
const BETWEEN: usize = RATE / 2;

/// Stretches to listen to in one go: as many as fit in the model's 30 s. It
/// understands far more with what was said before and after, and takes as
/// long over one word as over half a minute.
fn packs(stretches: &[(usize, usize, f64)]) -> Vec<&[(usize, usize, f64)]> {
    const MOST: usize = 28 * RATE;
    let mut out = Vec::new();
    let (mut from, mut length) = (0, 0);
    for (k, (a, b, _)) in stretches.iter().enumerate() {
        if k > from && length + b - a > MOST {
            out.push(&stretches[from..k]);
            (from, length) = (k, 0);
        }
        length += b - a + BETWEEN;
    }
    if from < stretches.len() {
        out.push(&stretches[from..]);
    }
    out
}

/// The words of each stretch of a pack, at their times in the clip, and the language.
fn listen(m: &mut whisper::Model, s: &[f32], pack: &[(usize, usize, f64)], lang: &str, threads: usize, hint: &str) -> Option<(Vec<Vec<Word>>, String)> {
    // One after the other, each brought up to a good volume.
    let mut sound: Vec<f32> = Vec::new();
    let mut starts = Vec::new();
    for (a, b, _) in pack {
        let part = &s[*a..*b];
        let peak = part.iter().fold(0f32, |m, v| m.max(v.abs()));
        let gain = (0.6 / peak.max(0.02)).min(8.0);
        starts.push(sound.len() as f64 / RATE as f64);
        // (Eased in and out over 25 ms: a hard edge sounds like a click.)
        sound.extend(part.iter().enumerate().map(|(i, v)| v * gain * (i.min(part.len() - i) as f32 / 400.0).min(1.0)));
        sound.resize(sound.len() + BETWEEN, 0.0);
    }
    // (It refuses anything under a second.)
    sound.resize(sound.len().max(RATE * 11 / 10), 0.0);
    // Only as much of its 30 s as there's sound for, but enough to think with.
    let window = ((sound.len() as f32 / RATE as f32 / 30.0 * 1500.0) as i32 + 100).clamp(768, 1500);
    let (heard, lang) = m.hear(&sound, lang, threads, window, hint)?;
    let mut out = vec![Vec::new(); pack.len()];
    for w in heard.into_iter().filter(|w| !w.text.trim().is_empty()) {
        // The stretch it's in, or the one right after.
        let k = starts.iter().rposition(|t| *t <= w.start + 0.15).unwrap_or(0);
        let (from, to) = (pack[k].0 as f64 / RATE as f64, pack[k].1 as f64 / RATE as f64);
        let at = |t: f64| (from + t - starts[k]).clamp(from, to);
        out[k].push(Word { start: at(w.start), end: at(w.end).max(at(w.start) + 0.05), text: w.text, sure: w.sure });
    }
    Some((out, lang))
}

/// Where someone's talking, with a bit of room around it: (from, to) in
/// samples and how many seconds of it have a voice. The model is only given
/// those: silence makes it write things nobody said, and takes time.
fn voices(s: &[f32]) -> Vec<(usize, usize, f64)> {
    const STEP: usize = 480; // 30 ms
    let loud: Vec<f32> = s.chunks(STEP).map(|c| (c.iter().map(|x| x * x).sum::<f32>() / c.len() as f32).sqrt()).collect();
    let mut order = loud.clone();
    order.sort_by(f32::total_cmp);
    let at = |f: f32| order.get((order.len().saturating_sub(1) as f32 * f) as usize).copied().unwrap_or(0.0);
    if at(1.0) < 0.003 {
        return Vec::new();
    }
    // Above the background, and not far below the loudest talking.
    let on = (at(0.2) * 3.0).max(at(0.98) * 0.06).min(at(0.98) * 0.5).max(0.003);
    // Runs with a voice (from, to, steps); breaks up to 0.6 s belong to them.
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    for i in (0..loud.len()).filter(|i| loud[*i] > on) {
        match runs.last_mut() {
            Some(r) if i - r.1 <= 20 => {
                r.1 = i;
                r.2 += 1;
            }
            _ => runs.push((i, i, 1)),
        }
    }
    // Shorter than 0.12 s is a click, not a word.
    runs.retain(|r| r.1 - r.0 >= 4);
    // With 0.25 s around each, joined while they're close and fit the model's window.
    let mut joined: Vec<(usize, usize, usize)> = Vec::new();
    for (a, b, n) in runs {
        let (a, b) = (a.saturating_sub(8), (b + 9).min(loud.len()));
        match joined.last_mut() {
            Some(j) if a <= j.1 + 25 && b - j.0 < 850 => {
                j.1 = b;
                j.2 += n;
            }
            _ => joined.push((a, b, n)),
        }
    }
    // Longer than the model's window (music, or a constant noise): cut where it's quietest.
    let mut out = Vec::new();
    for (mut a, b, n) in joined {
        let share = n as f64 / (b - a) as f64;
        let mut push = |a: usize, b: usize| out.push((a * STEP, (b * STEP).min(s.len()), share * ((b - a) * STEP) as f64 / RATE as f64));
        while b - a > 900 {
            let cut = (a + 500..a + 900).min_by(|x, y| loud[*x].total_cmp(&loud[*y])).unwrap_or(a + 900);
            push(a, cut);
            a = cut;
        }
        push(a, b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(secs: f32, level: f32) -> Vec<f32> {
        (0..(secs * RATE as f32) as usize).map(|i| (i as f32 * 0.1).sin() * level).collect()
    }

    #[test]
    fn finds_the_talking() {
        let s = [tone(3.0, 0.0), tone(2.0, 0.3), tone(5.0, 0.0), tone(0.05, 0.3), tone(5.0, 0.0), tone(1.0, 0.2), tone(2.0, 0.0)].concat();
        let v = voices(&s);
        assert_eq!(v.len(), 2, "{v:?}");
        let secs = |n: usize| n as f64 / RATE as f64;
        assert!((2.6..3.0).contains(&secs(v[0].0)) && (5.0..5.4).contains(&secs(v[0].1)));
        assert!((v[0].2 - 2.0).abs() < 0.2);
        assert!(voices(&tone(5.0, 0.0)).is_empty());
        assert!(voices(&[]).is_empty());
    }

    #[test]
    fn long_stretches_fit_the_window() {
        let v = voices(&tone(100.0, 0.3));
        assert!(v.len() >= 4 && v.iter().all(|(a, b, _)| (b - a) / RATE <= 28), "{v:?}");
        assert_eq!((v[0].0, v.last().unwrap().1), (0, 100 * RATE));
    }

    #[test]
    fn packs_fill_the_window() {
        let s = |a: usize, b: usize| (a * RATE, b * RATE, 1.0);
        let all = [s(0, 10), s(20, 30), s(40, 46), s(50, 60), s(70, 97), s(100, 101)];
        let sizes: Vec<usize> = packs(&all).iter().map(|p| p.len()).collect();
        assert_eq!(sizes, [3, 1, 1, 1]);
        assert!(packs(&[]).is_empty());
    }

    #[test]
    fn steady_noise_is_taken_out() {
        // (Loud noise all over isn't, always: see SURE for what's left.)
        let mut seed = 1u32;
        let mut t: Vec<[i16; 2]> = (0..288_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                [((seed >> 16) as i16) / 40; 2]
            })
            .collect();
        let loud = |t: &[[i16; 2]]| t[192_000..].iter().map(|f| (f[0] as f64).powi(2)).sum::<f64>().sqrt();
        let before = loud(&t);
        voices_only(&mut t);
        assert!(loud(&t) < before * 0.5, "{} of {before}", loud(&t));
        voices_only(&mut []);
    }

    #[test]
    fn keeps_the_voice_and_drops_the_hiss() {
        let wave = |hz: f32| (0..48_000).map(|i| [((i as f32 * hz * 2.0 * std::f32::consts::PI / 48_000.0).sin() * 16_000.0) as i16; 2]).collect::<Vec<_>>();
        let peak = |s: Vec<f32>| s[200..15_000].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert_eq!(to_16k(&wave(500.0)).len(), RATE);
        assert!((0.45..0.52).contains(&peak(to_16k(&wave(500.0)))));
        assert!(peak(to_16k(&wave(12_000.0))) < 0.02);
    }
}
