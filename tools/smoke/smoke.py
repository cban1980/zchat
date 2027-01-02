#!/usr/bin/env python3
"""GUI smoke runner for zchat — fully offscreen.

Launches target/debug/zchat with isolated HOME/XDG dirs (mktemp — never the
real ~/.config/zchat) against fakeircd, on GTK's **broadway** backend: a
private `gtk4-broadwayd :N` in the sandbox's XDG_RUNTIME_DIR, so no window is
ever opened on the user's Wayland session (nothing can steal focus). zchat is
driven by a startup Ruby script (tools/smoke/smoke_script.rb: commands arrive
as "!smoke …" PRIVMSGs from the fake server). Screenshots are taken by loading
http://127.0.0.1:<8080+N>/ in a headless browser (Edge / Chromium / Chrome,
throwaway profile); without one, screenshots are skipped and only logs/state
are checked. stderr is scanned for GTK warnings / criticals / panics. Only
PIDs started here are killed.

It never synthesizes input (no wtype / ydotool / uinput / hyprctl dispatch).

By default zchat runs on a private D-Bus session without service activation
(dbus-run-session), so it can't collide with a zchat you have open, starts no
portals and puts no icon in your tray. Scenarios marked user_bus (the tray
check) use your session bus; they refuse if a zchat instance already owns the
app id there. --no-user-bus skips them.

    tools/smoke.sh                      # all scenarios
    tools/smoke.sh main prefs-layout    # some
    tools/smoke.sh --list
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import socket
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "fakeircd"))
from fakeircd import DEFAULT_ISUPPORT, FakeIrcd  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
from dccpeer import Peer  # noqa: E402
from webproxy import WebProxy  # noqa: E402

APP_ID = "io.github.cban1980.zchat"
SCRIPT = Path(__file__).with_name("smoke_script.rb")

PHOTOS_SCRIPT = """
Zchat.register(name: "Photos")
Zchat.preview_site("Photos", links: ["photos.example/p/#"], ask: "https://photos.example/ask?u={link}",
                   pictures: ["photos-cdn.example"], video: true)
Zchat.preview_site("Pages", links: ["photos.example/page/*"])
"""

# Noise caused by the isolated test environment, not by zchat.
ENV_NOISE_RX = re.compile(r"xdg-desktop-portal|org\.a11y\.atspi|RealtimeKit|ServiceUnknown|"
                          r"Unable to register the application|accessibility bus|gdk_frame_timings_submitted")
WARN_RX = re.compile(r"(Gtk|Gdk|GLib|GLib-GObject|Adwaita|Pango|GLib-GIO)-(WARNING|CRITICAL)|"
                     r"\bpanicked\b|RUST_BACKTRACE|\bERROR\b|Segmentation|\[script error", re.I)

CHANNELS = [
    {"name": "#test", "topic": "Smoke test channel — https://example.org ✓ 🦀",
     "members": ["@ChanServ", "@smokebot", "alice", "+bob", "carol", "%dave"],
     "bans": ["*!*@spam.example", "troll!*@*"], "modes": "+nt"},
    {"name": "#second", "topic": "Second channel", "members": ["alice", "erin"]},
]


def isupport(*over: str) -> list:
    """The fake server's default ISUPPORT with some tokens replaced/added (KEY=… or KEY)."""
    keys = {t.split("=", 1)[0] for t in over}
    return [t for t in DEFAULT_ISUPPORT if t.split("=", 1)[0] not in keys] + list(over)


def channels(**test) -> list:
    """CHANNELS with #test's definition updated."""
    return [dict(c, **test) if c["name"] == "#test" else c for c in CHANNELS]


CHANNELS_B = [{"name": "#beta", "topic": "On the beta network", "members": ["@betabot", "zed"]}]

