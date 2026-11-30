# Luma

<img src="assets/luma.png" width="96" alt="Luma's icon: a sparkle star">

> **Pre-release.** Things will change and break. Download `luma.exe` from the
> latest release and run it. That's the whole app, and it updates itself.

A lightweight game clipping app for Windows, written in Rust with GPUI.
It keeps the last seconds of your game in a replay buffer, and a hotkey or a
game event saves them as a clip. It has no ads, no Discover tab, no Quests
and no Premium.

Luma isn't made by or affiliated with Medal. Its Medal features use Medal's
private API with your own account, which can break whenever Medal changes it.

Luma was called Reel until v0.2.0. On first start it moves Reel's settings,
library and Medal sign-in over by itself.

## What it does

- **Replay buffer:** Windows Graphics Capture records the monitor or the game
  window. The GPU scales it and converts its colours, and the GPU's encoder
  (NVENC, AMF or QuickSync through Media Foundation; H.264, HEVC or AV1)
  encodes it. If there's no GPU encoder, Windows' software encoder is used.
- **Audio:** game/system sound and the microphone are recorded as separate
  AAC tracks. Each has its own volume, and the mic can use push-to-talk.
- **Saving clips:** a clip is copied out of the buffer and written to MP4
  without re-encoding, so saving is instant. Screenshots work the same way.
- **Hotkeys:** save clip, bookmark, screenshot, full-length recording,
  recording on/off and "teach". They work while a full-screen game has focus,
  and mouse side buttons can be used too.
- **Auto-clip:**
  - League of Legends: Riot's Live Client Data API.
  - Counter-Strike 2 and Dota 2: Valve's Game State Integration. Luma writes
    the config file for you.
  - Other games (Valorant, Fortnite, Apex, Overwatch): Luma reads the screen
    and learns what the kill notice looks like from a few examples you teach
    it.
  - Events that happen close together become one clip.
- **Library:** clips grouped by game, plus favourites (a star on every
  thumbnail), search, rename, copy (paste straight into Discord), show in
  Explorer, and delete (to the Recycle Bin). A scroll slider and middle-mouse
  autoscroll get through big libraries, and only the rows on screen are drawn.
- **Medal's clips, both ways:** clips you recorded with the Medal app on this
  PC show up in Luma (with their audio tracks and highlights), and Luma's
  clips show up in Medal's library.
- **Editor:** play a clip with sound (click the video to play or pause, or
  go full screen), trim, cut sections out, set each track's volume with
  sliders, rename the clip in place, jump to highlights (kills, multi-kills,
  deaths) on the timeline, save a frame as a screenshot, and export at the
  original size, 1080p or 720p.
- **Overlay:** a "Clip saved" notice (thumbnail, length, what was saved)
  appears in a click-through window that never takes focus. Bookmarks show
  a small "Bookmarked" pill with the time in the recording. You can also turn on an in-game DirectX 11 overlay
  (`luma_hook.dll`, built into luma.exe and written to Luma's data folder
  when needed). It's only loaded into games you tick, never into games with
  anti-cheat, and never while an anti-cheat process is running.
- **Updates:** Luma checks its GitHub releases, downloads new versions in the
  background, verifies their Ed25519 signature, and installs them on restart.
- **Medal:**
  - Sign in with Google, Discord, Steam, Riot, Xbox, Twitch and the rest of
    Medal's options: Luma opens Medal's page in your browser and comes back
    once you're signed in. Email and password (with authenticator 2FA) work
    too. Only the session is kept, in Windows Credential Manager.
  - See clips from people you follow, your own uploads and friends, and a
    notifications dropdown like Medal's (pictures, clip thumbnails, Follow).
  - Like, comment and upload, including automatic uploads.
- **Settings like Medal's:** recorder, quality presets (with custom clip
  length and frame rate), codec, graphics card, screen recording and
  full-length recordings, hotkeys, audio (devices, volume sliders, game audio
  only, noise suppression, noise gate, mono mic, push-to-talk, separate or
  mixed tracks), sound alerts, per-game settings, storage limit and file
  names, upload privacy, voice clipping ("Luma clip that", offline), and
  Windows options. Medal's Premium, Cloud, quests and ads are left out.
- **Background:** a tray icon with a popover (what's recording, Save clip,
  Pause buffer, this session's clips, Open Luma, Quit), close-to-tray, start with Windows, a single
  instance only, and a log at `%LOCALAPPDATA%\Luma\luma.log`.

## Building

```powershell
./build.ps1 build -Release           # target\release\luma.exe (with the overlay DLL inside)
./build.ps1 build -Release -Low      # same, at low priority (while gaming)
./build.ps1 test                     # unit tests
```

`luma.exe --record-test 5 <folder>` records the main monitor for 5 seconds
with no window and saves one clip. It's a quick check of the encoder.

The icon is drawn by `assets/make_icon.py` (plain Python, no libraries).

## Not done yet / not verified

- Clip uploads to Medal follow what Medal's app does: get a signed Google
  Cloud Storage URL, then PUT the file. The exact requests still need checking
  against the real app.
- Passkey 2FA for Medal isn't supported yet (authenticator codes are).
- HEVC clips need Microsoft's "HEVC Video Extensions" to play and edit inside
  Luma and Windows.
- Medal chat (chat-api.medal.tv) isn't in yet.
- Highlights on the timeline come from Medal, which only adds them to some
  clips. Screen-reading auto-clip has to be taught for each game.
- The in-game overlay only supports DirectX 11. DX12 and Vulkan games get the
  notice window instead.
- "Game audio only" and voice clipping haven't been tried in a real match
  yet.

## License

MIT. The bundled Inter Tight font (`assets/fonts`) is under the SIL Open
Font License 1.1 (`assets/fonts/OFL.txt`). Luma isn't made by or affiliated
with Medal; "Medal" is their name and trademark, used here only to say what
Luma works with.
