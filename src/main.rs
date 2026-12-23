#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Luma (placeholder name): a lightweight game clipping app. A replay
//! buffer records the last seconds of gameplay with the GPU's encoder;
//! a hotkey or a game event saves them as a clip. Clips can be edited and
//! shared, and uploaded to a Medal account.

mod captions;
mod capture;
mod discord;
mod events;
mod folders;
mod fso;
mod games;
mod hotkeys;
mod installer;
mod launchers;
mod library;
mod media;
mod medal;
mod medal_local;
mod overlay;
mod paths;
mod report;
mod settings;
mod sounds;
mod system;
mod text_area;
mod text_input;
mod tray;
mod ui;
mod updater;
mod voice;
mod win;

use gpui::{App, Application};

/// `--sign-in-page`: a test build opens on Medal's sign-in page as if signed
/// out, beside a running Luma, for a look at it.
pub static SIGN_IN_PAGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// That, or `--first-start <folder>`: a test build opens as on a new PC, with
/// its data in that folder. Either way, signed out and beside a running Luma.
pub static LOOK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Only one Luma at a time (two would fight over the encoder and hotkeys).
fn single_instance() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = win::wide("Local\\LumaSingleInstance");
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if h.is_null() {
            return false;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Let go of it, so it goes away once the other Luma has closed.
            CloseHandle(h);
            return false;
        }
        true
    }
}

/// Like single_instance, but a Luma just started by an update (or a test
/// build's Ctrl+R restart) waits for the old one to finish closing (it starts
/// the new one, then quits) instead of giving up, so the app comes back.
fn single_instance_after(updated: bool) -> bool {
    if single_instance() {
        return true;
    }
    if !updated {
        return false;
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if single_instance() {
            return true;
        }
    }
    paths::log("update: the old Luma didn't close in time");
    false
}

