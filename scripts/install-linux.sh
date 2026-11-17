#!/bin/sh
# Build and install for the current user (binary, icon and launcher entry).
set -e
cd "$(dirname "$0")/.."
cargo build --release
install -Dm755 target/release/cadenza "$HOME/.local/bin/cadenza"
install -Dm644 ui/icons/app.svg "$HOME/.local/share/icons/hicolor/scalable/apps/cadenza.svg"
mkdir -p "$HOME/.local/share/applications"
cat > "$HOME/.local/share/applications/cadenza.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Cadenza
Comment=Jellyfin music player
Exec=$HOME/.local/bin/cadenza
Icon=cadenza
Categories=AudioVideo;Audio;Player;
StartupWMClass=cadenza
DESKTOP
echo "Installed. Launch Cadenza from your application menu or run: cadenza"
