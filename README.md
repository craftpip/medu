# MĒDU

A native Jellyfin music player for Linux and Windows, written in Rust with a
[Slint](https://slint.dev) interface. No web view, no Electron.

## Features

The layout and behaviour follow [Discrete](https://discrete.app/), the Jellyfin player for
Apple devices; `docs/DISCRETE-PARITY.md` lists every Discrete feature and its status here.

- Sidebar with Home, Library and Shortcuts, now-playing artwork, Force Offline and account
- Inspector with a compact player and the queue: History, Now Playing, Next Up
- Separate player window (Ctrl+P) with the queue; tray icon with playback menu
- Home shelves: Suggestions, New Releases, Recently Added, Try This Out, New Artists
- Gapless playback, 10-band equaliser, gain normalisation from Jellyfin's loudness data
- Insert into / Append to Queue, Play Station (instant mix), Similar Tracks, sleep timer
- Offline downloads of tracks, albums and playlists
- Copes with slow or flaky connections: buffers instead of stuttering, resumes dropped
  downloads where they stopped, and keeps finished tracks in a local cache
- Media keys and desktop media controls (MPRIS on Linux, SMTC on Windows)
- Auto / light / dark colour scheme and ten accent colours
- Reports playback to Jellyfin so play counts and history stay accurate

## Build

Linux needs a Rust toolchain plus the ALSA, fontconfig and Wayland/X11 development packages.

    cargo run --release            # run
    scripts/install-linux.sh       # install for the current user
    scripts/build-windows.sh       # cross-compile dist/MĒDU.exe

## Shortcuts

Playback keys work as on YouTube: Space or K play/pause · J / L back / forward 10 s ·
← / → 5 s · ↑ / ↓ volume · M mute · 0–9 jump to 0–90 % · Home restart · End or Shift+N next ·
Shift+P previous · F full screen · I player window · / search.

App: Ctrl+F search · Ctrl+R refresh · Ctrl+Shift+S queue · Ctrl+Shift+O Force Offline ·
Ctrl+[ / Ctrl+] back/forward · Ctrl+P player window · Ctrl+←/→ previous/next.

## Where things live

Settings and the sign-in token are in the user config directory (`~/.config/cadenza` on Linux,
`%APPDATA%\cadenza` on Windows), artwork and recently streamed tracks in the cache directory,
downloads in the data directory. Set `CADENZA_HOME` to keep everything in one folder.

## Layout

- `ui/` — Slint interface (`app.slint`, `views.slint`, `common.slint`); icons are from Lucide (ISC)
- `src/jellyfin.rs` — API client
- `src/audio/` — playback engine (symphonia decode → resample → EQ → cpal output)
- `src/playback.rs` — queue and player logic · `src/app.rs` — library and navigation ·
  `src/downloads.rs` — offline files

Formats decoded locally: FLAC, MP3, AAC/ALAC (M4A), Vorbis, WAV, AIFF. Anything else (e.g. Opus)
is transcoded by the server.

### MĒDU Echo on macOS

On macOS 13 or later, use **Stream sound** to send this Mac's system audio to
other Echo devices on your MĒDU Server. The existing quality, mono, and repeat
settings apply. No loopback audio driver is needed; microphone audio is not captured.

The setup guide appears only when a MĒDU Server with Echo is connected and you
choose to start streaming. Choose **Allow Audio Capture** and approve
the macOS recording prompt. If denied, use **Open System Settings** in the guide
to enable recording in **Privacy & Security**, then choose **Try Again**.
Permission may be attributed to the `medu-echo-capture` helper or the terminal
launching Medu. Capture requires an available display. Older macOS versions can
still receive Echo.

Building on macOS requires Xcode command line tools (`xcode-select --install`).
The build compiles and embeds the ScreenCaptureKit helper into Medu, so there is
no separate helper to install. Cross-compiling the macOS target requires an Apple
SDK and Swift toolchain.

To build the macOS app bundle, run `scripts/build-macos.sh`. It creates
`target/macos/MĒDU.app` with a signed executable and the Finder/Dock icon rendered
from Medu's existing waveform. Copy that bundle into Applications to install it.