fn record_test(args: &[String]) {
    // `luma --record-test <seconds> <folder>`: records the main monitor with
    // no window, saves one clip, prints what happened.
    let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(5);
    let dir = std::path::PathBuf::from(args.get(3).cloned().unwrap_or_else(|| ".".into()));
    let mut s = settings::load();
    // `--cfr`: every frame encoded, whether or not the screen changed (the most work).
    if args.iter().any(|a| a == "--cfr") {
        s.recording.vfr = false;
    }
    // `--clip <seconds>`: how much of it the clip takes (else all).
    let clip: Option<u32> = args.iter().position(|a| a == "--clip").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok());
    // `--window <pid>`: record just that program's main window (as "Just the game" does).
    let source = match args.iter().position(|a| a == "--window").and_then(|i| args.get(i + 1)).and_then(|p| p.parse::<u32>().ok()) {
        Some(pid) => match win::main_window_of(pid) {
            Some(h) => {
                println!("recording window {h:#x} of pid {pid}, rect {:?}", win::window_rect(h));
                capture::d3d::Source::Window(h)
            }
            None => {
                println!("no window for pid {pid}");
                return;
            }
        },
        None => capture::d3d::Source::PrimaryMonitor,
    };
    let (rec, rx) = capture::Recorder::new(&s.audio);
    rec.video.input_overlay.store(s.overlay.input_overlay_code(), std::sync::atomic::Ordering::Relaxed);
    rec.start(&capture::StartConfig { rec: s.recording.clone(), audio: s.audio.clone(), source, game: "Test".into(), game_pid: None, has_mic: false, keep_secs: secs as u32 * 2 + 5 });
    let mut saving = None;
    let mut stopped = None;
    // `--session`: a full-length recording started right away (as the hotkey
    // does when nothing was recording yet), stopped after `secs`.
    if args.iter().any(|a| a == "--session") {
        let req = capture::ClipRequest { game: "Test".into(), trigger: "session".into(), ..Default::default() };
        println!("session started: {}", rec.toggle_session(dir.clone(), req.clone()));
        std::thread::sleep(std::time::Duration::from_secs(secs));
        stopped = Some(std::time::Instant::now());
        rec.toggle_session(dir, req);
    } else {
        std::thread::sleep(std::time::Duration::from_secs(secs));
        // `--then <pid>`: then that program's window for as long again, as when
        // a game gets a new window; the clip should hold both halves.
        let then = args.iter().position(|a| a == "--then").and_then(|i| args.get(i + 1)).and_then(|p| p.parse::<u32>().ok()).and_then(win::main_window_of);
        let secs = if let Some(h) = then {
            // (On hold for as long in between, as while the game is away.)
            // Its memory freed after 2 s rather than 10 minutes.
            capture::FREE_AFTER.store(2, std::sync::atomic::Ordering::Relaxed);
            let state = |when: &str| {
                let secs = rec.buffered_secs();
                let r = rec.ring.lock();
                println!("{when}: {secs:.1} s, {} KB in memory, in a file: {}", r.memory_bytes() / 1000, r.is_parked());
            };
            state("before");
            for _ in 0..secs {
                rec.hold(true);
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            state("on hold");
            while rec.on_hold() {
                rec.hold(false);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            state("back");
            rec.start(&capture::StartConfig { rec: s.recording.clone(), audio: s.audio.clone(), source: capture::d3d::Source::Window(h), game: "Test".into(), game_pid: None, has_mic: false, keep_secs: secs as u32 + 5 });
            println!("after: {:.1} s in the buffer", rec.buffered_secs());
            std::thread::sleep(std::time::Duration::from_secs(secs));
            secs * 2
        } else {
            secs
        };
        saving = Some((std::time::Instant::now(), rec.ring.lock().video_end().unwrap_or(0)));
        rec.save_clip(dir, capture::ClipRequest { game: "Test".into(), before: clip.unwrap_or(secs as u32), trigger: "test".into(), ..Default::default() });
    }
    while let Ok(ev) = rx.recv_blocking() {
        println!("{ev:?}");
        if matches!(ev, capture::RecorderEvent::ClipSaved { .. } | capture::RecorderEvent::Error(_)) {
            break;
        }
    }
    if let Some(t) = stopped {
        eprintln!("recording saved {:.2} s after it was stopped", t.elapsed().as_secs_f64());
    }
    if let Some((asked, from)) = saving {
        println!("saved after {:.1} s", asked.elapsed().as_secs_f64());
        // Whether saving held up the recording going on meanwhile.
        let r = rec.ring.lock();
        let times: Vec<i64> = r.video.packets.iter().map(|p| p.time).filter(|t| *t >= from).collect();
        let longest = times.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0);
        println!("recorded meanwhile: {} frames, longest step {:.0} ms", times.len(), longest as f64 / capture::ring::SEC as f64 * 1000.0);
    }
    println!("buffer bytes {}", rec.ring.lock().memory_bytes());
    rec.stop();
}

