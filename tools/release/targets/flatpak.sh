#!/bin/bash
# In the flatpak-builder container (--privileged): the x86_64 Flatpak bundle.
# /cache persists the builder state and the generated cargo-sources.json.
set -e
cp -R "/w/src/zchat-$VER" /build && cd /build
mkdir -p target/cores && cp /w/cores/* target/cores/ && chmod +x target/cores/*
# Vendored crates for the offline build, keyed on Cargo.lock.
key=$(sha256sum Cargo.lock | cut -c1-16)
mkdir -p /cache/cargo-sources
if [ -f "/cache/cargo-sources/$key.json" ]; then
  cp "/cache/cargo-sources/$key.json" packaging/flatpak/cargo-sources.json
else
  gen=/tmp/flatpak-cargo-generator.py
  curl -sfLo "$gen" "https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/$FLATPAK_CARGO_GEN_COMMIT/cargo/flatpak-cargo-generator.py"
  echo "$FLATPAK_CARGO_GEN_SHA256  $gen" | sha256sum -c -
  python3 -m venv /tmp/venv
  /tmp/venv/bin/pip install -q aiohttp tomlkit
  /tmp/venv/bin/python -I "$gen" Cargo.lock -o packaging/flatpak/cargo-sources.json
  cp packaging/flatpak/cargo-sources.json "/cache/cargo-sources/$key.json"
fi
flatpak install -y --noninteractive flathub org.freedesktop.Sdk.Extension.rust-stable//26.08 org.freedesktop.Sdk.Extension.llvm22//26.08 >/dev/null
flatpak-builder --disable-rofiles-fuse --force-clean --state-dir=/cache/builder --repo=/tmp/repo /tmp/build-flatpak packaging/flatpak/io.github.cban1980.zchat.yml
flatpak build-bundle /tmp/repo "/out/zchat-$VER-x86_64.flatpak" io.github.cban1980.zchat --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo
