#!/bin/sh
# shellcheck disable=SC2034 # BIN and CORES_DIR are read by common.sh
zypper -q -n install --allow-unsigned-rpm /r/zchat-[0-9]*.rpm /r/zchat-core-[0-9]*.rpm >/dev/null 2>&1 || echo INSTALL-FAILED
# The container skips Recommends (openssh-clients); a normal install pulls it in.
zypper -q -n install openssh-clients python3 dbus-1-daemon gtk4-tools adwaita-icon-theme glycin-loaders dejavu-fonts >/dev/null 2>&1
zchat --version; zchat-core version
BIN=/usr/bin/zchat CORES_DIR=/usr/lib/zchat
. /rel/verify/common.sh
