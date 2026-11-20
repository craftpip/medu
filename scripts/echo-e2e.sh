#!/usr/bin/env bash
# End-to-end test of MĒDU Echo, desktop → Android, with numbers and nothing audible.
#
#   scripts/echo-e2e.sh [emulator|phone] [udp|relay] [lossless|high|standard|saver]
#
# The third argument (or ECHO_E2E_QUALITY) is the sender's Quality setting; default lossless.
#
# 1. A private null sink (medu_echo_test) and a 10 s, 1 kHz tone at amplitude 0.5 played into it.
# 2. A scratch test copy of MĒDU ("Echo Test", its own device id, volume 0, Echo receiving off)
#    that captures that sink (CADENZA_ECHO_CAPTURE_TARGET) and streams it to the receiver;
#    `relay` adds CADENZA_ECHO_FORCE_RELAY=1.
# 3. The receiver's `EchoStats` lines (tag MEDU) from adb logcat, the sender's `echo-state`.
# 4. PASS when: audio frames received ≥ 90 % of the sound frames sent, the received peak is
#    within ±3 dB of 0.5, and the path is the expected one.
#
# The receiver's media volume is 0 for the run and restored afterwards; the test copy's
# device is removed from the server at the end. The user's own MĒDU and config are untouched.
#
# Env: CADENZA_BIN (default target/debug/cadenza), MEDU_CONFIG (default ~/.config/cadenza/config.json),
#      ECHO_E2E_KEEP=1 keeps the scratch folder.
set -uo pipefail

TARGET=${1:-emulator}
WANT=${2:-udp}
QUALITY=${3:-${ECHO_E2E_QUALITY:-lossless}}
case $QUALITY in lossless) Q=0 ;; high) Q=1 ;; standard) Q=2 ;; saver) Q=3 ;; *) echo "quality: lossless|high|standard|saver" >&2; exit 2 ;; esac
ROOT=$(cd "$(dirname "$0")/.." && pwd)
BIN=${CADENZA_BIN:-$ROOT/target/debug/cadenza}
USER_CONFIG=${MEDU_CONFIG:-$HOME/.config/cadenza/config.json}
SINK=medu_echo_test
TONE_SECS=10
LEAD_SECS=4        # after echo-start: join, path settles (the relay fallback takes ~1.5 s)
STATE_SECS=24      # how long the test copy keeps the stream up (1 echo-state per second)

case $TARGET in
  emulator) SERIAL=emulator-5554; RNAME="Emulator Phone" ;;
  phone)    SERIAL=RZCW218WGLV;   RNAME="samsung SM-S911B" ;;
  *) echo "usage: $0 [emulator|phone] [udp|relay]" >&2; exit 2 ;;
esac
case $WANT in udp|relay) ;; *) echo "usage: $0 [emulator|phone] [udp|relay]" >&2; exit 2 ;; esac

