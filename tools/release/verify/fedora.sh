#!/bin/sh
# shellcheck disable=SC2034 # BIN and CORES_DIR are read by common.sh
dnf -y -q install /r/zchat-[0-9]*.rpm /r/zchat-core-[0-9]*.rpm >/dev/null 2>&1 || echo INSTALL-FAILED
dnf -y -q install python3 dbus-daemon ruby >/dev/null 2>&1
zchat --version; zchat-core version
BIN=/usr/bin/zchat CORES_DIR=/usr/lib/zchat
. /rel/verify/common.sh
