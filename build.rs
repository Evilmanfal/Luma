// 1. Embeds the Luma icon (resource ID 1, which GPUI uses for the window and
//    taskbar) and the app's name in the exe.
// 2. Builds the in-game overlay (hook/, `luma_hook.dll`) first and puts it
//    inside luma.exe, so Luma is a single file to download. Luma writes the
//    DLL out to its data folder when the in-game overlay needs it.
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=assets/luma.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/luma.ico", "1");
        // Full publisher details (Explorer → Properties → Details). Antivirus
        // programs trust an exe with complete, honest details more than a bare one.
        res.set("FileDescription", "Luma - game clipping for Windows");
        res.set("ProductName", "Luma");
        res.set("CompanyName", "Evilmanfal");
        res.set("LegalCopyright", "Copyright (c) 2026 Evilmanfal");
        res.set("OriginalFilename", "luma.exe");
        res.set("InternalName", "luma");
        res.set("Comments", "Records and clips games. Source: https://github.com/Evilmanfal/Luma");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the icon: {e}");
        }
    }
    build_hook();
}

fn build_hook() {
    println!("cargo:rerun-if-changed=hook/src");
    println!("cargo:rerun-if-changed=hook/Cargo.toml");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let dll = out.join("luma_hook.dll");
    // Its own target folder, so it doesn't wait on the build that's running this.
    let target = out.join("hook-target");
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let triple = std::env::var("TARGET").unwrap_or_default();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut cmd = std::process::Command::new(cargo);
    cmd.args(["build", "--manifest-path", "hook/Cargo.toml", "--target-dir"]).arg(&target);
    if release {
        cmd.arg("--release");
    }
    if !triple.is_empty() {
        cmd.args(["--target", &triple]);
    }
    // Settings meant for the outer build only.
    for k in ["CARGO_TARGET_DIR", "CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS", "CARGO_MAKEFLAGS", "MAKEFLAGS", "MFLAGS"] {
        cmd.env_remove(k);
    }
    let ok = cmd.status().map(|s| s.success()).unwrap_or(false);
    let built = target.join(&triple).join(if release { "release" } else { "debug" }).join("luma_hook.dll");
    if ok && built.exists() {
        std::fs::copy(&built, &dll).expect("copy luma_hook.dll");
    } else {
        // Still build Luma; the in-game overlay will say it's missing.
        println!("cargo:warning=couldn't build the in-game overlay (luma_hook.dll); it won't be in this luma.exe");
        let _ = std::fs::write(&dll, []);
    }
}
