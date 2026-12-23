#!/bin/bash
# In the Arch container: the generic Linux x86_64 tarball (cargo test, make dist).
set -e
pacman -Syu --noconfirm --needed base-devel git rust gtk4 libadwaita ruby clang pkgconf >/dev/null
cp -R "/w/src/zchat-$VER" /build && cd /build
mkdir -p target/cores && cp /w/cores/* target/cores/ && chmod +x target/cores/*
export ZCHAT_GIT_HASH=$GIT_HASH
cargo build -q --release --locked --bin zchat
[ "${RUN_TESTS:-1}" = 0 ] || cargo test -q --release --locked
make dist CORE_ARCHES="$CORE_ARCHES" >/dev/null
for z in target/dist/*/bin/zchat; do "$z" --version; done
cp target/dist/*.tar.gz /out/
