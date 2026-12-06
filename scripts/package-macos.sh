#!/bin/sh
# Package the macOS release on a Mac: a universal (Apple Silicon + Intel) MĒDU.app, zipped to
# dist/medu-<version>-macos-universal.zip. Needs both Rust targets and rsvg-convert (librsvg).
set -e
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin
app="dist/MĒDU.app"
rm -rf "$app" && mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/medu" \
  target/aarch64-apple-darwin/release/medu target/x86_64-apple-darwin/release/medu

# Icon: the app icon SVG rendered at every size macOS asks for.
set_dir=dist/medu.iconset && rm -rf "$set_dir" && mkdir -p "$set_dir"
for size in 16 32 128 256 512; do
  rsvg-convert -w $size -h $size ui/icons/app-icon.svg -o "$set_dir/icon_${size}x${size}.png"
  rsvg-convert -w $((size * 2)) -h $((size * 2)) ui/icons/app-icon.svg -o "$set_dir/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$set_dir" -o "$app/Contents/Resources/medu.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>MĒDU</string>
  <key>CFBundleDisplayName</key><string>MĒDU</string>
  <key>CFBundleIdentifier</key><string>pe.boniface.medu</string>
  <key>CFBundleExecutable</key><string>medu</string>
  <key>CFBundleIconFile</key><string>medu</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
</dict>
</plist>
PLIST

# Not notarised: an ad-hoc signature lets it run once the user allows it.
codesign --force --deep --sign - "$app"
zip_name="dist/medu-$version-macos-universal.zip"
rm -f "$zip_name"
ditto -c -k --keepParent "$app" "$zip_name"
echo "$zip_name"
