#!/bin/sh
# shellcheck disable=SC2034 # BIN and CORES_DIR are read by common.sh
pacman -Syu --noconfirm >/dev/null 2>&1
pacman -U --noconfirm /r/*.pkg.tar.zst >/dev/null 2>&1 || echo INSTALL-FAILED
pacman -S --noconfirm --needed python dbus >/dev/null 2>&1
zchat --version; zchat-core version
BIN=/usr/bin/zchat CORES_DIR=/usr/lib/zchat
. /rel/verify/common.sh
