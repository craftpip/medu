#!/bin/sh
# Build dist/medu-<version>-x86_64.flatpak, a single-file bundle: flatpak install --user medu-*.flatpak
# Needs flatpak-builder (or the org.flatpak.Builder Flatpak) and Flathub as a remote for the SDK.
set -e
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
if command -v flatpak-builder >/dev/null 2>&1; then builder=flatpak-builder; else builder="flatpak run org.flatpak.Builder"; fi
$builder --user --force-clean --disable-rofiles-fuse --install-deps-from=flathub --repo=flatpak-repo --state-dir=.flatpak-builder \
  flatpak-build packaging/flatpak/pe.boniface.medu.yml
mkdir -p dist
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
  flatpak-repo "dist/medu-$version-x86_64.flatpak" pe.boniface.medu
echo "dist/medu-$version-x86_64.flatpak"
