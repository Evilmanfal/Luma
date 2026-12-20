# [Luma](https://evilmanfal.github.io/Luma/)
<p align="center">
  <img src="assets/luma.png" width="96" alt="Luma's icon: the replay ring">
</p>


A game clipping app for Windows, written in Rust.

To install Luma, download `Luma-Setup.exe` (installs it) or `luma.exe` (runs
from anywhere) from the latest release.

## Features

- Records with your GPU's encoder (NVENC, AMF or QuickSync), with game audio
  and mic on separate tracks.
- Has a library and an editor: trim, cut, set track volumes, and export at
  1080p or 720p.
- Makes captions for clips on your own PC, from your mic and your friends'
  voices. You can edit them, and they're drawn into exports. The first use
  downloads a speech model (181 MB).
- Sorts clips into your own groups for extra organization over your library . Press `?` to see every shortcut.
- Comes in 13 themes and a theme creator to customize the app to your heart’s content.
- Works with Medal: sign in, browse, like, comment and upload. Clips from the
  Medal app show up in Luma, and Luma's clips show up in Medal.

> [!NOTE]
> **Captions are still a work in progress.** Their accuracy isn't perfect yet:
> expect some wrong or missing words, mostly with mumbling, shouting, loud game
> sound or people talking over each other. Check them before you share a clip.

Luma is not made by or affiliated with Medal. Its Medal features use Medal's
private API with your own account, so they can break when Medal changes it.


## Building

```powershell
./build.ps1 build -Release   # target\release\luma.exe
./build.ps1 test             # unit tests
cargo test write_icons -- --ignored  # remakes assets/luma.ico and luma.png from the mark
```

## License

MIT. The Inter Tight font in `assets/fonts` uses the SIL Open Font License 1.1.
Captions use whisper.cpp and OpenAI's Whisper model, both MIT.
"Medal" is Medal's trademark.
