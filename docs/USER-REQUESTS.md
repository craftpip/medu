# What the user asked for: master checklist (desktop, Android, server)

Kept by the coordinator so nothing gets dropped. One item at a time, in order.
An item is ✅ only once it has been **tested on the setup the user actually
uses**, not on a test setup:

- the phone signed in through **https://tv2.boniface.pe**, which now goes through the MĒDU Server;
- the desktop "meridian";
- the server deployed on 10.69.1.164:8097.

Status as of 2026-11-19 21:10.

## A. Setup facts (done)
- ✅ The new server is deployed on 10.69.1.164:8097. The backup is at `~/space/medu-server-backup-20261119-210126` on that host.
- ✅ tv2.boniface.pe went to Jellyfin :8096 through hand-written rules in Nginx Proxy Manager's Advanced tab. It now goes to the MĒDU Server :8097, with WebSocket headers added. Backups are in `/www1/proxy-man/data/*bak-medu-20261119-210240`.
- **Testing rule:** the emulator must be signed in through **tv2** like the phone. Every scenario is checked there and on the real phone when it is connected.

## B. Not a MĒDU Server → no MĒDU features anywhere (desktop + Android)
When the server is plain Jellyfin, **hide** every MĒDU-only feature. Hide it completely; don't leave it visible but broken:
- Devices button and picker, "Playing on…", following, remote control (Party). Android has a plain-Jellyfin `/Sessions` fallback; remove it from the UI.
- Echo button, panel and settings.
- Radio page, "For you", vibe search, Dislike, "Like" wording (it falls back to "Favorite"), and the "MĒDU Server" account note.
- **Kept:** "Start Radio" in menus. It falls back to Jellyfin's Instant Mix, which is a Jellyfin feature. *(Confirm with the user.)*
- **Server detection:**
  - The decision comes from one place: the `/backend/v1/ready` probe.
  - Until the probe answers, everything stays hidden; it doesn't flash on and off.
  - A failed probe means "not MĒDU".

