# MĒDU Party on the desktop: play on any device, control from any device

**Status (2026-11-19):**
- **Server side:** done in `medu-server` (see "Server API").
- **Desktop phases 1–3:** not started.
- **Android:** has its own plan in `medu-android/docs/PARTY-PLAN.md`. Both apps follow the same protocol, so a phone can control the desktop and the desktop can control the phone.

Goal: a Spotify Connect-style experience. Every MĒDU app signed in to the same
MĒDU Server appears as a device. From any device you can see what is playing
where ("Playing on Pixel 8"), control it (play/pause, skip, seek, volume),
start music on it, and move the current queue between devices.

## How it works

The feature is built on Jellyfin's own session remote control; MĒDU Server passes it
through unchanged, and adds the parts Jellyfin lacks.

```
 desktop A ──REST──▶ MĒDU Server ──▶ Jellyfin ──/socket──▶ desktop B / phone
  (controller)       /backend/v1/devices*      (pushes Play, Playstate,
                                                GeneralCommand messages)
```

**What a device must do to be controllable:**
1. Post its capabilities.
2. Keep Jellyfin's `/socket` WebSocket open. Without the socket, Jellyfin reports `SupportsRemoteControl: false`, which was verified against the real server.

**What a controller does:** it uses the MĒDU endpoints below. It can also call Jellyfin's `/Sessions/{id}/…` directly when the server is plain Jellyfin.

## Server API (done)

All of these use the user's normal token. The calling device is identified by the `DeviceId` in its `MediaBrowser` header.

- **`GET /backend/v1/devices`** returns the list of your devices.
  - **Ordering:** this device first, then playing, then online, then offline.
  - **`now_playing`:** set for a device that is playing now. The position is extrapolated between reports.
  - **`resume`:** what an idle or offline device last played, for "Continue where Laptop left off".
  - **Shown:** devices that can be controlled, or are playing.
  - **Hidden:** idle sessions that can't play, like the dashboard.
  ```json
  {"exclusive_playback": true, "devices": [{
    "device_id": "…", "session_id": "…", "name": "Living-room PC", "client": "MEDU",
    "online": true, "controllable": true, "current": false, "last_seen": 1795082400.1,
    "volume": 70, "muted": false,
    "now_playing": {"track": {"id","name","artists","album","album_id","image_id","duration_seconds"},
                    "paused": false, "position_seconds": 93.2, "queue_length": 42},
    "resume": null}]}
  ```
- **`POST /backend/v1/devices/transfer`** with `{"to": device_id, "from"?: device_id}` moves the music to another device.
  - **What it sends:** the source's queue (up to 200 tracks, 10 before the current one), the current track and the position. The target receives a `PlayNow`.
  - **The old device:** gets a `Stop`.
  - **Without `from`:** moves whatever is playing; failing that, what played last, even from an offline device.
  - **Errors:** `404` means the target is offline, and `409` means it can't be controlled or nothing is playing.
- **`POST /backend/v1/devices/command`** with `{"device_id", "action", …}` controls a device. `action` is one of:
  - `play_pause`, `pause`, `resume`, `next`, `previous`, `stop`;
  - `seek` with `position_seconds`;
  - `volume` with `volume` from 0 to 100;
  - `mute`, `unmute`, `toggle_mute`;
  - `play`, `play_next`, `play_last` with `item_ids` (at most 200) and `start_index`.
- **One device at a time:** when a device's report says it started or resumed, the server pauses the user's other playing devices. Set `EXCLUSIVE_PLAYBACK=false` on the server to turn this off.
- **Remembered state:** the server keeps the last queue each device reported (up to 1000 tracks) and its position, for 30 days.
- **Report limit:** playback report bodies over 64 KB are still forwarded, but the server won't record their state.
- **Dashboard:** `/backend/` has a "Your devices" panel with Play/Pause, Next and "Move music here".

## Phase 1: be a device (receiver), about 1 day

New file `src/remote.rs`, plus small hooks in `playback.rs`, `jellyfin.rs` and `main.rs`.

