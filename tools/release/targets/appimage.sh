#!/bin/sh
# In the Debian container: the x86_64 AppImage, with the cores bundled.
set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq && apt-get install -y -qq --no-install-recommends cargo rustc libgtk-4-dev libadwaita-1-dev ruby-dev libclang-dev pkg-config build-essential git ca-certificates curl file patchelf librsvg2-dev >/dev/null
cp -R "/w/src/zchat-$VER" /build && cd /build && mkdir -p target/cores && cp /w/cores/* target/cores/
export ZCHAT_GIT_HASH=$GIT_HASH
packaging/appimage/build-appimage.sh >/build/ai.log 2>&1 || { tail -40 /build/ai.log; exit 1; }
cp target/appimage/*.AppImage "/out/zchat-$VER-x86_64.AppImage"
chmod +x /out/*.AppImage && "/out/zchat-$VER-x86_64.AppImage" --appimage-extract-and-run --version
