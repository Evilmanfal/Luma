#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Reel (placeholder name): a lightweight game clipping app. A replay
//! buffer records the last seconds of gameplay with the GPU's encoder;
//! a hotkey or a game event saves them as a clip. Clips can be edited and
//! shared, and uploaded to a Medal account.

mod capture;
mod events;
mod games;
mod hotkeys;
mod library;
mod media;
mod medal;
mod overlay;
mod paths;
mod settings;
mod sounds;
mod system;
mod text_input;
mod tray;
mod ui;
mod voice;
mod win;

use gpui::{px, size, App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions};

/// Only one Reel at a time (two would fight over the encoder and hotkeys).
fn single_instance() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = win::wide("Local\\ReelSingleInstance");
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        !h.is_null() && GetLastError() != ERROR_ALREADY_EXISTS
    }
}

fn record_test(args: &[String]) {
    // `reel --record-test <seconds> <folder>`: records the main monitor with
    // no window, saves one clip, prints what happened.
    let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(5);
    let dir = std::path::PathBuf::from(args.get(3).cloned().unwrap_or_else(|| ".".into()));
    let s = settings::load();
    let (rec, rx) = capture::Recorder::new(&s.audio);
    rec.start(&capture::StartConfig { rec: s.recording.clone(), audio: s.audio.clone(), source: capture::d3d::Source::PrimaryMonitor, game: "Test".into(), game_pid: None, keep_secs: secs as u32 + 5 });
    std::thread::sleep(std::time::Duration::from_secs(secs));
    rec.save_clip(dir, capture::ClipRequest { game: "Test".into(), before: secs as u32, trigger: "test".into(), ..Default::default() });
    while let Ok(ev) = rx.recv_blocking() {
        println!("{ev:?}");
        if matches!(ev, capture::RecorderEvent::ClipSaved { .. } | capture::RecorderEvent::Error(_)) {
            break;
        }
    }
    println!("buffer bytes {}", rec.ring.lock().memory_bytes());
    rec.stop();
}

/// `reel --probe <clip>`: reads a clip back the way the library and editor do,
/// and exports a trimmed copy, printing what it finds.
fn probe(args: &[String]) {
    let Some(p) = args.get(2).map(std::path::PathBuf::from) else { return };
    capture::mf::init_thread();
    match media::info(&p) {
        Ok(i) => println!("info: {:.2}s {}x{} {:.2}fps audio_tracks={}", i.duration, i.width, i.height, i.fps, i.audio_tracks),
        Err(e) => println!("info failed: {e:#}"),
    }
    match media::FrameReader::open(&p) {
        Ok(r) => {
            let (mut n, mut first, mut last) = (0, None, 0.0);
            let mut keep = None;
            while let Ok(Some(f)) = r.next() {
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
            println!("frames: {n} decoded, first {:?} last {last:.3}", first);
            if let Some(f) = keep {
                let mean: f64 = f.bgra.iter().step_by(97).map(|&b| b as f64).sum::<f64>() / (f.bgra.len() / 97) as f64;
                println!("frame 30: {}x{} mean byte {mean:.1}", f.width, f.height);
                let _ = media::save_frame(&f, &p.with_extension("frame30.png"));
            }
        }
        Err(e) => println!("frames failed: {e:#}"),
    }
    match media::thumbnail(&p, false) {
        Ok(t) => println!("thumbnail: {}", t.display()),
        Err(e) => println!("thumbnail failed: {e:#}"),
    }
    match media::read_audio(&p) {
        Ok(tracks) => {
            for (i, t) in tracks.iter().enumerate() {
                let peak = t.iter().map(|s| s[0].abs().max(s[1].abs())).fold(0.0f32, f32::max);
                println!("audio track {i}: {:.2}s peak {peak:.3}", t.len() as f64 / 48_000.0);
            }
        }
        Err(e) => println!("audio failed: {e:#}"),
    }
    let out = p.with_extension("export.mp4");
    let job = media::ExportJob { input: p.clone(), output: out.clone(), keep: vec![(0.5, 1.5), (2.5, 3.5)], volumes: vec![1.0, 1.0], height: 720, bitrate_mbps: 10 };
    let (prog, cancel) = (std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicBool::new(false));
    match media::export(&job, &prog, &cancel) {
        Ok(()) => match media::info(&out) {
            Ok(i) => println!("export: {:.2}s {}x{} audio_tracks={}", i.duration, i.width, i.height, i.audio_tracks),
            Err(e) => println!("export written but unreadable: {e:#}"),
        },
        Err(e) => println!("export failed: {e:#}"),
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("Reel v{} crashed: {info}\n{}", env!("CARGO_PKG_VERSION"), std::backtrace::Backtrace::force_capture());
        paths::log(msg);
    }));
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("--record-test") {
        record_test(&args);
        return;
    }
    // `reel --medal-get <api path> <out.json>`: saves one Medal API reply (signed in) for debugging.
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
    if args.get(1).map(|s| s.as_str()) == Some("--probe") {
        probe(&args);
        return;
    }
    // "Always run as administrator": ask Windows to start an elevated copy.
    if settings::load().app.run_as_admin && !system::is_elevated() && !args.iter().any(|a| a == "--no-elevate") {
        let rest: Vec<String> = args.iter().skip(1).cloned().collect();
        if system::relaunch_as_admin(&format!("{} --no-elevate", rest.join(" "))) {
            return;
        }
    }
    if !single_instance() {
        return;
    }
    let hidden = args.iter().any(|a| a == "--minimized");
    Application::new().run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1320.), px(880.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some("Reel".into()), ..Default::default() }),
                window_min_size: Some(size(px(1000.), px(620.))),
                show: !hidden,
                focus: !hidden,
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| ui::AppView::new(window, cx, hidden));
                let v = view.clone();
                window.on_window_should_close(cx, move |_, cx| v.update(cx, |this, _| this.on_close()));
                view
            },
        )
        .expect("open window");
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        if !hidden {
            cx.activate(true);
        }
    });
}
