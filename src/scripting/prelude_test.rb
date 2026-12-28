# Tests for data/prelude.rb, run in a plain ruby with stubbed host
# primitives:  ruby src/scripting/prelude_test.rb
# (also run by `cargo test`, and in CI on Ruby 3.0–3.4). No gems needed.

require "tmpdir"

ROOT = File.expand_path("../..", __dir__)
TMP = Dir.mktmpdir("zchat-prelude-test")
EMITS = []
HOST = {
  "buffers" => [
    { net: 1, network: "libera", name: "#rust", kind: "channel", topic: "Rust!", modes: "+nt",
      unread: 0, highlights: 0, current: true, joined: true, users: 2 },
    { net: 0, network: "zchat", name: "notes", kind: "query", topic: "", modes: "",
      unread: 0, highlights: 0, current: false, joined: false, users: 0 }
  ],
  "networks" => [{ id: 1, name: "libera", nick: "me", connected: true, away: false, usermodes: "+i" }],
  "users" => [{ nick: "alice", prefix: "@", host: "a@host" }, { nick: "bob", prefix: "", host: "" }],
  "settings_path" => File.join(TMP, "script_settings.json"),
  "backend" => "embedded",
  "theme_info" => { id: "nord", name: "Nord", variant: "dark", author: "", description: "",
                    source: "builtin", colors: { background: "#2e3440" }, nicks: [], mirc: [] },
  "theme_list" => [{ id: "nord", name: "Nord", variant: "dark", source: "builtin" }]
}

module Zchat
  def self.__emit(op, *args)
    EMITS << [op, *args]
    nil
  end

  def self.__host(name, *args)
    return args[2].to_s.include?("me") if name == "highlight"
    return { error: "theme name is empty" } if name == "define_theme" && args[0].empty?
    return { id: args[0].downcase } if name == "define_theme"
    return args[0] == "nord" if name == "theme_exists"
    v = HOST[name]
    v.is_a?(Array) ? v.map(&:dup) : v
  end
end

eval(File.read(File.join(ROOT, "data/prelude.rb")), TOPLEVEL_BINDING, "(zchat prelude)", 1)

$failures = 0
$count = 0
def check(what, ok)
  $count += 1
  return if ok
  $failures += 1
  warn "FAIL: #{what}"
end

def emitted(op)
  EMITS.select { |e| e[0] == op }
end

def script(name, body)
  path = File.join(TMP, "#{name}.rb")
  File.write(path, body)
  Zchat.__load(path)
end

Zchat.__set_context("#rust", "me", "libera", 1)

# ---- load / register / events / commands -------------------------------------
err = script("one", <<~'RUBY')
  Zchat.register(name: "One", version: "1.2", author: "t", description: "test script")
  Zchat.on(:privmsg) { |ev| ev[:text] == "hide" ? :eat : nil }
  Zchat.command("hello", "/hello — hi") { |args, ctx| Zchat.say("hi #{args} in #{ctx[:buffer]}") }
  Zchat.menu(:nick, "Fun/Wave") { |m| Zchat.print("wave #{m[:nick]}") }
  Zchat.on_unload { Zchat.log("one unloaded") }
RUBY
check("load ok (#{err})", err.nil?)
check("meta", Zchat.__script_meta("one") == ["One", "1.2", "t", "test script", "/hello"])
check("eat", Zchat.__dispatch("privmsg", { text: "hide", from: "x", target: "#rust" }) == true)
check("no eat", Zchat.__dispatch("privmsg", { text: "show", from: "x", target: "#rust" }) == false)
EMITS.clear
check("command", Zchat.__run_command("hello", "bob") == true)
check("say via /msg", emitted("exec").last == ["exec", 1, "#rust", "/msg #rust hi bob in #rust"])
check("unknown command", Zchat.__run_command("nope", "") == false)
check("menu items", Zchat.__menu_items("nick").map(&:last) == ["Fun/Wave"])

