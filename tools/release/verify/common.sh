# shellcheck shell=sh
# Sourced by the per-target verify scripts, inside the clean test container,
# after the package is installed. Inputs:
#   E2E_HOST   the throwaway ssh server container (a different libc)
#   BIN        the zchat binary to run the GUI smoke test with
#   CORES_DIR  where the package puts the cores (empty: skip the count)
#   SCEN       smoke scenarios
# Prints the lines verify.sh judges: "cores: N in DIR", "[smoke] x: ok|fail",
# "e2e: ok|FAIL".
[ -z "$CORES_DIR" ] || { n=0; for c in "$CORES_DIR"/zchat-core-*; do [ -e "$c" ] && n=$((n+1)); done; echo "cores: $n in $CORES_DIR"; }
# shellcheck disable=SC2086 # SCEN is a word list
{
  sh /zc/tools/smoke/core-setup-e2e.sh "$E2E_HOST" 22 srv /e2e/key
  python3 /zc/tools/smoke/smoke.py --no-user-bus --binary "$BIN" --out /out $SCEN
} 2>&1
