// Publisher details for luma_hook.dll (Explorer → Properties → Details), so the
// overlay DLL inside luma.exe says plainly what it is and who made it.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set("FileDescription", "Luma in-game overlay (DirectX 11)");
        res.set("ProductName", "Luma");
        res.set("CompanyName", "Evilmanfal");
        res.set("LegalCopyright", "Copyright (c) 2026 Evilmanfal");
        res.set("OriginalFilename", "luma_hook.dll");
        res.set("InternalName", "luma_hook");
        res.set("Comments", "Draws Luma's notices inside games without anti-cheat. Source: https://github.com/Evilmanfal/Luma");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the version info: {e}");
        }
    }
}
