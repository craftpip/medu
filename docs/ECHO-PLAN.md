# MĒDU Echo on the desktop: stream this computer's sound to your devices, with minimal latency

**Status (2026-11-19):** phases 1 and 2 implemented on Linux (`src/echo/`, `ui/echo.slint`); phase 3 and Windows/macOS sending not yet. See "Implementation status" at the end.
- **Protocol, latency budget and server side:** `medu-server/plans/echo.md`. Read that first.
- **Android:** `medu-android/docs/ECHO-PLAN.md`. Android only receives.

**The desktop is the only sender.** It streams **whatever it is playing**: its system audio, meaning a video, a game, a browser tab or any app. There is no microphone source.

Targets (phones, other desktops) **play it automatically, mixed over their own music**. The receiver's music isn't paused, ducked or otherwise touched. The desktop can also receive, so one desktop can stream to another.

**Latency target:** about **30–60 ms**, from the desktop's sound to the other device's speaker on the LAN. That comes from direct encrypted UDP, 5 ms frames of 48 kHz stereo PCM, an adaptive jitter buffer of 5–30 ms, and small audio buffers.

## New modules

- **`src/echo/mod.rs`:** the control socket, stream setup and state, and the UI glue.
- **`src/echo/net.rs`:** the UDP socket, probes, the packet format, AES-128-GCM and the repeat scheduling.
  - **Crates:** `aes-gcm` and `socket2`, which sets `IP_TOS` to DSCP EF (46), so Wi-Fi WMM sends the packets in the high-priority queue.
- **`src/echo/jitter.rs`:** the adaptive jitter buffer, a pure function so it can be unit tested.
- **`src/echo/capture/`:** system-audio capture, with `pipewire.rs` for Linux and `wasapi.rs` for Windows.
- **`src/echo/overlay.rs`:** receiver output through cpal.

Networking runs on a **dedicated thread with a blocking UDP socket**, not on tokio, to avoid scheduler jitter. Audio callbacks talk to it through `rtrb` rings, the same pattern as `audio/realtime.rs`: no locks or allocation in the callbacks.

## Settings page: Settings → MĒDU Echo

All of these are saved in `Prefs` and take effect on the next stream; changing them mid-stream restarts the stream.

**Sending** (Linux and Windows):
- **Quality** (implemented 2026-11-20, `src/echo/codec.rs`; also in the "Stream sound" popup): "Lossless (PCM)" (default, 5 ms frames, lowest delay, about 3 Mbit/s per device with repeats) / "High (Opus 256 kbit/s)" (5 ms packets, about +3 ms) / "Standard (Opus 160 kbit/s)" (10 ms packets: half the packet rate, about +10 ms) / "Data saver (Opus 96 kbit/s)" (20 ms packets, about +25 ms). Mono halves the Opus bit rate. Opus is sent only when every receiver listed `opus` in its hello (from `GET /backend/v1/echo`), else the stream falls back to PCM and the streaming line says why. A server that rejects 10/20 ms frames (422) gets 5 ms Opus frames. Opus frames are always encoded, silence included, so the decoders stay in step. Changing it mid-stream restarts the stream.
- **Channels:** Stereo (default) / Mono, which halves the bandwidth.
- **Default source:** Everything / Everything except MĒDU's music / Ask each time.
- **Packet repeat:** On (default) / Off. Off halves the bandwidth but a lost packet becomes a click.
- **Only on the other devices:** Off (default) / On, which silences this computer's speakers while streaming.

**Receiving** (all desktops):
- **Play Echo from my other computers:** Automatically / Ask first / Off.
- **Delay vs. smoothness:** "Lowest delay" (jitter buffer 5–15 ms) / "Balanced" (default, 5–30 ms) / "Smooth" (20–80 ms, for weak Wi-Fi).
- **Echo volume:** the default volume of the overlay, separate from the music volume.
- **Output device:** the same as the music (default), or a chosen device.

**Not supported on this OS:** on macOS (and any build without a capture backend) the "Sending" section is replaced by one line: "Streaming this computer's sound isn't supported on macOS yet. You can still receive Echo from your other computers." The "Stream sound" button and the Party popup's "Stream this computer's sound" entry are hidden there. On Linux without PipeWire (plain PulseAudio or ALSA) the line says "MĒDU Echo needs PipeWire to stream this computer's sound." Support is decided by `echo::capture::supported() -> Result<(), Unsupported>`, which checks at runtime, not only at compile time.