ADB=$(command -v adb || echo "$HOME/Android/sdk/platform-tools/adb")
[ -x "$ADB" ] || { echo "FAIL: adb not found" >&2; exit 2; }
[ -x "$BIN" ] || { echo "FAIL: $BIN not built (cargo build)" >&2; exit 2; }
adb() { "$ADB" -s "$SERIAL" "$@"; }
adb get-state >/dev/null 2>&1 || { echo "FAIL: $SERIAL not attached" >&2; exit 2; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/medu-echo-e2e.XXXXXX")
chmod 700 "$WORK"
log() { printf '[%s] %s\n' "$(date +%T)" "$*"; }

# ---------------------------------------------------------------- server API (token never printed)
api() { # api <cmd> [args]: echo-id NAME | online ID | delete ID
  python3 - "$WORK/home/config/config.json" "$@" <<'PY'
import json, sys, urllib.request
cfg, cmd, args = sys.argv[1], sys.argv[2], sys.argv[3:]
s = json.load(open(cfg))["session"]
auth = f'MediaBrowser Client="MEDU echo-e2e", Device="echo-e2e", DeviceId="echo-e2e-probe", Version="0", Token="{s["token"]}"'
def call(method, path):
    r = urllib.request.urlopen(urllib.request.Request(s["server"].rstrip("/") + path, method=method, headers={"Authorization": auth}), timeout=10)
    body = r.read()
    return json.loads(body) if body else None
if cmd == "echo-id":      # the device id of an Echo receiver by name, or of a device id
    d = call("GET", "/backend/v1/echo")["devices"]
    print(next((x["device"] for x in d if x["name"] == args[0] or x["device"] == args[0]), ""))
elif cmd == "online":
    d = call("GET", "/backend/v1/devices")["devices"]
    print(next(("1" if x.get("online") else "0" for x in d if x["device_id"] == args[0]), "gone"))
elif cmd == "delete":
    call("DELETE", f"/backend/v1/devices/{args[0]}")
    print("deleted")
PY
}

# ---------------------------------------------------------------- cleanup
MODULE=""; APP_PID=""; LOGCAT_PID=""; TONE_PID=""; OLD_VOL=""; DEFAULT_SINK=$(pactl get-default-sink 2>/dev/null)
TEST_ID=$(python3 -c 'import uuid; print(uuid.uuid4())')
cleanup() {
  set +e
  [ -n "$TONE_PID" ] && kill "$TONE_PID" 2>/dev/null
  if [ -n "$APP_PID" ] && kill -0 "$APP_PID" 2>/dev/null; then
    sleep 2; kill "$APP_PID" 2>/dev/null; sleep 1; kill -9 "$APP_PID" 2>/dev/null
  fi
  [ -n "$LOGCAT_PID" ] && kill "$LOGCAT_PID" 2>/dev/null
  [ -n "$MODULE" ] && pactl unload-module "$MODULE" 2>/dev/null
  # A new sink may have been made the default: put the user's back.
  if [ -n "$DEFAULT_SINK" ] && [ "$(pactl get-default-sink 2>/dev/null)" != "$DEFAULT_SINK" ]; then
    pactl set-default-sink "$DEFAULT_SINK"
  fi
  if [ -n "$OLD_VOL" ]; then
    adb shell cmd media_session volume --stream 3 --set "$OLD_VOL" >/dev/null 2>&1 && log "restored $SERIAL media volume to $OLD_VOL"
  fi
  if [ -f "$WORK/home/config/config.json" ]; then
    for _ in $(seq 1 30); do
      st=$(api online "$TEST_ID" 2>/dev/null)
      [ "$st" = "1" ] || break
      sleep 1
    done
    [ "$st" != "gone" ] && api delete "$TEST_ID" >/dev/null 2>&1 && log "removed test device $TEST_ID from the server"
  fi
  if [ -n "${ECHO_E2E_KEEP:-}" ]; then log "kept $WORK"; rm -f "$WORK/home/config/config.json"; else rm -rf "$WORK"; fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# ---------------------------------------------------------------- the test copy's config
mkdir -p "$WORK/home/config"
( umask 077; python3 - "$USER_CONFIG" "$WORK/home/config/config.json" "$TEST_ID" "$Q" <<'PY'
import json, sys
src, dst, dev, q = sys.argv[1:]
c = json.load(open(src))
c["device_id"] = dev
c["session"]["device_id"] = dev
c["device_name"] = "Echo Test"
c["volume"] = 0.0
c["queue"] = []; c["queue_index"] = 0; c["position"] = 0.0
echo = c.setdefault("echo", {})
echo.update({"accept": 2, "volume": 0.0, "source": 0, "repeat": True, "mono": False, "quality": int(q)})
json.dump(c, open(dst, "w"))
PY
)

RID=$(api echo-id "$RNAME")
[ -n "$RID" ] || { echo "FAIL: \"$RNAME\" isn't on Echo (is MĒDU running on $SERIAL?)"; exit 1; }
log "receiver $RNAME = $RID ($SERIAL); test copy = $TEST_ID; want $WANT, quality $QUALITY"

# ---------------------------------------------------------------- silence the receiver
OLD_VOL=$(adb shell cmd media_session volume --stream 3 --get 2>/dev/null | sed -n 's/.*volume is \([0-9]*\).*/\1/p')
adb shell cmd media_session volume --stream 3 --set 0 >/dev/null 2>&1
log "$SERIAL media volume ${OLD_VOL:-?} → 0"

# ---------------------------------------------------------------- null sink + tone
MODULE=$(pactl load-module module-null-sink sink_name=$SINK sink_properties=device.description=MEDU-Echo-Test) || { echo "FAIL: null sink"; exit 1; }
if [ -n "$DEFAULT_SINK" ] && [ "$(pactl get-default-sink)" != "$DEFAULT_SINK" ]; then pactl set-default-sink "$DEFAULT_SINK"; fi
python3 - "$WORK/tone.wav" "$TONE_SECS" <<'PY'
import math, struct, sys, wave
path, secs = sys.argv[1], int(sys.argv[2])
rate, amp = 48000, 0.5
w = wave.open(path, "wb"); w.setnchannels(2); w.setsampwidth(2); w.setframerate(rate)
v = [int(round(amp * 32767 * math.sin(2 * math.pi * 1000 * i / rate))) for i in range(rate)]
second = b"".join(struct.pack("<hh", s, s) for s in v)
w.writeframes(second * secs); w.close()
PY

# ---------------------------------------------------------------- receiver logs
adb logcat -v epoch -T 1 -s MEDU:I > "$WORK/logcat.txt" 2>/dev/null &
LOGCAT_PID=$!

# ---------------------------------------------------------------- the test copy
SCRIPT="wait:4;echo-state;echo-start:all@$RID"
for _ in $(seq 1 "$STATE_SECS"); do SCRIPT+=";wait:1;echo-state"; done
SCRIPT+=";echo-stop;wait:2;echo-state;quit"
EXTRA=()
[ "$WANT" = relay ] && EXTRA+=(CADENZA_ECHO_FORCE_RELAY=1)
log "starting the test copy"
env CADENZA_HOME="$WORK/home" CADENZA_SCRIPT="$SCRIPT" CADENZA_ECHO_CAPTURE_TARGET=$SINK "${EXTRA[@]}" \
  "$(dirname "$0")/isolated-run.sh" "$BIN" > "$WORK/desktop.txt" 2>&1 &
APP_PID=$!

# Wait for the sender's stream id, then for the receiver to join it.
STREAM=""
for _ in $(seq 1 30); do
  STREAM=$(grep -o 'send=Some("{stream=[0-9a-f]*' "$WORK/desktop.txt" | head -1 | sed 's/.*stream=//')
  [ -n "$STREAM" ] && break
  sleep 0.5
done
[ -n "$STREAM" ] || { echo "FAIL: the test copy didn't start a stream"; tail -20 "$WORK/desktop.txt"; exit 1; }
log "stream $STREAM started"
JOINED=""
for _ in $(seq 1 20); do
  grep -q "EchoStats stream=$STREAM" "$WORK/logcat.txt" && { JOINED=1; break; }
  sleep 0.5
done
[ -n "$JOINED" ] || { echo "FAIL: $RNAME never joined stream $STREAM"; grep -i echo "$WORK/logcat.txt" | tail; exit 1; }
log "receiver joined; letting the path settle"
sleep 2
log "playing the ${TONE_SECS} s tone into $SINK"
TONE_START=$(date +%s.%N)
pw-play --target $SINK "$WORK/tone.wav" &
TONE_PID=$!
wait "$TONE_PID"; TONE_PID=""
TONE_END=$(date +%s.%N)
log "tone done; waiting for the test copy to stop the stream"
for _ in $(seq 1 40); do
  grep -q "EchoStats end stream=$STREAM" "$WORK/logcat.txt" && break
  sleep 0.5
done
wait "$APP_PID" 2>/dev/null; APP_PID=""
sleep 1

# ---------------------------------------------------------------- verdict
python3 - "$WORK/desktop.txt" "$WORK/logcat.txt" "$STREAM" "$WANT" "$TONE_START" "$TONE_END" "$TARGET" "$QUALITY" <<'PY'
import math, re, sys
desk, cat, stream, want, t0, t1, target, quality = sys.argv[1:]
t0, t1 = float(t0), float(t1)
def kv(line):
    return dict(re.findall(r"(\w+)=([^\s,(){}\]]+)", line))
# Sender: the last echo-state while the stream was up.
states = [l for l in open(desk, errors="replace") if l.startswith("ECHO ") and f"stream={stream}" in l]
if not states:
    print("FAIL: no sender echo-state"); sys.exit(1)
last = states[-1]
sent = kv(last.split("send=", 1)[1])
sent_quality = (re.search(r'quality=\\?"([^"\\]*)', last) or [None, "?"])[1]
sound_sent, frames_sent = int(sent["sound"]), int(sent["frames"])
max_sent = float(sent["max_level"])
rows = re.findall(r"\(udp=(\w+) relayed=(\w+) latency=([^ ]+) rtt=([^ ]+) left=(\w+)\)", last)
lat = [float(m.group(1)) for s in states for m in [re.search(r"latency=Some\(([\d.]+)\)", s)] if m]
# Receiver: per-second lines during the tone and the end line.
lines = []
for l in open(cat, errors="replace"):
    if f"stream={stream}" not in l or "EchoStats" not in l: continue
    ts = float(l.split()[0])
    lines.append((ts, "EchoStats end" in l, kv(l.split("EchoStats", 1)[1])))
ends = [d for _, e, d in lines if e]
if not ends:
    print("FAIL: no 'EchoStats end' from the receiver"); sys.exit(1)
end = ends[-1]
during = [d for ts, e, d in lines if not e and t0 + 1 <= ts <= t1]
paths = [d["path"] for d in during]
path = max(set(paths), key=paths.count) if paths else end["path"]
peaks = [float(d["peak"]) for d in during]
peak = sorted(peaks)[len(peaks) // 2] if peaks else float(end["peak"])
late = int(end.get("late", 0))
rx_audio = int(end["audio"]) + late
ratio = rx_audio / sound_sent if sound_sent else 0.0
db = 20 * math.log10(peak / 0.5) if peak > 0 else -99
rx_lat = [int(d["depthMs"]) + int(d["outMs"]) for d in during]
checks = {
    f"audio frames received {rx_audio}/{sound_sent} sent with sound = {ratio:.1%} (≥ 90 %; {late} of them arrived too late to play)": sound_sent > 0 and ratio >= 0.90,
    f"peak {peak:.3f} = {db:+.2f} dB vs 0.5 (±3 dB; sender's max {max_sent:.3f})": abs(db) <= 3,
    f"path {path} (want {want}; per second during the tone: {','.join(paths) or '-'})": path == want,
}
print()
print(f"== MĒDU Echo e2e: desktop → {target} over {want}, quality {quality} (sent as {sent_quality}), stream {stream}")
print(f"   sender: frames={frames_sent} sound={sound_sent} receiver rows={rows}")
print(f"   receiver end: " + " ".join(f"{k}={v}" for k, v in end.items() if k != "stream"))
if lat:
    lat.sort()
    print(f"   latency (sender's PING/PONG: rtt/2 + buffer + output): median {lat[len(lat)//2]:.1f} ms, range {lat[0]:.1f}–{lat[-1]:.1f} ms over {len(lat)} readings")
else:
    print("   latency: no PONG reached the sender")
if rx_lat:
    print(f"   receiver buffer+output: median {sorted(rx_lat)[len(rx_lat)//2]} ms, range {min(rx_lat)}–{max(rx_lat)} ms")
for k, ok in checks.items():
    print(f"   {'ok  ' if ok else 'FAIL'} {k}")
verdict = all(checks.values())
print(f"RESULT: {'PASS' if verdict else 'FAIL'}")
sys.exit(0 if verdict else 1)
PY
RC=$?
[ $RC -ne 0 ] && { echo "--- desktop (tail)"; grep -v '^ECHO' "$WORK/desktop.txt" | tail -15; echo "--- receiver (tail)"; tail -8 "$WORK/logcat.txt"; }
exit $RC
