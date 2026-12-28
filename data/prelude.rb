# zchat Ruby prelude — evaluated once at startup, before user scripts.
#
# Everything here except methods starting with "__" is the public scripting
# API (documented in docs/scripting.md). It must stay compatible with
# Ruby 3.0+ (no `it`, Data, anonymous argument forwarding, …).
#
# The host provides exactly two primitives (natively in the embedded VM,
# over JSON lines in the external backend, see data/script_host.rb):
#
#   Zchat.__emit(op, *args)   fire-and-forget: print, exec, send_raw, log,
#                             act, timer_add, timer_cancel
#   Zchat.__host(name, *args) synchronous query: buffers, users, networks,
#                             highlight, ignored, settings_path, backend
#
# Every block a script registers is owned by the script that registered it,
# so unloading a script removes its handlers, commands, menus, timers,
# modifiers, status items and buffers.

begin
  require "json"
rescue LoadError
  # Some distros package Ruby's json library on its own.
  raise LoadError, "Ruby's json library is missing; install it " \
                   "(Fedora: rubygem-json, openSUSE: ruby4.0)"
end

module Zchat
  VERSION = "0.2.18"

  PREVIEW_OPTIONS = %i[ask after title author picture pictures video].freeze
  MENU_CONTEXTS = %i[nick channel query network url text].freeze
  MODIFIERS = %i[input send display].freeze

  # Raised inside scripts for API misuse.
  class Error < StandardError; end

  # Metadata of a loaded script (see Zchat.register).
  ScriptMeta = Struct.new(:name, :file, :path, :version, :author, :description, :license, keyword_init: true)

  # A channel member, from Zchat.users.
  User = Struct.new(:nick, :prefix, :host, :away, keyword_init: true) do
    def op?     = prefix.to_s.match?(/[~&@]/)
    def halfop? = prefix.to_s.include?("%")
    def voice?  = prefix.to_s.include?("+")
    def away?   = !away.nil?
    def to_s    = nick
  end

  # ---- Timers --------------------------------------------------------------
  class Timer
    attr_reader :id, :interval, :owner

    def initialize(id, interval, repeat, owner, block)
      @id = id
      @interval = interval
      @repeat = repeat
      @owner = owner
      @block = block
      @active = true
    end

    def repeat? = @repeat
    def active? = @active

    # Stop the timer (safe to call from inside its own block).
    def cancel
      return false unless @active
      @active = false
      Zchat.__forget_timer(self)
      true
    end

    def __fire
      return false unless @active
      Zchat.__guard(@owner, "timer") { @block.call(self) }
      @active = false unless @repeat
      Zchat.__forget_timer(self) unless @active
      @active
    end
  end

  # ---- Script buffers ------------------------------------------------------
  # A custom buffer in the buffer list whose input goes to the script.
  class Buffer
    attr_reader :name, :owner

    def initialize(name, owner, handler)
      @name = name
      @owner = owner
      @handler = handler
    end

    # Print a line (mIRC colour codes work). Re-opens the buffer if closed.
    def print(text)
      text.to_s.each_line { |l| Zchat.__print_net(0, @name, l.chomp) }
      self
    end
    alias puts print
    alias << print

    def on_input(&block)
      @handler = block
      self
    end

    def clear     = (Zchat.__act("clear_buffer", 0, @name); self)
    def switch_to = (Zchat.__act("switch_to", 0, @name); self)
    def show      = (Zchat.__act("create_buffer", @name); self)

    # Close the buffer window and forget it.
    def close
      Zchat.__close_buffer(self)
      nil
    end

    def __input(text)
      return false unless @handler
      Zchat.__guard(@owner, "buffer #{@name}") { @handler.call(text, self) }
      true
    end

    def inspect = "#<Zchat::Buffer #{@name} (#{@owner})>"
  end

  # ---- Per-script settings -------------------------------------------------
  # Zchat.config for the running script. Values are JSON types and persist in
  # one file (settings_path). Declared options show up in the Script Manager.
  class Settings
    TYPES = %i[bool int float string password choice folder file].freeze

    attr_reader :script

    def initialize(script)
      @script = script
      @watchers = []
    end

    # Declare an option with a default (shown and editable in the UI).
    #   Zchat.config.declare(:interval, 300, "Seconds between checks")
    #   Zchat.config.declare(:mode, "short", "Format", choices: %w[short long])
    #   Zchat.config.declare(:dir, "~/Pictures", "Folder", type: :folder)
    def declare(key, default, description = nil, type: nil, choices: nil)
      type ||= if choices then :choice
               else
                 case default
                 when true, false then :bool
                 when Integer then :int
                 when Float then :float
                 else :string
                 end
               end
      type = type.to_sym
      raise Error, "unknown option type #{type} (#{TYPES.join(', ')})" unless TYPES.include?(type)
      Zchat.__options_for(@script)[key.to_s] = {
        default: default, description: description.to_s, type: type, choices: choices&.map(&:to_s)
      }
      get(key)
    end
    alias option declare

    def declared = Zchat.__options_for(@script)

    def get(key, default = nil)
      data = Zchat.__settings_data[@script] || {}
      k = key.to_s
      return data[k] if data.key?(k)
      opt = declared[k]
      opt ? opt[:default] : default
    end

    def [](key) = get(key)

    def set(key, value)
      k = key.to_s
      (Zchat.__settings_data[@script] ||= {})[k] = value
      Zchat.__save_settings
      @watchers.each { |w| Zchat.__guard(@script, "config watcher") { w.call(k, value) } }
      value
    end

    def []=(key, value)
      set(key, value)
    end

    # Forget a stored value (back to the declared default).
    def reset(key)
      (Zchat.__settings_data[@script] || {}).delete(key.to_s)
      Zchat.__save_settings
      @watchers.each { |w| Zchat.__guard(@script, "config watcher") { w.call(key.to_s, get(key)) } }
      get(key)
    end

    def key?(key) = (Zchat.__settings_data[@script] || {}).key?(key.to_s) || declared.key?(key.to_s)

    def to_h
      out = declared.transform_values { |o| o[:default] }
      out.merge(Zchat.__settings_data[@script] || {})
    end

    # Called with (key, value) whenever a value changes (also from the UI).
    def on_change(&block)
      @watchers << block
      block
    end

    def __clear_watchers = @watchers.clear
  end

  @handlers     = Hash.new { |h, k| h[k] = [] }
  @commands     = {}
  @menus        = Hash.new { |h, k| h[k] = [] }
  @menu_seq     = 0
  @context      = { buffer: nil, nick: nil, network: nil, net: 0 }
  @owner        = nil
  @scripts      = {}  # name => ScriptMeta
  @unload_hooks = Hash.new { |h, k| h[k] = [] }
  @timers       = {}  # id => Timer
  @timer_seq    = 0
  @popup_seq    = 0
  @modifiers    = Hash.new { |h, k| h[k] = [] }
  @status_items = {}  # name => { owner:, block: }
  @status_errors = {}
  @preview_sites = {}  # name => { owner:, site: }
  @completers   = []
  @ctcp         = Hash.new { |h, k| h[k] = [] }
  @buffers      = {}  # lowercase name => Buffer
  @options      = Hash.new { |h, k| h[k] = {} }
  @settings     = {}
  @settings_data = nil
  @away_users   = Hash.new { |h, k| h[k] = {} } # net => { nick_lc => message }
  @procs        = {}

  class << self
    attr_reader :context

    # ---- Primitives (thin wrappers over the host's __emit / __host) -------
    def __send_raw(line)            = __emit("send_raw", @context[:net], line.to_s)
    def __print(buffer, text)       = __emit("print", @context[:net], buffer, text.to_s)
    def __print_net(net, buf, text) = __emit("print", net, buf, text.to_s)
    def __exec(buffer, line)        = __emit("exec", @context[:net], buffer, line.to_s)
    def __exec_net(net, buf, line)  = __emit("exec", net, buf, line.to_s)
    def __log(level, script, text)  = __emit("log", level.to_s, script.to_s, text.to_s)
    def __timer_add(id, ms, repeat) = __emit("timer_add", id, ms, repeat)
    def __timer_cancel(id)          = __emit("timer_cancel", id)
    def __act(*args)                = __emit("act", *args)
    def __buffers                   = __host("buffers") || []
    def __users(net, channel)       = __host("users", net, channel) || []
    def __networks                  = __host("networks") || []
    def __highlight(net, from, txt) = __host("highlight", net, from, txt) ? true : false
    def __ignored(net, nick, mask)  = __host("ignored", net, nick, mask) ? true : false
    def __settings_path             = __host("settings_path").to_s

    # Theme primitives (used by the theming section at the end of this file).
    def __theme_info
      t = __host("theme_info") || {}
      t[:variant] = t[:variant].to_sym if t[:variant]
      t[:source] = t[:source].to_sym if t[:source]
      t[:colors] = (t[:colors] || {}).transform_keys(&:to_s)
      t
    end

    def __theme_list
      (__host("theme_list") || []).map do |t|
        t.merge(variant: t[:variant].to_s.to_sym, source: t[:source].to_s.to_sym)
      end
    end

    def __theme_exists(name) = __host("theme_exists", name.to_s) ? true : false

    def __define_theme(name, meta, colors, nicks, mirc)
      r = __host("define_theme", name, meta, colors, nicks, mirc) || {}
      raise ArgumentError, r[:error] if r[:error]
      r[:id]
    end

    def __add_css(id, css) = (__host("add_css", id, css); nil)
    def __remove_css(id) = __host("remove_css", id) ? true : false

    # Version of the Ruby running the scripts, e.g. "3.3.6".
    def ruby_version = RUBY_VERSION

    # :embedded (Ruby inside zchat) or :external (a separate ruby process).
    def backend = (__host("backend") || "embedded").to_sym

    # ---- Script metadata ---------------------------------------------------
    # Zchat.register(name: "Greeter", version: "1.0", author: "me",
    #                description: "Greets people")
    def register(name: nil, version: nil, author: nil, description: nil, license: nil)
      meta = (@scripts[script_name] ||= ScriptMeta.new(name: script_name, file: script_name))
      meta.name = name.to_s if name
      meta.version = version.to_s if version
      meta.author = author.to_s if author
      meta.description = description.to_s if description
      meta.license = license.to_s if license
      meta
    end

    # Name (file name without .rb) of the script whose code is running;
    # "console" for /rb and the Script Manager console.
    def script_name = @owner || "console"

    # Metadata of every loaded script.
    def scripts = @scripts.values

    # Run when this script is unloaded or reloaded (also on /reload).
    def on_unload(&block)
      raise ArgumentError, "Zchat.on_unload needs a block" unless block
      @unload_hooks[script_name] << block
      block
    end

    # ---- Events ------------------------------------------------------------
    # Zchat.on(:privmsg) { |ev| ... }  — see docs/scripting.md for events.
    # Return :eat from a handler to stop zchat's default display.
    def on(event, &block)
      raise ArgumentError, "Zchat.on needs a block" unless block
      # Typed, sent and displayed text go through modifiers, which take the
      # text and return it: a handler here would never be called.
      if MODIFIERS.include?(event.to_sym)
        raise ArgumentError, "#{event.to_sym.inspect} is not an event: use Zchat.on_#{event} { |text, info| ... }"
      end
      @handlers[event.to_sym] << [script_name, block]
      block
    end

    # Remove a handler previously returned by Zchat.on.
    def off(event, handler)
      @handlers[event.to_sym].reject! { |_, b| b.equal?(handler) }
    end

    # ---- Commands ----------------------------------------------------------
    # Zchat.command("hello", "/hello [name] — say hi") { |args, ctx| ... }
    def command(name, help = nil, &block)
      raise ArgumentError, "Zchat.command needs a block" unless block
      @commands[name.to_s.downcase.delete_prefix("/")] = { block: block, help: help, owner: script_name }
      block
    end

    def remove_command(name) = @commands.delete(name.to_s.downcase.delete_prefix("/"))

    # name => help of every script command.
    def commands
      @commands.transform_values { |c| c[:help] }
    end

    # ---- Right-click menus -------------------------------------------------
    # Zchat.menu(:nick, "Fun/Slap") { |m| ... } — contexts: :nick, :channel,
    # :query, :network, :url, :text. "/" makes submenus. Returns an id.
    def menu(context, label, &block)
      raise ArgumentError, "Zchat.menu needs a block" unless block
      ctx = context.to_sym
      raise ArgumentError, "unknown menu context #{ctx} (#{MENU_CONTEXTS.join(', ')})" unless MENU_CONTEXTS.include?(ctx)
      @menu_seq += 1
      @menus[ctx] << { id: @menu_seq, label: label.to_s, block: block, owner: script_name }
      @menu_seq
    end

    def menu_remove(id)
      @menus.each_value { |items| items.reject! { |i| i[:id] == id } }
    end

    # ---- Timers ------------------------------------------------------------
    # One-shot: Zchat.timer(5000) { ... }   Repeating: Zchat.every(1000) { |t| t.cancel if done }
    def timer(ms, &block) = __add_timer(ms, false, block)
    def every(ms, &block) = __add_timer(ms, true, block)
    def after(seconds, &block) = timer((seconds * 1000).round, &block)

    def cancel_timer(timer)
      t = timer.is_a?(Timer) ? timer : @timers[timer]
      t ? t.cancel : false
    end

    def timers = @timers.values.select { |t| t.owner == script_name }

    # ---- Modifiers ---------------------------------------------------------
    # Rewrite or drop text at three points. The block gets (text, info) and
    # returns the new String, or nil/false to drop it. Any other value
    # (true, a Symbol…) leaves the text unchanged.
    #   :input   — each line typed in the input box (before /commands run)
    #   :send    — each IRC line zchat sends (e.g. "PRIVMSG #c :hi")
    #   :display — incoming messages/notices/actions before they are shown
    def modifier(kind, &block)
      raise ArgumentError, "Zchat.modifier needs a block" unless block
      k = kind.to_sym
      raise ArgumentError, "unknown modifier #{k} (#{MODIFIERS.join(', ')})" unless MODIFIERS.include?(k)
      @modifiers[k] << [script_name, block]
      block
    end

    def on_input(&block)   = modifier(:input, &block)
    def on_send(&block)    = modifier(:send, &block)
    def on_display(&block) = modifier(:display, &block)

    def remove_modifier(kind, block)
      @modifiers[kind.to_sym].reject! { |_, b| b.equal?(block) }
    end

    # ---- Status bar --------------------------------------------------------
    # Zchat.status_item(:np) { "♪ #{track}" } — use ${script:np} in the
    # status bar format (Preferences → Layout). Call Zchat.refresh_status
    # when the text changes outside of normal UI updates.
    def status_item(name, &block)
      raise ArgumentError, "Zchat.status_item needs a block" unless block
      @status_items[name.to_s] = { owner: script_name, block: block }
      refresh_status
      block
    end

    def remove_status_item(name)
      @status_items.delete(name.to_s)
      refresh_status
    end

    def refresh_status = __act("refresh_status")

    # ---- Link previews -----------------------------------------------------
    # Zchat.preview_site("Vimeo", links: ["vimeo.com/#"],
    #                    ask: "https://vimeo.com/api/oembed.json?url={link}",
    #                    pictures: ["vimeocdn.com"], video: true)
    # zchat does the fetching (with the network's proxy, and only when link
    # previews are on). See docs/scripting.md for the options.
    def preview_site(name, links:, **options)
      unknown = options.keys - PREVIEW_OPTIONS
      raise ArgumentError, "unknown option #{unknown.join(", ")} (#{PREVIEW_OPTIONS.join(", ")})" unless unknown.empty?
      @preview_sites[name.to_s] = { owner: script_name, site: { name: name.to_s, links: Array(links), **options } }
      __preview_sites
    end

    def remove_preview_site(name)
      @preview_sites.delete(name.to_s) && __preview_sites
    end

    def __preview_sites = __act("preview_sites", @preview_sites.values.map { |s| s[:site] })

    # ---- Completion --------------------------------------------------------
    # Zchat.on_complete { |word, candidates, ctx| candidates + extra }
    # Return a new Array of candidates, or nil to keep them.
    def on_complete(&block)
      raise ArgumentError, "Zchat.on_complete needs a block" unless block
      @completers << [script_name, block]
      block
    end

    # ---- CTCP --------------------------------------------------------------
    # Zchat.ctcp("FINGER") { |args, ev| "reply text" } — a String result is
    # sent back as the CTCP reply; nil sends nothing. Handled requests are
    # not answered or shown by zchat itself.
    def ctcp(name, &block)
      raise ArgumentError, "Zchat.ctcp needs a block" unless block
      @ctcp[name.to_s.upcase] << [script_name, block]
      block
    end

    # ---- Output / actions --------------------------------------------------
    # Print locally (never sent to IRC). buffer: name in the context network.
    def print(text, buffer: nil, network: nil)
      net = network ? __net_id(network) : nil
      text.to_s.each_line do |l|
        if net
          __print_net(net, buffer || "status", l.chomp)
        else
          __print(buffer, l.chomp)
        end
      end
      nil
    end

    # Send a message to a target (default: the current buffer).
    def say(text, to: nil)
      target = to || @context[:buffer]
      return print("[zchat] no target for say") if target.nil? || target == "status"
      text.to_s.each_line do |line|
        line = line.chomp
        next if line.empty?
        # Goes through /msg so it is split, encoded and shown as our own message.
        __exec(target, "/msg #{target} #{line}")
      end
      nil
    end
    alias msg say

    def notice(target, text) = __exec(nil, "/notice #{target} #{text}")

    def action(text, to: nil)
      target = to || @context[:buffer]
      return print("[zchat] no target for action") if target.nil? || target == "status"
      __exec(target, "/me #{text}")
    end

    def join(channel, key = nil) = __send_raw(key ? "JOIN #{channel} #{key}" : "JOIN #{channel}")
    def part(channel, why = nil) = __send_raw(why ? "PART #{channel} :#{why}" : "PART #{channel}")
    # Send a raw IRC line (default: the context network). Never shown or
    # logged by zchat, so it suits passwords.
    def raw(line, network: nil)
      return __send_raw(line.to_s) unless network
      id = __net_id(network)
      raise Error, "unknown network #{network}" unless id
      __emit("send_raw", id, line.to_s)
    end

    # Run any zchat command as if typed, e.g. Zchat.exec("/whois bob").
    def exec(line, buffer: nil, network: nil)
      line = line.to_s
      line = "/#{line}" unless line.start_with?("/")
      if network
        __exec_net(__net_id(network), buffer || "status", line)
      else
        __exec(buffer, line)
      end
    end

    # Append a line to the Script Manager console log.
    def log(text, level: :info)
      __log(level.to_s, script_name, text.to_s)
      nil
    end

    # Desktop notification.
    def notify(title, body = "") = __act("notify", title.to_s, body.to_s)

    # Open a script's page (its settings) in the Script Manager.
    def open_settings(script = nil) = __act("script_settings", (script || script_name).to_s)

    # Copy text to the clipboard.
    def copy(text) = __act("clipboard", text.to_s)
    alias clipboard= copy

    def open_url(url) = __act("open_url", url.to_s)

    # A card floating over a buffer's chat view (default: the context
    # buffer); q or Esc closes it. Calling again with the same id updates
    # it. mIRC colour codes work; links are clickable. Returns the id.
    #   id = Zchat.popup("working…", title: "AI")
    #   Zchat.popup("done!", title: "AI", id: id)
    def popup(text, title: "", id: nil, buffer: nil, network: nil)
      id = (id || "#{script_name}-#{@popup_seq += 1}").to_s
      net = network ? __net_id(network) : @context[:net]
      __act("popup", net, (buffer || @context[:buffer]).to_s, id, title.to_s, text.to_s)
      id
    end

    def popup_close(id) = __act("popup_close", id.to_s)

    # Run a command without blocking the UI; the block gets (output, status)
    # when it exits. Output is stdout + stderr. Returns the pid.
    #   Zchat.spawn("uptime") { |out, st| Zchat.print(out) }
    def spawn(*cmd, timeout: 30, &block)
      require "tempfile"
      out = Tempfile.new("zchat-spawn")
      pid = Process.spawn(*cmd, out: out.path, err: [:child, :out], in: File::NULL)
      owner = script_name
      started = Time.now
      @procs[pid] = out
      every(100) do |t|
        done = Process.wait2(pid, Process::WNOHANG)
        if !done && Time.now - started > timeout
          Process.kill("TERM", pid) rescue nil
          done = Process.wait2(pid)
        end
        next unless done
        t.cancel
        @procs.delete(pid)
        text = File.read(out.path, mode: "rb").force_encoding(Encoding::UTF_8).scrub
        out.close!
        __guard(owner, "spawn callback") { block&.call(text, done[1]) }
      end
      pid
    rescue SystemCallError => e
      out&.close!
      raise Error, "spawn failed: #{e.message}"
    end

    # ---- State -------------------------------------------------------------
    def network        = @context[:network]
    def nick           = @context[:nick]
    def current_buffer = @context[:buffer]

    # Info about yourself on the context (or given) network.
    def me(network: nil)
      n = __find_net(network)
      return nil unless n
      { nick: n[:nick], network: n[:name], net: n[:id], away: n[:away], usermodes: n[:usermodes], connected: n[:connected] }
    end

    # Every network slot: [{id:, name:, nick:, connected:, away:, usermodes:}]
    def networks = __networks

    # Every open buffer: [{net:, network:, name:, kind:, topic:, modes:, unread:,
    # highlights:, current:, joined:, users:}]; kind is :status, :channel,
    # :query or :script.
    def buffers
      __buffers.map do |b|
        b[:kind] = (b[:net].zero? && @buffers.key?(b[:name].downcase)) ? :script : b[:kind].to_sym
        b
      end
    end

    # Channel names you are in on a network (default: the context network).
    def channels(network = nil)
      id = network ? __net_id(network) : @context[:net]
      __buffers.select { |b| b[:net] == id && b[:kind] == "channel" && b[:joined] }.map { |b| b[:name] }
    end

    # Members of a channel as Zchat::User (nick, prefix, host, away).
    def users(channel = nil, network: nil)
      channel ||= @context[:buffer]
      id = network ? __net_id(network) : @context[:net]
      away = @away_users[id]
      __users(id, channel.to_s).map do |u|
        User.new(nick: u[:nick], prefix: u[:prefix], host: u[:host].empty? ? nil : u[:host],
                 away: away[u[:nick].downcase])
      end
    end

    def user(nick, channel = nil, network: nil)
      users(channel, network: network).find { |u| u.nick.casecmp?(nick.to_s) }
    end

    def topic(channel = nil, network: nil)
      channel ||= @context[:buffer]
      id = network ? __net_id(network) : @context[:net]
      b = __buffers.find { |x| x[:net] == id && x[:name].casecmp?(channel.to_s) }
      b && b[:topic]
    end

    # ---- Buffers -----------------------------------------------------------
    def switch_to(name, network: nil)
      id = network ? __net_id(network) : (@buffers.key?(name.to_s.downcase) ? 0 : @context[:net])
      __act("switch_to", id, name.to_s)
    end

    def open_query(nick, network: nil)
      __act("open_query", network ? __net_id(network) : @context[:net], nick.to_s)
    end

    def close_buffer(name, network: nil)
      if (b = @buffers[name.to_s.downcase]) && network.nil?
        return b.close
      end
      __act("close_buffer", network ? __net_id(network) : @context[:net], name.to_s)
    end

    # A script-owned buffer: Zchat.buffer("notes") { |line, buf| buf.print(line) }
    # Returns the existing Zchat::Buffer if this name is open already.
    def buffer(name, &on_input)
      name = name.to_s
      raise ArgumentError, "invalid buffer name" if name.empty? || name.casecmp?("status") || name.include?(" ")
      key = name.downcase
      b = @buffers[key]
      if b
        b.on_input(&on_input) if on_input
        return b
      end
      b = @buffers[key] = Buffer.new(name, script_name, on_input)
      __act("create_buffer", name)
      b
    end

    def find_buffer(name) = @buffers[name.to_s.downcase]

    # ---- Highlight / ignore helpers ---------------------------------------
    # Would this text from `from` highlight you (nick + highlight words)?
    def highlight?(text, from: "", network: nil)
      __highlight(network ? __net_id(network) : @context[:net], from.to_s, text.to_s)
    end

    def ignored?(nick, mask = nil, network: nil)
      __ignored(network ? __net_id(network) : @context[:net], nick.to_s, (mask || nick).to_s)
    end

    def ignore(mask)   = exec("/ignore #{mask}")
    def unignore(mask) = exec("/unignore #{mask}")

    # ---- Settings ----------------------------------------------------------
    def config(script = nil)
      s = (script || script_name).to_s
      @settings[s] ||= Settings.new(s)
    end

    # Shorthand for Zchat.config.declare.
    def option(key, default, description = nil, **kw) = config.declare(key, default, description, **kw)

    def settings_path = __settings_path

    # =====================================================================
    # Host entry points (called from Rust) and internals
    # =====================================================================

    # Run a block as `owner`, reporting (never raising) errors.
    def __guard(owner, where)
      prev = @owner
      @owner = owner
      yield
    rescue Exception => e # rubocop:disable Lint/RescueException — keep zchat alive
      __report(owner, where, e)
      nil
    ensure
      @owner = prev
    end

    def __report(owner, where, e)
      trace = (e.backtrace || []).reject { |l| l.match?(/\(zchat prelude\)|script_host\.rb|<internal:/) }.first(8)
      who = owner || "console"
      msg = "#{e.class}: #{e.message}"
      __log("error", who, "#{where}: #{msg}\n" + trace.map { |l| "    #{l}" }.join("\n"))
      __print_net(0, "status", "\x0304[script #{who}]\x0F #{where}: #{msg}#{trace.first ? " (#{trace.first})" : ''}")
    end

    def __set_context(buffer, nick, network = nil, net = 0)
      @context[:buffer] = buffer
      @context[:nick] = nick
      @context[:network] = network
      @context[:net] = net
    end

    def __find_net(network)
      list = __networks
      if network.nil? then list.find { |n| n[:id] == @context[:net] }
      elsif network.is_a?(Integer) then list.find { |n| n[:id] == network }
      else list.find { |n| n[:name].casecmp?(network.to_s) }
      end
    end

    def __net_id(network)
      return network if network.is_a?(Integer)
      n = __find_net(network)
      raise Error, "no such network: #{network}" unless n
      n[:id]
    end

    def __menu_items(context)
      @menus[context.to_sym].map { |i| [i[:id], i[:label]] }
    end

    def __run_menu(id, data)
      item = @menus.values.flatten.find { |i| i[:id] == id }
      return false unless item
      __guard(item[:owner], "menu '#{item[:label]}'") { item[:block].call(data) }
      true
    end

    # Does any script handle `event`? (Lets zchat skip work nobody wants.)
    def __has_handlers(event) = @handlers.key?(event.to_sym) && !@handlers[event.to_sym].empty?

    # Returns true if any handler asked to :eat the event.
    def __dispatch(event, data)
      event = event.to_sym
      data[:event] = event
      __track(event, data)
      eaten = false
      if event == :privmsg && (m = data[:text].to_s.match(/\A\x01([^\s\x01]+) ?(.*?)\x01?\z/m)) && m[1].upcase != "ACTION"
        eaten = true if __run_ctcp(m[1].upcase, m[2], data)
      end
      @handlers[event].dup.each do |owner, h|
        __guard(owner, "#{event} handler") { eaten = true if h.call(data) == :eat }
      end
      eaten
    end

    def __run_ctcp(name, args, data)
      handlers = @ctcp[name]
      return false if handlers.empty?
      handlers.dup.each do |owner, h|
        __guard(owner, "CTCP #{name}") do
          reply = h.call(args, data)
          __send_raw("NOTICE #{data[:from]} :\x01#{name} #{reply}\x01") if reply.is_a?(String)
        end
      end
      true
    end

    # Keep per-user away state for Zchat.users.
    def __track(event, data)
      net = @context[:net]
      case event
      when :away
        who = data[:who].to_s.downcase
        if data[:message].to_s.empty? then @away_users[net].delete(who)
        else @away_users[net][who] = data[:message]
        end
      when :quit then @away_users[net].delete(data[:who].to_s.downcase)
      when :nick
        if (m = @away_users[net].delete(data[:old].to_s.downcase))
          @away_users[net][data[:new].to_s.downcase] = m
        end
      when :disconnected then @away_users.delete(net)
      end
    end

    # Returns true if the command was handled by a script.
    def __run_command(name, args)
      cmd = @commands[name.downcase]
      return false unless cmd
      __guard(cmd[:owner], "/#{name}") { cmd[:block].call(args, @context.dup) }
      true
    end

    # Chain modifiers of `kind`; returns the final String or nil (dropped).
    def __modify(kind, text, data)
      kind = kind.to_sym
      data[:kind] = kind
      @modifiers[kind].dup.each do |owner, m|
        result = text
        ok = false
        __guard(owner, "#{kind} modifier") do
          result = m.call(text, data)
          ok = true
        end
        next unless ok # a failing modifier leaves the text alone
        return nil if result.nil? || result == false
        text = result if result.is_a?(String)
      end
      text
    end

    def __status_items
      @status_items.filter_map do |name, item|
        text = nil
        prev = @owner
        @owner = item[:owner]
        begin
          text = item[:block].call.to_s
          @status_errors.delete(name)
        rescue Exception => e # rubocop:disable Lint/RescueException
          # Status items run on every redraw: report each new error once.
          __report(item[:owner], "status item #{name}", e) if @status_errors[name] != e.message
          @status_errors[name] = e.message
          text = "!"
        ensure
          @owner = prev
        end
        ["script:#{name}", text]
      end
    end

    def __complete(word, candidates, data)
      @completers.dup.each do |owner, c|
        __guard(owner, "completion") do
          r = c.call(word, candidates.dup, data)
          candidates = r.map(&:to_s) if r.is_a?(Array)
        end
      end
      candidates
    end

    def __buffer_input(net, name, text)
      return false unless net.zero?
      b = @buffers[name.downcase]
      b ? b.__input(text) : false
    end

    def __close_buffer(buf)
      @buffers.delete(buf.name.downcase)
      __act("close_buffer", 0, buf.name)
    end

    def __add_timer(ms, repeat, block)
      raise ArgumentError, "timer needs a block" unless block
      ms = Integer(ms)
      raise ArgumentError, "timer interval must be > 0 ms" if ms <= 0
      @timer_seq += 1
      t = Timer.new(@timer_seq, ms, repeat, script_name, block)
      @timers[t.id] = t
      __timer_add(t.id, ms, repeat)
      t
    end

    def __forget_timer(t)
      __timer_cancel(t.id) if @timers.delete(t.id)
    end

    # Returns whether the timer keeps running.
    def __timer_fire(id)
      t = @timers[id]
      t ? t.__fire : false
    end

    # ---- Settings storage -------------------------------------------------
    def __options_for(script) = @options[script]

    def __settings_data
      @settings_data ||= begin
        path = __settings_path
        File.exist?(path) ? JSON.parse(File.read(path)) : {}
      rescue StandardError => e
        __log("error", "zchat", "could not read #{path}: #{e.message}")
        {}
      end
    end

    def __save_settings
      path = __settings_path
      tmp = "#{path}.tmp"
      # Private: settings may hold tokens or passwords.
      File.open(tmp, File::WRONLY | File::CREAT | File::TRUNC, 0o600) do |f|
        f.chmod(0o600)
        f.write(JSON.pretty_generate(__settings_data))
      end
      File.rename(tmp, path)
    rescue StandardError => e
      __log("error", "zchat", "could not save #{path}: #{e.message}")
    end

    # For the Script Manager: [[key, type, value, default, description, choices], …]
    def __options(script)
      cfg = config(script)
      @options[script].map do |key, o|
        val = cfg.get(key)
        [key, o[:type].to_s, __opt_s(val), __opt_s(o[:default]), o[:description], (o[:choices] || []).join("\n")]
      end
    end

    def __opt_s(v) = v.is_a?(String) ? v : v.to_s

    def __set_option(script, key, value)
      o = @options[script][key]
      return false unless o
      v = case o[:type]
          when :bool then value == "true"
          when :int then Integer(value, exception: false) || o[:default]
          when :float then Float(value, exception: false) || o[:default]
          else value
          end
      prev = @owner
      @owner = script
      config(script).set(key, v)
      true
    ensure
      @owner = prev
    end

    # ---- Script lifecycle --------------------------------------------------
    # Load (or reload) a script file. Returns nil, or the error text.
    def __load(path)
      name = File.basename(path, ".rb")
      __unload(name) if @scripts.key?(name)
      @scripts[name] = ScriptMeta.new(name: name, file: name, path: path)
      prev = @owner
      @owner = name
      begin
        load(path, true)
        nil
      rescue Exception => e # rubocop:disable Lint/RescueException
        __report(name, "load", e)
        __unload(name)
        trace = (e.backtrace || []).first(3).join("\n")
        "#{e.class}: #{e.message}\n#{trace}"
      ensure
        @owner = prev
      end
    end

    # Remove everything a script registered. Runs its on_unload hooks first.
    def __unload(name)
      @unload_hooks.delete(name)&.each { |h| __guard(name, "on_unload") { h.call } }
      @handlers.each_value { |hs| hs.reject! { |o, _| o == name } }
      @commands.reject! { |_, c| c[:owner] == name }
      @menus.each_value { |items| items.reject! { |i| i[:owner] == name } }
      @timers.values.select { |t| t.owner == name }.each(&:cancel)
      @modifiers.each_value { |ms| ms.reject! { |o, _| o == name } }
      __preview_sites if @preview_sites.reject! { |_, s| s[:owner] == name }
      had_items = @status_items.reject! { |_, i| i[:owner] == name }
      @completers.reject! { |o, _| o == name }
      @ctcp.each_value { |hs| hs.reject! { |o, _| o == name } }
      @buffers.values.select { |b| b.owner == name }.each(&:close)
      @options.delete(name)
      @settings.delete(name)&.__clear_watchers
      @scripts.delete(name)
      refresh_status if had_items
      true
    end

    def __unload_all
      @scripts.keys.each { |n| __unload(n) }
      true
    end

    # [title, version, author, description, commands] for the Script Manager.
    def __script_meta(name)
      m = @scripts[name]
      return nil unless m
      cmds = @commands.select { |_, c| c[:owner] == name }.keys.sort.map { |c| "/#{c}" }
      [m.name.to_s, m.version.to_s, m.author.to_s, m.description.to_s, cmds.join(" ")]
    end

    # /rb and the Script Manager console. Returns [ok, text].
    def __eval(code)
      @console_binding ||= Object.new.instance_eval { binding }
      prev = @owner
      @owner = nil
      begin
        [true, eval(code, @console_binding, "(console)").inspect]
      rescue Exception => e # rubocop:disable Lint/RescueException
        [false, "#{e.class}: #{e.message}"]
      ensure
        @owner = prev
      end
    end
  end
end

# --- theming ---------------------------------------------------------------
# Primitives: __theme_info, __theme_list, __theme_exists, __define_theme,
# __add_css, __remove_css (shims above over __host; src/scripting/theme_api.rs).
module Zchat
  THEME_META = %i[author description variant inherits base css font chat_font input_font list_font].freeze

  class << self
    # The active theme: { id:, name:, variant: :dark|:light, author:,
    # description:, source: :builtin|:user|:script,
    # colors: { "background" => "#…", … }, nicks: [...], mirc: [16 colors] }.
    # Colors include the user's [appearance.colors] overrides.
    def theme
      __theme_info
    end

    # Every theme: [{ id:, name:, variant:, source: }, …]
    def themes
      __theme_list
    end

    # Switch theme by id or name, like /theme (saved to the config).
    # Applies on the next main-loop turn.
    def set_theme(name)
      name = name.to_s
      raise ArgumentError, "unknown theme #{name.inspect} (see Zchat.themes)" unless __theme_exists(name)
      __exec(nil, "/theme #{name}")
      true
    end

    # Register a theme from a script; returns its id. Options: author:,
    # description:, variant: (:dark/:light), inherits: (theme to start from),
    # css:, font:, input_font:, list_font:, nicks: [...], mirc: [16 colors];
    # every other key is a color (see Zchat.theme[:colors] for names).
    #   Zchat.define_theme("Midnight", inherits: "nord", background: "#0b0e14", link: "#ffcc66")
    def define_theme(name, colors = {}, **opts)
      all = colors.to_h.merge(opts).transform_keys(&:to_sym)
      nicks = Array(all.delete(:nicks)).map(&:to_s)
      mirc = Array(all.delete(:mirc)).map(&:to_s)
      meta = {}
      THEME_META.each { |k| meta[k.to_s] = all.delete(k).to_s if all.key?(k) }
      cols = all.each_with_object({}) { |(k, v), h| h[k.to_s] = v.to_s }
      __define_theme(name.to_s, meta, cols, nicks, mirc)
    end

    # Add CSS on top of the theme (before ~/.config/zchat/style.css).
    # Returns an id for remove_css; passing the same id replaces the block.
    def add_css(css, id: nil)
      @css_seq = (@css_seq || 0) + 1
      id = (id || "script-css-#{@css_seq}").to_s
      __add_css(id, css.to_s)
      id
    end

    # Remove CSS added with add_css; true if it existed.
    def remove_css(id)
      __remove_css(id.to_s)
    end
  end
end