## Phase 1: receiver (about 1.5 days)

This comes first because it's shared with Android's design, and it lets the server's WAV test script exercise the whole pipeline before any sender exists.

1. **Control socket.** When `Client.medu` is set, open `WS /backend/v1/echo/socket` (`tokio-tungstenite`, shared with the Party plan).
   - Send `hello {udp: true, codecs: ["pcm_s16le"], rates: [48000], low_latency: true}`, then a ping every 25 s.
   - Reconnect with backoff.
2. **On `echo.offer`:** check the setting (Automatically / Ask first / Off).
   - **To join:** bind a UDP socket, send PROBE packets to the sender's candidates every 20 ms, and post `echo.answer` with our LAN candidates.
   - **Fallback:** if no packet arrives within 1 s, use the relay `WS /backend/v1/echo/{S}/listen`, and mark the banner "relayed".
3. **Receive:** check the tag, decrypt, and drop replays and duplicates. An AUDIO_REPEAT only fills a gap.
4. **Overlay output: a second cpal output stream** on the default output device, **separate from the music stream** in `audio/mod.rs`.
   - **Format:** 48 kHz stereo with `BufferSize::Fixed(240)` (5 ms), or the smallest size `supported_output_configs` allows.
   - **Linux (PipeWire):** give this stream `node.latency = 240/48000`. The music stream keeps its large buffer, and PipeWire mixes the two.
   - **Windows:** WASAPI shared mode with the smallest period.
   - **The callback** pulls from the jitter-buffer ring and applies the overlay's gain.
   - **Device rate isn't 48 kHz:** resample with `rubato` in small fixed chunks, at a small latency cost.
5. **End:** `BYE`, `echo.end`, or 2 s with no packets. Fade out over 5 ms and close the stream.
6. **UI (`ui/app.slint`):**
   - **Banner:** a 🔴 "Echo from Work PC · 38 ms" banner above the player bar, with a level meter, volume, mute and **Leave**.
   - **Notes:** "relayed · higher delay" on the relay, and "Bluetooth adds delay" for Bluetooth outputs.
   - **Setting:** see "Settings page" above.

## Phase 2: stream this computer's sound (about 1.5 days)

### UI

- **Where it starts:**
  - a **"Stream sound" button** (Lucide `cast-audio` or `speaker`) next to the devices button in the player bar;
  - "Stream this computer's sound to ▸" in the Party device popup;
  - `Ctrl+Shift+L` to start or stop with the last-used targets.
- **Picker popup:**
  - online devices from `GET /backend/v1/devices`, with checkboxes, "All my devices", and **Start**;
  - **What to send:** "Everything" (default), "Everything except MĒDU's music", or "One app ▸", which lists the apps playing right now;
  - the last choice is remembered, so the next start is a single click.
- **While streaming:**
  - the button turns accent, with a level meter;
  - a strip reads "🔴 Streaming to Pixel 8 · 42 ms · 0:42 · Stop";
  - the tray icon shows a red dot.
  - **Each receiver's state** is shown: connected with its latency, relayed, offline, or turned off.

### Capture on Linux (PipeWire, which the user runs)

- **Library:** the `pipewire` crate (libpipewire bindings), not cpal. cpal's ALSA backend can't reliably see monitor sources.
- **Everything:** create a capture stream with `stream.capture.sink = true`, aimed at the **default sink**. This is the same as `pw-record -P stream.capture.sink=true`, and records exactly what goes to the speakers.
  - **Properties:** `node.latency = 240/48000`, `audio.rate = 48000`, `audio.channels = 2`, `audio.format = S16LE`. PipeWire converts other formats for us.
  - **Follow the default output:** watch the registry and metadata (`default.audio.sink`) and re-target when the user switches outputs.
- **Everything except MĒDU's music:** create our own capture node and **link every other app's output node** to it.
  - **Leave out** nodes whose `application.process.id` is our own process.
  - **Watch the registry:** new apps get linked when they start, and links are removed when they stop. PipeWire mixes everything linked to our input.
- **One app:** the same linking, restricted to the chosen app's nodes, matched by `application.name` or `application.process.binary`. A browser can have several nodes; link them all.

### Capture on Windows

