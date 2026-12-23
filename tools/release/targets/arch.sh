#!/bin/bash
# In the Arch container: the pacman package, built from the tag by makepkg.
set -e
pacman -Syu --noconfirm --needed base-devel git sudo >/dev/null
useradd -m builder && echo 'builder ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/builder
mkdir /build
# Build this tag rather than the PKGBUILD's GitHub URL.
# shellcheck disable=SC2016 # $url, $pkgver are PKGBUILD text
sed 's|"zchat::git+$url.git#tag=v$pkgver"|"zchat::git+file:///w/repo.git#tag=v$pkgver"|' "/w/src/zchat-$VER/packaging/arch/PKGBUILD" > /build/PKGBUILD
grep -q 'git+file' /build/PKGBUILD
# makepkg uses a source file that is already next to the PKGBUILD.
cp "/w/zchat-cores-$VER-linux.tar.gz" /build/
chown -R builder /build
sudo -u builder git config --global --add safe.directory '*'
cd /build && sudo -u builder sh -c 'makepkg -s --noconfirm >/build/makepkg.log 2>&1' || { tail -40 /build/makepkg.log; exit 1; }
cp /build/zchat-[0-9]*.pkg.tar.zst /out/
