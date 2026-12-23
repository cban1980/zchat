#!/bin/sh
# In the Fedora / openSUSE container: the .rpm packages. The two differ only
# in the install line; DIST_TAG=.suse for openSUSE, which has no dist tag.
set -e
if command -v dnf >/dev/null; then
  dnf -q -y install rpm-build cargo rust gcc git xz tar 'pkgconfig(gtk4)' 'pkgconfig(libadwaita-1)' ruby-devel clang-devel desktop-file-utils systemd-rpm-macros >/dev/null
else
  zypper -q -n install rpm-build cargo rust gcc git xz tar gzip 'pkgconfig(gtk4)' 'pkgconfig(libadwaita-1)' ruby-devel clang-devel desktop-file-utils systemd-rpm-macros >/dev/null
fi
git config --global --add safe.directory '*'
# A real checkout of the tag: make-vendor.sh archives HEAD.
git clone -q --branch "v$VER" /w/repo.git /build && cd /build
packaging/rpm/make-vendor.sh
# Source2 of the spec: the cores tarball (a release asset, here the local one).
cp "/w/zchat-cores-$VER-linux.tar.gz" "$(rpm --eval %_sourcedir)/"
export ZCHAT_GIT_HASH=$GIT_HASH
rpmbuild -ba ${DIST_TAG:+--define "dist $DIST_TAG"} packaging/rpm/zchat.spec >/build/rpm.log 2>&1 || { tail -60 /build/rpm.log; exit 1; }
# Not the -debuginfo/-debugsource subpackages.
cp "$(rpm --eval %_rpmdir)"/*/zchat-[0-9]*.rpm "$(rpm --eval %_rpmdir)"/*/zchat-core-[0-9]*.rpm /out/