1. **Announce capabilities** after sign-in and on every reconnect: `POST /Sessions/Capabilities/Full`.
   ```json
   {"PlayableMediaTypes":["Audio"], "SupportsMediaControl":true,
    "SupportedCommands":["SetVolume","Mute","Unmute","ToggleMute","VolumeUp","VolumeDown",
                         "SetRepeatMode","SetShuffleQueue","DisplayMessage"]}
   ```
2. **Socket:** `wss?://{server}/socket?api_key={token}&deviceId={device_id}`.
   - Add the `tokio-tungstenite` dependency with the `rustls-tls-webpki-roots` feature, matching reqwest's rustls.
   - When the server sends `ForceKeepAlive` (data: seconds), reply with `{"MessageType":"KeepAlive"}` at half that interval.
   - Reconnect with backoff: 1, 2, 5, 15, then 30 s. Post the capabilities again after each reconnect.
   - Close the socket in offline mode and on sign-out.
3. **Dispatch commands.** Socket messages arrive on the tokio runtime. Parse them into a small `enum RemoteCommand` and send it to the UI thread with `slint::invoke_from_event_loop`, because `Playback` is `Rc` and lives on the UI thread. Keep parsing a pure function, so it can be unit tested.
   - **`Play`** carries `{ItemIds, StartIndex, StartPositionTicks, PlayCommand}`:
     - `PlayNow` fetches the IDs in one `GET /Users/{uid}/Items?Ids=…`, then calls `play_queue(tracks, StartIndex)` and seeks to the start position;
     - `PlayNext` and `PlayLast` use the existing "Play next" and "Add to queue";
     - `PlayInstantMix` uses `start_mix`.
   - **`Playstate`** carries `{Command, SeekPositionTicks}`:
     - `PlayPause` and `Pause`/`Unpause` call `set_playing`;
     - `NextTrack` and `PreviousTrack` call next and previous;
     - `Seek`, `Stop`.
   - **`GeneralCommand`** carries `{Name, Arguments}`:
     - `SetVolume` (`Arguments.Volume` is a string from 0 to 100), `Mute`, `Unmute`, `ToggleMute`, `VolumeUp`, `VolumeDown`;
     - `SetRepeatMode` (`RepeatNone`, `RepeatAll` or `RepeatOne`), `SetShuffleQueue` (`Shuffle` or `Sorted`);
     - `DisplayMessage` shows a toast.
4. **Richer reports**, so other devices see changes live. Extend `Client::report`:
   - **New fields:** `VolumeLevel` (0–100), `IsMuted`, `RepeatMode`, `ShuffleMode`, and `NowPlayingQueue: [{Id, PlaylistItemId}]` with the current entry's `PlaylistItemId`. A stable per-entry ID such as `"q{index}"` is enough.
   - **When to report:** right away on play/pause, seek, volume, track change and queue change, not only every 10 s. Debounce to at most one every 300 ms, so volume drags don't flood the server.
   - **Size cap:** cap `NowPlayingQueue` at 500 entries around the current track, so the body stays under the server's 64 KB.
5. **Device name:** today it is `$HOSTNAME`. Add Settings → "Device name" (default: the hostname) and save it in `Prefs`. `DeviceId` stays as it is: it's already stable per install.
6. **Setting:** "Let my other devices control this one" (default on). When it's off, send `SupportsMediaControl: false` and keep the socket closed.

**Test:**
- Open the dashboard's "Your devices" panel: the desktop should show as controllable.
- Pause it and skip from there.
- Also try Jellyfin Web's cast icon.

## Phase 2: control other devices (controller), about 1.5 days

### Where it shows up in the UI

