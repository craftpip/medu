#!/bin/sh
# Package the Linux release: dist/medu-<version>-linux-x86_64.tar.gz with the app, its icon,
# a menu entry and install.sh (installs for the current user, no root needed).
set -e
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="medu-$version-linux-x86_64"
cargo build --release
rm -rf "dist/$name" && mkdir -p "dist/$name"
cp target/release/medu "dist/$name/medu"
strip "dist/$name/medu" 2>/dev/null || true
cp ui/icons/app-icon.svg "dist/$name/medu.svg"
cp LICENSE "dist/$name/LICENSE"
cat > "dist/$name/install.sh" <<'INSTALL'
#!/bin/sh
# Install MĒDU for the current user: ~/.local/bin/medu plus its icon and menu entry.
set -e
cd "$(dirname "$0")"
install -Dm755 medu "$HOME/.local/bin/medu"
install -Dm644 medu.svg "$HOME/.local/share/icons/hicolor/scalable/apps/medu-waveform-outlined.svg"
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
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" >/dev/null 2>&1 || true
echo "Installed. Launch MĒDU from your application menu or run: medu"
INSTALL
chmod +x "dist/$name/install.sh"
tar -C dist -czf "dist/$name.tar.gz" "$name"
echo "dist/$name.tar.gz"
