#!/bin/bash
# Local release pipeline: build every Linux artifact of a release from a git
# tag, in pinned containers, then verify them. The offline equivalent of
# .github/workflows/release.yml, for when Actions is unavailable. See
# packaging/README.md ("Local release builds").
#
#   tools/release/build.sh [options] VERSION|TAG [target...]
#
# targets (default: all):  cores tarball arch deb fedora suse apk void appimage flatpak
# (extra: source = just the git archive of the tag, as dist/zchat-<ver>-source.tar.gz)
# (tarball is the generic .tar.gz; every target needs the cores, built first
# unless --reuse-cores)
#
# options:
#   --dry-run       print the commands instead of running them
#   --out DIR       output root (default: target/release-local)
#   --cache DIR     persistent caches: cargo target for the cores, void-packages,
#                   flatpak-builder (default: $XDG_CACHE_HOME/zchat-release)
#   --jobs N        package builds in parallel (default 3)
#   --reuse-cores   keep the cores already in OUT/VERSION/work/cores
#   --no-tests      skip `cargo test` in the tarball build
#   --no-verify     do not install and test the packages afterwards
#
# environment: ZIG_DIR (directory with the zig binary, for the cores).
#
# Result, in OUT/VERSION/: dist/ (everything a release uploads + SHA256SUMS),
# SUMMARY.txt, status, logs/<target>.log, verify/, pkg/<target>/, work/.
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
# shellcheck source=images.env
. "$here/images.env"

DRY=0 OUT=$repo/target/release-local CACHE=${XDG_CACHE_HOME:-$HOME/.cache}/zchat-release
JOBS=3 REUSE_CORES=0 TESTS=1 VERIFY=1
while [ $# -gt 0 ]; do
  case $1 in
    --dry-run) DRY=1 ;;
    --out) OUT=$2; shift ;;
    --cache) CACHE=$2; shift ;;
    --jobs) JOBS=$2; shift ;;
    --reuse-cores) REUSE_CORES=1 ;;
    --no-tests) TESTS=0 ;;
    --no-verify) VERIFY=0 ;;
    -h | --help) sed -n '2,/^set -uo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    -*) echo "build.sh: unknown option $1" >&2; exit 2 ;;
    *) break ;;
  esac
  shift
done
[ $# -ge 1 ] || { echo "usage: build.sh [options] VERSION|TAG [target...]" >&2; exit 2; }
TAG=v${1#v}; VER=${TAG#v}; shift
ALL="cores tarball arch deb fedora suse apk void appimage flatpak"
TARGETS=${*:-$ALL}
for t in $TARGETS; do case " $ALL source " in *" $t "*) ;; *) echo "build.sh: unknown target $t (have: $ALL)" >&2; exit 2 ;; esac; done
want() { case " $TARGETS " in *" $1 "*) return 0 ;; esac; return 1; }
# Everything but the source tarball needs the cores.
need_cores() { want cores || [ $REUSE_CORES = 1 ] || TARGETS="cores $TARGETS"; }
[ "$TARGETS" = cores ] || [ "$TARGETS" = source ] || need_cores

git -C "$repo" rev-parse --verify -q "refs/tags/$TAG^{commit}" >/dev/null || { echo "build.sh: no tag $TAG in $repo" >&2; exit 1; }
GIT_HASH=$(git -C "$repo" rev-parse --short "$TAG^{commit}")
tag_ver=$(git -C "$repo" show "$TAG:Cargo.toml" | sed -n 's/^version = "\(.*\)"/\1/p' | head -n1)
[ "$tag_ver" = "$VER" ] || { echo "build.sh: $TAG has Cargo.toml version $tag_ver" >&2; exit 1; }

