#!/bin/sh
# shellcheck disable=SC2034 # BIN and CORES_DIR are read by common.sh
apk add -q --allow-untrusted /r/zchat-[0-9]*.apk /r/zchat-core-[0-9]*.apk /r/zchat-core-openrc-[0-9]*.apk >/dev/null 2>&1 || echo INSTALL-FAILED
apk add -q python3 dbus gtk4.0 ruby >/dev/null 2>&1
zchat --version; zchat-core version
BIN=/usr/bin/zchat CORES_DIR=/usr/lib/zchat
. /rel/verify/common.sh