/// `luma --probe <clip>`: reads a clip back the way the library and editor do,
/// and exports a trimmed copy, printing what it finds.
fn probe(args: &[String]) {
    let Some(p) = args.get(2).map(std::path::PathBuf::from) else { return };
    // `--read-only`: don't write a frame picture or a test export next to the clip.
    let read_only = args.iter().any(|a| a == "--read-only");
    capture::mf::init_thread();
    match media::info(&p) {
        Ok(i) => println!("info: {:.2}s {}x{} {:.2}fps audio_tracks={} codec={} hevc_decoder={}", i.duration, i.width, i.height, i.fps, i.audio_tracks, i.codec, media::hevc_supported()),
        Err(e) => println!("info failed: {e:#}"),
    }
    match media::FrameReader::open(&p) {
        Ok(r) => {
            let (mut n, mut first, mut last) = (0, None, 0.0);
            let mut keep = None;
            let started = std::time::Instant::now();
            println!("decoding on {} at {}x{}", if r.hardware { "GPU" } else { "CPU" }, r.width, r.height);
            while let Ok(Some(f)) = r.next() {
                if read_only && n >= 300 {
                    break;
                }
                if f.bgra.is_empty() {
                    continue;
                }
                n += 1;
                first.get_or_insert(f.time);
                last = f.time;
                if n == 30 {
                    keep = Some(f);
                }
            }
            println!("frames: {n} decoded, first {:?} last {last:.3} ({:.0} frames/s)", first, n as f64 / started.elapsed().as_secs_f64().max(0.001));
            if let Some(f) = keep {
                let mean: f64 = f.bgra.iter().step_by(97).map(|&b| b as f64).sum::<f64>() / (f.bgra.len() / 97) as f64;
                println!("frame 30: {}x{} mean byte {mean:.1}", f.width, f.height);
                if !read_only {
                    let _ = media::save_frame(&f, &p.with_extension("frame30.png"));
                }
            }
        }
        Err(e) => println!("frames failed: {e:#}"),
    }
    // Seek speed at the player's size and at full size (what each step of a timeline drag costs).
    for w in [1280u32, 3840] {
        if let Ok(r) = media::FrameReader::open_scaled(&p, w) {
            let d = r.duration.max(1.0);
            let spots: Vec<f64> = (1..=10).map(|i| d * i as f64 / 11.0 + 0.7).collect();
            let t0 = std::time::Instant::now();
            for &t in &spots {
                let _ = r.frame_at(t);
            }
            let exact = t0.elapsed().as_secs_f64() * 100.0;
            println!("seek at {}x{}: exact frame {exact:.0} ms (average)", r.width, r.height);
        }
    }
    if read_only {
        // Audio check that writes nothing: time to read, and each track's loudness.
        let t0 = std::time::Instant::now();
        match media::read_audio(&p) {
            Ok(tracks) => {
                println!("audio: {} track(s) read in {:.2}s", tracks.len(), t0.elapsed().as_secs_f64());
                let names = media::audio_track_names(&p);
                let n = tracks.iter().map(|t| t.len()).min().unwrap_or(0);
                let rms = |t: &Vec<[i16; 2]>| (t.iter().take(n).map(|s| (s[0] as f64 / 32768.0).powi(2)).sum::<f64>() / n.max(1) as f64).sqrt();
                for (i, t) in tracks.iter().enumerate() {
                    let name = names.get(i).cloned().unwrap_or_default();
                    println!("  track {i} ({name}): {:.1}s rms {:.4}", t.len() as f64 / 48_000.0, rms(t));
                }
                // How alike are the tracks? (correlation, 1.0 = the same sound)
                let corr = |a: &dyn Fn(usize) -> f64, b: &dyn Fn(usize) -> f64| {
                    let (mut ab, mut aa, mut bb) = (0f64, 0f64, 0f64);
                    for i in 0..n {
                        let (x, y) = (a(i), b(i));
                        ab += x * y;
                        aa += x * x;
                        bb += y * y;
                    }
                    ab / (aa.sqrt() * bb.sqrt()).max(1.0)
                };
                for i in 0..tracks.len() {
                    for j in i + 1..tracks.len() {
                        let (ti, tj) = (&tracks[i], &tracks[j]);
                        println!("  corr track {i} vs {j}: {:.3}", corr(&|k| ti[k][0] as f64, &|k| tj[k][0] as f64));
                    }
                }
                if tracks.len() >= 3 {
                    let t0 = &tracks[0];
                    let rest = &tracks[1..];
                    println!("  corr track 0 vs sum of others: {:.3}", corr(&|k| t0[k][0] as f64, &|k| rest.iter().map(|t| t[k][0] as f64).sum::<f64>()));
                }
                // Is track 0 the sum of the others?
                if tracks.len() >= 3 {
                    let mut err = 0f64;
                    let mut energy = 0f64;
                    for i in 0..n {
                        let sum: f64 = tracks[1..].iter().map(|t| t[i][0] as f64).sum();
                        err += (tracks[0][i][0] as f64 - sum).powi(2);
                        energy += (tracks[0][i][0] as f64).powi(2);
                    }
                    println!("  track 0 vs sum of others: difference {:.1}% of its energy", 100.0 * err / energy.max(1.0));
                }
            }
            Err(e) => println!("audio failed: {e:#}"),
        }
        return;
    }
    match media::thumbnail(&p, false) {
        Ok(t) => println!("thumbnail: {}", t.display()),
        Err(e) => println!("thumbnail failed: {e:#}"),
    }
    match media::read_audio(&p) {
        Ok(tracks) => {
            for (i, t) in tracks.iter().enumerate() {
                let peak = t.iter().map(|s| (s[0] as f32 / 32768.0).abs().max((s[1] as f32 / 32768.0).abs())).fold(0.0f32, f32::max);
                println!("audio track {i}: {:.2}s peak {peak:.3}", t.len() as f64 / 48_000.0);
            }
        }
        Err(e) => println!("audio failed: {e:#}"),
    }
    let out = p.with_extension("export.mp4");
    // The editor's three export sizes: original, 1080p, 720p.
    for height in [0u32, 1080, 720] {
        let job = media::ExportJob { input: p.clone(), output: out.clone(), keep: vec![(0.5, 1.5), (2.5, 3.5)], volumes: vec![1.0, 1.0], height, bitrate_kbps: 10_000, captions: None };
        let (prog, cancel) = (std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicBool::new(false));
        let label = if height == 0 { "original".to_string() } else { format!("{height}p") };
        match media::export(&job, &prog, &cancel) {
            Ok(()) => match media::info(&out) {
                Ok(i) => println!("export ({label}): {:.2}s {}x{} audio_tracks={}", i.duration, i.width, i.height, i.audio_tracks),
                Err(e) => println!("export ({label}) written but unreadable: {e:#}"),
            },
            Err(e) => println!("export ({label}) failed: {e:#}"),
        }
    }
}

