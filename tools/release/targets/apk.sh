#!/bin/sh
# In the Alpine container: the .apk packages (zchat, zchat-core, zchat-core-openrc).
set -e
apk add -q alpine-sdk sudo git
adduser -D b && addgroup b abuild && echo 'b ALL=(ALL) NOPASSWD: ALL' >/etc/sudoers.d/b
mkdir -p /home/b/zchat /home/b/distfiles
cp "/w/src/zchat-$VER"/packaging/alpine/* /home/b/zchat/
cp "/w/zchat-$VER.tar.gz" /home/b/zchat/
# The cores come from SRCDEST, like the release asset would.
cp "/w/zchat-cores-$VER-linux.tar.gz" /home/b/distfiles/
chown -R b /home/b
cd /home/b/zchat
# Build this tag rather than the APKBUILD's GitHub URL.
# shellcheck disable=SC2016 # $pkgname is APKBUILD text
sed -i 's|^source="$pkgname-$pkgver.tar.gz::[^ ]*|source="$pkgname-$pkgver.tar.gz|' APKBUILD
# A throwaway signing key: install with `apk add --allow-untrusted`.
su b -c 'abuild-keygen -a -i -n -q && export REPODEST=/home/b/packages SRCDEST=/home/b/distfiles && abuild checksum && abuild -r'
cp /home/b/packages/*/*/*.apk /out/
