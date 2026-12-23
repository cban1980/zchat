#!/bin/sh
# In the Void container, with /vp a void-packages checkout: the .xbps packages.
set -e
xbps-install -Syu -y xbps >/dev/null 2>&1 || true
xbps-install -Sy -y bash git >/dev/null
git config --global --add safe.directory '*'
cp -a "/w/src/zchat-$VER"/packaging/void/srcpkgs/zchat "/w/src/zchat-$VER"/packaging/void/srcpkgs/zchat-core /vp/srcpkgs/
# Build this tag rather than the template's GitHub URLs: both distfiles
# (the source tarball and the cores) are put where xbps-src looks first.
src=/vp/hostdir/sources/zchat-$VER
mkdir -p "$src"
cp "/w/zchat-$VER.tar.gz" "$src/v$VER.tar.gz"
cp "/w/zchat-cores-$VER-linux.tar.gz" "$src/"
sums=$(cd "$src" && sha256sum "v$VER.tar.gz" "zchat-cores-$VER-linux.tar.gz" | cut -d' ' -f1 | paste -sd' ')
sed -i "s/^checksum=.*/checksum=\"$sums\"/" /vp/srcpkgs/zchat/template
cd /vp
# The container is the build root (xbps-src "ethereal" mode).
export XBPS_ALLOW_CHROOT_BREAKOUT=yes XBPS_CHROOT_CMD=ethereal ZCHAT_GIT_HASH=$GIT_HASH
rm -rf masterdir masterdir-*; ln -s / masterdir
./xbps-src binary-bootstrap 2>&1 | tail -5
./xbps-src pkg zchat
# The whole repository (index included): verify installs from it.
cp -a hostdir/binpkgs/. /out/
