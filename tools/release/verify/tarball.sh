#!/bin/sh
# shellcheck disable=SC2034 # BIN and CORES_DIR are read by common.sh
pacman -Syu --noconfirm --needed gtk4 libadwaita ruby openssh python dbus >/dev/null 2>&1
cd /tmp && tar xzf /r/zchat-*-linux-x86_64.tar.gz && cd zchat-*-linux-x86_64 && ./install.sh >/dev/null || echo INSTALL-FAILED
cd /
zchat --version; zchat-core version
BIN=/usr/local/bin/zchat CORES_DIR=/usr/local/lib/zchat
. /rel/verify/common.sh
