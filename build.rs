// Embeds the Luma icon (resource ID 1, which GPUI uses for the window and
// taskbar) and the app's name in the exe.
fn main() {
    println!("cargo:rerun-if-changed=assets/luma.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/luma.ico", "1");
        res.set("FileDescription", "Luma");
        res.set("ProductName", "Luma");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the icon: {e}");
        }
    }
}
