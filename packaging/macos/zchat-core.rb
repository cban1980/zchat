# Homebrew formula for the headless zchat-core bouncer only (no GTK/Ruby).
#   brew install --HEAD ./packaging/macos/zchat-core.rb && brew services start zchat-core
class ZchatCore < Formula
  desc "Headless IRC bouncer core for the zchat client"
  homepage "https://github.com/cban1980/zchat"
  url "https://github.com/cban1980/zchat/archive/refs/tags/v0.2.0.tar.gz"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000" # update on release
  license "GPL-2.0-or-later"
  head "https://github.com/cban1980/zchat.git", branch: "main"

  depends_on "rust" => :build

  conflicts_with "zchat", because: "both install `zchat-core`"

  def install
    system "cargo", "install", "--no-default-features", "--bin", "zchat-core", *std_cargo_args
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
