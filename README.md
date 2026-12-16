# Luma

<img src="assets/luma.png" width="96" alt="Luma's icon: the replay ring">

A game clipping app for Windows, written in Rust.

Luma is in pre-release, so expect things to change and break. To install it,
download `luma.exe` from the latest release and run it.

## Features

- Records with your GPU's encoder (NVENC, AMF or QuickSync), with game audio
  and mic on separate tracks.
- Has a library and an editor: trim, cut, set track volumes, and export at
  1080p or 720p.
- Sorts clips into your own groups, and lets you drag clips straight into
  Discord, a browser or a folder. Press `?` to see every shortcut.
- Comes in 13 themes. Cyberpunk, Samurai, Anime and Noir also put their own
  symbol in Luma's logo, in the app and on the taskbar.
- Works with Medal: sign in, browse, like, comment and upload. Clips from the
  Medal app show up in Luma, and Luma's clips show up in Medal.

Luma is not made by or affiliated with Medal. Its Medal features use Medal's
private API with your own account, so they can break when Medal changes it.

## Roadmap
- ~~Fledged out social features such as tagging friends in clips,~~ clips you're in, etc. - ETA: Soon
- ~~Auto-clipping~~ - Working on this, but a lot of work required per game, might not ship.
## Building

```powershell
./build.ps1 build -Release   # target\release\luma.exe
./build.ps1 test             # unit tests
cargo test write_icons -- --ignored  # remakes assets/luma.ico and luma.png from the mark
```

## License

MIT. The Inter Tight font in `assets/fonts` uses the SIL Open Font License 1.1.
"Medal" is Medal's trademark.
