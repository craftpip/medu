#!/bin/bash
# Build a self-contained macOS application with its Finder/Dock icon.
set -euo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] || { echo 'This script requires macOS.' >&2; exit 1; }
cargo build --release --no-default-features
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP="$PWD/target/macos/MĒDU.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" target/macos/Medu.iconset
cp target/release/medu "$APP/Contents/MacOS/medu"
xcrun swiftc scripts/macos-icon.swift -module-cache-path "$PWD/target/macos/swift-cache" -o target/macos/render-icon
target/macos/render-icon ui/icons/app-icon.svg target/macos/Medu.iconset
iconutil -c icns target/macos/Medu.iconset -o "$APP/Contents/Resources/Medu.icns"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleDisplayName</key><string>MĒDU</string>
<key>CFBundleName</key><string>MĒDU</string>
<key>CFBundleExecutable</key><string>medu</string>
<key>CFBundleIdentifier</key><string>app.cadenza.player</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$VERSION</string>
<key>CFBundleVersion</key><string>$VERSION</string>
<key>CFBundleIconFile</key><string>Medu.icns</string>
<key>NSHighResolutionCapable</key><true/>
<key>LSMinimumSystemVersion</key><string>13.0</string>
</dict></plist>
PLIST
# MEDU_SIGN_IDENTITY: a code-signing identity in the keychain (Developer ID, or a local one). macOS
# ties privacy permissions (Screen & System Audio Recording, for Echo) to the signature: with the
# default ad-hoc signature every build is a new app to it and loses them; a fixed identity keeps them.
codesign --force --deep --sign "${MEDU_SIGN_IDENTITY:--}" "$APP"
plutil -lint "$APP/Contents/Info.plist"
codesign --verify --deep --strict "$APP"
printf 'Built %s\n' "$APP"