# ---- errors are isolated -------------------------------------------------------
script("boom", "Zchat.on(:join) { raise 'kaboom' }\n")
EMITS.clear
check("error doesn't raise", Zchat.__dispatch("join", { who: "a", channel: "#c" }) == false)
check("error logged", emitted("log").any? { |e| e[1] == "error" && e[2] == "boom" && e[3].include?("kaboom") })
check("error printed to status", emitted("print").any? { |e| e[1].zero? && e[3].include?("kaboom") })
bad = script("bad", "def broken(\n")
check("syntax error reported", bad.is_a?(String) && bad.include?("SyntaxError"))
check("failed script not registered", Zchat.__script_meta("bad").nil?)
exiting = script("exiter", "Zchat.command('quit2') { exit }\n")
check("exit loads", exiting.nil?)
check("exit is contained", Zchat.__run_command("quit2", "") == true)

# ---- unload removes everything the script owned -------------------------------
EMITS.clear
Zchat.__unload("one")
check("on_unload ran", emitted("log").any? { |e| e[3] == "one unloaded" })
check("command gone", Zchat.__run_command("hello", "") == false)
check("menu gone", Zchat.__menu_items("nick").empty?)
check("handler gone", Zchat.__dispatch("privmsg", { text: "hide" }) == false)

# ---- modifiers ----------------------------------------------------------------
script("mods", <<~'RUBY')
  Zchat.on_input { |t, _| t.gsub("teh", "the") }
  Zchat.on_input { |t, _| t == "drop me" ? nil : true }
  Zchat.on_send { |line, _| line.sub("PRIVMSG", "NOTICE") }
  Zchat.on_display { |t, info| info[:from] == "spam" ? nil : t.upcase }
  Zchat.modifier(:input) { |_t, _| raise "broken modifier" }
RUBY
check("input rewrite", Zchat.__modify("input", "teh cat", {}) == "the cat")
check("input drop", Zchat.__modify("input", "drop me", {}).nil?)
check("send", Zchat.__modify("send", "PRIVMSG #a :x", {}) == "NOTICE #a :x")
check("display", Zchat.__modify("display", "hi", { from: "bob" }) == "HI")
check("display drop", Zchat.__modify("display", "hi", { from: "spam" }).nil?)
Zchat.__unload("mods")
check("modifiers unloaded", Zchat.__modify("input", "teh", {}) == "teh")

# ---- CTCP -------------------------------------------------------------------------
script("ctcp", "Zchat.ctcp('FINGER') { |args, ev| \"no \#{args}\" }\n")
EMITS.clear
check("ctcp eaten", Zchat.__dispatch("privmsg", { from: "bob", target: "me", text: "\x01FINGER x\x01" }) == true)
check("ctcp reply", emitted("send_raw").last == ["send_raw", 1, "NOTICE bob :\x01FINGER no x\x01"])
check("action is not ctcp", Zchat.__dispatch("privmsg", { from: "bob", target: "me", text: "\x01ACTION waves\x01" }) == false)

# ---- timers -------------------------------------------------------------------------
EMITS.clear
fired = []
script("timers", "")
Zchat.__guard("timers", "test") do
  $once = Zchat.timer(50) { fired << :once }
  $rep = Zchat.every(10) { |t| fired << :rep; t.cancel if fired.count(:rep) == 2 }
end
check("timer_add emitted", emitted("timer_add").map { |e| e[2] } == [50, 10])
Zchat.__timer_fire($once.id)
check("one-shot fired and forgotten",
      fired == [:once] && !$once.active? && emitted("timer_cancel").any? { |e| e[1] == $once.id })
3.times { Zchat.__timer_fire($rep.id) }
check("repeat until cancel", fired.count(:rep) == 2 && !$rep.active?)
Zchat.__guard("timers", "test") { $left = Zchat.every(1000) {} }
Zchat.__unload("timers")
check("unload cancels timers", !$left.active?)

# ---- settings -------------------------------------------------------------------------
script("conf", <<~'RUBY')
  c = Zchat.config
  c.declare(:count, 3, "How many")
  c.declare(:on, true, "Toggle")
  c.declare(:mode, "a", "Mode", choices: %w[a b])
  c.declare(:name, "x", "Name")
  $changes = []
  c.on_change { |k, v| $changes << [k, v] }
RUBY
opts = Zchat.__options("conf")
check("options listed",
      opts.map { |o| o[0, 3] } == [%w[count int 3], %w[on bool true], %w[mode choice a], %w[name string x]])
