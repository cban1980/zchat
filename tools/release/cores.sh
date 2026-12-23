#!/bin/bash
# Host step: the static bouncer cores for every server arch, then the cores
# tarball. x86_64/aarch64/armv7 come from packaging/build-cores.sh (musl
# targets), the rest from cargo-zigbuild (the same split as release.yml).
#
# Environment (set by build.sh): SRC_TREE (the unpacked tag), OUT_CORES (where
# the cores end up), CORES_TARBALL, CARGO_TARGET_DIR, ZCHAT_GIT_HASH, VER,
# CORE_ARCHES. ZIG_DIR: a directory holding the zig binary, if zig is not on
# PATH. Needs rustup, clang, make, and zig + cargo-zigbuild.
set -euo pipefail

[ -z "${ZIG_DIR:-}" ] || PATH=$ZIG_DIR:$PATH
export PATH="$HOME/.cargo/bin:$PATH"
for c in cargo rustup zig make; do
  command -v "$c" >/dev/null || { echo "cores: '$c' not found (see packaging/README.md, \"Local release builds\")" >&2; exit 1; }
done
command -v cargo-zigbuild >/dev/null || cargo install cargo-zigbuild --locked
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl armv7-unknown-linux-musleabihf \
  riscv64gc-unknown-linux-musl powerpc64le-unknown-linux-musl loongarch64-unknown-linux-musl s390x-unknown-linux-gnu

cd "$SRC_TREE"
rm -f "$CARGO_TARGET_DIR"/cores/zchat-core-*
CARGO_FLAGS=--locked packaging/build-cores.sh x86_64 aarch64 armv7

# arch:rust target:zigbuild target. s390x musl is tier 3: glibc 2.17 instead.
for p in riscv64:riscv64gc-unknown-linux-musl:riscv64gc-unknown-linux-musl \
         ppc64le:powerpc64le-unknown-linux-musl:powerpc64le-unknown-linux-musl \
         loongarch64:loongarch64-unknown-linux-musl:loongarch64-unknown-linux-musl \
         s390x:s390x-unknown-linux-gnu:s390x-unknown-linux-gnu.2.17; do
  a=${p%%:*}; rest=${p#*:}; t=${rest%%:*}; z=${rest#*:}
  echo "==> zchat-core for $a ($z)"
  CARGO_PROFILE_RELEASE_STRIP=symbols cargo zigbuild -q --release --locked --no-default-features --bin zchat-core --target "$z"
  cp "$CARGO_TARGET_DIR/$t/release/zchat-core" "$CARGO_TARGET_DIR/cores/zchat-core-$a"
done

mkdir -p "$OUT_CORES"
rm -f "$OUT_CORES"/zchat-core-*
for a in $CORE_ARCHES; do cp "$CARGO_TARGET_DIR/cores/zchat-core-$a" "$OUT_CORES/"; done
make -s cores-dist TARGET_DIR="$CARGO_TARGET_DIR" CORE_ARCHES="$CORE_ARCHES"
cp "$CARGO_TARGET_DIR/dist/zchat-cores-$VER-linux.tar.gz" "$CORES_TARBALL"
file "$OUT_CORES"/* || true
tar -tzvf "$CORES_TARBALL"

# Smoke test, as release.yml does: run each core that this machine can run
# (the host's, and foreign ones under qemu-user when installed).
host=$(uname -m)
for a in $CORE_ARCHES; do
  q=qemu-$a; [ "$a" != armv7 ] || q=qemu-arm
  if [ "$a" = "$host" ]; then run=
  elif command -v "$q" >/dev/null; then run=$q
  else echo "cores: $a not run (no $q)"; continue
  fi
  # The s390x core is glibc-dynamic: it needs the cross libc as qemu's prefix.
  if [ "$a" = s390x ] && [ -d /usr/s390x-linux-gnu ]; then export QEMU_LD_PREFIX=/usr/s390x-linux-gnu
  elif [ "$a" = s390x ]; then echo "cores: s390x not run (no /usr/s390x-linux-gnu)"; continue
  fi
  echo "cores: $a: $($run "$OUT_CORES/zchat-core-$a" version)"
done