## C. Party = exactly Spotify Connect (desktop + Android + server)
The spec is `medu-server/plans/one-player.md`. The scenarios below are the acceptance tests. Each is run against the deployed server via tv2.
1. **Open the app while something plays on another device:** within 2 s it shows that track, its cover, its position moving forward, and "Playing on X". Nothing needs to be played or picked first, even on a fresh install.
2. **The controls act on that device:** play/pause, next, previous, seek, volume (slider and phone volume keys), shuffle, repeat, and tapping any song, album or playlist. The queue panel shows that device's queue, and tapping a queue entry jumps to it.
3. **Picker → another device:** the music *moves* there, with the same song, position and queue. This device stops and from now on shows and controls the other one. **Bug seen on the phone:** picking meridian kept the phone playing in the background and gave no control.
4. **Picker → "Play here":** the music moves to this device, the other device stops, and every other device now follows this one.
5. **Starting music here while another device is active:** it plays on the active device, as Spotify does. Playing locally means choosing "Play here" first.
6. **The active device goes offline:** the others drop back to local within about 5 s and don't start playing by themselves.
7. **Two devices at once:** only one ever plays; the server pauses the other.
8. **The notification, lock screen, media keys and MPRIS** follow the active device.
9. **No flicker or flip-flopping:** one stable state, the correct cover (the track's own), and the correct artist.


### C+. Full Spotify Connect gap analysis (2026-11-19 22:05)
**The model:** the *account* has one player state (track, position, queue, shuffle, repeat, volume, playing). A device is only the place that state is played. Every app always shows that state and controls it. "Play here" or picking a device only changes *where* it plays.

| # | Spotify behaviour | Desktop today | Android today | Server | Owner |
|---|---|---|---|---|---|
| G1 | The progress bar moves forward smoothly and never steps back, except after a seek. | ✅ Measured live: 119→141 s in steady 2 s steps. | Seen: 46→55→52→55→64→61 s. | — | desktop + Android |
| G2 | When the active device goes idle or offline, every app keeps showing **the account's last state** (track, position, paused). Pressing play **continues it on this device** from that point. | Drops back to its own stale local queue. | The same. | Needs a "last account state" (`resume`), even for online-but-stopped devices. | all |
| G3 | The mini player's play button on a device that isn't playing resumes the **account** state. It never plays the device's own old queue. | Plays its local queue. | The same. | — | desktop + Android |
| G4 | The heart, like and favourite act on the **shown** track while following. | ✅ Fixed (`shown_track`). | To check. | — | desktop + Android |
| G5 | The now-playing track menu (right-click or long-press) acts on the shown track. | ✅ Fixed. | To check. | — | desktop + Android |
| G6 | OS media info (MPRIS on desktop, the tray text, the Android notification) shows the shown track. | ✅ Fixed. The Play media key no longer pauses the followed device. | Passed (C8). | — | desktop |
| G7 | Queue on another device: Play next, Add to queue, Remove, Jump. | Play next and add work. Remove and jump act locally or reload a 100-item window. | Jump reloads a 100-item window. | New action `queue_jump {index}` that plays the device's *recorded* queue from there. Remove: `queue_remove`. | all |
| G8 | Moving music carries shuffle and repeat too. | — | — | Transfer doesn't carry repeat or shuffle. | server |
| G9 | After a seek, volume change or other command, the UI holds the new value until the device confirms it. | ✅ Fixed (4 s hold, `merge_view`). | Done (phase 4). | — | desktop |
| G10 | Radio started from any device keeps going (refill) wherever it plays. | Remote radio stops after the first 20 tracks. | The same. | Have the server keep refilling the radio: attach the session to the device's queue. | all (later) |
| G11 | The device list shows real devices only. | Stale test devices show (Fake PC, Party A/B, curl test, Test Desk). | The same. | Forget offline devices with nothing to resume after 7 days. Remove the test devices *I* created now. | server + cleanup |
| G12 | A fresh sign-in on any device shows what's playing within about 2 s. | ✅ | ✅ (new app). The old `pe.boniface.cadenza` was still on the emulator; removed. | — | — |
| G13 | Every app and window follows: compact player, mini window, notification, lock screen, media keys. | Compact and mini follow; MPRIS doesn't (G6). | ✅ | — | desktop |
| G14 | Exactly one device plays. Starting on a second one pauses the first. | ✅ server | ✅ | ✅ exclusive | — |
| G15 | Only installed and current apps: no leftover old app on any device. | — | ✅ removed from the phone and emulator | — | — |

## D. Android app: rebuild to desktop quality
The plan is `medu-android/docs/REBUILD-PLAN.md`.
- ✅ Phase 1: follow bugs. Phase 2: design system and Library spacing. Player redesign. Phase 3: AppContainer, Session, API split, sign-in-expired dialog.
- ⏳ Phase 4: ConnectManager. **Must also fix C3** (picking a device moves the music and stops the phone).
- ⬜ Phases 5–8: QueueController as the only writer to the player, PlayerUiState, per-screen state, emulator test suite.
- ⬜ A continuous screenshot review of every screen, especially Now Playing and the mini player. Spotify is the quality bar.
- ⬜ The Radio page (`docs/RADIO-PAGE-PLAN.md`), if it isn't built yet. MĒDU only (see B).

## E. Artist page (desktop + Android)
- No "Top tracks". First a horizontally scrolling row of all the artist's albums, then **every** song by the artist.
  - Desktop: built and the build passes; needs a visual check, then install.
  - Android: ✅ built and checked on the emulator (albums row, then every song: "10 albums · 19 songs"). ⬜ Check on the phone via tv2.

## F. Now-playing artist name opens the artist (desktop + Android)
- Desktop: the sidebar and the compact player/mini window. Built; needs a check, then install.
- Android: ✅ built and checked on the emulator. ⬜ Check on the phone.

## G. Album art correct everywhere
- ✅ Server: `image_id` is the track's own cover, else the album's (deployed).
- ✅ Desktop: the followed track's real cover; a stale local cover no longer overwrites it.
- ⬜ Android: verify on the phone via tv2 after deploy, then drop the client workaround if it's no longer needed.

## H. Echo (stream the desktop's sound to other devices)
- ✅ Server deployed (`live_audio` capability on).
- ✅ Desktop sender and receiver built, tested only against a local server.
- ⬜ End to end on the live server: desktop → phone (via tv2) and desktop → desktop.
- ⬜ Port the desktop's "answer PROBE with PROBE" fix to the Android receiver.

## I. Desktop polish
- ✅ The devices button is out of the transport row; the devices and Echo icons are in the volume row; a quiet "Playing on X" line.
- ⬜ Install every finished desktop change (rule: run `scripts/install-linux.sh`, then restart `medu`).

## K. UI must never jump (process fix)
- ✅ (emulator; element bounds identical in every state) **Android Now Playing:** the "MP3 · 48 kHz" quality badge appears and disappears and changes the layout's height. Reserve its space so nothing moves.
- **The process from now on** applies to every UI change on desktop and Android before it counts as done:
  1. **States:** screenshot each screen in every state it can be in: loading, loaded, empty, error, local and following, badge present and absent, buffering, long titles and artists, no cover art, light and dark, small and large windows or phones.
  2. **Layout stability:** compare the state transitions, such as badge on/off, buffering on/off, following on/off and a track change. **No element may move or resize** unless the change is meant to move it. Text that comes and goes gets a fixed slot (reserved height, or an overlay that doesn't take part in layout).
  3. **The review:** the agent doing the work runs this, then the coordinator looks at the screenshots before reporting. Anything that jumps is a bug.
  5. **Golden screenshot tests (Android, Roborazzi/Paparazzi):** every key composable is rendered in every state on the JVM and compared with approved reference images on every build. Any pixel change fails until it has been looked at and re-approved. This is the guard against "small things slipping through".
  6. **Seen 22:12:** the mini player's title and artist sat above centre because of the hidden reserved "Playing on" line. Fix: centre the block on the art's centre line; the card height stays fixed.
  4. **Android:** add a UI test that measures key element bounds (artwork, title, seek bar, buttons) in both states of each toggle, and fails if they differ.

## L. Android player queue
- ✅ (emulator) Show no history in the queue: only the current song and Next Up.
- ✅ (emulator; the local-queue screenshots are still missing) The "Clear" button sits on the same line as the "Next Up" header and lines up with the rows below.

## M. A full UI pass (after the current agents finish)
- ⬜ The user says many small issues have been overlooked. Do one agent pass over **every screen** on Android, and the same on the desktop, using the K process: every state, stability, alignment against the 16 dp gutter, typography and spacing tokens, both themes. Each finding is fixed and screenshotted before and after. The coordinator reviews the screenshots.

## N. Server deploy 22:14 (live)
- ✅ last_state (live: "Runaway" on meridian), resume via transfer, queue_jump, shuffle/repeat carried on transfer, forgetting devices, one position clock (G1 root cause). 100 tests. Backup at `~/space/medu-server-backup-20261119-221432`.
- ✅ Test devices forgotten. Devices now: meridian, Emulator Phone, samsung.
- ⬜ Desktop G2/G3: show last_state when nothing is active; play continues it here (transfer to own). G7: queue_jump with `indexes`.

## O. Android round 22:40
- ✅ G1 (client clock), G2/G3 (last state + "Continuing here…", checked live), G4/G5, G7 (code), the picker's Forget, `docs/UI-SPEC.md`, the mini player centred (V1), 31 golden images with verify wired into the build (219 tests).
- ✅ Desktop: per-setting holds (no volume or seek bounce), last state (follow or adopt), `queue_jump`. 54 tests. Installed.
- ⏳ Next Android round: V7 (Home sections push the page), V9 (search results jump), V11 (the snackbar covers the mini player) and the other V items; the notification while the last state shows; G1 tolerance down to 3 s; goldens for the remaining screens; sign in through tv2.

## J. Working rules the user gave
- Always deploy tested server changes to 10.69.1.164 without asking: it's the test bench.
- The user reviews Android on the **emulator**; never ask for their phone.
- Only one agent uses the emulator at a time.
- Install on the phone directly over adb (serial RZCW218WGLV). If it isn't connected, ask the user to turn on USB debugging.
- Commit only when asked, on `main`.
- Be honest about what was and wasn't tested.

## P. Round 2026-11-20 (Android player polish + desktop)
- ✅ Desktop sign-in: window header pinned to the top (was centred); form without card or glow. Android sign-in also card-free; default server tv2.boniface.pe.
- ✅ Android mini player: missing 2nd/3rd line takes no room (block re-centres on the art); artist is not a link (tap opens the player).
- ✅ Android mini player swipe: the offset is moved in the same frame as the track change (no flash of the wrong track; button changes slide too). Main-thread stall on every track change removed (queue save debounced and encoded off-thread; decoded tracks cached). Measured: steady 16 ms frames during the slide.
- ✅ Android full player: Echo banner under the transport row (not over the art); "NOW PLAYING" centred when no album; quality badge removed; cover + title grouped and centred, cover shrinks on small screens (goldens: small-phone, tall-phone); cover swipes like the mini player across the screen.
- ✅ Android player buttons: haptic tick + press-in scale on every player button.
- ⏳ Desktop right panel: queue rows slide up/down on next/previous (agent working).
- ⚠️ Testing incident: a full-player swipe test on the emulator skipped meridian's track while the emulator was following it. Rule: check "Playing on" is absent before any gesture test.

## Q. Round 2026-11-21 (in the order the user asked)
1. ⏳ **Test the Windows build.** `scripts/build-windows.sh` cross-compiles `dist/MĒDU.exe` (rebuilt 18:26 from `4abc21a`; needs only system DLLs). How to test it on a real Windows machine still needs answering.
2. ✅ (goldens + emulator + installed on the phone 19:03, not committed) **Android full player laid out like the desktop mini player:** cover centred with a tinted backdrop, title and "artist · album" centred under it, thin seek bar with the times under it, then shuffle · previous · round white play · next · repeat.
3. ✅ (goldens + emulator) **Android player icons = the desktop mini player's icons** (Lucide, `ui/icons`), not Material.
4. ✅ (goldens + emulator) **Android player spacing is "not good":** a big gap between the title block and the seek bar, and the cover crowds the header. Done: the cover's spare height is split evenly above and below it; "Playing on X" / "Last played on X" moved into the header's top line (no dead reserved row); the always-empty volume slot now holds the phone's media volume, like the desktop mini player's volume row. The screen is always dark and tinted, light theme too, as on the desktop.
5. ✅ checked / ⬜ fix pending the user's go-ahead. **MĒDU Server: are yesterday's new albums and playlists analysed automatically?** **No** for AudioMuse (vibe/CLAP/taste): 0 of the 309 new tracks are analysed, because nothing ever starts an AudioMuse run (the last one finished 2026-11-19, and AudioMuse has no cron). The local FFmpeg acoustic analysis is automatic (the daily sync at 02:39 UTC) and covers 308 of the 309. The server also runs by hand in an SSH session, not under `medu-server.service`. Fixes: start an analysis now; make `scheduled_sync` start AudioMuse after each sync; run the server under systemd.
6. Android ✅ (emulator: Home scrolled → album → back; Albums grid scrolled → album → artist → back → back, both exactly restored) · desktop ✅ (installed 2026-11-21; tests/back-navigation.rs + real-app run: Home → Playlists → playlist → album → artist, back ×4, forward ×2, positions exact) **Back navigation keeps the page's state (Android first, desktop too):** going back after several levels must restore the previous page as it was, including its scroll position, without jumping to the top or reloading.
7. ✅ **Write down everything the user says, one by one** (this section).
8. Android ✅ (emulator: Play count ↓ reorders 10,594 tracks; server-side sort, pages cached for back) · desktop ✅ (installed; each option checked against the server's own /Items order) **Tracks page sorting, on both Android and desktop** (as on the other library pages): Date added ↑↓, Play count ↑↓, Release date ↑↓, A–Z ↑↓.
9. ✅ (installed; tests/mini-drag.rs now checks a cover click does nothing) **Desktop mini player: clicking the cover must not play or pause.** The cover is now just a picture, and dragging it moves the window. Android's full player follows: a tap does nothing, long-press opens the menu.
10. Android ✅ (code + tests; order taken when the page opens, Refresh re-takes it) · desktop ✅ (installed; playing one leaves My radios and Home's Recent radios in place) **Radio page, My Radios (desktop and Android):** playing one of them must not move it to the first position on the spot. The list may reorder only when the page is refreshed or opened again.
11. ✅ (golden `rows/recent-radios.png`; columns 46% wide, max 200 dp, one gutter apart) **Android Home, Recent radios:** narrower items packed closer together horizontally; radio names are mostly short.
12. ✅ (reproduced and fixed on the emulator, 2026-11-21 20:03; phone install pending) **Bug (2026-11-20 night): play/stop loop on the phone after meridian went away.** Setup: the phone was controlling playback on meridian. Then the PC was turned off (or the phone's internet dropped and came back). Later the phone showed "Last played on meridian". Pressing play made it play and stop over and over, non-stop, and it couldn't be stopped; only force-stopping the app from Android settings ended it. After a restart it worked. Reproduce, find the root cause, fix, and prove it under the same conditions.
    - Evidence (2026-11-21): Android exit-info shows the only force-stop from Settings at **03:46:38** (the app had been updated at 03:38:39). Jellyfin (`/var/log/jellyfin/jellyfin20261121.log` on lap) shows meridian ("MĒDU" client) playing and changing tracks 03:38–03:47; the phone ("MEDU Android") reported only a stop of "First of the Year" at 25 s (03:46:22, and the same 25 s stop at 01:28 and 04:48). The proxy log (`/www1/proxy-man/data/logs/proxy-host-17_access.log`, IST) has the phone fetching meridian's queue (device 1a1be653…) and no `/devices/transfer`. 06:35–07:17: "MEDU Android" stopped a different track every 1–8 s (skipping or the loop?), then the app was removed from recents at 07:20:42. The server log has no timestamps or app events. A repro agent was started.
    - Root cause (reproduced): with "Last played on X" shown, the phone's own commands reached the media-session stand-in (RemoteDevicePlayer). When moving the state to the phone failed (no network, socket not back, phone not listed), the fallback's Play went to the stand-in, which made it another resume: a loop of about 60 ms with no network traffic, 96% CPU, and Pause had no effect. Fixed in PlayerConnection/ConnectManager (local commands go to the local player; one press = one attempt; the fallback continues the recorded queue). The same flaw made a tapped song play the last state instead. Proven offline and online on the emulator; the server now logs Party events with timestamps.
13. Desktop ✅ (restarted 20:04; no desktop code changed) · phone ⏳ (installs automatically when it is plugged in) **When item 12 is fixed:** install the update on the phone (RZCW218WGLV) and update the desktop app (install-linux.sh + restart). The agent has been told.
14. ✅ **Push all changes.** Desktop 83acfb5 · server 13fed09 + 6f4a8da (deployed on lap 20:01, backup `~/space/medu-server-backup-20261121-200051`) · Android 16b76b2. Found on the way: lap runs server 6a3f68c, without /v1/radios, so radio sync between devices is down; the item-12 agent deploys 13fed09+.
