#!/bin/sh
# Build a self-contained Windows tree of zchat in MSYS2 (UNTESTED; the Rust
# sources need the phase-2 portability changes before this compiles).
# Run in an MSYS2 UCRT64 shell (x86_64) or CLANGARM64 shell (Windows on ARM):
#   pacman -S --needed $MINGW_PACKAGE_PREFIX-{rust,gtk4,libadwaita,ruby,clang,pkgconf,ntldd,librsvg} git
#   packaging/windows/build-msys2.sh        → target/windows/zchat/ (+ zchat-<ver>-<arch>.zip)
# Then build the installer with Inno Setup: iscc packaging/windows/zchat.iss
set -eu
top=$(cd "$(dirname "$0")/../.." && pwd)
cd "$top"
: "${MINGW_PREFIX:?run this in an MSYS2 UCRT64/CLANGARM64 shell}"
ver=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
case "$MSYSTEM_CARCH" in aarch64) arch=arm64 ;; *) arch=x64 ;; esac
dest=target/windows/zchat
rm -rf "$dest"
mkdir -p "$dest/bin" "$dest/lib" "$dest/share"

export LIBCLANG_PATH="$MINGW_PREFIX/bin"
export RUBY="$MINGW_PREFIX/bin/ruby.exe"
cargo build --release --locked
cp target/release/zchat.exe target/release/zchat-core.exe "$dest/bin/"

# All MinGW DLLs the executables (and GTK's loadable modules) need.
copy_deps() {
	ntldd -R "$@" 2>/dev/null | sed -n 's/.*=> \(.*\.dll\).*/\1/Ip' | tr '\\' '/' |
		while read -r dll; do
			dll=$(cygpath -u "$dll")
			case "$dll" in "$MINGW_PREFIX"/*) cp -n "$dll" "$dest/bin/" ;; esac
		done
}
copy_deps "$dest/bin/zchat.exe"

# GDK-Pixbuf loaders (SVG icons), GSettings schemas, icons.
cp -R "$MINGW_PREFIX/lib/gdk-pixbuf-2.0" "$dest/lib/"
rm -f "$dest"/lib/gdk-pixbuf-2.0/2.10.0/loaders/*.a
copy_deps "$dest"/lib/gdk-pixbuf-2.0/2.10.0/loaders/*.dll
mkdir -p "$dest/share/glib-2.0/schemas"
cp "$MINGW_PREFIX"/share/glib-2.0/schemas/org.gtk.gtk4.*.xml "$dest/share/glib-2.0/schemas/" 2>/dev/null || true
glib-compile-schemas "$dest/share/glib-2.0/schemas"
mkdir -p "$dest/share/icons"
cp -R "$MINGW_PREFIX/share/icons/Adwaita" "$MINGW_PREFIX/share/icons/hicolor" "$dest/share/icons/"
mkdir -p "$dest/share/icons/hicolor/scalable/apps"
cp data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg "$dest/share/icons/hicolor/scalable/apps/"
gtk4-update-icon-cache -q -f "$dest/share/icons/hicolor" 2>/dev/null || true

# Ruby standard library: Windows Ruby finds it relative to its DLL
# (bin/../lib/ruby/<ver>), so keep the same layout.
cp -R "$MINGW_PREFIX/lib/ruby" "$dest/lib/"
rm -rf "$dest"/lib/ruby/gems/*/cache "$dest"/lib/ruby/gems/*/doc
copy_deps "$dest"/lib/ruby/*/*-mingw*/*.so "$dest"/lib/ruby/*/*-mingw*/enc/*.so

mkdir -p "$dest/share/zchat/scripts"
cp data/scripts/*.rb "$dest/share/zchat/scripts/"
cp LICENSE README.md "$dest/"

# Icon for the installer and shortcuts.
if command -v rsvg-convert >/dev/null && command -v magick >/dev/null; then
	tmp=$(mktemp -d)
	for s in 16 32 48 256; do
		rsvg-convert -w $s -h $s data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg -o "$tmp/$s.png"
	done
	magick "$tmp"/16.png "$tmp"/32.png "$tmp"/48.png "$tmp"/256.png "$dest/zchat.ico"
fi

(cd target/windows && rm -f "zchat-$ver-windows-$arch.zip" && zip -qr "zchat-$ver-windows-$arch.zip" zchat)
echo "built $top/$dest and target/windows/zchat-$ver-windows-$arch.zip"
