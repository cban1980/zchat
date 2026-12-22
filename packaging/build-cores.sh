#!/bin/sh
# Build the static (musl) zchat-core bouncer for the given server
# architectures and collect them as target/cores/zchat-core-<arch>.
#
#   packaging/build-cores.sh [x86_64] [aarch64] [armv7]   (default: all three)
#
# Needs `rustup target add <triple>` for each arch (or your distro's Rust musl
# target packages) and clang + rust-lld (or ld.lld) — see .cargo/config.toml
# and packaging/README.md.
# Extra cargo flags can be passed in CARGO_FLAGS (e.g. --locked / --frozen).
set -eu

cd "$(dirname "$0")/.."
[ $# -gt 0 ] || set -- x86_64 aarch64 armv7
target_dir=${CARGO_TARGET_DIR:-target}
out="$target_dir/cores"
mkdir -p "$out"
# Host CFLAGS (e.g. makepkg's -march=x86-64) would break the cross builds.
unset CFLAGS CXXFLAGS LDFLAGS

for arch in "$@"; do
  case "$arch" in
    x86_64) triple=x86_64-unknown-linux-musl ;;
    aarch64 | arm64) arch=aarch64; triple=aarch64-unknown-linux-musl ;;
    armv7 | armv7l | armhf) arch=armv7; triple=armv7-unknown-linux-musleabihf ;;
    *) echo "build-cores: unknown arch '$arch' (x86_64, aarch64, armv7)" >&2; exit 2 ;;
  esac
  # Fall back to the system ld.lld when the toolchain has no rust-lld.
  linker_var=CARGO_TARGET_$(echo "$triple" | tr 'a-z-' 'A-Z_')_LINKER
  if ! eval "[ -n \"\${$linker_var:-}\" ]"; then
    sysroot=$(rustc --print sysroot)
    if ! ls "$sysroot"/lib/rustlib/*/bin/rust-lld >/dev/null 2>&1 && command -v ld.lld >/dev/null; then
      export "$linker_var=ld.lld"
    fi
  fi
  echo "==> zchat-core for $arch ($triple)"
  # shellcheck disable=SC2086
  CARGO_PROFILE_RELEASE_STRIP=symbols cargo build --release ${CARGO_FLAGS:-} \
    --target "$triple" --no-default-features --bin zchat-core
  cp -f "$target_dir/$triple/release/zchat-core" "$out/zchat-core-$arch"
done
ls -l "$out"