check("set int from UI", Zchat.__set_option("conf", "count", "7") && Zchat.config("conf")[:count] == 7)
check("set bool from UI", Zchat.__set_option("conf", "on", "false") && Zchat.config("conf")[:on] == false)
check("on_change", $changes == [["count", 7], ["on", false]])
check("persisted", JSON.parse(File.read(HOST["settings_path"]))["conf"] == { "count" => 7, "on" => false })
check("settings file private", (File.stat(HOST["settings_path"]).mode & 0o077).zero?)

# ---- password options, open_settings, raw(network:) ---------------------------
script("secret", <<~'RUBY')
  Zchat.config.declare(:pw, "", "Password", type: :password)
  Zchat.command("prefs2") { Zchat.open_settings }
RUBY
check("password option", Zchat.__options("secret").first[0, 3] == ["pw", "password", ""])
check("set password from UI", Zchat.__set_option("secret", "pw", "s3cret") && Zchat.config("secret")[:pw] == "s3cret")
script("paths", <<~'RUBY')
  Zchat.config.declare(:dir, "~/Pictures", "Folder", type: :folder)
  Zchat.config.declare(:tool, "", "File", type: :file)
RUBY
check("path options", Zchat.__options("paths").map { |o| o[0, 3] } == [%w[dir folder ~/Pictures], ["tool", "file", ""]])
check("set folder from UI", Zchat.__set_option("paths", "dir", "/tmp/a b") && Zchat.config("paths")[:dir] == "/tmp/a b")
Zchat.__run_command("prefs2", "")
check("open_settings", emitted("act").last == ["act", "script_settings", "secret"])
Zchat.raw("PING x", network: "libera")
check("raw to a network", emitted("send_raw").last == ["send_raw", 1, "PING x"])
check("raw to an unknown network raises", (Zchat.raw("PING", network: "nope") rescue :raised) == :raised)

# ---- popups ---------------------------------------------------------------------
EMITS.clear
id = Zchat.popup("hello\nworld", title: "T")
pop = emitted("act").find { |e| e[1] == "popup" }
check("popup act", pop && pop[2] == 1 && pop[3] == "#rust" && pop[4] == id && pop[5] == "T" && pop[6] == "hello\nworld")
check("popup ids differ", Zchat.popup("x") != id)
check("popup same id", Zchat.popup("y", id: id) == id)
Zchat.popup("z", buffer: "#other", network: "libera")
check("popup buffer", emitted("act").last[3] == "#other")
Zchat.popup_close(id)
check("popup close", emitted("act").last == ["act", "popup_close", id])

# ---- __has_handlers: zchat asks before sending :backlog ----------------------
check("no backlog handler", Zchat.__has_handlers("backlog") == false)
script("bl", 'Zchat.on(:backlog) { |ev| $bl = ev }')
check("backlog handler", Zchat.__has_handlers("backlog") == true)
Zchat.__dispatch("backlog", { type: "privmsg", from: "a", target: "#c", text: "hi", ts: "5" })
check("backlog fields", $bl[:type] == "privmsg" && $bl[:ts] == "5")
Zchat.__unload("bl")
check("backlog handler gone", Zchat.__has_handlers("backlog") == false)

# ---- the bundled dalnet script: founder identify once NickServ accepts ---------
check("dalnet loads", Zchat.__load(File.join(ROOT, "data/scripts/dalnet.rb")).nil?)
Zchat.config("dalnet")[:networks] = "libera"
Zchat.config("dalnet")[:channel_passwords] = "#mine=founderpw"
EMITS.clear
accepted = { from: "NickServ", mask: "NickServ!s@dal.net", target: "me", network: "libera",
             text: "Password accepted - you are now recognized." }
check("dalnet eats services notices", Zchat.__dispatch("notice", accepted) == true)
check("dalnet founder identify",
      emitted("send_raw").include?(["send_raw", 1, "PRIVMSG ChanServ@services.dal.net :IDENTIFY #mine founderpw"]))
