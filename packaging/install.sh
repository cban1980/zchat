#!/bin/sh
# Install an unpacked zchat release tarball.
#
#   ./install.sh                 into ~/.local (or /usr/local when run as root)
#   ./install.sh --prefix DIR    somewhere else
#   ./install.sh --uninstall     remove what this script installed
#
# Runtime dependencies: gtk4, libadwaita >= 1.6, ruby (the version zchat was
# built against), openssh (for the bouncer core).
set -eu

here=$(cd "$(dirname "$0")" && pwd)
if [ "$(id -u)" = 0 ]; then prefix=/usr/local; else prefix="$HOME/.local"; fi
uninstall=no
while [ $# -gt 0 ]; do
  case "$1" in
    --prefix) prefix=$2; shift 2 ;;
    --prefix=*) prefix=${1#*=}; shift ;;
    --uninstall) uninstall=yes; shift ;;
    -h | --help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "install.sh: unknown option $1" >&2; exit 2 ;;
  esac
done

app=io.github.cban1980.zchat
files="bin/zchat bin/zchat-core share/applications/$app.desktop
share/metainfo/$app.metainfo.xml share/icons/hicolor/scalable/apps/$app.svg
share/icons/hicolor/symbolic/apps/$app-symbolic.svg share/licenses/zchat/LICENSE"

if [ "$uninstall" = yes ]; then
  for f in $files; do rm -f "$prefix/$f"; done
  rm -rf "$prefix/lib/zchat" "$prefix/share/zchat" "$prefix/share/doc/zchat"
  echo "zchat removed from $prefix"
  exit 0
fi

mkdir -p "$prefix"
# bin/zchat-core is a relative symlink into lib/zchat: copy it as a link.
(cd "$here" && tar -cf - bin lib share) | (cd "$prefix" && tar --no-same-owner -xf -)
gtk-update-icon-cache -qtf "$prefix/share/icons/hicolor" 2>/dev/null || true
update-desktop-database -q "$prefix/share/applications" 2>/dev/null || true
echo "zchat installed into $prefix"
case ":$PATH:" in
  *":$prefix/bin:"*) ;;
  *) echo "note: $prefix/bin is not in your PATH" ;;
esac
