#!/bin/sh
# shellcheck disable=SC2034 # BIN and CORES_DIR are read by common.sh
xbps-install -Syu -y xbps >/dev/null 2>&1
xbps-install -y -R /r -S zchat >/dev/null 2>&1 || echo INSTALL-FAILED
xbps-install -y -S python3 dbus gtk4 ruby dejavu-fonts-ttf >/dev/null 2>&1
zchat --version; zchat-core version
BIN=/usr/bin/zchat CORES_DIR=/usr/lib/zchat
. /rel/verify/common.sh
