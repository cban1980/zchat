#!/bin/sh
# Build zchat-<arch>.AppImage with linuxdeploy + its GTK plugin.
# Run on the OLDEST distro you want to support that still has libadwaita >= 1.6
# (Debian 13 "trixie" is a good base; see the appimage job in .github/workflows/release.yml).
#   packaging/appimage/build-appimage.sh            # from the repo root
# Needs: cargo, gtk4/libadwaita/ruby dev packages, clang, curl, file, patchelf.
set -eu
top=$(cd "$(dirname "$0")/../.." && pwd)
arch=$(uname -m)
work=${WORK:-$top/target/appimage}
tools=$work/tools
appdir=$work/AppDir
rm -rf "$appdir"
mkdir -p "$tools" "$appdir"

fetch() { [ -x "$tools/$1" ] || { curl -fsSL -o "$tools/$1" "$2"; chmod +x "$tools/$1"; }; }
fetch linuxdeploy "https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-$arch.AppImage"
# The plugin is pinned to a commit. linuxdeploy only publishes a rolling
# "continuous" build; set LINUXDEPLOY_SHA256 to require a known checksum.
fetch linuxdeploy-plugin-gtk.sh "https://raw.githubusercontent.com/linuxdeploy/linuxdeploy-plugin-gtk/7a3fbc31a9e5075073ff8790f26effbac5f84453/linuxdeploy-plugin-gtk.sh"
if [ -n "${LINUXDEPLOY_SHA256:-}" ]; then
  echo "$LINUXDEPLOY_SHA256  $tools/linuxdeploy" | sha256sum -c -
fi

cd "$top"
cargo build --release --locked

# Ruby: libruby is pulled in by linuxdeploy (ldd); its stdlib is not, so copy
# it and point the embedded VM at it from the AppRun hook.
rubylib=$(ruby -e 'print RbConfig::CONFIG["rubylibdir"]')
rubyarch=$(ruby -e 'print RbConfig::CONFIG["archdir"]')
rubyver=$(ruby -e 'print RbConfig::CONFIG["ruby_version"]')
mkdir -p "$appdir/usr/lib/ruby/$rubyver"
cp -a "$rubylib/." "$appdir/usr/lib/ruby/$rubyver/"
mkdir -p "$appdir/usr/lib/ruby/$rubyver/$(basename "$rubyarch")"
cp -a "$rubyarch/." "$appdir/usr/lib/ruby/$rubyver/$(basename "$rubyarch")/"
mkdir -p "$appdir/apprun-hooks"
cat > "$appdir/apprun-hooks/zchat-ruby.sh" <<HOOK
export RUBYLIB="\$APPDIR/usr/lib/ruby/$rubyver:\$APPDIR/usr/lib/ruby/$rubyver/$(basename "$rubyarch")\${RUBYLIB:+:\$RUBYLIB}"
HOOK

install -Dm755 target/release/zchat-core "$appdir/usr/bin/zchat-core"
install -Dm644 data/scripts/*.rb -t "$appdir/usr/share/zchat/scripts/"

export DEPLOY_GTK_VERSION=4
export OUTPUT="zchat-$arch.AppImage"
export APPIMAGE_EXTRACT_AND_RUN=1 # no FUSE in containers
cd "$work"
"$tools/linuxdeploy" --appdir "$appdir" \
	-e "$top/target/release/zchat" \
	-d "$top/data/io.github.cban1980.zchat.desktop" \
	-i "$top/data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg" \
	--plugin gtk
# The gtk plugin's hook forces GDK_BACKEND=x11 (no native Wayland, and no
# start at all without XWayland) and GTK_THEME=Adwaita:<light|dark>, which
# overrides zchat's own (dark by default) styling. GTK 4 picks the backend
# itself; GTK_THEME is only set if the user sets APPIMAGE_GTK_THEME.
hook="$appdir/apprun-hooks/linuxdeploy-plugin-gtk.sh"
# shellcheck disable=SC2016 # the hook's own variables, expanded at run time
sed -i -e '/^export GDK_BACKEND=x11/d' -e '/^APPIMAGE_GTK_THEME=/d' \
	-e 's/^export GTK_THEME="\$APPIMAGE_GTK_THEME".*/[ -z "${APPIMAGE_GTK_THEME:-}" ] || export GTK_THEME="$APPIMAGE_GTK_THEME"/' "$hook"
if grep -q '^export GDK_BACKEND\|^export GTK_THEME\|^APPIMAGE_GTK_THEME=' "$hook"; then
  echo "build-appimage: could not patch $hook" >&2
  exit 1
fi
# Static cores for "Set up core on server…" (zchat looks in usr/lib/zchat
# next to its binary): packaging/build-cores.sh output, or the release's
# zchat-core-<arch> files copied to target/cores/. Added after linuxdeploy's
# ELF pass, which would set an rpath on them and try to resolve the foreign
# s390x core's libc.
for c in "$top"/target/cores/zchat-core-*; do
  [ -f "$c" ] && install -Dm755 "$c" "$appdir/usr/lib/zchat/${c##*/}"
done
[ -n "$(ls "$appdir/usr/lib/zchat" 2>/dev/null)" ] ||
  echo "warning: no static cores in target/cores; the AppImage can only upload its glibc core" >&2
# Pack with linuxdeploy's own appimage plugin, which leaves the files alone.
[ -d "$tools/linuxdeploy-root" ] ||
  (cd "$tools" && ./linuxdeploy --appimage-extract >/dev/null && mv squashfs-root linuxdeploy-root)
ARCH=$arch "$tools/linuxdeploy-root/usr/bin/linuxdeploy-plugin-appimage" --appdir "$appdir"
echo "built $work/$OUTPUT"