- **Player bar (`ui/app.slint`), next to the volume control:** a devices icon (Lucide `cast` → `ui/icons/cast.svg`).
  - It's tinted accent while playback is on another device.
  - Clicking it opens a **Devices popup** above it, built from `GET /backend/v1/devices`:
    ```
    ┌ Current device ──────────────────────┐
    │ ▶ Living-room PC          ▂▄▆ (anim)  │
    │   Tum Hi Ho · Arijit Singh            │
    ├ Select another device ───────────────┤
    │ 🖥  This computer (Work laptop)        │
    │ 📱 Pixel 8 · paused                    │
    │ 💤 Laptop · offline · last: Kesariya  │
    └───────────────────────────────────────┘
    ```
  - **Icons** come from `client`: "MEDU Android" gets a phone, "MEDU" a desktop, "Jellyfin Web" a globe.
  - **Offline devices** show their `resume` track and can't be picked, but "Continue here" pulls the music to this computer.
- **"Playing on …" strip:** a thin accent strip above the player bar, "🔊 Playing on Pixel 8", shown only while the target is another device. Clicking it opens the popup.
- **Player bar while the target is another device:**
  - It shows that device's track, artwork, position and volume.
  - Its buttons call `POST /backend/v1/devices/command` and stop driving the local engine.
  - The seek bar sends `seek` on release, not while dragging.
  - Between updates, the position moves forward locally (`position_seconds + elapsed` while not paused).
- **Every play action** (album, playlist, track row, Play Station, Similar): when the target is another device, send `command play` with the IDs and start index. "Play next" and "Add to queue" become `play_next` and `play_last`.
- **Queue page:** read-only from the target's state, plus a "jump to" that sends `play` with a new start index.
- **Mini player window and OS media keys:** they follow the target, as in Spotify.
- **Track context menu:** a "Play on ▸" submenu plays one track on a device without changing the target.

### State and refresh

- **`App.target`:** `Option<Target { device_id, name }>`, where `None` means this computer. It's saved in `Prefs` so a restart can offer "Continue on Living-room PC?", but it never takes control on its own.
- **Polling:** fetch `GET /backend/v1/devices` every 2 s while the popup is open or the target is another device, and every 15 s otherwise. Commands update the UI optimistically; the next poll corrects it.
- **Target disappears:** drop back to local with the toast "Living-room PC disconnected", and don't start playing locally on your own.

## Phase 3: transfer and resume, about half a day

- **Picking a device while music plays:** call `POST /backend/v1/devices/transfer {"to": id}` and set the target to it. The server stops the old device.
- **Picking "This computer" while the music is elsewhere:** call `transfer {"to": own_device_id}`. This needs phase 1, because this computer must be controllable for the server to send it the queue.
- **Startup:** if this device has a `resume` and nothing plays anywhere, show "Continue where you left off" on Home.

## Plain Jellyfin fallback

Without MĒDU Server (`Client.medu == false`), phases 1 and 2 still work directly against Jellyfin:
- **List:** `GET /Sessions?activeWithinSeconds=960`, filtered to our user.
- **Playstate commands:** `POST /Sessions/{session_id}/Playing/{Command}`.
- **Play:** `POST /Sessions/{session_id}/Playing?playCommand=PlayNow&itemIds=…&startIndex=…&startPositionTicks=…`.
- **General commands:** `POST /Sessions/{session_id}/Command` with `{Name, Arguments}`.

Transfer then has to be done on the client (play on the target, stop the source). There's no offline resume and no "one device at a time".

## Edge cases

- **Two controllers at once:** the last command wins, and both catch up on the next poll.
- **Track the target can't play** (deleted, or not visible to the user): the receiver skips it and reports normally.
- **Your own session:** it's marked `current` in the list. Controlling yourself is just local playback.
- **Offline mode:** no socket, so the desktop isn't listed as online. Its last state still shows as `resume` elsewhere.
- **Security:** nothing new is exposed. Everything uses the user's own token, and Jellyfin only lets a user control their own sessions.

## Tests

- **Unit tests:**
  - parsing socket messages into `RemoteCommand`, including unknown messages, which are ignored;
  - building the report body, including the queue cap;
  - position extrapolation;
  - the debounce.
- **Manual:**
  - the dashboard controls the desktop;
  - desktop A controls desktop B;
  - transfer A → B → A keeps the position within 2 s;
  - kill B while it's the target, and A falls back to local;
  - start music on B while A plays, and A pauses.