B=$OUT/$VER W=$OUT/$VER/work
case $OUT in /*) ;; *) OUT=$PWD/$OUT; B=$OUT/$VER; W=$B/work ;; esac
SRC=$W/src/zchat-$VER CORES=$W/cores CORES_TAR=$W/zchat-cores-$VER-linux.tar.gz

# x CMD...: run, or in a dry run print.
x() { if [ $DRY = 1 ]; then printf '+'; printf ' %q' "$@"; echo; else "$@"; fi; }
# A container build. The work dir is mounted read-only at /w, the target's
# output dir at /out, its script at /b.sh.
#   inner TARGET SCRIPT IMAGE SHELL [extra docker options...]
inner() {
  local t=$1 script=$2 img=$3 sh=$4; shift 4
  x mkdir -p "$B/pkg/$t"
  x docker run --rm -v "$W:/w:ro" -v "$B/pkg/$t:/out" -v "$here/targets/$script:/b.sh:ro" \
    -e "VER=$VER" -e "GIT_HASH=$GIT_HASH" -e "CORE_ARCHES=$CORE_ARCHES" -e "RUN_TESTS=$TESTS" "$@" "$img" "$sh" /b.sh
}

run_source() { :; }   # prepare() has made it
run_cores() {
  x env "SRC_TREE=$SRC" "OUT_CORES=$CORES" "CORES_TARBALL=$CORES_TAR" "CARGO_TARGET_DIR=$CACHE/cores-target" \
    "ZCHAT_GIT_HASH=$GIT_HASH" "VER=$VER" "CORE_ARCHES=$CORE_ARCHES" ${ZIG_DIR:+"ZIG_DIR=$ZIG_DIR"} bash "$here/cores.sh"
}
run_deb() { inner deb deb.sh "$IMG_DEBIAN" sh; }
run_fedora() { inner fedora rpm.sh "$IMG_FEDORA" sh -e DIST_TAG=; }
run_suse() { inner suse rpm.sh "$IMG_TUMBLEWEED" bash -e DIST_TAG=.suse; }
run_apk() { inner apk apk.sh "$IMG_ALPINE" sh; }
run_arch() { inner arch arch.sh "$IMG_ARCH" bash; }
run_appimage() { inner appimage appimage.sh "$IMG_DEBIAN" sh; }
run_tarball() { inner tarball tarball.sh "$IMG_ARCH" bash; }
run_void() {
  # A throwaway copy of a void-packages clone (xbps-src writes into it).
  if [ ! -d "$CACHE/void-packages/.git" ]; then
    x mkdir -p "$CACHE" && x git clone -q --depth 1 https://github.com/void-linux/void-packages.git "$CACHE/void-packages"
  fi
  x rm -rf "$B/void-vp" && x cp -a "$CACHE/void-packages" "$B/void-vp"
  inner void void.sh "$IMG_VOID" sh -v "$B/void-vp:/vp"
}
run_flatpak() {
  x mkdir -p "$CACHE/flatpak"
  inner flatpak flatpak.sh "$IMG_FLATPAK" bash --privileged -v "$CACHE/flatpak:/cache" \
    -e "FLATPAK_CARGO_GEN_COMMIT=$FLATPAK_CARGO_GEN_COMMIT" -e "FLATPAK_CARGO_GEN_SHA256=$FLATPAK_CARGO_GEN_SHA256"
}

# The source: git archive of the tag (what the distro recipes build), the same
# as a tarball, and a bare clone of the tag for the recipes that want git.
prepare() {
  x rm -rf "$W/src" "$W/repo.git" "$W/zchat-$VER.tar.gz"
  x mkdir -p "$W/src" "$W/cores" "$B/logs"
  x git -C "$repo" archive --prefix="zchat-$VER/" -o "$W/zchat-$VER.tar.gz" "$TAG"
  x tar -C "$W/src" -xzf "$W/zchat-$VER.tar.gz"
  x git clone -q --bare --branch "$TAG" "$repo" "$W/repo.git"
}

fix_owner() {
  [ $DRY = 1 ] || [ ! -d "$OUT" ] || docker run --rm -v "$OUT:/o" "$IMG_ALPINE" chown -R "$(id -u):$(id -g)" /o >/dev/null 2>&1
}

STATUS=$B/status
# run_one TARGET: log to logs/TARGET.log, record the exit code.
run_one() {
  local t=$1 rc
  if [ $DRY = 1 ]; then "run_$t"; return; fi
  echo "$(date +%T) start $t"
  "run_$t" >"$B/logs/$t.log" 2>&1; rc=$?
  echo "$t $rc" >>"$STATUS"
  echo "$(date +%T) done  $t (exit $rc)"
}

[ $DRY = 1 ] || trap fix_owner EXIT
echo "zchat $VER ($TAG, $GIT_HASH) -> $B  targets:$TARGETS"
[ $DRY = 1 ] || { mkdir -p "$B"; : >"$STATUS"; }

have_cores=0; [ $REUSE_CORES = 1 ] && [ -f "$CORES_TAR" ] && have_cores=1
[ $REUSE_CORES = 0 ] || [ $have_cores = 1 ] || [ $DRY = 1 ] || { echo "build.sh: --reuse-cores but no $CORES_TAR" >&2; exit 1; }
prepare

fail=0
if want cores && [ $have_cores = 0 ]; then
  run_one cores
  [ $DRY = 1 ] || grep -q '^cores 0$' "$STATUS" || { echo "cores failed: see $B/logs/cores.log" >&2; fail=1; }
fi

if [ $fail = 0 ]; then
  for t in $TARGETS; do
    [ "$t" != cores ] || continue
    if [ $DRY = 1 ]; then run_one "$t"; continue; fi
    while [ "$(jobs -rp | wc -l)" -ge "$JOBS" ]; do wait -n; done
    run_one "$t" &
  done
  wait
fi
[ $DRY = 1 ] || fix_owner

# dist/: what a release uploads, plus SHA256SUMS.
collect() {
  x rm -rf "$B/dist" && x mkdir -p "$B/dist"
  if want cores || [ $REUSE_CORES = 1 ]; then
    for a in $CORE_ARCHES; do x install -m755 "$CORES/zchat-core-$a" "$B/dist/zchat-core-$VER-linux-$a"; done
    x cp "$CORES_TAR" "$B/dist/"
  fi
  for t in $TARGETS; do
    case $t in
      cores) ;;
      source) x cp "$W/zchat-$VER.tar.gz" "$B/dist/zchat-$VER-source.tar.gz" ;;
      void) x cp "$B"/pkg/void/*.xbps "$B/dist/" ;;
      tarball) x cp "$B"/pkg/tarball/*.tar.gz "$B/dist/" ;;
      *) x cp "$B/pkg/$t"/* "$B/dist/" ;;
    esac
  done
  [ $DRY = 1 ] && { echo "+ (cd $B/dist && sha256sum -- * > SHA256SUMS)"; return; }
  (cd "$B/dist" && sha256sum -- * >SHA256SUMS)
}
collect

if [ $VERIFY = 1 ] && [ $fail = 0 ] && [ -n "$(for t in $TARGETS; do case $t in cores | source) ;; *) echo x ;; esac; done)" ]; then
  vt=$(for t in $TARGETS; do case $t in cores | source) ;; *) echo "$t" ;; esac; done)
  # shellcheck disable=SC2086 # word list
  if [ $DRY = 1 ]; then "$here/verify.sh" --dry-run "$B" "$VER" $vt
  else "$here/verify.sh" "$B" "$VER" $vt | tee "$B/verify.txt"; fi
fi

[ $DRY = 1 ] && exit 0
{
  echo "zchat $VER ($TAG, $GIT_HASH) built $(date -u +%FT%TZ)"
  echo "-- build (exit code per target; 0 = ok)"; cat "$STATUS"
  [ ! -f "$B/verify.txt" ] || { echo "-- verify"; cat "$B/verify.txt"; }
  echo "-- dist"; ls -l "$B/dist"
} >"$B/SUMMARY.txt"
cat "$B/SUMMARY.txt"
! grep -qv ' 0$' "$STATUS" && [ $fail = 0 ] && ! grep -q 'FAIL' "$B/verify.txt" 2>/dev/null
