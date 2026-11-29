#!/bin/sh
# Build and install for the current user (binary, icon and launcher entry).
set -e
cd "$(dirname "$0")/.."
cargo build --release
install -Dm755 target/release/medu "$HOME/.local/bin/medu"
install -Dm644 ui/icons/app-icon.svg "$HOME/.local/share/icons/hicolor/scalable/apps/medu-waveform-outlined.svg"
# Older installs used the name "cadenza"; remove those leftovers.
rm -f "$HOME/.local/share/icons/hicolor/scalable/apps/cadenza.svg" "$HOME/.local/share/applications/cadenza.desktop"
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor"
fi
mkdir -p "$HOME/.local/share/applications"
cat > "$HOME/.local/share/applications/medu.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=MĒDU
Comment=Jellyfin music player
Exec=$HOME/.local/bin/medu
Icon=medu-waveform-outlined
Categories=AudioVideo;Audio;Player;
StartupWMClass=medu
DESKTOP
# The icon keeps its name when the artwork changes, so KDE's panel and menu keep
# showing the old picture until told to reload.
command -v kbuildsycoca6 >/dev/null 2>&1 && kbuildsycoca6 >/dev/null 2>&1 || true
command -v dbus-send >/dev/null 2>&1 && dbus-send --session --type=signal /KIconLoader org.kde.KIconLoader.iconChanged int32:0 2>/dev/null || true
echo "Installed. Launch MĒDU from your application menu or run: medu"
