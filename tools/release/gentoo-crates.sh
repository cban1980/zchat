#!/bin/sh
# Make zchat-<ver>-crates.tar.xz, the vendored crates the Gentoo ebuild
# builds with (unpacked: vendor/<crate>/), from the tag v<ver>.
#   tools/release/gentoo-crates.sh 0.2.5 [outdir]
set -eu
ver=$1
out=$(cd "${2:-.}" && pwd)
repo=$(cd "$(dirname "$0")/../.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
git -C "$repo" archive --prefix=src/ "v$ver" | tar -x -C "$tmp"
cd "$tmp/src"
cargo vendor --locked -q "$tmp/vendor" >/dev/null
tar -C "$tmp" --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 \
    -cJf "$out/zchat-$ver-crates.tar.xz" vendor
echo "$out/zchat-$ver-crates.tar.xz"
