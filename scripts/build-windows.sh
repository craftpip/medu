#!/bin/sh
# Cross-compile the Windows build from Linux.
# Needs: rustup target add x86_64-pc-windows-gnu, and the mingw-w64 toolchain
# (Debian/Ubuntu: gcc-mingw-w64-x86-64-posix g++-mingw-w64-x86-64-posix).
set -e
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cargo build --release --target x86_64-pc-windows-gnu
mkdir -p dist
cp target/x86_64-pc-windows-gnu/release/medu.exe "dist/medu-$version-windows-x86_64.exe"
echo "dist/medu-$version-windows-x86_64.exe"
