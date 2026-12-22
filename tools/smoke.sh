#!/bin/sh
# GUI smoke test: see tools/smoke/smoke.py. Builds zchat first.
set -e
cd "$(dirname "$0")/.."
[ -n "$SMOKE_NO_BUILD" ] || cargo build --quiet --bin zchat
exec python3 tools/smoke/smoke.py "$@"
