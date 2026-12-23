#!/bin/sh
# In the Debian container: the .deb packages (client + core variant).
set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq && apt-get install -y -qq --no-install-recommends cargo rustc libgtk-4-dev libadwaita-1-dev ruby-dev libclang-dev clang pkg-config build-essential dpkg-dev git ca-certificates >/dev/null
cp -R "/w/src/zchat-$VER" /build && cd /build
# The cores go where Cargo.toml's deb assets look for them.
mkdir -p target/cores && tar -xzf "/w/zchat-cores-$VER-linux.tar.gz" -C target/cores --strip-components=1 --wildcards '*/zchat-core-*'
export ZCHAT_GIT_HASH=$GIT_HASH
cargo install cargo-deb --version "~2.7" --locked -q
~/.cargo/bin/cargo-deb -q --locked
~/.cargo/bin/cargo-deb -q --locked --variant core
cp target/debian/*.deb /out/
