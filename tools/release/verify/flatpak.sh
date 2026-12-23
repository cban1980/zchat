#!/bin/sh
# shellcheck disable=SC2034 # BIN and CORES_DIR are read by common.sh
flatpak install -y --noninteractive /r/zchat-*-x86_64.flatpak >/dev/null 2>&1 || echo INSTALL-FAILED
flatpak run io.github.cban1980.zchat --version
# Wrappers that run the sandboxed app the way the smoke runner runs a binary.
export ZCHAT=/e2e/bin/zchat-e2e-fp CONFIG_DIR=$HOME/.var/app/io.github.cban1980.zchat/config/zchat
export PATH=/b:$PATH
export SCEN="main themes"
BIN=/b/zchat-fp CORES_DIR=''
. /rel/verify/common.sh
