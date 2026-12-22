#!/bin/sh
# Make the rpm sources: zchat-VERSION.tar.gz (git archive of HEAD) and
# zchat-VERSION-vendor.tar.xz (cargo vendor) in $1 (default ~/rpmbuild/SOURCES).
set -eu
top=$(git rev-parse --show-toplevel)
ver=$(sed -n 's/^version = "\(.*\)"/\1/p' "$top/Cargo.toml" | head -n1)
out=${1:-$HOME/rpmbuild/SOURCES}
mkdir -p "$out"
cd "$top"
git archive --prefix="zchat-$ver/" -o "$out/zchat-$ver.tar.gz" HEAD
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cargo vendor --quiet --locked --versioned-dirs "$tmp/vendor" >/dev/null
tar -C "$tmp" -cJf "$out/zchat-$ver-vendor.tar.xz" vendor
echo "wrote $out/zchat-$ver.tar.gz and $out/zchat-$ver-vendor.tar.xz"