- **Everything:** WASAPI **loopback** on the default render device, which cpal supports by opening an input stream on the output device. Use event-driven mode with the smallest period.
- **Everything except MĒDU's music:** **process loopback** (`ActivateAudioInterfaceAsync` with `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE` on our own PID), on Windows 10 2004 or later. This needs the `windows` crate.
- **One app:** process loopback with `INCLUDE_TARGET_PROCESS_TREE` on that app's PID, chosen from the active audio sessions.

### macOS

There's no system capture without a virtual device (BlackHole), or ScreenCaptureKit audio on macOS 13+. **Not for now:** macOS can receive, but streaming out of it is deferred, and the button is hidden there.

### Send pipeline

1. **Capture callback:** writes interleaved stereo s16 into an `rtrb` ring.
2. **Network thread** cuts 240-frame (5 ms) chunks, then for each chunk:
   - **Silence:** a frame that's *digitally* silent (every sample within ±2 LSB) is sent as a `silence` frame with no payload. Never use a noise gate, which would cut quiet music.
   - **Send:** encrypt and send an AUDIO packet (about 1 KB) to each receiver, then the AUDIO_REPEAT copy **30 ms later** (`tx::REPEAT_DELAY`; it was 2.5 ms, but Wi-Fi loses packets in bursts that took both copies, ~7 % of frames on a phone). Receivers deepen their buffer to cover the delay only once a repeat has actually rescued a frame, and come back down after 30 s without one.
