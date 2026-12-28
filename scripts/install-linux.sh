#!/bin/sh
# Build and install for the current user (binary, icon and launcher entry).
set -e
cd "$(dirname "$0")/.."
# The "quick" profile (Cargo.toml): as fast a program as a release, built in a fraction of the time.
cargo build --profile quick
install -Dm755 target/quick/medu "$HOME/.local/bin/medu"
install -Dm644 ui/icons/app-icon.svg "$HOME/.local/share/icons/hicolor/scalable/apps/pe.boniface.medu.svg"
mkdir -p "$HOME/.local/share/applications"
sed "s|^Exec=.*|Exec=$HOME/.local/bin/medu|" packaging/linux/pe.boniface.medu.desktop \
    > "$HOME/.local/share/applications/pe.boniface.medu.desktop"
# Older installs used other names ("cadenza", then "medu"); remove those leftovers.
rm -f "$HOME/.local/share/icons/hicolor/scalable/apps/cadenza.svg" "$HOME/.local/share/applications/cadenza.desktop" \
      "$HOME/.local/share/icons/hicolor/scalable/apps/medu-waveform-outlined.svg" "$HOME/.local/share/applications/medu.desktop"
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" >/dev/null 2>&1 || true
fi
# The icon keeps its name when the artwork changes, so KDE's panel and menu keep
# showing the old picture until told to reload.
command -v kbuildsycoca6 >/dev/null 2>&1 && kbuildsycoca6 >/dev/null 2>&1 || true
command -v dbus-send >/dev/null 2>&1 && dbus-send --session --type=signal /KIconLoader org.kde.KIconLoader.iconChanged int32:0 2>/dev/null || true
echo "Installed. Launch MĒDU from your application menu or run: medu"
