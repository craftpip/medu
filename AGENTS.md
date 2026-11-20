# Medu — agent notes

## Running a test copy of the app

- Never start a test copy with plain `dbus-run-session`. Use `scripts/isolated-run.sh <binary>`, for example
  `CADENZA_HOME=... CADENZA_SCRIPT="wait:3;quit" scripts/isolated-run.sh ./target/debug/cadenza`.
  The crate, binary and `CADENZA_*` variables still use the app's old name; the app is Medu.
- Why: a stock `dbus-run-session` bus starts its own `xdg-desktop-portal-kde`, `ksecretd` and `xdg-document-portal` whenever the app's toolkit touches them. They outlive the bus and stay attached to the real desktop. By 2026-11-20, 182 had built up and pinned all 6 CPU cores whenever a window was dragged, and each leftover document portal unmounted `/run/user/1000/doc`, which broke every Flatpak app.
- The wrapper uses `scripts/test-bus.conf`, which has no service directories, so nothing can be started on the test bus. The app's own single-instance name and MPRIS still work there.
- To check for leaks: `pgrep -c -x ksecretd` should print 1.