3. **Relayed receivers** (the server's `echo.relay {state: "joined"}`): open `WS /backend/v1/echo/{S}/send` and send `u16 0 | packet` frames, broadcast to every listener, with **no AUDIO_REPEAT**. TCP doesn't lose packets, and PCM with repeats would exceed the relay's 256 KB/s limit. Replies arrive as `u16 n | device ID | packet`. See "Wire protocol as implemented" in `medu-server/plans/echo.md`, and use `medu-server/tests/echo_send.py` as a reference sender.
4. **Opus for relayed receivers:** receivers on the relay that listed `opus` get Opus (phase 3) instead of PCM, to save bandwidth through the server.
5. **Start fast:** start capturing when the picker opens, so the first moment isn't lost.

## Phase 3: extras (about 1 day)

- **"Only on the other devices":** silences this computer's speakers while streaming, so only the receivers play the sound. There's no echo when you're in the same room.
  - **Linux:** create a null sink, "MĒDU Echo", make it the default while streaming, and capture its monitor. When streaming stops, restore the previous default sink.
  - **Windows:** capture as usual and set the default render endpoint's volume to mute for the duration, through `IAudioEndpointVolume`. Loopback still captures at full level, because it taps the audio before the endpoint volume. Restore the volume afterwards, including after a crash: keep a marker file and restore at startup.
- **Opus:** add the `opus` crate in `RESTRICTED_LOWDELAY` mode, with 5 ms frames at 160 kbit/s stereo, for relayed or remote receivers.

## Edge cases

- **Same room (local sound plus receiver):** the receiver is 30–60 ms behind, which can sound like a slight echo. "Only on the other devices" solves it.
- **Video lip sync** on a receiver in another room: 30–60 ms of delay is below what's noticeable for most content.
- **The desktop is receiving a live stream while streaming:** the capture would include the overlay, and loop it back. The sender excludes its own overlay node on Linux, the same way it excludes MĒDU's music. On Windows, the sender pauses its overlay while streaming.
- **The default output device changes mid-stream:** re-target the capture, as described for Linux, or rebuild the loopback on cpal's error callback.
- **Two senders streaming to the same receiver:** two overlays, mixed (at most 2, per the server's limit).
- **Wi-Fi power saving on a Linux laptop:** it causes bursty latency. If the readout shows spikes, the banner suggests `iw dev wlan0 set power_save off`; we don't change system settings ourselves.
- **Sleep or suspend:** the sockets close, and the stream ends after the server's 5 s timeout. "Only on the other devices" restores the sink or volume on resume.

## Tests

- **Unit tests:**
  - packet encoding and decoding, plus GCM round-trip, tamper rejection and replay rejection;
  - nonce uniqueness between AUDIO and AUDIO_REPEAT packets;
  - the jitter buffer: starts at 1 frame, grows under simulated jitter, shrinks when delivery is smooth, uses the repeat for a lost packet, ignores duplicates, and makes no clicks at the seams;
  - digital-silence detection, which must not trigger on quiet music at about -60 dBFS;
  - candidate filtering.
- **Integration (Linux):** a test that plays a known tone with `pw-play` and checks the capture stream records it. Skipped when PipeWire isn't available.
- **Manual:**
  - a YouTube video on the desktop plays on the phone over its music, which keeps playing unaffected, and the readout stays under 60 ms on Wi-Fi;
  - "Everything except MĒDU's music" really leaves the music out;
  - "One app" captures only that app;
  - "Only on the other devices" silences the speakers and restores them afterwards;
  - block UDP, check the relay fallback within 1 s, and check the banner says "relayed".

## Implementation status (2026-11-19)

**Built** (`src/echo/`: `mod.rs` control socket + UI glue, `net.rs`, `jitter.rs`, `overlay.rs`, `rx.rs`, `tx.rs`, `capture/`; UI in `ui/echo.slint`):
- Control socket `WS /backend/v1/echo/socket` (Authorization header, hello with `send`/`accept`, ping every 2 s, reconnect with backoff), started automatically on a MĒDU Server.
- Receiver: offer → UDP probes for 1 s → relay `…/listen` fallback; AES-128-GCM, per-type replay window, duplicate (repeat) handling, adaptive jitter buffer (net-thread lateness tracker + lock-free callback playout with 1 ms crossfades at seams), separate cpal overlay stream asking for a 240-frame buffer, linear resampling for non-48 kHz devices, PONG with buffer/output ms, BYE/`echo.end`/2 s silence end with a 5 ms fade. Ask first (Listen / Ignore) and Off.
- Sender: `POST /backend/v1/echo` (retrying `not_connected` until the hello lands), probes, AUDIO + AUDIO_REPEAT 30 ms later, digital-silence frames, PING every 500 ms and per-receiver latency, relay `…/send` broadcast (`n = 0`, no repeats) for receivers that joined it, BYE ×3 + DELETE on stop. Mono option.
- The receiver answers a sender's PROBE with its own PROBE, so the path comes up even when the sender's candidates for us don't work (NAT, loopback-only server tests).
- Capture (Linux, `pipewire` crate 0.9): Everything = `stream.capture.sink` with no target (follows the default output); Everything except MĒDU / One app = a non-autoconnected node plus our own channel-by-channel links to matching `Stream/Output/Audio` nodes from the registry. MĒDU's own nodes are matched by process id, from the node or (for ALSA-plugin streams) its client's `pipewire.sec.pid`. `echo::capture::supported()` checks for a running PipeWire at runtime; the `pipewire` cargo feature (default on) can be turned off where libpipewire headers/libclang are missing.
- UI: Settings → MĒDU Echo tab (Channels, Default source, Packet repeat, Play Echo from my other computers, Delay vs. smoothness, Echo volume, Output device; the unsupported-OS line replaces Sending), the "Stream sound" button (speaker icon, next to the devices button) with the picker popup (devices from `GET /backend/v1/echo`, All my devices, What to send, One app list, Start / Stop and per-receiver status), the "Streaming to …" line and the "Echo from … · 38 ms" line with level, mute, volume and leave, Ctrl+Shift+L.
- Test script commands: `echo-state`, `echo-start:all|except|app=NAME[@DEV+DEV]`, `echo-stop`, `echo-leave`, `echo-picker`. Testing env: `CADENZA_ECHO_FORCE_RELAY=1` (never use UDP), `CADENZA_ECHO_CAPTURE_TARGET=<sink>` (capture that sink instead of the default), `CADENZA_ECHO_LOOPBACK=1` (announce/accept 127.0.0.1), `CADENZA_ECHO_DEBUG=1` (capture graph).

**Measured** (local MĒDU Server, two desktop copies on one machine, null sinks, true end-to-end from the source sink to the receiver's output sink, 1 kHz bursts): UDP median 25 ms (15–36 ms); relay median 45 ms (38–48 ms). `echo_send.py --tone` → desktop: joined over UDP, readout 10–15 ms (buffer + output); with `--relay`: joined via relay, readout 19–23 ms.

**Not yet:** Opus (quality options other than Lossless), "Only on the other devices" (null sink), Windows WASAPI loopback (stub reports unsupported), macOS, the Party popup's "Stream this computer's sound" entry, tray red dot, starting capture when the picker opens, Bluetooth / Wi-Fi power-save notes, re-targeting the overlay when the output device changes. The output-latency figure is cpal's timestamp or the callback buffer, which under-reports PipeWire's own quantum.