check("dalnet never prints a password", emitted("print").none? { |e| e.join(" ").include?("founderpw") })
EMITS.clear
check("dalnet leaves other networks alone", Zchat.__dispatch("notice", accepted.merge(network: "other")) == false)
check("dalnet sent nothing there", emitted("send_raw").empty?)
Zchat.__unload("dalnet")
Zchat.instance_variable_set(:@settings_data, nil) # re-read from disk
check("reloaded from disk", Zchat.config("conf")[:count] == 7)
check("reset", Zchat.config("conf").reset(:count) == 3)

# ---- state queries -------------------------------------------------------------------------
check("channels", Zchat.channels == ["#rust"])
check("topic", Zchat.topic == "Rust!")
Zchat.__dispatch("away", { who: "alice", message: "lunch" })
users = Zchat.users
check("users",
      users.map(&:nick) == %w[alice bob] && users[0].op? && users[0].away == "lunch" && users[1].host.nil?)
check("me", Zchat.me[:nick] == "me" && Zchat.me[:usermodes] == "+i")
check("highlight?", Zchat.highlight?("hey me") && !Zchat.highlight?("hey you"))
check("ruby_version", Zchat.ruby_version == RUBY_VERSION)
check("backend", Zchat.backend == :embedded)

# ---- script buffers, status items, completion -------------------------------------------------
EMITS.clear
script("bufs", <<~'RUBY')
  $got = []
  Zchat.buffer("notes") { |line, buf| $got << line; buf.print("ok #{line}") }
  Zchat.status_item(:clock) { "12:00" }
  Zchat.status_item(:bad) { raise "nope" }
  Zchat.on_complete { |word, cands, _| word == "zz" ? ["zzz"] : nil }
RUBY
check("buffer created", emitted("act").any? { |e| e[1] == "create_buffer" && e[2] == "notes" })
check("buffers kind script", Zchat.buffers.find { |b| b[:name] == "notes" }[:kind] == :script)
check("buffer input", Zchat.__buffer_input(0, "notes", "hey") && $got == ["hey"])
check("buffer input other net", !Zchat.__buffer_input(1, "notes", "hey"))
items = Zchat.__status_items
check("status items", items.include?(["script:clock", "12:00"]) && items.include?(["script:bad", "!"]))
check("completion", Zchat.__complete("zz", ["a"], {}) == ["zzz"] && Zchat.__complete("x", ["a"], {}) == ["a"])
EMITS.clear
Zchat.__unload("bufs")
check("unload closes buffer", emitted("act").any? { |e| e[1] == "close_buffer" && e[3] == "notes" })
check("unload removes status items", Zchat.__status_items.none? { |k, _| k == "script:clock" })

# ---- theming shims ------------------------------------------------------------------------
t = Zchat.theme
check("theme info", t[:variant] == :dark && t[:colors]["background"] == "#2e3440")
check("themes", Zchat.themes.first[:source] == :builtin)
check("define_theme", Zchat.define_theme("Midnight", background: "#000000") == "midnight")
check("define_theme error", (begin; Zchat.define_theme(""); false; rescue ArgumentError; true; end))
check("on(:input) points to on_input", (begin; Zchat.on(:input) {}; false; rescue ArgumentError => e; e.message.include?("on_input"); end))
check("set_theme unknown", (begin; Zchat.set_theme("nope"); false; rescue ArgumentError; true; end))

# ---- console eval -------------------------------------------------------------------------
check("eval", Zchat.__eval("x = 40; x + 2") == [true, "42"])
check("eval keeps locals", Zchat.__eval("x") == [true, "40"])
check("eval error", Zchat.__eval("raise 'no'")[0] == false)

# ---- bundled examples load cleanly -----------------------------------------------------------
Dir[File.join(ROOT, "data/scripts/*.rb")].sort.each do |f|
  e = Zchat.__load(f)
  check("example #{File.basename(f)} loads (#{e})", e.nil?)
end
Zchat.__unload_all
check("unload_all", Zchat.scripts.empty?)

if $failures.zero?
  puts "prelude_test: #{$count} checks passed on ruby #{RUBY_VERSION}"
else
  warn "prelude_test: #{$failures} of #{$count} checks failed on ruby #{RUBY_VERSION}"
  exit 1
end
