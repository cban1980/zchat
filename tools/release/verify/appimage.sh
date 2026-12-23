#!/bin/sh
# shellcheck disable=SC2034 # BIN and CORES_DIR are read by common.sh
dnf -y -q install python3 dbus-daemon gtk4 openssh-clients >/dev/null 2>&1
export APPIMAGE_EXTRACT_AND_RUN=1
ai=$(ls /r/zchat-*-x86_64.AppImage)
"$ai" --version
# The e2e test runs the AppImage; no cores in a system directory to count.
export ZCHAT=$ai
export SCEN="main prefs-general themes core-setup script-watch"
BIN=$ai CORES_DIR=''
. /rel/verify/common.sh
