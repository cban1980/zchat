#!/bin/sh
# shellcheck disable=SC2034 # BIN and CORES_DIR are read by common.sh
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq /r/zchat_*_amd64.deb /r/zchat-core_*_amd64.deb >/dev/null 2>&1 || echo INSTALL-FAILED
apt-get install -y -qq python3 dbus-daemon libgtk-4-bin ruby >/dev/null 2>&1
zchat --version; zchat-core version
BIN=/usr/bin/zchat CORES_DIR=/usr/lib/zchat
. /rel/verify/common.sh
