#!/bin/bash
# Fail if .github/workflows/release.yml and tools/release/images.env disagree
# on the pinned images, the flatpak generator pin or the core arches.
# Run from anywhere; CI-less, needs only bash and grep.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
wf=$here/../../.github/workflows/release.yml
# shellcheck source=images.env
. "$here/images.env"
rc=0
digests() { grep -oE '[a-z0-9./-]+@sha256:[0-9a-f]{64}' "$1" | sort -u; }
want=$(grep -E '^IMG_' "$here/images.env" | sed 's/^[A-Z_]*=//' | sort -u)
have=$(digests "$wf")
if [ "$want" != "$have" ]; then
  echo "drift: images differ (< images.env, > release.yml)" >&2
  diff <(echo "$want") <(echo "$have") >&2 || true
  rc=1
fi
for v in "$FLATPAK_CARGO_GEN_COMMIT" "$FLATPAK_CARGO_GEN_SHA256"; do
  grep -q "$v" "$wf" || { echo "drift: $v is not in release.yml" >&2; rc=1; }
done
for a in $CORE_ARCHES; do
  grep -q "arch: $a," "$wf" || { echo "drift: core arch $a is not in release.yml's matrix" >&2; rc=1; }
done
n=$(grep -c 'arch: [a-z0-9_]*,' "$wf" || true)
[ "$n" = "$(echo "$CORE_ARCHES" | wc -w)" ] || { echo "drift: release.yml has $n core arches, images.env has $(echo "$CORE_ARCHES" | wc -w)" >&2; rc=1; }
[ $rc = 0 ] && echo "release.yml and tools/release/images.env agree"
exit $rc
