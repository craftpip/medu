# Discrete feature reference and parity

Cadenza follows the layout, behaviour and feature set of [Discrete](https://discrete.app/)
(a Jellyfin music player for iPhone, iPad and Mac) on Linux and Windows. This file records
what Discrete has, taken from its site and Mac screenshots (November 2026), and where
Cadenza stands on each point.

Status: ✅ done · 🟡 partly / different · ❌ not yet · ➖ not applicable on Linux/Windows

Cadenza does not use Discrete's name, icon or artwork; those belong to its author.

## Window layout (Mac app)

| Discrete | Cadenza |
| --- | --- |
| Sidebar: Home; **Library** – Playlists, Albums, Artists, Tracks; **Shortcuts** – History, Favorites, Downloaded; **Activity** – Downloading (while active) | ✅ same order and grouping |
| Now-playing artwork at the bottom of the sidebar | ✅ |
| Optional sidebar playback controls | ✅ seek, previous / play / next, volume (Settings → Interface) |
| Force Offline switch in the sidebar | ✅ |
| Account area at the very bottom (name + server), opening the account menu | ✅ menu: History, Favorites, Downloaded, Downloading, Settings, Log Out |
| Toolbar: sidebar toggle, back / forward, page title, inspector toggle, search | ✅ |
| Detail pages: heart and "…" in the toolbar | ✅ |
| Right inspector: compact player (art, title, artist · album, play/pause) above the queue | ✅ |
| Queue header: shuffle, repeat, time remaining, "…" menu | ✅ |
| Queue history above a "Now Playing" divider | ✅ labelled History / Now Playing / Next Up, with the playing row highlighted |
| Accent-coloured selection, warm dark / light surfaces | ✅ ten accent colours, amber by default |
| Multiple browser windows | ❌ |

## Pages

| Discrete | Cadenza |
| --- | --- |
| Home: Suggestions, New Releases, Recently Added, Try This Out, New Artists | ✅ |
| Albums / Artists / Playlists grids | ✅ virtualised, adapt to width |
| Section index strip for fast jumping (iOS) | ❌ |
| Tracks list | ✅ loads the whole library progressively |
| Album page: cover, artist, year, genres, description, Play and Shuffle, tracks grouped by disc | ✅ (description is clipped to two lines, no "more") |
| Artist page | ✅ top tracks and albums |
| Playlist page | ✅ |
| Search across tracks, albums, artists, playlists | ✅ two-column results |
| History: up to 200 server-side plays | ✅ |
| Favorites: tracks, albums, artists, playlists, stored on the Jellyfin account | 🟡 tracks, albums, artists (no playlists tab) |
| Downloaded: collection header with Play / Shuffle | ✅ |
| Downloading: queue grouped into metadata, images, audio | 🟡 audio files only |
| Similar Tracks | ✅ |

## Playback

| Discrete | Cadenza |
| --- | --- |
| Streaming and offline playback | ✅ |
| Shuffle; repeat off → one → all → off | ✅ |
| Previous restarts the track after three seconds | ✅ |
| Sleep timer: 15 min, 30 min, 1 h, 2 h, 4 h, Clear | ✅ (no "Add") |
| Cover Tap toggles play / pause | ✅ with a setting |
| In-app volume independent of system volume | ✅ |
| Media keys, lock-screen / Control Center controls | ✅ MPRIS on Linux, SMTC on Windows |
| AirPlay / output picker | ❌ uses the system default output |
| Queue and position persist across launches | ✅ |
| Play Station (Jellyfin Instant Mix) | ✅ |
| Playback reported to Jellyfin | ✅ |
| Audio details (format, bit depth, sample rate, channels) | ❌ |
| Gapless playback (Discrete roadmap v0.9) | ✅ |
| Equaliser and gain normalisation (Discrete roadmap v0.10) | ✅ 10 bands, presets, Jellyfin loudness data |
| Crossfade | ❌ (Discrete does not have it either) |

## Queue

| Discrete | Cadenza |
| --- | --- |
| Insert into Queue, Append to Queue, Play Now | ✅ |
| Drag to reorder upcoming tracks | 🟡 Move Up / Move Down in the row menu |
| Clear, Clear and Stop | ✅ |
| Add to Playlist from the queue | ✅ per track |
| Keep Index / Keep Shuffled / Show Confirmation settings | ❌ |

## Track menu

Discrete's order: album, artist · Favorite · Add to Playlist… · Similar Tracks · Insert into
Queue · Append to Queue · Play Now · Play Station · Download. ✅ Cadenza uses the same order,
plus Remove from Playlist and the queue moves where they apply.

## Lyrics

Discrete shows synced and plain lyrics from Jellyfin. ❌ Cadenza had this and it was removed
on request (November 2026); the player window and inspector show the queue only.

## Player window

| Discrete | Cadenza |
| --- | --- |
| Separate Player window (Cmd-P) with art, title, progress with elapsed / remaining | ✅ Ctrl+P |
| Shows lyrics or the queue | 🟡 queue only |
| Can be pinned above other windows | 🟡 always on top where the window manager allows it |
| Menu bar player; Dock menu (Like, Play/Pause, Next, Previous) | 🟡 tray icon with the same menu |
| Default Window setting (Browser, Player, Both, None) | ❌ |

## Downloads

| Discrete | Cadenza |
| --- | --- |
| Download tracks, albums, playlists with artwork and metadata | ✅ |
| Force Offline mode | ✅ |
| Download quality: Original (default), Auto, custom AAC | 🟡 Original only |
| Retry limit | ❌ |
| "Show at Home" setting | ❌ |

## Streaming settings

| Discrete | Cadenza |
| --- | --- |
| Transcoding Off (original) / Auto / Custom (codec, bitrate, sampling, adaptive) | 🟡 Off, 320, 192 or 128 kbps |
| Separate settings for cellular and Wi-Fi/Ethernet | ➖ |

## Settings sections

Discrete: Audio, Interface, Behavior, Downloads, Advanced, About.
Cadenza: Audio, Interface, Behavior, Downloads, About (✅ except Advanced).

## Keyboard shortcuts

| Discrete (Mac) | Cadenza |
| --- | --- |
| Space – play / pause | ✅ |
| Cmd-F – search | ✅ Ctrl+F |
| Cmd-R – refresh | ✅ Ctrl+R |
| Cmd-Shift-S – queue | ✅ Ctrl+Shift+S |
| Cmd-Shift-L – lyrics | ❌ (lyrics removed) |
| Cmd-Shift-O – Force Offline | ✅ Ctrl+Shift+O |
| Cmd-[ / Cmd-] – back / forward | ✅ Ctrl+[ / Ctrl+] (also Alt+← / Alt+→) |
| Cmd-P – Player window | ✅ Ctrl+P |

Cadenza also has YouTube-style playback keys, which Discrete does not: Space or K play/pause,
J / L ∓10 s, ← / → ∓5 s, ↑ / ↓ volume, M mute, 0–9 jump to 0–90 %, Home restart, End or
Shift+N next, Shift+P previous, F full screen, I player window, / search. YouTube's speed
(< >), frame-step (, .), captions (C) and theatre (T) keys have no equivalent here.

## Accounts and servers

| Discrete | Cadenza |
| --- | --- |
| Jellyfin only; server address with port and base path, username and password | ✅ |
| Quick Connect (roadmap v0.8) | ❌ |
| Multiple accounts and servers (Pro) | ❌ |
| Emby / Navidrome / Subsonic, WebDAV (roadmap v2), Apple Music / Spotify (roadmap v3) | ❌ |

## Other

| Discrete | Cadenza |
| --- | --- |
| Colour scheme Auto / Light / Dark | ✅ |
| Accent colours (Pro on iOS) | ✅ |
| Alternate app icons (Pro) | ❌ |
| Languages: English, German, Spanish, French, Indonesian, Luxembourgish, Russian, Serbian | 🟡 English only |
| CarPlay, Live Activities, iPad / iPhone layouts, Apple TV, Apple Watch, Siri, widgets | ➖ |
