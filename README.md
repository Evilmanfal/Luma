# Luma

<img src="assets/luma.png" width="96" alt="Luma's icon: a sparkle star">

Luma is a game clipping app for Windows, written in Rust with GPUI. It keeps
the last few seconds of your game in a buffer. Press a hotkey, or let a game
event like a kill do it, and those seconds are saved as a clip. It has no ads,
no quests and no Premium.

Luma is in pre-release, so expect things to change and break. To install it,
download `luma.exe` from the latest release and run it. It updates itself.

## Features

- Records with your GPU's encoder (NVENC, AMF or QuickSync), with game audio
  and mic on separate tracks.
- Saves clips instantly, without re-encoding.
- Clips League of Legends, CS2 and Dota 2 automatically from their game data.
  For other games, you show it a few examples of the kill notice.
- Has a library and an editor: trim, cut, set track volumes, and export at
  1080p or 720p.
- Works with Medal: sign in, browse, like, comment and upload. Clips from the
  Medal app show up in Luma, and Luma's clips show up in Medal.

Luma is not made by or affiliated with Medal. Its Medal features use Medal's
private API with your own account, so they can break when Medal changes it.

Luma was called Reel until v0.2.0. On first start it moves Reel's settings,
library and Medal sign-in over.

## Building

```powershell
./build.ps1 build -Release   # target\release\luma.exe
./build.ps1 test             # unit tests
```

## Known gaps

Medal uploads and passkey 2FA are not finished. The in-game overlay supports
DirectX 11 only. HEVC clips need Microsoft's HEVC Video Extensions to play.

## License

MIT. The Inter Tight font in `assets/fonts` uses the SIL Open Font License 1.1.
"Medal" is Medal's trademark.
