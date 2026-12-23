#!/bin/bash
# Install each built package in a clean container of its own distribution and
# check it: the seven cores in the package's lib dir, the GUI smoke scenarios
# (offscreen, tools/smoke/smoke.py) and `zchat --setup-core` end to end against
# a throwaway sshd container of a *different* libc (tools/smoke/core-setup-e2e.sh).
# Containers and the network are named zchat-rel-<pid>* and removed afterwards.
#
#   tools/release/verify.sh [--dry-run] WORKDIR VERSION [target...]
#
# WORKDIR is build.sh's per-version directory (pkg/<target>/ and work/src).
# Writes WORKDIR/verify/<target>.txt and prints "<target> pass|FAIL: why".
# Exit status: 0 if every target passed.
# SMOKE_SCENARIOS overrides the scenario list.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=images.env
. "$here/images.env"
DRY=0; [ "${1:-}" != --dry-run ] || { DRY=1; shift; }
B=${1:?usage: verify.sh [--dry-run] WORKDIR VERSION [target...]}; VER=${2:?}; shift 2
TARGETS=${*:-deb fedora suse apk void arch tar appimage flatpak}
SC=${SMOKE_SCENARIOS:-main prefs-general themes external-ruby core-setup script-watch}
RUN=$$
ncores=$(echo "$CORE_ARCHES" | wc -w)
NET=zchat-rel-$RUN

x() { if [ $DRY = 1 ]; then printf '+'; printf ' %q' "$@"; echo; else "$@"; fi; }

# target -> image the package is installed in, and image of the ssh server
# (a different libc from the client: glibc clients upload to musl and vice versa).
case_img() {
  case $1 in
    deb) img=$IMG_DEBIAN srv=$IMG_ALPINE ;;
    fedora | appimage) img=$IMG_FEDORA srv=$IMG_ALPINE ;;
    suse) img=$IMG_TUMBLEWEED srv=$IMG_ALPINE ;;
    apk) img=$IMG_ALPINE srv=$IMG_DEBIAN ;;
    void) img=$IMG_VOID srv=$IMG_ALPINE ;;
    arch | tarball) img=$IMG_ARCH srv=$IMG_ALPINE ;;
    flatpak) img=$IMG_FLATPAK srv=$IMG_ALPINE ;;
    *) return 1 ;;
  esac
}

cleanup() { for t in $TARGETS; do docker rm -f "$NET-$t" >/dev/null 2>&1; done; docker network rm "$NET" >/dev/null 2>&1; }
if [ $DRY = 0 ]; then trap cleanup EXIT; fi

x mkdir -p "$B/e2e" "$B/verify"
if [ $DRY = 1 ] || [ ! -f "$B/e2e/key" ]; then
  # A throwaway key pair for the ssh server.
  x docker run --rm -v "$B/e2e:/e2e" "$IMG_ALPINE" sh -c 'apk add -q openssh-keygen && ssh-keygen -q -t ed25519 -N "" -f /e2e/key'
fi
x cp "$here/verify/e2e-server.sh" "$B/e2e/server.sh"
x mkdir -p "$B/e2e/bin" && x cp "$here/verify/flatpak-bin/zchat-e2e-fp" "$B/e2e/bin/"
x docker network create "$NET" >/dev/null

rc=0
for t in $TARGETS; do
  case_img "$t" || { echo "$t FAIL: unknown target"; rc=1; continue; }
  [ $DRY = 1 ] || [ -d "$B/pkg/$t" ] || { echo "$t FAIL: no packages in $B/pkg/$t"; rc=1; continue; }
  x docker run -d --rm --name "$NET-$t" --network "$NET" -v "$B/e2e:/e2e:ro" "$srv" sh /e2e/server.sh >/dev/null
  x mkdir -p "$B/smoke/$t"
  opts=()
  [ "$t" != flatpak ] || opts=(--privileged -v "$here/verify/flatpak-bin:/b:ro")
  out=$B/verify/$t.txt
  if [ $DRY = 1 ]; then
    x docker run --rm --network "$NET" "${opts[@]}" -v "$B/work/src/zchat-$VER:/zc:ro" -v "$here:/rel:ro" -v "$B/e2e:/e2e:ro" \
      -v "$B/pkg/$t:/r:ro" -v "$B/smoke/$t:/out" -e "E2E_HOST=$NET-$t" -e "SCEN=$SC" "$img" sh "/rel/verify/$t.sh"
  else
    # The server installs and starts sshd first; the e2e test retries nothing.
    for _ in $(seq 60); do grep -q 'Server listening' <<<"$(docker logs "$NET-$t" 2>&1)" && break; sleep 2; done
    docker run --rm --network "$NET" "${opts[@]}" -v "$B/work/src/zchat-$VER:/zc:ro" -v "$here:/rel:ro" -v "$B/e2e:/e2e:ro" \
      -v "$B/pkg/$t:/r:ro" -v "$B/smoke/$t:/out" -e "E2E_HOST=$NET-$t" -e "SCEN=$SC" "$img" sh "/rel/verify/$t.sh" >"$out.full" 2>&1
    grep -E '^\[smoke\] [a-z-]+: (ok|fail)|^e2e: |zchat|INSTALL|cores:' "$out.full" >"$out"
    docker rm -f "$NET-$t" >/dev/null 2>&1
    why=
    grep -q 'INSTALL-FAILED' "$out" && why="$why install failed;"
    grep -qE '^\[smoke\] [a-z-]+: fail|^e2e: FAIL' "$out" && why="$why failures;"
    grep -q '^e2e: ok' "$out" || why="$why no e2e ok;"
    grep -qE '^\[smoke\] [a-z-]+: ok' "$out" || why="$why no smoke ok;"
    case $t in appimage | flatpak) ;; *) grep -qE "^cores: $ncores in" "$out" || why="$why not $ncores cores;" ;; esac
    if [ -n "$why" ]; then echo "$t FAIL:$why (see $out.full)"; rc=1; else echo "$t pass"; fi
  fi
done
exit $rc
