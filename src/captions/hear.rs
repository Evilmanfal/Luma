//! Hearing a clip's words. The speech model runs in a helper process
//! (`luma --hear`) that ends when it's done: its memory (about 170 MB) goes
//! straight back to Windows, it runs below everything else on the PC, and
//! whatever happens in it can't touch a recording.

use std::io::{BufRead, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

/// The model: whisper's "base" for all languages (MIT licence).
const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base-q5_1.bin";
const MODEL_SHA256: &str = "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898";
const MODEL_BYTES: u64 = 59_707_625;
pub const MODEL_MB: u32 = 57;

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
    crate::paths::data_dir().join("speech").join("ggml-base-q5_1.bin")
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
    std::fs::rename(&part, &path)?;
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

/// The words in some of a clip's audio tracks (each heard by itself, so
/// people talking at once don't garble each other). `lang`: "en", or "auto".
/// `gently`: a game is running.
pub fn hear(clip: &Path, tracks: &[usize], lang: &str, gently: bool, progress: &AtomicU32, cancel: &AtomicBool) -> Result<Vec<Part>> {
    let audio = crate::media::read_audio(clip)?;
    let sound: Vec<(usize, Vec<f32>)> = tracks.iter().filter_map(|&k| Some((k, to_16k(audio.get(k)?)))).filter(|(_, s)| !s.is_empty()).collect();
    drop(audio);
    if sound.is_empty() {
        bail!("there's no sound in it");
    }
    const BELOW_NORMAL: u32 = 0x4000;
    const IDLE: u32 = 0x40;
    const NO_WINDOW: u32 = 0x0800_0000;
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let threads = if gently { 2 } else { (cores / 2).clamp(2, 6) };
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--hear")
        .arg(model_path())
        .arg(lang)
        .arg(threads.to_string())
        .creation_flags(NO_WINDOW | if gently { IDLE } else { BELOW_NORMAL })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("couldn't start the speech helper")?;
    let mut input = child.stdin.take().context("no pipe")?;
    let output = child.stdout.take().context("no pipe")?;
    // It reads everything before it starts. `input` stays open after that:
    // the helper ends by itself when it closes (Luma went away).
    let sent = (|| -> std::io::Result<()> {
        for (k, s) in &sound {
            input.write_all(&(*k as u32).to_le_bytes())?;
            input.write_all(&(s.len() as u32).to_le_bytes())?;
            let bytes: Vec<u8> = s.iter().flat_map(|v| v.to_le_bytes()).collect();
            input.write_all(&bytes)?;
        }
        input.write_all(&u32::MAX.to_le_bytes())?;
        input.flush()
    })();
    drop(sound);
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

/// The helper's side (`luma --hear <model> <language> <threads>`).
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
    let [model, lang, threads] = args else { bail!("usage: --hear <model> <language> <threads>") };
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
        let mut bytes = vec![0u8; u32::from_le_bytes(number) as usize * 4];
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
        whisper::Model::open(&bytes).context("the speech model can't run on this PC")?
    };
    let todo: Vec<Vec<(usize, usize, f64)>> = tracks.iter().map(|(_, s)| voices(s)).collect();
    let total: usize = todo.iter().flatten().map(|(a, b, _)| b - a).sum::<usize>().max(1);
    let threads: usize = threads.parse().unwrap_or(2);
    // "auto": the language of the longest stretch, for all of them. Guessing
    // again for every grunt would mix languages.
    let mut lang = lang.clone();
    if lang == "auto" {
        let longest = todo.iter().enumerate().flat_map(|(i, v)| v.iter().map(move |p| (i, p.0, p.1))).max_by_key(|(_, a, b)| b - a);
        lang = longest.and_then(|(i, a, b)| listen(&mut m, &tracks[i].1[a..b], "auto", threads)).map_or_else(|| "en".into(), |(_, l)| l);
    }
    let mut done = 0;
    for ((track, s), stretches) in tracks.iter().zip(todo) {
        for (a, b, voiced) in stretches {
            let (at, length) = (a as f64 / RATE as f64, (b - a) as f64 / RATE as f64);
            if let Some((heard, _)) = listen(&mut m, &s[a..b], &lang, threads) {
                let words = heard.into_iter().filter(|w| !w.text.trim().is_empty()).map(|w| Word { start: at + w.start.min(length), end: at + w.end.min(length), text: w.text, sure: w.sure }).collect();
                say(&Said::Part(Part { track: *track, voiced, words }));
            }
            done += b - a;
            say(&Said::Progress((done * 1000 / total) as u32));
        }
    }
    Ok(())
}

/// One stretch, brought up to a good volume: its words and language.
fn listen(m: &mut whisper::Model, s: &[f32], lang: &str, threads: usize) -> Option<(Vec<whisper::Word>, String)> {
    let peak = s.iter().fold(0f32, |m, v| m.max(v.abs()));
    let gain = (0.7 / peak.max(0.02)).min(8.0);
    let mut s: Vec<f32> = s.iter().map(|v| v * gain).collect();
    let secs = s.len() as f32 / RATE as f32;
    // (It refuses anything under a second.)
    s.resize(s.len().max(RATE * 11 / 10), 0.0);
    // The model looks at 30 s at a time, most of it silence here: a shorter
    // window takes a third of the time. Shorter still and it makes things up.
    let window = ((secs / 30.0 * 1500.0) as i32 + 200).clamp(512, 1500);
    m.hear(&s, lang, threads, window)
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
    // With 0.25 s around each, joined while they're close and under 12 s.
    let mut joined: Vec<(usize, usize, usize)> = Vec::new();
    for (a, b, n) in runs {
        let (a, b) = (a.saturating_sub(8), (b + 9).min(loud.len()));
        match joined.last_mut() {
            Some(j) if a <= j.1 + 25 && b - j.0 < 400 => {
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
    fn keeps_the_voice_and_drops_the_hiss() {
        let wave = |hz: f32| (0..48_000).map(|i| [((i as f32 * hz * 2.0 * std::f32::consts::PI / 48_000.0).sin() * 16_000.0) as i16; 2]).collect::<Vec<_>>();
        let peak = |s: Vec<f32>| s[200..15_000].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert_eq!(to_16k(&wave(500.0)).len(), RATE);
        assert!((0.45..0.52).contains(&peak(to_16k(&wave(500.0)))));
        assert!(peak(to_16k(&wave(12_000.0))) < 0.02);
    }
}
