# Homebrew formula for the zchat client (+ its core). Tap install:
#   brew install --HEAD ./packaging/macos/zchat.rb
# Builds natively, so Apple Silicon and Intel each get their own bottle.
class Zchat < Formula
  desc "XChat/HexChat-style IRC client with Ruby scripting (GTK4/libadwaita)"
  homepage "https://github.com/cban1980/zchat"
  url "https://github.com/cban1980/zchat/archive/refs/tags/v0.2.0.tar.gz"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000" # update on release
  license "GPL-2.0-or-later"
  head "https://github.com/cban1980/zchat.git", branch: "main"

  depends_on "llvm" => :build # libclang for rb-sys/bindgen
  depends_on "pkgconf" => :build
  depends_on "rust" => :build
  depends_on "adwaita-icon-theme"
  depends_on "glib"
  depends_on "gtk4"
  depends_on "libadwaita"
  depends_on "pango"
  depends_on "ruby"

  conflicts_with "zchat-core", because: "both install `zchat-core`"

  def install
    # Homebrew's ruby is keg-only; point rb-sys at it so it links that libruby.
    ENV["RUBY"] = Formula["ruby"].opt_bin/"ruby"
    ENV["LIBCLANG_PATH"] = Formula["llvm"].opt_lib
    system "cargo", "install", *std_cargo_args
    share.install "data/icons"
    (share/"zchat/scripts").install Dir["data/scripts/*.rb"]
  end

  service do
    run [opt_bin/"zchat-core", "serve"]
    keep_alive crashed: true
    log_path var/"log/zchat-core.log"
    error_log_path var/"log/zchat-core.log"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/zchat-core version")
  end
end
