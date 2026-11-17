#!/bin/sh
# Build and install for the current user (binary, icon and launcher entry).
set -e
cd "$(dirname "$0")/.."
cargo build --release
install -Dm755 target/release/cadenza "$HOME/.local/bin/medu"
install -Dm644 ui/icons/app.svg "$HOME/.local/share/icons/hicolor/scalable/apps/medu-waveform-outlined.svg"
install -Dm644 ui/icons/app.svg "$HOME/.local/share/icons/hicolor/scalable/apps/cadenza.svg"
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor"
fi
mkdir -p "$HOME/.local/share/applications"
cat > "$HOME/.local/share/applications/cadenza.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=MĒDU
Comment=Jellyfin music player
Exec=$HOME/.local/bin/medu
Icon=medu-waveform-outlined
Categories=AudioVideo;Audio;Player;
StartupWMClass=cadenza
DESKTOP
echo "Installed. Launch MĒDU from your application menu or run: medu"
