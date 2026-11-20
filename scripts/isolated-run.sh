#!/bin/bash
# Run a command (usually a test copy of the app) on its own private session bus
# that can't start services. Use this instead of plain `dbus-run-session`, which
# leaks desktop portals and breaks Flatpak apps; see scripts/test-bus.conf.
#   scripts/isolated-run.sh "$BIN"   (the Medu binary)
exec dbus-run-session --config-file="$(dirname "$(readlink -f "$0")")/test-bus.conf" -- "$@"
