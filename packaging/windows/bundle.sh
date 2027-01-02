#!/bin/bash
# Build the Windows client and everything it needs to run into
# target/windows/zchat/. Run in an MSYS2 UCRT64 shell with the packages of
# .github/workflows/windows.yml. Then the installer:
#   iscc packaging/windows/zchat.iss
#
# Bouncer cores (Linux binaries the client uploads to servers) are included
# when they are in target/cores/.
set -euo pipefail
cd "$(dirname "$0")/../.."
: "${MINGW_PREFIX:?run this in an MSYS2 UCRT64 shell}"
dest=target/windows/zchat

cargo build --release --locked --bin zchat

rm -rf "$dest"
mkdir -p "$dest"/{bin,lib,share/icons,share/glib-2.0/schemas}
cp target/release/zchat.exe "$dest/bin/"
# GLib runs these: starting programs, and the private message bus that keeps
# zchat to one instance.
cp "$MINGW_PREFIX"/bin/{gspawn-win64-helper,gspawn-win64-helper-console,gdbus}.exe "$dest/bin/"

# GDK-Pixbuf's loaders (SVG icons, previews).
cp -R "$MINGW_PREFIX/lib/gdk-pixbuf-2.0" "$dest/lib/"
find "$dest/lib" -name '*.a' -delete

# The DLLs all of that links, recursively, as far as they come from MSYS2.
mapfile -t programs < <(find "$dest" -name '*.exe' -o -name '*.dll')
ntldd -R "${programs[@]}" | sed -n 's/.*=> \(.*\.dll\) (.*/\1/Ip' | sort -u |
    while IFS= read -r dll; do
        dll=$(cygpath -u "$dll")
        case $dll in
        "$MINGW_PREFIX"/bin/*) cp -u "$dll" "$dest/bin/" ;;
        esac
    done

cp "$MINGW_PREFIX"/share/glib-2.0/schemas/org.gtk.gtk4.*.xml "$dest/share/glib-2.0/schemas/"
glib-compile-schemas "$dest/share/glib-2.0/schemas"
cp -R "$MINGW_PREFIX"/share/icons/{Adwaita,hicolor} "$dest/share/icons/"
rm -rf "$dest/share/icons/Adwaita/cursors"
cp -R data/icons/hicolor/. "$dest/share/icons/hicolor/"
gtk4-update-icon-cache -q -t -f "$dest/share/icons/hicolor"

mkdir -p "$dest/share/zchat/scripts" "$dest/share/licenses"
cp data/scripts/*.rb "$dest/share/zchat/scripts/"
for l in gtk4 libadwaita glib2 pango cairo gdk-pixbuf2 librsvg; do
    if [ -d "$MINGW_PREFIX/share/licenses/$l" ]; then
        cp -R "$MINGW_PREFIX/share/licenses/$l" "$dest/share/licenses/"
    fi
done
cp LICENSE README.md "$dest/"

if compgen -G 'target/cores/zchat-core-*' >/dev/null; then
    mkdir -p "$dest/lib/zchat"
    cp target/cores/zchat-core-* "$dest/lib/zchat/"
fi
echo "$dest: $(du -sh "$dest" | cut -f1), $(find "$dest/bin" -name '*.dll' | wc -l) DLLs"