PRIVATE_BUS_CONF = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"""

# Ruby: is #test the open buffer, and how many highlights does it have?
HL_TEST = "Zchat.buffers.find { |b| b[:name] == '#test' }.values_at(:current, :highlights)"

# name -> dict(config overrides, steps). A step is (command, screenshot-name | None, settle secs).
SCENARIOS = {
    "main": {"steps": [
        ("rb:[RUBY_VERSION, RUBY_PLATFORM, Zchat::VERSION]", None, 0.2),
        ("/buffer #test", "main-test-channel", 1.0),
        ("/whois alice", "whois-in-current-window", 1.5),
        ("/buffer #beta", "second-network-channel", 1.0),
        ("/smokeinfo", None, 0.3),
    ], "inject": True},
    "light-theme": {"config": {"appearance": {"theme": "light"}},
                    "steps": [("/buffer #test", "light-theme", 1.0)]},
    "modern-style": {"config": {"layout": {"style": "modern"}},
                     "steps": [("/buffer #test", "layout-modern", 1.0)]},
    "prefs-general": {"steps": [("/prefs", "prefs-general", 1.2)]},
    # Link handlers: a matching link runs its command with the link as one
    # argument (no shell), others don't; a missing program says so.
    "links": {"config": {"behavior": {"link_handlers": [
        {"pattern": "youtube.com", "enabled": True,
         "command": "sh -c 'printf %s \"$1\" > \"$XDG_CONFIG_HOME/linkhit\"' _ {url}"},
        {"pattern": "open.spotify.com", "enabled": True,
         "command": "sh -c 'printf %s \"$1\" > \"$XDG_CONFIG_HOME/linkhit\"' _ {spotify_uri}"},
        {"pattern": "broken.example", "enabled": True, "command": "zchat-no-such-program {url}"},
        {"pattern": "off.example", "enabled": False, "command": "sh -c 'touch \"$XDG_CONFIG_HOME/linkhit\"'"}]}},
     "steps": [
        ("/openurl https://www.youtube.com/watch?v=a;id&b=$(id)'x", None, 1.0),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], 'linkhit')) rescue :none", None, 0.2),
        ("rb:File.delete(File.join(ENV['XDG_CONFIG_HOME'], 'linkhit'))", None, 0.2),
        ("/openurl https://open.spotify.com/intl-sv/track/4uLU6?si=z", None, 1.0),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], 'linkhit')) rescue :none", None, 0.2),
        ("rb:File.delete(File.join(ENV['XDG_CONFIG_HOME'], 'linkhit'))", None, 0.2),
        ("/openurl -browser https://youtube.com/watch?v=b", None, 1.0),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], 'browserhit')) rescue :none", None, 0.2),
        ("/openurl https://off.example/x", None, 1.0),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], 'linkhit')) rescue :none", None, 0.2),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], 'browserhit')) rescue :none", None, 0.2),
        ("/openurl https://broken.example/x", "links-broken", 1.0),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], 'browserhit')) rescue :none", None, 0.2),
    ], "expect": ['"https://www.youtube.com/watch?v=a;id&b=$(id)\'x"', "1", '"spotify:track:4uLU6"', "1",
                  '"https://youtube.com/watch?v=b"', ":none", '"https://off.example/x"',
                  '"https://broken.example/x"']},
    # Link previews, from a stand-in web behind the network's proxy.
    "previews": {"web": True, "config": {"behavior": {"link_previews": "auto"},
                                        "core": {"setup_hint": False}}, "steps": [
        ("/buffer #test", None, 0.5),
        ("inject::alice!a@h PRIVMSG #test :look http://images.example/wide.png nice", None, 0.2),
        ("web:^images.example /wide.png$", None, 5.0),
        ("inject::bob!b@h PRIVMSG #test :https://www.youtube.com/watch?v=dQw4w9WgXcQ", None, 0.2),
        ("web:^i.ytimg.com /vi/dQw4w9WgXcQ/", None, 5.0),
        ("/buffer #test", "previews-image-video", 1.5),
        ("inject::carol!c@h PRIVMSG #test :https://open.spotify.com/intl-sv/track/4uLU6hMCjMI75M1A2tKUQC?si=x",
         None, 0.2),
        ("web:^image-cdn-fa.spotifycdn.com /image/cover$", None, 5.0),
        ("/buffer #test", "previews-spotify", 1.5),
        # Hide it, then show it again.
        ("/preview", "previews-hidden", 1.0),
        ("/preview", None, 0.2),
        ("web:^image-cdn-fa.spotifycdn.com /image/cover$", None, 5.0),
        ("inject::alice!a@h PRIVMSG #test :http://images.example/gone.png http://127.0.0.1/x.png "
         "http://images.example/page.png", None, 0.2),
        ("web:^images.example /page.png$", None, 5.0),
        ("noweb:127.0.0.1", None, 1.0),
        # The last of the three has its result (and button) too.
        ("/preview", None, 0.2),
        ("web:^images.example /page.png$", None, 5.0),
        ("/buffer #test", "previews-failed", 1.0),
        ("inject::alice!a@h PRIVMSG #test :the last line", None, 0.5),
        ("/clear", None, 0.5),
        ("/preview", "previews-none", 0.5)]},
    "previews-click": {"web": True, "config": {"behavior": {"link_previews": "click"}, "core": {"setup_hint": False},
                                              "appearance": {"align_nicks": False}}, "steps": [
        ("/buffer #test", None, 0.5),
        ("inject::alice!a@h PRIVMSG #test :look http://images.example/tall.png", None, 0.2),
        ("noweb:images.example", None, 1.5),
        ("/buffer #test", "previews-button", 0.5),
        ("/preview", None, 0.2),
        ("web:^images.example /tall.png$", None, 5.0),
        ("/buffer #test", "previews-clicked", 1.5)]},
    # A site described by a script (Zchat.preview_site), until the script goes.
    "previews-script": {"web": True, "startup": {"photos.rb": PHOTOS_SCRIPT},
                        "config": {"behavior": {"link_previews": "auto"}, "core": {"setup_hint": False}}, "steps": [
        ("/buffer #test", None, 0.5),
        ("inject::alice!a@h PRIVMSG #test :https://photos.example/x/12?utm_source=x", None, 0.2),
        ("noweb:photos.example", None, 0.5),
        ("inject::alice!a@h PRIVMSG #test :https://photos.example/p/12?utm_source=x", None, 0.2),
        ("web:^cdn.photos-cdn.example /12.png$", None, 5.0),
        ("inject::bob!b@h PRIVMSG #test :https://photos.example/p/13", None, 0.2),
        ("web:^photos.example /ask.*13$", None, 5.0),
        ("noweb:images.example", None, 1.0),
        ("inject::bob!b@h PRIVMSG #test :https://photos.example/page/14", None, 0.2),
        ("web:^photos.example /page/14$", None, 5.0),
        ("/buffer #test", "previews-script", 1.5),
        ("rm:photos.rb", None, 1.5),
        ("inject::bob!b@h PRIVMSG #test :https://photos.example/p/12", None, 0.2),
        ("noweb:photos.example", None, 1.5),
        ("/buffer #test", "previews-script-gone", 0.5)]},
    "previews-script-external": {},
    "previews-off": {"web": True, "steps": [
        ("/buffer #test", None, 0.5),
        ("inject::alice!a@h PRIVMSG #test :look http://images.example/wide.png", None, 0.2),
        ("noweb:images.example", None, 2.0),
        ("/buffer #test", "previews-off", 0.5)]},
    "prefs-links": {"config": {"behavior": {"link_handlers": [
        {"pattern": "youtube.com", "command": "mpv {url}", "enabled": True},
        {"pattern": "open.spotify.com", "command": "spotify --uri={spotify_uri}", "enabled": True}]}},
     "steps": [("/prefs links", "prefs-links", 1.2)]},
    "prefs-appearance": {"steps": [("/prefs appearance", "prefs-appearance", 1.2)]},
    "prefs-layout": {"steps": [("/prefs layout", "prefs-layout", 1.2)]},
    "prefs-interface": {"steps": [("/prefs interface", "prefs-interface", 1.2)]},
    "prefs-notifications": {"steps": [("/prefs notifications", "prefs-notifications", 1.2)]},
    "themes": {"steps": [("/theme", "theme-command", 1.0), ("/theme list", "theme-list", 1.0)]},
    "external-ruby": {"config": {"scripting": {"backend": "external", "ruby": "ruby"}},
                      "steps": [("rb:[RUBY_VERSION, RUBY_ENGINE, Process.pid]", None, 0.2),
                                ("/buffer #test", "external-ruby-backend", 1.0)]},
    "search": {"steps": [("/buffer #test", None, 0.3), ("/find hello", "search-find", 1.2)]},
    "urls": {"steps": [("/buffer #test", None, 0.3), ("/urls", "url-list", 1.2)]},
    "lastlog": {"steps": [("/buffer #test", None, 0.3), ("/lastlog alice", "lastlog", 1.2)]},
    # Switching back to a channel with a long backlog shows its newest line.
    "scrollback": {"steps": [
        ("/buffer #test", None, 0.5),
        ("rb:1500.times { |i| Zchat.print(\"line #{i} \" + 'word ' * (i % 37), buffer: '#test') }; :ok", None, 1.0),
        ("/buffer #beta", None, 0.8),
        # New lines from the server while away.
        ("inject::alice!a@h PRIVMSG #test :while you were away 0 " + "word " * 0, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 1 " + "word " * 1, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 2 " + "word " * 2, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 3 " + "word " * 3, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 4 " + "word " * 4, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 5 " + "word " * 5, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 6 " + "word " * 6, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 7 " + "word " * 7, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 8 " + "word " * 8, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 9 " + "word " * 9, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 10 " + "word " * 10, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 11 " + "word " * 11, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 12 " + "word " * 12, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 13 " + "word " * 13, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 14 " + "word " * 14, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 15 " + "word " * 15, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 16 " + "word " * 16, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 17 " + "word " * 17, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 18 " + "word " * 18, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 19 " + "word " * 19, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 20 " + "word " * 20, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 21 " + "word " * 21, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 22 " + "word " * 22, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 23 " + "word " * 0, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 24 " + "word " * 1, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 25 " + "word " * 2, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 26 " + "word " * 3, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 27 " + "word " * 4, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 28 " + "word " * 5, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 29 " + "word " * 6, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 30 " + "word " * 7, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 31 " + "word " * 8, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 32 " + "word " * 9, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 33 " + "word " * 10, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 34 " + "word " * 11, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 35 " + "word " * 12, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 36 " + "word " * 13, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 37 " + "word " * 14, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 38 " + "word " * 15, None, 0.0),
        ("inject::alice!a@h PRIVMSG #test :while you were away 39 " + "word " * 16, None, 0.0),
        ("/buffer #test", "scrollback-newest-line", 1.5)]},
    # The same with a full 5000-line scrollback of long, wrapped lines, and
    # lines arriving after the switch (GTK is still measuring then).
    "scrollback-long": {"config": {"behavior": {"max_scrollback_lines": 5000}}, "steps": [
        ("/buffer #test", None, 0.5),
        ("rb:5200.times { |i| Zchat.print(\"line #{i} \" + 'longword ' * (5 + i % 61), buffer: '#test') }; :ok",
         None, 2.0),
        ("/buffer #beta", None, 1.0),
        ("/buffer #test", None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 0 " + "word " * 0, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 1 " + "word " * 7, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 2 " + "word " * 14, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 3 " + "word " * 21, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 4 " + "word " * 28, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 5 " + "word " * 35, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 6 " + "word " * 2, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 7 " + "word " * 9, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 8 " + "word " * 16, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 9 " + "word " * 23, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 10 " + "word " * 30, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 11 " + "word " * 37, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 12 " + "word " * 4, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 13 " + "word " * 11, None, 0.05),
        ("inject::alice!a@h PRIVMSG #test :arriving 14 " + "word " * 18, None, 0.05),
        ("rb::settled", "scrollback-long-newest", 2.0)]},
    # Opening a query from a channel (the nick menu's "Query") rebuilds the member list.
    "query": {"steps": [("/buffer #test", None, 0.5), ("/query alice", "query-alice", 1.2),
                        ("/buffer #test", None, 0.5), ("/query bob", None, 0.8),
                        ("/buffer #test", "query-back-to-channel", 1.0)]},
    # A nick change onto a nick whose query is open keeps that query (its
    # history and the view), instead of dropping it for the renamed one.
    # /lastlog searches the buffer the map holds and prints into its log.
    "query-rename-clash": {"steps": [
        ("inject::qa!a@h PRIVMSG zq :qa says first", None, 0.3),
        ("inject::qb!b@h PRIVMSG zq :qb says hello", None, 0.3),
        ("/buffer qa", None, 0.5),
        ("inject::qb!b@h NICK qa", None, 0.3),
        ("inject::qa!b@h PRIVMSG zq :after the rename", None, 0.3),
        ("/lastlog says first", None, 0.5),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], '..', 'logs', 'alpha', 'qa.log'))"
         "[/Lastlog .says first.: (\\d+)/, 1]", None, 0.2),
        ("rb:Zchat.buffers.map { |b| b[:name].downcase }.select { |n| %w[qa qb].include?(n) }.sort", None, 0.2),
        # The renamed query is the one on screen: the open one takes over.
        ("inject::qc!c@h PRIVMSG zq :qc one", None, 0.3),
        ("inject::qd!d@h PRIVMSG zq :qd one", None, 0.3),
        ("/buffer qd", None, 0.5),
        ("inject::qd!d@h NICK qc", None, 0.5),
        ("rb:Zchat.buffers.find { |b| b[:current] }[:name]", None, 0.2),
        ("/lastlog qc one", None, 0.5),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], '..', 'logs', 'alpha', 'qc.log'))"
         "[/Lastlog .qc one.: (\\d+)/, 1]", None, 0.2),
        ("rb:Zchat.buffers.map { |b| b[:name].downcase }.select { |n| %w[qc qd].include?(n) }.sort", None, 0.2),
    ], "expect": ['"1"', '["qa"]', '"qc"', '"1"', '["qc"]']},
    # A query keeps all its lines when messages arrive while another buffer
    # (with a trimmed, full scrollback) is on screen.
    "query-away": {"config": {"appearance": {"max_scrollback_lines": 1000, "show_day_separators": True},
                              "layout": {"style": "weechat"}}, "steps": [
        ("inject::livet!l@h PRIVMSG zq :her line one", None, 0.2),
        ("inject::livet!l@h PRIVMSG zq :her line two", None, 0.2),
        ("/buffer livet", None, 0.5),
        ("/msg livet my line one", None, 0.2),
        ("/msg livet my line two", None, 0.2),
        ("/buffer #test", None, 0.5),
        ("rb:1300.times { |i| Zchat.print(\"chan line #{i}\", buffer: '#test') }; :ok", None, 1.0),
        ("inject::livet!l@h PRIVMSG zq :her line three", None, 0.2),
        ("inject::livet!l@h PRIVMSG zq :her line four", None, 0.2),
        ("inject::livet!l@h PRIVMSG zq :her line five", None, 0.2),
        ("/buffer livet", None, 1.0),
        ("/lastlog line", None, 0.5),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], '..', 'logs', 'alpha', 'livet.log'))"
         "[/Lastlog .line.: (\\d+)/, 1]", None, 0.2),
        ("rb:Zchat.buffers.find { |b| b[:current] }[:name]", None, 0.2),
    ], "expect": [None, '"7"', '"livet"']},
    "prefs-behavior": {"steps": [("/prefs behavior", "prefs-behavior", 1.2)]},
    "prefs-logging": {"steps": [("/prefs logging", "prefs-logging-scripts", 1.2)]},
    "prefs-menus": {"steps": [("/prefs menus", "prefs-menus", 1.2)]},
    "prefs-networks": {"steps": [("/prefs networks", "prefs-networks", 1.2)]},
    "editnet": {"steps": [("/editnet alpha", "editnet-alpha", 1.5)]},
    "editnet-nickserv": {"config": {"networks": {"alpha": {"nickserv_password": "hunter2"}}},
                         "steps": [("/dalnet password", None, 0.1), ("/editnet alpha", "editnet-nickserv", 1.5)]},
    "chanset": {"steps": [("/buffer #test", None, 0.5), ("/chanset #test", "chanset-channel", 2.0)]},
    "chanset-members": {"steps": [("/buffer #test", None, 0.5),
                                  ("/chanset #test members", "chanset-members", 2.5)]},
    "chanset-autoop": {"steps": [("/autoop add alice o #test", None, 0.5),
                                 ("/chanset #test autoop", "chanset-autoop", 2.0)]},
    "chanset-bans": {"steps": [("/chanset #test bans", "chanset-bans", 2.0)]},
    "core-setup": {"steps": [("/core", "bouncer-core-dialog", 1.5)]},
    # The bundled DALnet services script, with alpha standing in for DALnet.
    # NickServ identify (built in, from the network's settings) and the bundled
    # DALnet services script, with alpha standing in for DALnet.
    "dalnet": {"config": {"networks": {"alpha": {"nickserv_password": "hunter2",
                                                 "nickserv_service": "NickServ@services.dal.net"}}},
               "steps": [
        # Identified right after registering, before any script runs.
        (r"sent:^PRIVMSG NickServ@services\.dal\.net :IDENTIFY zq hunter2$", None, 5),
        ("/script install dalnet", None, 1.5),
        ("rb:c = Zchat.config('dalnet'); c[:networks] = 'alpha'; "
         "c[:channel_passwords] = '#test=founderpw'; c[:op_channels] = '#test'; :set", None, 0.3),
        ("inject::NickServ!service@dal.net NOTICE zq :Password accepted - you are now recognized.", None, 0.5),
        (r"sent:^PRIVMSG ChanServ@services\.dal\.net :IDENTIFY #test founderpw$", None, 5),
        ("inject::irc.fake.test 474 zq #locked :Cannot join channel (+b)", None, 0.3),
        (r"sent:^PRIVMSG ChanServ@services\.dal\.net :UNBAN #locked zq$", None, 5),
        (r"sent:^JOIN #locked", None, 6),
        ("inject::ChanServ!service@dal.net INVITE zq :#vip", None, 0.3),
        (r"sent:^JOIN #vip", None, 5),
        ("/ns info alice", None, 0.3),
        (r"sent:^PRIVMSG NickServ@services\.dal\.net :info alice$", None, 5),
        ("inject::MemoServ!service@dal.net NOTICE zq :You have 2 new memos. To list them, use: "
         "/msg MemoServ@services.dal.net list", None, 0.5),
        ("/dalnet status", None, 0.3),
        ("/buffer dalnet", "dalnet-buffer", 1.2),
        ("rb:Zchat.find_buffer('dalnet') ? :buffer : :none", None, 0.2),
    ], "expect": [":set", ":buffer"]},
    # Its settings page, opened by the script. (A dialog opened after an
    # earlier screenshot doesn't show in the next one, so this is separate.)
    "dalnet-settings": {"steps": [
        ("/script install dalnet", None, 1.5),
        ("rb:Zchat.config('dalnet')[:password] = 'hunter2'", None, 0.3),
        ("/dalnet settings", "dalnet-settings", 2.0),
    ]},
    # Options that are paths have a button to choose them.
    "script-paths": {"steps": [
        ("write:paths.rb=Zchat.config.declare(:dir, '~', 'Where pictures go', type: :folder); "
         "Zchat.config.declare(:tool, '/bin/sh', 'Program', type: :file); "
         "Zchat.config.declare(:name, 'x', 'Name'); Zchat.command('pathprefs') { Zchat.open_settings }", None, 1.5),
        ("/pathprefs", "script-paths", 2.0),
    ]},
    "scripts": {"steps": [("/scripts", "scripts-command", 1.0)]},
    # The folder watcher: a script dropped in loads, an edit reloads it, removing it unloads it.
    "script-watch": {"steps": [
        ('write:watched.rb=Zchat.register(name: "watched", version: "1")', None, 1.5),
        ("rb:Zchat.scripts.find { |s| s.name == 'watched' }&.version", None, 0.2),
        ('write:watched.rb=Zchat.register(name: "watched", version: "2")', None, 1.5),
        ("rb:Zchat.scripts.find { |s| s.name == 'watched' }&.version", None, 0.2),
        ("/scripts", "scripts-watched", 1.0),
        ("rm:watched.rb", None, 1.5),
        ("rb:Zchat.scripts.map(&:name).include?('watched')", None, 0.2),
    ], "expect": ['"1"', '"2"', "false"]},
    "script-watch-external": {"config": {"scripting": {"backend": "external", "ruby": "ruby"}}},
    "scripts-legacy": {"legacy_scripts": True, "config": {"scripting": {"directory": ""}}, "steps": [
        ("rb:Zchat.scripts.map(&:path)", None, 0.2),
        ("rb:File.exist?(File.join(ENV['XDG_CONFIG_HOME'], 'zchat', 'scripts'))", None, 0.2),
        ('write:later.rb=Zchat.register(name: "later")', None, 1.5),
        ("rb:Zchat.scripts.map(&:name).sort", None, 0.2),
    ], "expect": ["/data/zchat/scripts/smoke.rb", "false", '["later", "smoke"]']},
    # Zchat.popup: a card over the chat view; same id updates it; popup_close hides it.
    "popup": {"steps": [
        ("/buffer #test", None, 0.5),
        # Text behind the card, to see that it is opaque.
        ("rb:30.times { |i| Zchat.print(\"filler line #{i} \" * 6, buffer: '#test') }; :ok", None, 1.0),
        (r'rb:Zchat.popup("fact-check alice: \u00abThe Eiffel Tower is in Berlin\u00bb\n'
         r'   \x02\x0304FALSE\x0F \u2014 It is in Paris, and has been since 1889.\n'
         r'   \x0314\u21b3 Eiffel Tower https://en.wikipedia.org/wiki/Eiffel_Tower\x0F", title: "AI", id: "p1")',
         "popup-shown", 1.5),
        (r'rb:Zchat.popup("updated in place", title: "AI", id: "p1")', "popup-updated", 1.2),
        ("/buffer #second", "popup-other-buffer", 1.0),
        ("/buffer #test", "popup-back", 1.0),
        ("rb:Zchat.popup_close('p1')", None, 1.2),
        ("/buffer #second", None, 1.0),
        ("/buffer #test", None, 1.0),
        # Broadway only draws while a browser is attached, so a screenshot
        # can show the frame before the last step: shoot the state twice.
        ("rb::closed", "popup-closed-pre", 1.0),
        ("rb::closed", "popup-closed", 1.0),
    ], "expect": [":ok", '"p1"', '"p1"']},
    # CTCP requests are answered (also one we sent to ourselves, which the
    # server delivers back); channel CTCPs are not.
    "ctcp": {"steps": [
        ("inject::alice!a@h PRIVMSG zq :\x01VERSION\x01", None, 0.5),
        ("sent:^NOTICE alice :\x01VERSION zchat \\d", None, 3.0),
        ("inject::zq!zqu@h PRIVMSG zq :\x01VERSION\x01", None, 0.5),
        ("sent:^NOTICE zq :\x01VERSION zchat \\d", None, 3.0),
        ("inject::alice!a@h PRIVMSG zq :\x01CLIENTINFO\x01", None, 0.5),
        ("sent:^NOTICE alice :\x01CLIENTINFO .*VERSION", None, 3.0),
        ("inject::alice!a@h PRIVMSG zq :\x01PING 42\x01", None, 0.5),
        ("sent:^NOTICE alice :\x01PING 42\x01", None, 3.0),
        ("inject::bob!b@h PRIVMSG #test :\x01VERSION\x01", None, 1.0),
        # Nobody's CTCP opens a query; our own notice to a nick doesn't either.
        ("inject::dave!d@h PRIVMSG zq :\x01TIME\x01", None, 0.5),
        ("/notice erin hello there", None, 0.5),
        # The same from another client of ours, or replayed by the bouncer.
        ("/buffer #test", None, 0.3),
        ("inject::zq!zqu@h NOTICE frank :sent from elsewhere", None, 0.5),
        ("inject::zq!zqu@h PRIVMSG grace :\x01VERSION\x01", None, 0.5),
        ("rb:%w[alice dave zq erin frank grace] & Zchat.buffers.map { |b| b[:name] }", None, 0.2),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], '..', 'logs', 'alpha', '#test.log'))"
         ".include?('sent from elsewhere')", None, 0.2),
        # A notice goes to the sender's query if open, else the current buffer.
        ("inject::heidi!h@h NOTICE zq :notice without query", None, 0.5),
        ("/query ivan", None, 0.5),
        ("/buffer #test", None, 0.3),
        ("inject::ivan!i@h NOTICE zq :notice with query", None, 0.5),
        ("rb:d = File.join(ENV['XDG_CONFIG_HOME'], '..', 'logs', 'alpha'); "
         "t = File.read(File.join(d, '#test.log')); q = File.read(File.join(d, 'ivan.log')); "
         "[%w[heidi ivan] & Zchat.buffers.map { |b| b[:name] }, t.include?('notice without query'), "
         "t.include?('notice with query'), q.include?('notice with query')]", None, 0.2),
        ("/buffer status", "ctcp-status", 1.0),
    ], "expect": ["[]", "true", "[[\"ivan\"], true, false, true]"]},
    # Bouncer mode: closed queries stay closed when zchat restarts, also
    # when closed while the link was down
    # and the core restarted meanwhile.
    "bouncer-queries": {"bouncer": True, "steps": [
        ("inject::alice!a@h PRIVMSG zq :old from alice", None, 0.3),
        ("inject::bob!b@h PRIVMSG zq :old from bob", None, 0.5),
        ("restart-client", None, 5.0),
        ("rb:%w[alice bob] & Zchat.buffers.map { |b| b[:name] }", None, 0.2),
        ("/buffer alice", None, 0.3),
        ("/close", None, 0.5),
        ("restart-client", None, 5.0),
        ("rb:%w[alice bob] & Zchat.buffers.map { |b| b[:name] }", None, 0.2),
        ("inject::alice!a@h PRIVMSG zq :new from alice", None, 0.5),
        ("rb:%w[alice bob] & Zchat.buffers.map { |b| b[:name] }", None, 0.2),
        ("/buffer bob", None, 0.3),
        ("rb:Zchat.after(2) { Zchat.close_buffer('bob', network: 'alpha') }; 1", None, 0.2),
        ("link-down", None, 3.0),
        ("core-restart", None, 1.0),
        ("link-up", None, 9.0),
        ("rb:%w[alice bob] & Zchat.buffers.map { |b| b[:name] }", None, 0.2),
        ("restart-client", None, 5.0),
        ("rb:%w[alice bob] & Zchat.buffers.map { |b| b[:name] }", None, 0.2),
    ], "expect": ['["alice", "bob"]', '["bob"]', '["alice", "bob"]', None, '["alice"]', '["alice"]']},
    # Server replies in the buffer they are about (or where the user is),
    # in words: errors, /names, another channel's topic, /links, /whois.
    "irc-replies": {"steps": [
        ("/buffer #test", None, 0.5),
        ("inject::irc.fake.test 404 zq #test :Cannot send to channel (+m)", None, 0.3),
        ("inject::irc.fake.test 475 zq #locked :Cannot join channel (+k)", None, 0.3),
        ("inject::irc.fake.test 482 zq #second :You're not a channel operator", None, 0.3),
        ("/names #second", None, 0.8),
        ("/names #nowhere", None, 0.8),
        ("inject::irc.fake.test 332 zq #elsewhere :a topic from elsewhere", None, 0.3),
        ("inject::irc.fake.test 333 zq #elsewhere bob!b@h 1700000000", None, 0.3),
        ("inject::alice!a@alice.users.test TOPIC #test :changed by alice", None, 0.3),
        ("/links", None, 0.8),
        ("sent:^LINKS$", None, 3),
        ("inject::oper!o@h WALLOPS :maintenance tonight", None, 0.3),
        ("/buffer #second", None, 0.3),
        ("/whois alice", None, 0.8),
        ("/buffer #test", "irc-replies", 1.2),
        ("rb:%w[#elsewhere #nowhere #locked] & Zchat.buffers.map { |b| b[:name] }",
         None, 0.2),
        ("rb:l = File.read(File.join(ENV['XDG_CONFIG_HOME'], '..', 'logs', 'alpha', '#test.log')); "
         "{e404: 'Cannot send to #test:', e475: '/join #locked <key>', names: 'Names #second (', "
         "nobody: 'Names #nowhere: nobody', topic: 'Topic for #elsewhere: a topic from elsewhere', "
         "setby: 'Topic set by bob on 2023-11-', changed: 'alice changed the topic to: changed by alice', "
         "links: '(hops 1): Fake leaf server', end: 'End of LINKS'}.reject { |_, v| l.include?(v) }.keys",
         None, 0.2),
        ("rb:l = File.read(File.join(ENV['XDG_CONFIG_HOME'], '..', 'logs', 'alpha', '#second.log')); "
         "{e482: \"#second: you're not a channel operator\", whois: '[alice]', "
         "end: '[alice] End of WHOIS'}.reject { |_, v| l.include?(v) }.keys", None, 0.2),
        ("/buffer 2", "irc-replies-status", 1.0),
    ], "expect": ["[]", "[]", "[]"]},
    # STATUSMSG: a message to @#test is shown in #test (marked [@]), not
    # as a query with the sender or a "@#test" buffer.
    "statusmsg": {"steps": [
        ("/buffer #test", None, 0.5),
        ("inject::alice!a@h PRIVMSG @#test :ops only hello", None, 0.5),
        ("inject::bob!b@h NOTICE +#test :voiced notice", None, 0.5),
        ("/msg @#test to the ops", None, 0.3),
        (r"sent:^PRIVMSG @#test :to the ops$", None, 3.0),
        ("rb:Zchat.buffers.map { |b| b[:name] }.grep(/alice|bob|@|\\+/)", None, 0.2),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], '..', 'logs', 'alpha', '#test.log'))"
         ".scan(/ops only hello|voiced notice|to the ops/).size", None, 0.2),
        ("rb::shot", "statusmsg-in-channel", 1.0),
    ], "expect": ["[]", "3"]},
    # CASEMAPPING=rfc1459 (the default): [nick] and {NICK} are one person.
    "casemap-rfc1459": {"steps": [
        ("inject::[nick]!n@h PRIVMSG zq :first line", None, 0.5),
        ("inject::{NICK}!n@h PRIVMSG zq :second line", None, 0.5),
        ("inject::a~b!n@h PRIVMSG zq :tilde", None, 0.5),
        ("inject::A^B!n@h PRIVMSG zq :caret", None, 0.5),
        ("rb:Zchat.buffers.map { |b| b[:name] }.grep(/nick|a.b/i).sort", None, 0.2),
        ("/buffer {nick}", "casemap-rfc1459-query", 1.0),
    ], "expect": ['["[nick]", "a~b"]']},
    # CASEMAPPING=ascii: they are two.
    "casemap-ascii": {"isupport": isupport("CASEMAPPING=ascii"), "steps": [
        ("inject::[nick]!n@h PRIVMSG zq :first line", None, 0.5),
        ("inject::{NICK}!n@h PRIVMSG zq :second line", None, 0.5),
        ("rb:Zchat.buffers.map { |b| b[:name] }.grep(/nick/i).sort", None, 0.2),
    ], "expect": ['["[nick]", "{NICK}"]']},
    # A PREFIX with a symbol of its own ('!' above '~'), CHANTYPES with '+'.
    "custom-prefix": {"isupport": isupport("PREFIX=(Yqaohv)!~&@%+", "CHANTYPES=#+"),
                      "channels": channels(members=["@ChanServ", "@smokebot", "alice", "+bob", "carol",
                                                    {"nick": "yuri", "user": "yuri", "host": "yuri.users.test",
                                                     "prefix": "!"}]),
                      "steps": [
        ("/buffer #test", None, 0.8),
        ("rb:Zchat.users('#test').find { |u| u[:nick] == 'yuri' }&.[](:prefix)", None, 0.2),
        ("inject::yuri!yuri@yuri.users.test PRIVMSG #test :I rank highest", None, 0.5),
        ("inject::alice!a@h PRIVMSG +plus :plus channel", None, 0.5),
        ("rb:Zchat.buffers.find { |b| b[:name] == '+plus' }&.[](:kind)", None, 0.2),
        ("rb::shot", "custom-prefix-members", 1.0),
    ], "expect": ['"!"', None]},
    # /quiet where q is a list mode (charybdis), /ban and /kickban with the host.
    # MODES=2: /op of four nicks takes two lines.
    "quiet-ban": {"isupport": isupport("PREFIX=(ov)@+", "CHANMODES=eIbq,k,flj,imnpst", "MODES=2"), "steps": [
        ("/buffer #test", None, 1.5),
        ("/quiet alice", None, 0.3),
        (r"sent:^MODE #test \+q \*!\*@alice\.users\.test$", None, 3.0),
        ("/unquiet alice", None, 0.3),
        (r"sent:^MODE #test -q \*!\*@alice\.users\.test$", None, 3.0),
        ("/ban alice", None, 0.3),
        (r"sent:^MODE #test \+b \*!\*@alice\.users\.test$", None, 3.0),
        ("/ban carol nick", None, 0.3),
        (r"sent:^MODE #test \+b carol!\*@\*$", None, 3.0),
        ("/ban nobody", None, 0.3),
        (r"sent:^MODE #test \+b nobody!\*@\*$", None, 3.0),
        ("/kickban bob user go away", None, 0.3),
        (r"sent:^MODE #test \+b \*!\*bob@bob\.users\.test$", None, 3.0),
        (r"sent:^KICK #test bob :go away$", None, 3.0),
        ("/op alice bob carol dave", None, 0.3),
        (r"sent:^MODE #test \+oo alice bob$", None, 3.0),
        (r"sent:^MODE #test \+oo carol dave$", None, 3.0),
    ]},
    # /quiet via the mute extban where q is a prefix mode (InspIRCd).
    "quiet-extban": {"isupport": isupport("EXTBAN=,ABCMNOQRSTUcjmprsz"), "steps": [
        ("/buffer #test", None, 1.5),
        ("/quiet alice", None, 0.3),
        (r"sent:^MODE #test \+b m:\*!\*@alice\.users\.test$", None, 3.0),
    ]},
    # No +q list mode (q is the owner prefix) and no extban: an error.
    "quiet-none": {"steps": [("/buffer #test", None, 1.0), ("/quiet alice", "quiet-unsupported", 1.0)]},
    # The Exceptions page of Channel Settings: ban and invite exceptions.
    "chanset-exceptions": {"channels": channels(excepts=["*!*@trusted.example", "friend!*@*"],
                                                invex=["*!*@invited.example"]),
                           # The list requests go out at the flood-control pace.
                           "steps": [("/chanset #test exceptions", "chanset-exceptions", 9.0)]},
    "chanset-quiets": {"isupport": isupport("PREFIX=(ov)@+", "CHANMODES=eIbq,k,flj,imnpst"),
                       "channels": channels(quiets=["*!*@noisy.example"]),
                       "steps": [("/chanset #test bans", "chanset-quiets", 9.0)]},
    # IRCv3 extras: someone typing (status bar), a reaction, a classic
    # netsplit (one line per channel) and the netjoin after it, SETNAME.
    "ircv3": {"config": {"core": {"setup_hint": False}}, "steps": [
        ("/buffer #test", None, 0.5),
        ("inject:@+typing=active :alice!a@h TAGMSG #test", None, 0.3),
        ("rb::typing", "typing-indicator", 1.0),
        ("inject:@+draft/react=\U0001F44D;+draft/reply=abc :bob!b@h TAGMSG #test", None, 0.3),
        ("inject::alice!a@h PRIVMSG #test :done typing now", None, 0.3),
        ("rb::reacted", "reaction-typing-cleared", 1.0),
        ("inject::alice!a@h QUIT :hub.fake.test leaf.fake.test", None, 0.0),
        ("inject::bob!b@h QUIT :hub.fake.test leaf.fake.test", None, 0.0),
        ("inject::carol!c@h QUIT :hub.fake.test leaf.fake.test", None, 2.5),
        ("rb:Zchat.users('#test').map(&:nick) & %w[alice bob carol]", "netsplit-line", 1.0),
        ("inject::alice!a@h JOIN #test", None, 0.0),
        ("inject::bob!b@h JOIN #test", None, 0.0),
        ("inject::carol!c@h JOIN #test", None, 2.5),
        ("rb:(Zchat.users('#test').map(&:nick) & %w[alice bob carol]).sort", None, 1.0),
        # Broadway can show the frame before the last step: shoot after another.
        ("rb::joined", "netjoin-line", 1.0),
        ("inject::dave!d@h SETNAME :Dave the Brave", None, 0.5),
        ("/buffer 2", None, 1.0),
        ("rb:Zchat.buffers.find { |b| b[:current] }[:name]", None, 1.0),
        ("rb::status", "setname-status", 1.0),
    ], "expect": [":typing", ":reacted", "[]", '["alice", "bob", "carol"]', ":joined", None, ":status"]},
    # DCC against a real peer (tools/smoke/dccpeer.py) on the LAN address:
    # files both ways (active, passive, resume), a chat, a refused offer,
    # and an offer pointing at loopback that is refused.
    "dcc": {"config": {"core": {"setup_hint": False}}, "steps": [
        ("/buffer 2", None, 0.5),
        ("peer:offer:song.mp3:300000", None, 0.5),
        ("/dcc get alice", None, 0.5),
        ("peer:check:song.mp3:300000", None, 8.0),
        # A partial file of the same name is resumed.
        ("peer:partial:big.bin:900000:123457", None, 0.0),
        ("peer:offer:big.bin:900000", None, 0.5),
        ("/dcc get alice big.bin", None, 0.2),
        ("peer:resume-ok", None, 3.0),
        ("peer:check:big.bin:900000", None, 8.0),
        # Passive offer to us: zchat listens and answers with a token.
        ("peer:offer:pas.bin:70000:passive", None, 0.5),
        ("/dcc get alice pas.bin", None, 0.2),
        ("peer:serve-passive:pas.bin", None, 5.0),
        ("peer:check:pas.bin:70000", None, 8.0),
        # Sending: zchat's address is private here, so it offers passively.
        ("peer:mkfile:out file.bin:250000", None, 0.0),
        ("/dcc send alice {SB}/send/out file.bin", None, 0.2),
        ("peer:take:out_file.bin", None, 5.0),
        # A refused offer, and one that points at loopback.
        ("inject::bob!b@h PRIVMSG zq :\x01DCC SEND nope.txt 16843009 5000 10\x01", None, 0.3),
        ("/dcc close bob", None, 0.3),
        ("inject::eve!e@h PRIVMSG zq :\x01DCC SEND evil.txt 2130706433 5000 10\x01", None, 0.3),
        ("/dcc get eve", None, 0.5),
        ("rb:[File.exist?(File.expand_path('../dl/nope.txt', ENV['XDG_CONFIG_HOME'])), File.exist?(File.expand_path('../dl/evil.txt', ENV['XDG_CONFIG_HOME']))]", None, 0.2),
        # A chat.
        ("peer:chat-offer", None, 0.3),
        ("/dcc chat alice", None, 1.0),
        ("peer:chat-say:hello from alice", None, 0.5),
        ("rb:Zchat.exec('/say hi from zq', buffer: '=alice'); Zchat.exec('/me waves', buffer: '=alice'); :sent", None, 0.5),
        ("peer:chat-wait:hi from zq", None, 3.0),
        ("peer:chat-wait:\x01ACTION waves\x01", None, 3.0),
        ("/buffer =alice", "dcc-chat", 1.0),
        ("rb:(File.read(Dir.glob(File.expand_path(\'../logs/**/*alice*\', ENV[\'XDG_CONFIG_HOME\'])).find { |f| f.include?(\'=\') }.to_s) rescue \'\').include?('hello from alice')", None, 0.3),
        ("/dcc list", "dcc-list", 1.0),
        ("/dcc", "dcc-window", 1.5),
    ], "expect": ["[false, false]", ":sent", "true"]},
    # Active DCC (passive = never): zchat listens; the peer resumes a send.
    "dcc-active": {"config": {"core": {"setup_hint": False}, "dcc": {"passive": "never"}}, "steps": [
        ("/buffer 2", None, 0.5),
        ("peer:mkfile:act.bin:400000", None, 0.0),
        ("/dcc send alice {SB}/send/act.bin", None, 0.3),
        ("peer:take:act.bin:resume=100001", None, 5.0),
        ("peer:mkfile:act2.bin:1000", None, 0.0),
        ("/dcc send alice {SB}/send/act2.bin", None, 0.3),
        ("peer:take:act2.bin", None, 5.0),
        ("/dcc list", "dcc-active-list", 1.0),
    ]},
    # IRC operator commands: the raw lines they build (default ircd family:
    # fakeircd's 004 says "fakeircd-1"), a nick resolved to *@host (known or
    # via USERHOST), /die refused without -yes.
    "oper-commands": {"steps": [
        ("/buffer #test", None, 0.5),
        ("/kline 60 *@bad.example spam bot", None, 0.3),
        ("sent:^KLINE 60 \\*@bad\\.example :spam bot$", None, 3),
        ("/kline 1d alice too much", None, 0.8),
        ("sent:^KLINE 1440 \\*@alice\\.users\\.test :too much$", None, 3),
        ("/unkline *@bad.example", None, 0.3),
        ("sent:^UNKLINE \\*@bad\\.example$", None, 3),
        ("/dline 30 192.0.2.0/24 scanner", None, 0.3),
        ("sent:^DLINE 30 192\\.0\\.2\\.0/24 :scanner$", None, 3),
        ("/gline nobody_here", None, 1.0),
        ("/sajoin alice #elsewhere", None, 0.3),
        ("sent:^SAJOIN alice #elsewhere$", None, 3),
        ("/chgname alice A New Name", None, 0.3),
        ("sent:^CHGNAME alice :A New Name$", None, 3),
        ("/globops maintenance at 10", None, 0.3),
        ("sent:^GLOBOPS :maintenance at 10$", None, 3),
        ("/sconnect leaf.fake.test 6667", None, 0.3),
        ("sent:^CONNECT leaf\\.fake\\.test 6667$", None, 3),
        ("/squit leaf.fake.test bye", None, 0.3),
        ("sent:^SQUIT leaf\\.fake\\.test :bye$", None, 3),
        ("/die", None, 0.5),
        ("/restart now", "oper-refusals", 1.0),
        ("rb:l = Dir.glob(File.join(ENV['XDG_CONFIG_HOME'], '..', 'logs', '*', '*.log')).map { |f| File.read(f) }.join; "
         "{die: 'To do it: /die -yes', restart: 'To do it: /restart -yes', nobody: 'nobody_here: no such nick'}"
         ".reject { |_, v| l.include?(v) }.keys", None, 0.2),
        ("/die -yes irc.fake.test", None, 0.3),
        ("sent:^DIE irc\\.fake\\.test$", None, 3),
    ], "expect": ["[]"]},
    # Server notices: routed to *snotices* with [category] tags; a hide rule
    # (from the config) hides some connects, /snfilter rules make kills a
    # highlight and put K-lines in *lines*; WALLOPS go there too.
    "snotices": {"config": {"behavior": {"server_notices_buffer": True},
                            "snotice_filters": [{"category": "connect", "regex": "quiet\\.example",
                                                 "action": "hide"},
                                                {"regex": "([", "action": "status"}]},
     "steps": [
        ("/snfilter add highlight category=kill", None, 0.3),
        ("/snfilter add buffer category=xline target=lines", None, 0.3),
        ("/snfilter add status regex=([", None, 0.3),
        ("/snfilter list", None, 0.3),
        ("inject::irc.fake.test NOTICE zq :*** Notice -- Client connecting: alice2 (a@h.example) [192.0.2.1] {users} [Alice]", None, 0.2),
        ("inject::irc.fake.test NOTICE zq :*** Notice -- Client connecting: shy (s@quiet.example) [192.0.2.2] {users} [Shy]", None, 0.2),
        ("inject::irc.fake.test NOTICE zq :*** Notice -- Client exiting: bob2 (b@h.example) [Quit: bye] [192.0.2.3]", None, 0.2),
        ("inject::irc.fake.test NOTICE zq :*** Notice -- Nick change: From alice2 to alice3 [a@h.example]", None, 0.2),
        ("inject::irc.fake.test NOTICE zq :*** Notice -- Received KILL message for spammer!s@h.example. From oper Path: irc.fake.test!oper (spam)", None, 0.2),
        ("inject::irc.fake.test NOTICE zq :*** Notice -- oper{irc.fake.test} added temporary 60 min. K-Line for [*@bad.example] [spam]", None, 0.2),
        ("inject::irc.fake.test NOTICE zq :*** Notice -- Netsplit hub.fake.test <-> leaf.fake.test (1S 2C)", None, 0.2),
        ("inject::irc.fake.test NOTICE zq :*** Notice -- Possible Flooder bob[b@h] on irc.fake.test target: #test", None, 0.2),
        ("inject::irc.fake.test NOTICE zq :*** Notice -- oper is rehashing server config file", None, 0.2),
        ("inject::oper!o@h WALLOPS :maintenance tonight", None, 0.5),
        ("rb:Zchat.buffers.select { |b| b[:name].start_with?('*') }.map { |b| [b[:name], b[:highlights]] }.sort",
         None, 0.2),
        ("rb:l = File.read(File.join(ENV['XDG_CONFIG_HOME'], '..', 'logs', 'alpha', '_snotices_.log')); "
         "{c: '[connect] Client connecting: alice2', e: '[exit] ', n: '[nick] ', k: '[kill] ', s: '[link] ', "
         "f: '[flood] ', r: '[rehash] ', w: '[wallops] !oper! maintenance tonight'}.reject { |_, v| l.include?(v) }.keys "
         "+ (l.include?('quiet.example') || l.include?('K-Line') ? [:leak] : [])", None, 0.2),
        ("rb:File.read(File.join(ENV['XDG_CONFIG_HOME'], '..', 'logs', 'alpha', '_lines_.log')).include?('[xline] ')",
         None, 0.2),
        ("/buffer *snotices*", None, 0.5),
        ("/buffer *snotices*", "snotices-buffer", 1.0),
    ], "expect": ['[["*lines*", 0], ["*snotices*", 1]]', "[]", "true"]},
    # (A dialog opened after earlier screenshots doesn't always show in the
    # next one, so the Preferences page is a scenario of its own.)
    "prefs-snotices": {"config": {"behavior": {"server_notices_buffer": True},
                                  "snotice_filters": [
                                      {"regex": "([", "action": "status", "network": "alpha"},
                                      {"category": "connect", "regex": "quiet\\.example", "action": "hide"},
                                      {"category": "kill", "action": "highlight"},
                                      {"category": "xline", "action": "buffer", "target": "*lines*"}]},
                       "steps": [("/prefs snotices", "prefs-snotices", 1.2)]},
    # A mention in the open channel while the main window lacks focus marks it;
    # coming back to the window (not only switching buffer) clears the mark.
    # The File Transfers window takes the focus, a second launch gives it back.
    "mention-refocus": {"steps": [
        ("/buffer #test", None, 0.5),
        ("rb:" + HL_TEST, None, 0.2),
        ("/dcc", None, 1.0),
        ("inject::carol!c@h PRIVMSG #test :zq: are you there?", None, 0.5),
        ("rb:" + HL_TEST, "mention-unfocused", 0.2),
        ("rb:Process.detach(spawn(File.readlink('/proc/self/exe'))); :ok", None, 1.0),
        ("rb:" + HL_TEST, "mention-refocused", 0.2),
    ], "expect": ["[true, 0]", "[true, 1]", None, "[true, 0]"]},
    "chanlist": {"steps": [("/list", "channel-list", 1.5)]},
    "help": {"steps": [("/help", "help", 1.0)]},
    "statusfile": {"config": {"behavior": {"tray_icon": True}},
                   "steps": [("/buffer #second", None, 1.0)]},
    "tray": {"user_bus": True, "config": {"behavior": {"tray_icon": True}},
             "steps": [("/buffer #test", None, 0.5)], "check_tray": True},
}


# The same watch steps on the external backend.
SCENARIOS["previews-script-external"].update(SCENARIOS["previews-script"], config=dict(
    SCENARIOS["previews-script"]["config"], scripting={"backend": "external", "ruby": "ruby"}))
SCENARIOS["script-watch-external"].update(
    {k: v for k, v in SCENARIOS["script-watch"].items() if k != "config"})
SCENARIOS["dalnet-external"] = dict(SCENARIOS["dalnet"], config=dict(
    SCENARIOS["dalnet"]["config"], scripting={"backend": "external", "ruby": "ruby"}))


def _ruby_versions():
    """External-backend scenarios for every Ruby found (system + mise/rbenv installs)."""
    found = {}
    sysr = shutil.which("ruby")
    if sysr:
        found["system"] = os.path.realpath(sysr)
    home = Path(os.environ.get("REAL_HOME", os.path.expanduser("~")))
    for base in (home / ".local/share/mise/installs/ruby", home / ".rbenv/versions", home / ".rubies"):
        if base.is_dir():
            for d in sorted(base.iterdir()):
                exe = d / "bin" / "ruby"
                if exe.exists() and not d.is_symlink():
                    found[d.name] = str(exe)
    return found


for _ver, _exe in _ruby_versions().items():
    SCENARIOS[f"ruby-{_ver}"] = {"config": {"scripting": {"backend": "external", "ruby": _exe}},
                                 "steps": [("rb:[RUBY_VERSION, RUBY_ENGINE]", None, 0.2),
                                           ("/smokeinfo", None, 0.2)]}


def toml_value(v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (int, float)):
        return str(v)
    if isinstance(v, str):
        return json.dumps(v)
    if isinstance(v, list):
        return "[" + ", ".join(toml_value(x) for x in v) + "]"
    if isinstance(v, dict):  # inline table
        return "{" + ", ".join(f"{k} = {toml_value(x)}" for k, x in v.items()) + "}"
    raise TypeError(v)


def zchat_config(sb: Path, alpha_port: int, beta_port: int, beta_host: str, over: dict,
                 identd_port: int = 0) -> str:
    appearance = {"theme": "dark"}
    appearance.update(over.get("appearance", {}))
    layout = over.get("layout", {})
    behavior = {"tray_icon": False, "close_to_tray": False, "notify_on_highlight": False,
                "notify_on_private": False, "beep_on_highlight": False, "autoconnect": True}
    behavior.update(over.get("behavior", {}))
    out = ["[identity]", 'nick = "zq"', 'alt_nicks = ["zq_"]', 'username = "zqu"', 'realname = "Smoke Tester"', ""]
    out.append("[appearance]")
    out += [f"{k} = {toml_value(v)}" for k, v in appearance.items()]
    if layout:
        out.append("[appearance.layout]")
        out += [f"{k} = {toml_value(v)}" for k, v in layout.items()]
    out.append("\n[behavior]")
    out += [f"{k} = {toml_value(v)}" for k, v in behavior.items()]
    out += ["\n[logging]", "enabled = true", f'directory = {json.dumps(str(sb / "logs"))}']
    scripting = {"enabled": True, "autoload": True, "directory": str(sb / "scripts")}
    scripting.update(over.get("scripting", {}))
    out.append("\n[scripting]")
    out += [f"{k} = {toml_value(v)}" for k, v in scripting.items()]
    if over.get("core"):
        out.append("\n[core]")
        out += [f"{k} = {toml_value(v)}" for k, v in over["core"].items()]
    dcc = {"download_dir": str(sb / "dl")}
    dcc.update(over.get("dcc", {}))
    out.append("\n[dcc]")
    out += [f"{k} = {toml_value(v)}" for k, v in dcc.items()]
    # Port 113 needs permission: the built-in identd listens on a free port.
    out += ["\n[identd]", f"enabled = {toml_value(identd_port > 0)}", f"port = {identd_port or 113}"]
    for name, port, host, chans in (("alpha", alpha_port, "127.0.0.1", ["#test", "#second"]),
                                    ("beta", beta_port, beta_host, ["#beta"])):
        out += ["\n[[networks]]", f'name = "{name}"', "autoconnect = true", "auto_reconnect = false",
                "autojoin_delay_secs = 0", f"autojoin = {toml_value(chans)}"]
        # "networks": {"alpha": {...}} adds settings to a network.
        out += [f"{k} = {toml_value(v)}" for k, v in over.get("networks", {}).get(name, {}).items()]
        out += ["[[networks.servers]]", f'host = "{host}"', f"port = {port}", "tls = false"]
    for f in over.get("snotice_filters", []):
        out += ["\n[[snotice_filters]]"] + [f"{k} = {toml_value(v)}" for k, v in f.items()]
    return "\n".join(out) + "\n"


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def ident_query(port: int, ours: int, theirs: int):
    """Ask the identd on localhost about the connection ours -> theirs."""
    for _ in range(50):
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=5) as s:
                s.sendall(f"{ours}, {theirs}\r\n".encode())
                return s.makefile().readline().strip()
        except OSError:
            time.sleep(0.1)
    return None


BROWSERS = ("microsoft-edge-stable", "microsoft-edge", "chromium", "chromium-browser", "google-chrome-stable",
            "google-chrome")


def find_browser():
    for b in BROWSERS:
        p = shutil.which(b)
        if p:
            return p
    return None


def free_display() -> int:
    """A broadway display number whose HTTP port (8080+N) is free."""
    import socket as _s
    for n in range(40, 99):
        s = _s.socket()
        try:
            s.bind(("127.0.0.1", 8080 + n))
            return n
        except OSError:
            continue
        finally:
            s.close()
    raise RuntimeError("no free broadway display")


def descendants(pid: int) -> list:
    out, todo = [], [pid]
    while todo:
        p = todo.pop()
        for task in Path(f"/proc/{p}/task").glob("*"):
            try:
                kids = (task / "children").read_text().split()
            except OSError:
                kids = []
            for k in kids:
                out.append(int(k))
                todo.append(int(k))
    return out


def png_luminance(path: Path) -> float | None:
    """Mean relative luminance (0..1) of an 8-bit RGB/RGBA PNG (stdlib only)."""
    import struct
    import zlib
    try:
        data = path.read_bytes()
    except OSError:
        return None
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        return None
    pos, idat, w = 8, b"", 0
    while pos < len(data):
        ln, typ = struct.unpack(">I4s", data[pos:pos + 8])
        chunk = data[pos + 8:pos + 8 + ln]
        if typ == b"IHDR":
            w, h, depth, ctype, _, _, interlace = struct.unpack(">IIBBBBB", chunk)
            if depth != 8 or ctype not in (2, 6) or interlace:
                return None
            bpp = 3 if ctype == 2 else 4
        elif typ == b"IDAT":
            idat += chunk
        pos += 12 + ln
    raw = zlib.decompress(idat)
    stride = w * bpp
    prev = bytearray(stride)
    total = n = 0
    for y in range(h):
        f = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for x in range(stride):
            a = line[x - bpp] if x >= bpp else 0
            b = prev[x]
            c = prev[x - bpp] if x >= bpp else 0
            if f == 1:
                line[x] = (line[x] + a) & 255
            elif f == 2:
                line[x] = (line[x] + b) & 255
            elif f == 3:
                line[x] = (line[x] + (a + b) // 2) & 255
            elif f == 4:
                pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
                line[x] = (line[x] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        if y % 5 == 0:
            for x in range(0, stride, bpp * 5):
                r, g, b_ = line[x], line[x + 1], line[x + 2]
                if r == g == b_ == 255:  # broadway's empty white backdrop
                    continue
                total += 0.2126 * r + 0.7152 * g + 0.0722 * b_
                n += 1
        prev = line
    return round(total / n / 255, 3) if n else 1.0


class Runner:
    def __init__(self, out: Path, binary: Path, verbose=False):
        self.out = out
        self.binary = binary
        self.browser = find_browser()
        self.verbose = verbose
        self.results = []

    def log(self, *a):
        print("[smoke]", *a, file=sys.stderr, flush=True)

    def run(self, name: str, sc: dict) -> dict:
        res = {"scenario": name, "screenshots": [], "acks": {}, "warnings": [], "status": "ok", "notes": []}
        sb = Path(tempfile.mkdtemp(prefix=f"zchat-smoke-{name}-"))
        for d in ("home", "config/zchat", "data", "runtime", "cache", "scripts", "logs"):
            (sb / d).mkdir(parents=True, exist_ok=True)
        os.chmod(sb / "runtime", 0o700)
        # "legacy_scripts": start with the scripts where zchat ≤ 0.2.1 kept
        # them and the default folder, which zchat should move them to.
        scripts = sb / "data" / "zchat" / "scripts" if sc.get("legacy_scripts") else sb / "scripts"
        first = sb / "config" / "zchat" / "scripts" if sc.get("legacy_scripts") else scripts
        first.mkdir(parents=True, exist_ok=True)
        shutil.copy(SCRIPT, first / "smoke.rb")
        # "startup": more scripts that are there from the start.
        for script, source in sc.get("startup", {}).items():
            (first / script).write_text(source)
        # A stand-in default browser: links zchat opens in "the browser" are
        # written to config/browserhit instead of starting the real one.
        apps = sb / "data" / "applications"
        apps.mkdir(parents=True, exist_ok=True)
        (apps / "smoke-browser.desktop").write_text(
            "[Desktop Entry]\nType=Application\nName=Smoke browser\n"
            "Exec=sh -c 'printf %s \"$1\" > \"$XDG_CONFIG_HOME/browserhit\"' _ %u\n"
            "MimeType=x-scheme-handler/http;x-scheme-handler/https;\nNoDisplay=true\n")
        (sb / "config" / "mimeapps.list").write_text(
            "[Default Applications]\nx-scheme-handler/http=smoke-browser.desktop\n"
            "x-scheme-handler/https=smoke-browser.desktop\n")

        irc = FakeIrcd(log_path=str(sb / "irc.jsonl"))
        alpha = irc.add_network("alpha", [("127.0.0.1", 0, False)], channels=sc.get("channels", CHANNELS),
                                isupport=sc.get("isupport"),
                                whois={"alice": {"account": "alice", "realname": "Alice Liddell"}})
        try:
            import socket as _s
            t = _s.socket(_s.AF_INET6)
            t.bind(("::1", 0))
            t.close()
            beta_host = "::1"
        except OSError:
            beta_host = "127.0.0.1"
        beta = irc.add_network("beta", [(beta_host, 0, False)], channels=CHANNELS_B)
        irc.start()
        identd_port = free_port()
        over = dict(sc.get("config", {}))
        # "web": a stand-in web behind a SOCKS5 proxy that network alpha uses.
        web = WebProxy(sb) if sc.get("web") else None
        if web:
            nets = over.get("networks", {})
            over["networks"] = {**nets, "alpha": {**nets.get("alpha", {}), "proxy": "socks5",
                                                  "proxy_port": web.port}}
        cfg = zchat_config(sb, alpha.ports[0], beta.ports[0], beta_host, over, identd_port)
        bouncer = sc.get("bouncer", False)
        if bouncer:  # the core gets the networks; the client attaches to it
            (sb / "config" / "zchat-core").mkdir()
            (sb / "config" / "zchat-core" / "config.toml").write_text(cfg)
            over["core"] = {"enabled": True, "host": "smoke.invalid", **over.get("core", {})}
            cfg = zchat_config(sb, alpha.ports[0], beta.ports[0], beta_host, over, 0)
        (sb / "config" / "zchat" / "config.toml").write_text(cfg)

        env = dict(os.environ)
        real_runtime = os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
        for k in ("WAYLAND_DISPLAY", "DISPLAY", "WAYLAND_SOCKET", "HYPRLAND_INSTANCE_SIGNATURE"):
            env.pop(k, None)
        disp = free_display()
        env.update({
            "HOME": str(sb / "home"), "XDG_CONFIG_HOME": str(sb / "config"), "XDG_DATA_HOME": str(sb / "data"),
            "XDG_CACHE_HOME": str(sb / "cache"), "XDG_RUNTIME_DIR": str(sb / "runtime"),
            "GDK_BACKEND": "broadway", "BROADWAY_DISPLAY": f":{disp}",
            "RUST_LOG": "info", "RUST_BACKTRACE": "1", "G_MESSAGES_DEBUG": "",
        })
        if web:
            env["SSL_CERT_FILE"] = str(web.ca)
        core_bin = self.binary.with_name("zchat-core")
        if bouncer:
            # A stand-in ssh: "logs in" by running the sandbox's own core.
            (sb / "bin").mkdir()
            (sb / "bin" / "ssh").write_text(f'#!/bin/sh\n[ -e "{sb / "nolink"}" ] && exit 255\n'
                                           f'exec "{core_bin}" attach\n')
            (sb / "bin" / "ssh").chmod(0o755)
            env["PATH"] = f"{sb / 'bin'}:{env['PATH']}"


        def start_core():
            with open(self.out / f"{name}.core.log", "ab") as f:
                p = subprocess.Popen([str(core_bin), "serve"], env=env, stdin=subprocess.DEVNULL,
                                     stdout=f, stderr=f, start_new_session=True)
            for _ in range(100):
                if (sb / "data" / "zchat-core" / "core.sock").exists():
                    break
                time.sleep(0.1)
            return p

        core = start_core() if bouncer else None
        bwd_log = open(sb / "broadwayd.log", "wb")
        bwd = subprocess.Popen([shutil.which("gtk4-broadwayd") or "broadwayd", f":{disp}"], env=env,
                               stdin=subprocess.DEVNULL, stdout=bwd_log, stderr=bwd_log, start_new_session=True)
        self.url = f"http://127.0.0.1:{8080 + disp}/"
        for _ in range(50):
            if any(p.name.startswith("broadway") for p in (sb / "runtime").iterdir()):
                break
            time.sleep(0.1)
        user_bus = sc.get("user_bus", False)
        if user_bus:
            env.setdefault("DBUS_SESSION_BUS_ADDRESS", f"unix:path={real_runtime}/bus")
            owned = subprocess.run(["busctl", "--user", "status", APP_ID], capture_output=True).returncode == 0
            if owned:
                res.update(status="skipped", notes=["a zchat instance already owns the app id on the user bus"])
                irc.stop()
                self.kill(bwd, {bwd.pid})
                return res
            argv = [str(self.binary)]
        else:
            # A private bus with *no* service activation: otherwise it would
            # start a second xdg-desktop-portal(-hyprland), at-spi etc.
            # (portal-hyprland segfaults when it can't take the real session).
            env.pop("DBUS_SESSION_BUS_ADDRESS", None)
            env.update({"GDK_DEBUG": "no-portals", "GTK_A11Y": "none", "NO_AT_BRIDGE": "1",
                        "GSETTINGS_BACKEND": "memory"})
            buscfg = sb / "session-bus.conf"
            buscfg.write_text(PRIVATE_BUS_CONF)
            argv = ["dbus-run-session", f"--config-file={buscfg}", "--", str(self.binary)]

        stderr_path = self.out / f"{name}.stderr.log"
        errf = open(stderr_path, "wb")
        self.log(f"{name}: launching on broadway :{disp} ({'user bus' if user_bus else 'private bus'})")

        def start_client():
            return subprocess.Popen(argv, env=env, stdin=subprocess.DEVNULL, stdout=errf, stderr=errf,
                                    start_new_session=True)

        proc = start_client()
        ours = {proc.pid}
        try:
            # Wait for IRC registration + autojoin on both networks.
            conn = alpha.wait_registered(timeout=25)
            alpha.wait_sent(r"^JOIN .*#test", timeout=10)
            # The built-in identd names zchat's own connection, as a server would ask.
            ident = ident_query(identd_port, conn.addr[1], alpha.ports[0])
            res["acks"]["identd"] = ident
            if not web and (not ident or "USERID : UNIX : zqu" not in ident):
                res["status"] = "fail"
                res["notes"].append(f"identd answered {ident!r}")
            try:
                beta.wait_registered(timeout=10)
            except AssertionError as e:
                res["notes"].append(f"beta (IPv6 {beta_host}) did not register: {e}")
            time.sleep(5.0 if bouncer else 1.0)
            # Server-side content for the screenshots.
            alpha.user_msg("alice", "#test", "hello zq! ✨ some **text** with a link https://example.org")
            alpha.user_msg("bob", "#test", "\x02bold\x02 \x0304red\x03 \x1ditalic\x1d mIRC formatting")
            alpha.user_msg("carol", "#test", "zq: this line should be a highlight")
            alpha.user_msg("carol", "#test", "\x01ACTION waves at everyone\x01")
            alpha.inject(b":latin!l@old.client PRIVMSG #test :r\xe4ksm\xf6rg\xe5s (latin-1 bytes)")
            alpha.user_join("frank", "#test")
            beta.user_msg("zed", "#beta", "message on the beta network (IPv6)")
            time.sleep(0.5)
            expect = list(sc.get("expect", []))
            sent_mark = 0  # sent: matches anything zchat sent since it connected
            peer = None
            for i, (cmd, shot, settle) in enumerate(sc["steps"], 1):
                cmd = cmd.replace("{SB}", str(sb))
                # peer:… — the other side of a DCC transfer or chat (dccpeer.py).
                if cmd.startswith("peer:"):
                    peer = peer or Peer(alpha, sb)
                    err = peer.step(cmd[5:], settle, sent_mark)
                    res["acks"][cmd] = err or "ok"
                    if err:
                        res["status"] = "fail"
                        res["notes"].append(f"{cmd}: {err}")
                    continue
                # Bouncer scenarios: restart zchat or the core, cut their link.
                if cmd in ("restart-client", "core-restart", "link-down", "link-up"):
                    if cmd == "restart-client":
                        self.kill(proc, ours)
                        proc = start_client()
                        ours = {proc.pid}
                    elif cmd == "core-restart":
                        self.kill(core, {core.pid})
                        core = start_core()
                    elif cmd == "link-down":
                        (sb / "nolink").touch()
                        for p in descendants(proc.pid):
                            if b"\0attach\0" in Path(f"/proc/{p}/cmdline").read_bytes():
                                os.kill(p, signal.SIGTERM)
                    else:
                        (sb / "nolink").unlink()
                    time.sleep(settle)
                    continue
                # inject:LINE sends a server line to zchat; sent:REGEX waits
                # (up to `settle` s) for zchat to send a matching line.
                # web:REGEX / noweb:REGEX: was a matching "host /path" asked
                # for since the last such check?
                if cmd.startswith(("web:", "noweb:")):
                    op, _, pat = cmd.partition(":")
                    hit = web.wait(pat, settle)
                    res["acks"][cmd] = hit
                    if bool(hit) != (op == "web"):
                        res["status"] = "fail"
                        res["notes"].append(f"{cmd}: got {hit!r}")
                    continue
                if cmd.startswith("inject:"):
                    alpha.inject(cmd.split(":", 1)[1])
                    time.sleep(settle)
                    continue
                if cmd.startswith("sent:"):
                    pat = cmd.split(":", 1)[1]
                    try:
                        alpha.wait_sent(pat, timeout=max(settle, 1.0), since=sent_mark)
                        res["acks"][cmd] = "sent"
                    except AssertionError:
                        res["status"] = "fail"
                        res["notes"].append(f"zchat never sent /{pat}/")
                    continue
                # write:NAME=TEXT / rm:NAME change the sandbox's scripts folder.
                if cmd.startswith(("write:", "rm:")):
                    op, _, arg = cmd.partition(":")
                    fname, _, text = arg.partition("=")
                    f = scripts / fname
                    if op == "write":
                        f.write_text(text + "\n")
                    else:
                        f.unlink()
                    time.sleep(settle)
                    continue
                m = alpha.mark()
                alpha.user_msg("smokebot", "#test", f"!smoke {i} {cmd}")
                try:
                    ack = alpha.wait_sent(rf"^NOTICE smokebot :ack {i} ", timeout=8, since=m)
                    got = ack.split(f"ack {i} ", 1)[1]
                    if cmd.startswith("rb:") and expect:
                        want = expect.pop(0)
                        if want is not None and want not in got:
                            res["status"] = "fail"
                            res["notes"].append(f"{cmd!r}: expected {want}, got {got}")
                    res["acks"][f"{i}:{cmd}" if cmd in res["acks"] else cmd] = got
                except AssertionError:
                    res["acks"][cmd] = None
                    res["notes"].append(f"no ack for {cmd!r} (Ruby script not running?)")
                    res["status"] = "fail"
                time.sleep(settle)
                if shot:
                    res["screenshots"].append(self.screenshot(proc.pid, ours, shot, name))
            if peer:
                peer.close()
                for e in peer.errors:
                    res["status"] = "fail"
                    res["notes"].append(f"DCC peer: {e}")
            if sc.get("check_tray"):
                res["tray"] = self.tray_items(proc.pid, ours)
            status = sb / "runtime" / "zchat" / "status.json"
            res["status_json"] = status.read_text() if status.exists() else None
            res["irc_sent_by_client"] = [l for l in alpha.sent() if not l.startswith(("PONG", "PING"))][-40:]
            if proc.poll() is not None:
                res["status"] = "fail"
                res["notes"].append(f"zchat exited early with {proc.returncode}")
        except AssertionError as e:
            res["status"] = "fail"
            res["notes"].append(str(e)[:1500])
        finally:
            self.kill(proc, ours)
            if core:
                self.kill(core, {core.pid})
            self.kill(bwd, {bwd.pid})
            if web:
                web.close()
            errf.close()
            bwd_log.close()
            irc.stop()
        text = stderr_path.read_text(errors="replace")
        hits = [l for l in text.splitlines() if WARN_RX.search(l)]
        res["warnings"] = [l for l in hits if not ENV_NOISE_RX.search(l)][:60]
        res["env_noise"] = len(hits) - len([l for l in hits if not ENV_NOISE_RX.search(l)])
        res["stderr"] = str(stderr_path)
        if any("panicked" in w for w in res["warnings"]):
            res["status"] = "fail"
        logs = sorted(str(p.relative_to(sb)) for p in (sb / "logs").rglob("*") if p.is_file())
        res["chat_logs"] = logs
        if os.environ.get("ZCHAT_KEEP_TMP"):
            res["sandbox"] = str(sb)
        else:
            shutil.rmtree(sb, ignore_errors=True)
        return res

    def _browser_shot(self, png: Path, timeout_ms: int) -> str:
        prof = Path(tempfile.mkdtemp(prefix="zchat-smoke-browser-"))
        argv = [self.browser, "--headless=new", "--disable-gpu", "--no-first-run", "--no-default-browser-check",
                "--disable-extensions", "--disable-sync", "--hide-scrollbars", f"--user-data-dir={prof}",
                "--window-size=1400,900", f"--timeout={timeout_ms}", f"--screenshot={png}", self.url]
        benv = {k: v for k, v in os.environ.items()
                if k not in ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS")}
        note = ""
        try:
            b = subprocess.Popen(argv, env=benv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                 stderr=subprocess.DEVNULL, start_new_session=True)
            try:
                b.wait(30)
            except subprocess.TimeoutExpired:
                note = "browser timed out"
            self.kill(b, {b.pid})
        finally:
            shutil.rmtree(prof, ignore_errors=True)
        return note

    def screenshot(self, pid, ours, shot, scenario):
        """Broadway only pushes frames while a browser is attached, so the first
        page load can show a stale or blank frame: load once to wake the frame
        clock, then capture (retrying while the page is still blank)."""
        entry = {"name": shot, "path": None, "luminance": None, "note": ""}
        if not self.browser:
            entry["note"] = "no headless browser; screenshot skipped"
            return entry
        png = self.out / f"{scenario}--{shot}.png"
        warm = self.out / f".warm-{scenario}.png"
        self._browser_shot(warm, 1500)
        warm.unlink(missing_ok=True)
        # A pure white frame means the page hadn't drawn yet: give each
        # retry longer.
        for attempt in range(5):
            entry["note"] = self._browser_shot(png, 3000 + 1500 * attempt)
            lum = png_luminance(png) if png.exists() else None
            if lum is not None and lum < 0.97:
                break
        else:
            entry["note"] = entry["note"] or "every capture was blank"
        if png.exists():
            entry["path"] = str(png)
            entry["luminance"] = png_luminance(png)
        else:
            entry["note"] = entry["note"] or "browser produced no screenshot"
        return entry

    def tray_items(self, pid, ours):
        out = subprocess.run(["busctl", "--user", "--json=short", "get-property", "org.kde.StatusNotifierWatcher",
                              "/StatusNotifierWatcher", "org.kde.StatusNotifierWatcher",
                              "RegisteredStatusNotifierItems"], capture_output=True, text=True)
        try:
            items = json.loads(out.stdout)["data"]
        except Exception:
            return {"error": out.stderr.strip() or out.stdout.strip()}
        ours.update(descendants(pid))
        mine = []
        for it in items:
            svc = it.split("/", 1)[0]
            r = subprocess.run(["busctl", "--user", "--json=short", "call", "org.freedesktop.DBus", "/",
                                "org.freedesktop.DBus", "GetConnectionUnixProcessID", "s", svc],
                               capture_output=True, text=True)
            try:
                if json.loads(r.stdout)["data"][0] in ours:
                    mine.append(it)
            except Exception:
                pass
        return {"registered_items": len(items), "ours": mine}

    def kill(self, proc, ours):
        ours.update(descendants(proc.pid))
        for sig in (signal.SIGTERM, signal.SIGKILL):
            alive = [p for p in ours if Path(f"/proc/{p}").exists()]
            if not alive:
                break
            for p in alive:
                try:
                    os.kill(p, sig)
                except ProcessLookupError:
                    pass
            try:
                proc.wait(3)
            except subprocess.TimeoutExpired:
                pass
            time.sleep(0.3)


def main():
    ap = argparse.ArgumentParser(description="zchat GUI smoke runner")
    ap.add_argument("scenarios", nargs="*")
    ap.add_argument("--out", default=os.environ.get("SMOKE_OUT") or str(ROOT / "target" / "smoke"))
    ap.add_argument("--binary", default=str(ROOT / "target" / "debug" / "zchat"))
    ap.add_argument("--no-user-bus", action="store_true", help="skip scenarios that need the user session bus")
    ap.add_argument("--list", action="store_true")
    a = ap.parse_args()
    if a.list:
        for k, v in SCENARIOS.items():
            print(f"{k:18} {', '.join(s[0] for s in v['steps'])}")
        return 0
    for tool in ("gtk4-broadwayd", "dbus-run-session"):
        if not shutil.which(tool):
            print(f"smoke: {tool} not found", file=sys.stderr)
            return 2
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    names = a.scenarios or list(SCENARIOS)
    r = Runner(out, Path(a.binary))
    results = []
    for n in names:
        sc = SCENARIOS[n]
        if sc.get("user_bus") and a.no_user_bus:
            results.append({"scenario": n, "status": "skipped", "notes": ["--no-user-bus"]})
            continue
        res = r.run(n, sc)
        results.append(res)
        shots = ", ".join(f"{s['name']}(L={s['luminance']})" for s in res.get("screenshots", []))
        r.log(f"{n}: {res['status']} warnings={len(res.get('warnings', []))} {shots}")
    (out / "results.json").write_text(json.dumps(results, indent=2, ensure_ascii=False))
    print(str(out / "results.json"))
    return 0 if all(x["status"] in ("ok", "skipped") for x in results) else 1


if __name__ == "__main__":
    sys.exit(main())
