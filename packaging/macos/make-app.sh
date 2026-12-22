#!/bin/sh
# Build zchat.app on macOS (UNTESTED). The app uses GTK4/libadwaita/Ruby from
# Homebrew (it is not self-contained: `brew install gtk4 libadwaita ruby
# adwaita-icon-theme` must be present on the Mac that runs it). For a fully
# relocatable bundle use gtk-mac-bundler, plus a Ruby built with
# --enable-load-relative (Homebrew's is not).
# Also builds a universal2 zchat-core (arm64 + x86_64) for "Set up core".
#   packaging/macos/make-app.sh     → target/macos/zchat.app, target/macos/zchat-core-macos-universal
set -eu
top=$(cd "$(dirname "$0")/../.." && pwd)
cd "$top"
out=target/macos
ver=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
brew=$(brew --prefix)

RUBY="$(brew --prefix ruby)/bin/ruby"
LIBCLANG_PATH="$(brew --prefix llvm)/lib"
export RUBY LIBCLANG_PATH
export PKG_CONFIG_PATH="$brew/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
cargo build --release --locked

# Universal core (pure Rust + ring; needs both rustup targets).
rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
for t in aarch64-apple-darwin x86_64-apple-darwin; do
	cargo build --release --locked --no-default-features --bin zchat-core --target "$t"
done
mkdir -p "$out"
lipo -create -output "$out/zchat-core-macos-universal" \
	target/aarch64-apple-darwin/release/zchat-core target/x86_64-apple-darwin/release/zchat-core

app="$out/zchat.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/scripts"
install -m755 target/release/zchat "$app/Contents/MacOS/zchat-bin"
install -m755 "$out/zchat-core-macos-universal" "$app/Contents/MacOS/zchat-core"
install -m644 data/scripts/*.rb "$app/Contents/Resources/scripts/"
cat > "$app/Contents/MacOS/zchat" <<'SH'
#!/bin/sh
# Finder starts apps with a minimal PATH; make Homebrew (ssh, ruby) reachable.
for p in /opt/homebrew/bin /usr/local/bin; do [ -d "$p" ] && PATH="$p:$PATH"; done
export PATH
here=$(cd "$(dirname "$0")" && pwd)
export ZCHAT_CORE_BINARY="${ZCHAT_CORE_BINARY:-$here/zchat-core}"
exec "$here/zchat-bin" "$@"
SH
chmod 755 "$app/Contents/MacOS/zchat"

# Icon: render the SVG to .icns when rsvg-convert is available.
if command -v rsvg-convert >/dev/null; then
	set_dir=$(mktemp -d)/zchat.iconset
	mkdir -p "$set_dir"
	for s in 16 32 128 256 512; do
		rsvg-convert -w $s -h $s data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg -o "$set_dir/icon_${s}x${s}.png"
		rsvg-convert -w $((s*2)) -h $((s*2)) data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg -o "$set_dir/icon_${s}x${s}@2x.png"
	done
	iconutil -c icns "$set_dir" -o "$app/Contents/Resources/zchat.icns"
fi

sed "s/@VERSION@/$ver/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
codesign --force --deep --sign - "$app" 2>/dev/null || true # ad-hoc (Apple Silicon needs a signature)
echo "built $app"
