# Protocol test for data/script_host.rb (the external backend), playing
# zchat's side of the JSON-lines conversation:
#   ruby src/scripting/host_test.rb [ruby-command]
# Runs on Ruby 3.0+ with no gems (also run by `cargo test` and CI).

require "json"
require "open3"
require "rbconfig"
require "tmpdir"
require "timeout"

ROOT = File.expand_path("../..", __dir__)
ruby = ARGV[0] || RbConfig.ruby
TMP = Dir.mktmpdir("zchat-host-test")
$count = 0
$failures = 0

def check(what, ok)
  $count += 1
  return if ok
  $failures += 1
  warn "FAIL: #{what}"
end

stdin, stdout, stderr, wait = Open3.popen3(ruby, File.join(ROOT, "data/script_host.rb"), File.join(ROOT, "data/prelude.rb"))
$in = stdin
$out = stdout
$emits = []
$seq = 0
ANSWERS = {
  "settings_path" => File.join(TMP, "settings.json"),
  "backend" => "external",
  "networks" => [{ id: 1, name: "libera", nick: "me", connected: true, away: false, usermodes: "" }],
  "buffers" => [],
  "users" => []
}

def send_msg(h) = $in.puts(JSON.generate(h))

# Read until `pred` matches, answering queries and collecting emits.
def read_until
  Timeout.timeout(10) do
    loop do
      line = $out.gets or raise "host exited"
      m = JSON.parse(line)
      case m["t"]
      when "emit" then $emits << m
      when "query" then send_msg({ t: "res", id: m["id"], v: ANSWERS[m["m"]] })
      end
      return m if yield(m)
    end
  end
end

def call(method, *args)
  id = ($seq += 1)
  send_msg({ t: "call", id: id, m: method, a: args })
  m = read_until { |x| x["t"] == "ret" && x["id"] == id }
  m.key?("err") ? raise(m["err"]) : m["v"]
end

hello = read_until { |m| m["t"] == "hello" }
check("hello has version", hello["ruby"].include?(RUBY_VERSION.split(".").first(1).join))

send_msg({ t: "cast", m: "__set_context", a: ["#rust", "me", "libera", 1] })
script = File.join(TMP, "t.rb")
File.write(script, <<~'RUBY')
  Zchat.register(name: "T", version: "1")
  Zchat.command("hi") { |args, ctx| Zchat.say("hi #{args}"); puts "stdout is redirected" }
  Zchat.on(:privmsg) { |ev| ev[:text] == "x" ? :eat : nil }
  Zchat.on_input { |t, _| t.upcase }
  Zchat.every(1000) {}
  Zchat.config.declare(:n, 1, "n")
RUBY
check("load", call("__load", script).nil?)
check("meta over JSON", call("__script_meta", "t")[0] == "T")
check("timer emitted", $emits.any? { |e| e["op"] == "timer_add" })
check("command", call("__run_command", "hi", "bob") == true)
check("say emitted", $emits.any? { |e| e["op"] == "exec" && e["a"] == [1, "#rust", "/msg #rust hi bob"] })
check("dispatch eat", call("__dispatch", "privmsg", { text: "x" }) == true)
check("modifier", call("__modify", "input", "abc", {}) == "ABC")
check("backend query", call("__eval", "Zchat.backend") == [true, ":external"])
check("networks query", call("__eval", "Zchat.me[:nick]") == [true, "\"me\""])
check("options", call("__options", "t").first[0, 3] == %w[n int 1])
check("set option", call("__set_option", "t", "n", "5") == true)
check("eval error is a value", call("__eval", "raise 'x'")[0] == false)
check("unknown method is an error", (begin; call("__nope"); false; rescue RuntimeError; true; end))
check("exit inside a script is contained", call("__eval", "exit")[0] == false)
check("still alive", call("__eval", "1 + 1") == [true, "2"])
check("unload", call("__unload", "t") == true)
check("unload cancels timer", $emits.any? { |e| e["op"] == "timer_cancel" })

stdin.close
status = Timeout.timeout(10) { wait.value }
check("exits when zchat closes stdin", status.success?)
err = stderr.read
check("script stdout went to stderr", err.include?("stdout is redirected"))

if $failures.zero?
  puts "host_test: #{$count} checks passed with #{hello['ruby']}"
else
  warn "host_test: #{$failures} of #{$count} checks failed"
  exit 1
end
