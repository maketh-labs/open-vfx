#!/bin/sh
# Builds the release archives into target/dist. Nothing is tagged or uploaded.
#   scripts/release.sh <directory with THIRD-PARTY.txt and RUST-STANDARD-LIBRARY.html>
# Needs: rustup target add {aarch64,x86_64}-apple-darwin {aarch64,x86_64}-unknown-linux-musl x86_64-pc-windows-gnu, and mingw-w64.
set -eu
notices=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."
version=v$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
dist=$PWD/target/dist
rm -rf "$dist" && mkdir -p "$dist"
# no path of the machine it was built on ends up in the binary
remap="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/openvfx"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
for pair in macos-aarch64:aarch64-apple-darwin macos-x86_64:x86_64-apple-darwin \
  linux-aarch64:aarch64-unknown-linux-musl linux-x86_64:x86_64-unknown-linux-musl windows-x86_64:x86_64-pc-windows-gnu; do
  name=openvfx-$version-${pair%%:*} target=${pair#*:}
  RUSTFLAGS=$remap cargo build --release --locked --target "$target"
  stage=$(mktemp -d)
  mkdir "$stage/notices" && cp "$notices/THIRD-PARTY.txt" "$notices/RUST-STANDARD-LIBRARY.html" "$stage/notices/"
  case $target in
    *windows*)
      cp "target/$target/release/openvfx.exe" "$stage/"
      (cd "$stage" && zip -qrX "$dist/$name.zip" openvfx.exe notices) ;;
    *)
      cp "target/$target/release/openvfx" "$stage/"
      COPYFILE_DISABLE=1 tar -C "$stage" --uid 0 --gid 0 --uname '' --gname '' -czf "$dist/$name.tar.gz" openvfx notices ;;
  esac
  rm -rf "$stage"
done
cd "$dist" && shasum -a 256 openvfx-* > SHA256SUMS && cat SHA256SUMS
