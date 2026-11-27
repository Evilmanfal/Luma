# Reel (placeholder name)

> **Pre-release.** Things will change and break. Download `reel.exe` and
> `reel_hook.dll` from the latest release and keep them in the same folder.

A lightweight game clipping app for Windows, written in Rust with GPUI.
It keeps the last seconds of your game in a replay buffer, and a hotkey or a
game event saves them as a clip. It has no ads, no Discover tab, no Quests
and no Premium.

Reel isn't made by or affiliated with Medal. Its Medal features use Medal's
private API with your own account, which can break whenever Medal changes it.

## What it does

- **Replay buffer:** Windows Graphics Capture records the monitor or the game
  window. The GPU scales it and converts its colours, and the GPU's H.264
  encoder (NVENC, AMF or QuickSync through Media Foundation) encodes it. If
  there's no GPU encoder, Windows' software encoder is used instead.
- **Audio:** game/system sound and the microphone are recorded as separate
  AAC tracks. Each has its own volume, and the mic can use push-to-talk.
- **Saving clips:** a clip is copied out of the buffer and written to MP4
  without re-encoding, so saving is instant. Screenshots work the same way.
- **Hotkeys:** save clip, save long clip, screenshot, start/stop recording and
  "teach". They work while a full-screen game has focus, and mouse side
  buttons can be used too.
- **Auto-clip:**
  - League of Legends: Riot's Live Client Data API.
  - Counter-Strike 2 and Dota 2: Valve's Game State Integration. Reel writes
    the config file for you.
  - Other games (Valorant, Fortnite, Apex, Overwatch): Reel reads the screen
    and learns what the kill notice looks like from a few examples you teach
    it.
  - Events that happen close together become one clip.
- **Library:** clips grouped by game, plus favorites, search, rename, copy
  (paste straight into Discord), show in Explorer, and delete (to the Recycle
  Bin).
- **Editor:** play a clip with sound, trim the start and end, cut sections
  out, set each track's volume, save a frame as a screenshot, and export at
  the original size, 1080p or 720p.
- **Overlay:** a "Clip saved" notice appears in a click-through window that
  never takes focus. You can also turn on an in-game DirectX 11 overlay
  (`reel_hook.dll`). It's only loaded into games you tick, never into games
  with anti-cheat, and never while an anti-cheat process is running.
- **Medal:**
  - Sign in with Google, Discord, Steam, Riot, Xbox, Twitch and the rest of
    Medal's options: Reel opens Medal's page in your browser and comes back
    once you're signed in. Email and password (with authenticator 2FA) work
    too. Only the session is kept, in Windows Credential Manager.
  - See clips from people you follow, your own uploads, friends and
    notifications.
  - Like, comment and upload, including automatic uploads.
- **Settings like Medal's:** recorder, quality presets, codec (H.264, HEVC,
  AV1), graphics card, screen recording and full-length recordings, hotkeys,
  audio (devices, game audio only, noise suppression, noise gate, mono mic,
  push-to-talk, separate or mixed tracks), sound alerts, per-game settings,
  storage limit and file names, upload privacy, voice clipping ("clip that",
  offline), and Windows options. Medal's Premium, Cloud, quests and ads are
  left out.
- **Background:** a tray icon, close-to-tray, start with Windows, a single
  instance only, and a log at `%LOCALAPPDATA%\Reel\reel.log`.

## Building

```powershell
./build.ps1 build -Release           # target\release\reel.exe + reel_hook.dll
./build.ps1 build -Release -Low      # same, at low priority (while gaming)
./build.ps1 test                     # unit tests
```

`reel.exe --record-test 5 <folder>` records the main monitor for 5 seconds
with no window and saves one clip. It's a quick check of the encoder.

## Not done yet / not verified

- Clip uploads to Medal follow what Medal's app does: get a signed Google
  Cloud Storage URL, then PUT the file. The exact requests still need checking
  against the real app.
- Passkey 2FA for Medal isn't supported yet (authenticator codes are).
- HEVC clips need Microsoft's "HEVC Video Extensions" to play and edit inside
  Reel and Windows.
- Medal chat (chat-api.medal.tv) isn't in yet.
- Screen-reading auto-clip has to be taught for each game, and its accuracy
  depends on the examples it's given.
- The in-game overlay only supports DirectX 11. DX12 and Vulkan games get the
  notice window instead.
- "Game audio only" and voice clipping haven't been tried in a real match
  yet.

## License

MIT. Reel isn't made by or affiliated with Medal; "Medal" is their name and
trademark, used here only to say what Reel works with.