/// Captures raw stack return addresses with `RtlCaptureStackBackTrace` so
/// stripped release crash logs have real offsets (`luma+0x...`) to look up
/// in `luma.pdb`, instead of only `<unknown>` lines from `std::backtrace`.
fn capture_stack(base: usize, size: u32) -> String {
    use std::fmt::Write;
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let mut frames = [std::ptr::null_mut(); 64];
    let n = unsafe { RtlCaptureStackBackTrace(1, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    let end = base.saturating_add(size as usize);
    let mut out = String::new();
    for (i, &p) in frames[..n].iter().enumerate() {
        let addr = p as usize;
        if base != 0 && addr >= base && (size == 0 || addr < end) {
            let _ = writeln!(out, "  {i:2}: {addr:#x} (luma+{:#x})", addr - base);
        } else {
            let _ = writeln!(out, "  {i:2}: {addr:#x}");
        }
    }
    out
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        // Log luma.exe's ASLR load base, image size, and raw stack addresses
        // so crashes from a stripped release build can be looked up in luma.pdb.
        let (base, size) = unsafe {
            use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows_sys::Win32::System::ProcessStatus::{GetModuleInformation, MODULEINFO};
            use windows_sys::Win32::System::Threading::GetCurrentProcess;
            let hmod = GetModuleHandleW(std::ptr::null());
            let mut mi: MODULEINFO = std::mem::zeroed();
            let size = if !hmod.is_null() && GetModuleInformation(GetCurrentProcess(), hmod, &mut mi, std::mem::size_of::<MODULEINFO>() as u32) != 0 {
                mi.SizeOfImage
            } else {
                0
            };
            (hmod as usize, size)
        };
        let where_ = if size > 0 { format!("base {base:#x}, size {size:#x}") } else { format!("base {base:#x}") };
        let frames = capture_stack(base, size);
        let has_pdb = std::env::current_exe().ok().is_some_and(|e| e.with_extension("pdb").exists());
        let extra = if has_pdb { format!("{}", std::backtrace::Backtrace::force_capture()) } else { String::new() };
        paths::log(format!("Luma v{} ({where_}) crashed: {info}\n{frames}{extra}", env!("CARGO_PKG_VERSION")));
    }));
    let args: Vec<String> = std::env::args().collect();
    // Release signing (for publishing updates): `--new-release-key <key file>` once,
    // then `--sign-release <key file> <files…>` for each release. Output goes to <key file>.txt.
    if args.get(1).map(|s| s.as_str()) == Some("--new-release-key") {
        let key = std::path::PathBuf::from(args.get(2).cloned().unwrap_or_default());
        let out = match updater::new_key(&key) {
            Ok(public) => format!("[{public}]\n"),
            Err(e) => format!("error: {e:#}"),
        };
        let _ = std::fs::write(key.with_extension("pub.txt"), out);
        return;
    }
    if args.get(1).map(|s| s.as_str()) == Some("--encrypt-release-key") {
        let key = std::path::PathBuf::from(args.get(2).cloned().unwrap_or_default());
        let r = updater::encrypt_key(&key);
        let _ = std::fs::write(key.with_extension("encrypt.txt"), format!("{r:?}"));
        return;
    }
    if args.get(1).map(|s| s.as_str()) == Some("--sign-release") {
        let key = std::path::PathBuf::from(args.get(2).cloned().unwrap_or_default());
        let files: Vec<std::path::PathBuf> = args.iter().skip(3).map(std::path::PathBuf::from).collect();
        let r = updater::sign_files(&key, &files);
        let _ = std::fs::write(key.with_extension("sign.txt"), format!("{r:?}"));
        return;
    }
    // Luma-Setup.exe (or `--install`): install Luma for this user; `--uninstall` removes it.
    if args.get(1).map(|s| s.as_str()) == Some("--uninstall") {
        installer::uninstall();
        return;
    }
    if installer::wanted(&args) {
        installer::install();
        return;
    }
    // `luma --extract-hook <out.txt>`: writes the built-in overlay DLL out, as the in-game overlay would.
    if args.get(1).map(|s| s.as_str()) == Some("--extract-hook") {
        let r = overlay::hook_dll_path();
        let _ = std::fs::write(args.get(2).cloned().unwrap_or_else(|| "hook.txt".into()), format!("{r:?}"));
        return;
    }
    // The captions' speech helper, started by Luma itself (see captions/hear.rs).
    if args.get(1).map(|s| s.as_str()) == Some("--hear") {
        captions::hear::helper(&args[2..]);
        return;
    }
    // `luma --captions-test <clip> <folder> <tracks: voices, or like 0,3> [language]`: a
    // clip's captions as clip.srt, and drawn into clip.mp4.
    if args.get(1).map(|s| s.as_str()) == Some("--captions-test") && args.len() > 4 {
        let dir = std::path::PathBuf::from(&args[3]);
        let r = captions::test_clip(args[2].as_ref(), &dir, &args[4], args.get(5).map_or("en", |s| s));
        let _ = std::fs::write(dir.join("result.txt"), r.unwrap_or_else(|e| format!("failed: {e:#}")));
        return;
    }
    if args.get(1).map(|s| s.as_str()) == Some("--record-test") {
        record_test(&args);
        return;
    }
    // `luma --overlay-test [corner 0-3] [a game's process id] [inject]`: the notices of a clip
    // being saved, for a look at them (over that game; drawn inside it).
    if args.get(1).map(|s| s.as_str()) == Some("--overlay-test") {
        let pid: u32 = args.get(3).and_then(|a| a.parse().ok()).unwrap_or(0);
        overlay::GAME_PID.store(pid, std::sync::atomic::Ordering::Relaxed);
        let inject = args.get(4).is_some_and(|a| a == "inject");
        let o = overlay::Overlay::start(!inject, args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1));
        if inject {
            println!("{:?}", overlay::inject(pid));
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        o.clip("Clip Saved", "Test", "2:30");
        std::thread::sleep(std::time::Duration::from_millis(5000));
        return;
    }
    // `luma --mux-bench <clip.mp4> <folder>`: writes a clip again as if it were in the buffer, timed.
    if args.get(1).map(|s| s.as_str()) == Some("--mux-bench") {
        capture::mf::init_thread();
        let (Some(from), Some(dir)) = (args.get(2), args.get(3)) else { return };
        match capture::mux::read_mp4(std::path::Path::new(from)) {
            Ok(clip) => {
                let bytes: usize = clip.video.1.iter().chain(clip.audio.iter().flat_map(|a| &a.1)).map(|p| p.data.len()).sum();
                println!("{:.1} s, {} pictures, {} sounds, {:.0} MB", clip.duration as f64 / 1e7, clip.video.1.len(), clip.audio.iter().map(|a| a.1.len()).sum::<usize>(), bytes as f64 / 1e6);
                let t = std::time::Instant::now();
                let r = capture::mux::write_by_windows(&std::path::Path::new(dir).join("windows.mp4"), &clip);
                println!("{r:?} in {:.0} ms by Windows", t.elapsed().as_secs_f64() * 1000.0);
                for i in 0..3 {
                    let t = std::time::Instant::now();
                    let r = capture::mux::write_mp4(&std::path::Path::new(dir).join(format!("bench{i}.mp4")), &clip);
                    println!("{r:?} in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
                }
            }
            Err(e) => println!("{e:#}"),
        }
        return;
    }
    // `luma --medal-get <api path> <out.json>`: saves one Medal API reply (signed in) for debugging.
    if args.get(1).map(|s| s.as_str()) == Some("--medal-get") {
        let c = medal::Client::new();
        let r = c.get(args.get(2).map(|s| s.as_str()).unwrap_or("users/@me"));
        let text = match r {
            Ok(v) => serde_json::to_string_pretty(&v).unwrap_or_default(),
            Err(e) => format!("error: {e:#}"),
        };
        let _ = std::fs::write(args.get(3).cloned().unwrap_or_else(|| "medal.json".into()), text);
        return;
    }
    // `luma --stream-audio-test <url> <from secs> <out.txt>`: streams a clip's sound for 3 s and
    // writes how much arrived (checks Medal-tab playback without speakers).
    if args.get(1).map(|s| s.as_str()) == Some("--stream-audio-test") {
        let url = args.get(2).cloned().unwrap_or_default();
        let from: f64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0.0);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let t0 = std::time::Instant::now();
        let (mut first_ts, mut secs, mut first_at, mut peak) = (None, 0.0f64, None, 0f32);
        let r = media::stream_audio(&url, from, &stop, |ts, s| {
            first_ts.get_or_insert(ts);
            first_at.get_or_insert(t0.elapsed().as_secs_f64());
            secs += s.len() as f64 / 2.0 / 48_000.0;
            peak = s.iter().fold(peak, |p, v| p.max(v.abs()));
            t0.elapsed().as_secs_f64() < 3.0
        });
        let _ = std::fs::write(
            args.get(4).cloned().unwrap_or_else(|| "stream-test.txt".into()),
            format!("result {r:?}; first sound after {first_at:?} s at clip time {first_ts:?}; {secs:.1} s of sound in 3 s; loudest {peak:.3}"),
        );
        return;
    }
    // `luma --medal-mark <notification id|all> <read|clicked> <out.txt>`: sets notification state on Medal (debugging).
    if args.get(1).map(|s| s.as_str()) == Some("--medal-mark") {
        let c = medal::Client::new();
        let id = args.get(2).cloned().unwrap_or_default();
        let state = args.get(3).cloned().unwrap_or_else(|| "read".into());
        let ids = vec![id.clone()];
        let r = c.mark_notifications(if id == "all" { None } else { Some(&ids) }, &state);
        let _ = std::fs::write(args.get(4).cloned().unwrap_or_else(|| "medal-mark.txt".into()), format!("{r:?}"));
        return;
    }
    // `luma --medal-sync-test`: reads Medal's library and adds Luma's clips to it
    // (use LUMA_MEDAL_DB=<copy> to try it on a copy), printing what happened.
    if args.get(1).map(|s| s.as_str()) == Some("--medal-sync-test") {
        capture::mf::init_thread();
        println!("db: {:?}", medal_local::db_path());
        match medal_local::read_clips() {
            Ok(list) => {
                println!("medal clips with files: {}", list.len());
                for m in list.iter().take(3) {
                    println!("  {} | {} | {:.1}s | thumb {} | fav {} | remote {:?}", m.game, m.path.display(), m.duration, m.thumbnail.is_some(), m.favorite, m.remote_id);
                }
            }
            Err(e) => println!("read failed: {e:#}"),
        }
        let mut lib = library::Library::load();
        lib.rescan(std::path::Path::new(settings::load().clips_dir()));
        let mine: Vec<library::Clip> = lib.clips.iter().filter(|c| c.own()).cloned().collect();
        println!("clips folder: {} ({} clips in the library)", settings::load().clips_dir(), lib.clips.len());
        println!("luma clips: {}", mine.len());
        match medal_local::add_clips(&mine) {
            Ok((n, _)) => println!("added to medal: {n}"),
            Err(e) => println!("add failed: {e:#}"),
        }
        match medal_local::add_clips(&mine) {
            Ok((n, _)) => println!("added again (should be 0): {n}"),
            Err(e) => println!("add again failed: {e:#}"),
        }
        println!("luma clips in medal: {}", medal_local::luma_clip_count());
        return;
    }
    // `luma --medal-tags <out.txt>`: every tag list in Medal's library (where
    // Medal keeps tagged people, and in what shape).
    if args.get(1).map(|s| s.as_str()) == Some("--medal-tags") {
        let text = match medal_local::tag_fields() {
            Ok(lines) if lines.is_empty() => "no tag lists in Medal's library".to_string(),
            Ok(lines) => lines.join("\n"),
            Err(e) => format!("error: {e:#}"),
        };
        let _ = std::fs::write(args.get(2).cloned().unwrap_or_else(|| "medal-tags.txt".into()), format!("db: {:?}\n{text}\n", medal_local::db_path()));
        return;
    }
    // `luma --medal-prune-test`: takes rows for Luma clips whose file is gone
    // out of Medal's library (use LUMA_MEDAL_DB=<copy> to try it on a copy).
    if args.get(1).map(|s| s.as_str()) == Some("--medal-prune-test") {
        println!("db: {:?}", medal_local::db_path());
        for p in medal_local::luma_clip_paths().unwrap_or_default() {
            println!("  {} {}", if p.exists() { "ok     " } else { "MISSING" }, p.display());
        }
        println!("luma clips in medal before: {}", medal_local::luma_clip_count());
        match medal_local::prune_missing() {
            Ok(n) => println!("removed: {n}"),
            Err(e) => println!("prune failed: {e:#}"),
        }
        println!("luma clips in medal after: {}", medal_local::luma_clip_count());
        return;
    }
    // Lists the games Luma can find through Steam / Epic install folders.
    // `luma --scan-folder <folder>`: what adding it in Settings would show.
    if args.get(1).map(|s| s.as_str()) == Some("--scan-folder") {
        capture::mf::init_thread();
        let t = std::time::Instant::now();
        let found = folders::scan(&args[2..], std::path::Path::new(settings::load().clips_dir()));
        let ms = t.elapsed().as_millis();
        for c in found.iter().flat_map(|s| &s.clips) {
            println!("{}	{}	{}	{:.1}s	{}", c.game, ui::date(c.created), if c.screenshot { "screenshot" } else { "video" }, media::info(&c.path).map(|i| i.duration).unwrap_or(0.0), c.path.display());
        }
        println!("{} files in {ms} ms", found.iter().map(|s| s.clips.len()).sum::<usize>());
        return;
    }
    if args.get(1).map(|s| s.as_str()) == Some("--installed-games") {
        for g in launchers::installed().iter() {
            println!("{}	{}", g.name, g.dir);
        }
        let t = std::time::Instant::now();
        let list = launchers::scan_this_pc();
        println!("--- Settings > Games lists ({} ms):", t.elapsed().as_millis());
        for n in list.iter() {
            println!("{n}");
        }
        let t = std::time::Instant::now();
        let exes = launchers::exes_on_this_pc();
        println!("--- Their .exe files ({} ms):", t.elapsed().as_millis());
        for (n, exes) in exes {
            println!("{n}	fullscreen optimizations {}	{}", if exes.iter().any(|e| fso::is_off(e)) { "off" } else { "on" }, exes.join("	"));
        }
        return;
    }
    // `luma --audio-levels <clip>`: each audio track's name (as stored) and how
    // loud it is, to check which sound went into which track.
    if args.get(1).map(|s| s.as_str()) == Some("--audio-levels") {
        let p = std::path::PathBuf::from(args.get(2).cloned().unwrap_or_default());
        let names = media::audio_track_names(&p);
        match media::read_audio(&p) {
            Ok(tracks) => {
                println!("{} audio track(s)", tracks.len());
                for (k, t) in tracks.iter().enumerate() {
                    let peak = t.iter().map(|s| s[0].unsigned_abs().max(s[1].unsigned_abs())).max().unwrap_or(0);
                    let rms = (t.iter().map(|s| (s[0] as f64).powi(2)).sum::<f64>() / t.len().max(1) as f64).sqrt();
                    println!("  track {k}: name {:?}, {:.1}s, peak {peak}, rms {rms:.0}", names.get(k).cloned().unwrap_or_default(), t.len() as f64 / 48_000.0);
                }
            }
            Err(e) => println!("read failed: {e:#}"),
        }
        return;
    }
    if args.get(1).map(|s| s.as_str()) == Some("--discord-copy-test") {
        if let Some(p) = args.get(2) {
            ui::discord_copy_self_test(std::path::Path::new(p), args.get(3).is_some_and(|a| a == "nitro"));
        }
        return;
    }
    if args.get(1).map(|s| s.as_str()) == Some("--probe") {
        probe(&args);
        return;
    }
    // Reads the audio of every clip Medal knows about; lists the ones that fail or are silent.
    if args.get(1).map(|s| s.as_str()) == Some("--audio-scan") {
        let clips = medal_local::read_clips().unwrap_or_default();
        let (mut ok, mut bad) = (0, 0);
        for c in &clips {
            if !c.path.exists() {
                continue;
            }
            match media::read_audio(&c.path) {
                Ok(t) if t.iter().any(|t| !t.is_empty()) => ok += 1,
                Ok(t) => {
                    bad += 1;
                    println!("no audio ({} tracks): {}", t.len(), c.path.display());
                }
                Err(e) => {
                    bad += 1;
                    println!("failed: {}: {e:#}", c.path.display());
                }
            }
        }
        println!("{ok} clips with audio, {bad} without");
        return;
    }
    let boot_settings = settings::load();
    // "Always run as administrator": ask Windows to start an elevated copy.
    if boot_settings.app.run_as_admin && !system::is_elevated() && !args.iter().any(|a| a == "--no-elevate") {
        let rest: Vec<String> = args.iter().skip(1).cloned().chain(["--no-elevate".to_string()]).collect();
        if system::relaunch_as_admin(&rest) {
            return;
        }
    }
    // Updates: tidy up after one, and install a downloaded one before starting.
    updater::cleanup();
    if boot_settings.app.auto_update && !args.iter().any(|a| a == "--updated") {
        if let Some((v, dir)) = updater::staged() {
            let rest: Vec<String> = args.iter().skip(1).cloned().collect();
            match updater::apply(&dir, &rest) {
                Ok(()) => return, // the new Luma is starting
                Err(e) => paths::log(format!("couldn't install update {}: {e:#}", updater::version_string(v))),
            }
        }
    }
    let sign_in = updater::is_test_build() && args.iter().any(|a| a == "--sign-in-page");
    SIGN_IN_PAGE.store(sign_in, std::sync::atomic::Ordering::Relaxed);
    let look = sign_in || paths::first_start_dir().is_some();
    LOOK.store(look, std::sync::atomic::Ordering::Relaxed);
    if !look && !single_instance_after(args.iter().any(|a| a == "--updated" || a == "--restarted")) {
        return;
    }
    installer::refresh_version();
    installer::set_app_id();
    // (Not left to the window: starting minimized, there may be none for hours.)
    let app = &boot_settings.app;
    ui::theme::set_custom(&app.custom_theme);
    ui::theme::set_theme(&app.theme, false);
    installer::theme_shortcuts(ui::mark::Colors::picked());
    discord::start();
    let hidden = args.iter().any(|a| a == "--minimized");
    Application::new().with_assets(ui::icons::Icons).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        text_area::bind_keys(cx);
        // Inter Tight (SIL Open Font License, assets/fonts/OFL.txt), built into the exe.
        let fonts: Vec<std::borrow::Cow<'static, [u8]>> = vec![
            std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/InterTight-Regular.ttf")),
            std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/InterTight-Medium.ttf")),
            std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/InterTight-SemiBold.ttf")),
            std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/InterTight-Bold.ttf")),
            std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/InterTight-ExtraBold.ttf")),
        ];
        if let Err(e) = cx.text_system().add_fonts(fonts) {
            paths::log(format!("couldn't load Inter Tight: {e:#}"));
        }
        // Luma's window closes when it goes to the tray (freeing what only the
        // window needs) and a new one opens when it's shown again, so the app
        // keeps running with no window; it quits itself (below, or from the tray).
        gpui::KEEP_RUNNING_WITHOUT_WINDOWS.store(true, std::sync::atomic::Ordering::Relaxed);
        ui::open_main_window(cx, hidden);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() && !ui::in_tray(cx) {
                cx.quit();
            }
        })
        .detach();
        if !hidden {
            cx.activate(true);
        }
    });
}
