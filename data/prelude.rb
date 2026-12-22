# zchat Ruby prelude — evaluated once at startup, before user scripts.
#
# Native primitives provided by the Rust host:
#   Zchat.__send_raw(line)          send a raw IRC line
#   Zchat.__print(buffer_or_nil, s) print text into a buffer (nil = current)
#   Zchat.__exec(buffer_or_nil, s)  run a zchat /command line in a buffer
#
# Everything acts on the network of the event being handled (or of the
# current buffer for commands and menus).
#
# Everything below is the public scripting API.

module Zchat
  VERSION = "0.1.0"

  @handlers = Hash.new { |h, k| h[k] = [] }
  @commands = {}
  @menus    = Hash.new { |h, k| h[k] = [] }
  @menu_seq = 0
  @context  = { buffer: nil, nick: nil, network: nil, net: 0 }

  MENU_CONTEXTS = %i[nick channel query network url text].freeze

  class << self
    attr_reader :context

    # ---- Events ----------------------------------------------------------
    # Zchat.on(:privmsg) { |ev| ... }
    # Events: :connected, :registered, :disconnected, :privmsg, :notice,
    #         :join, :part, :quit, :nick, :topic, :numeric, :input
    # `ev` is a Hash with symbol keys (e.g. ev[:from], ev[:text]).
    # Return :eat from a handler to stop zchat's default display.
    def on(event, &block)
      raise ArgumentError, "Zchat.on needs a block" unless block
      @handlers[event.to_sym] << block
      block
    end

    # Remove a handler previously returned by Zchat.on.
    def off(event, handler)
      @handlers[event.to_sym].delete(handler)
    end

    # ---- Commands --------------------------------------------------------
    # Zchat.command("hello") { |args, ev| Zchat.say("hi #{args}") }
    # Registers /hello. `args` is the rest of the input line as a String.
    def command(name, help = nil, &block)
      raise ArgumentError, "Zchat.command needs a block" unless block
      @commands[name.to_s.downcase] = { block: block, help: help }
    end

    def commands
      @commands.transform_values { |c| c[:help] }
    end

    # ---- Right-click menus ----------------------------------------------
    # Zchat.menu(:nick, "Fun/Slap") { |m| Zchat.action("slaps #{m[:nick]}", to: m[:channel]) }
    # Contexts: :nick (user list + nicks in chat), :channel, :query,
    # :network (a network's status buffer), :url, :text (selected text).
    # "/" in the label makes submenus. `m` has :nick, :channel, :buffer,
    # :network, :url, :text (whichever apply). Returns an id for menu_remove.
    def menu(context, label, &block)
      raise ArgumentError, "Zchat.menu needs a block" unless block
      ctx = context.to_sym
      raise ArgumentError, "unknown menu context #{ctx} (#{MENU_CONTEXTS.join(', ')})" unless MENU_CONTEXTS.include?(ctx)
      @menu_seq += 1
      @menus[ctx] << { id: @menu_seq, label: label.to_s, block: block }
      @menu_seq
    end

    def menu_remove(id)
      @menus.each_value { |items| items.reject! { |i| i[:id] == id } }
    end

    # ---- Output / actions -----------------------------------------------
    # Print locally (not sent to IRC).
    def print(text, buffer: nil)
      __print(buffer, text.to_s)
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
    end

    def notice(target, text) = __send_raw("NOTICE #{target} :#{text}")
    def action(text, to: nil)
      target = to || @context[:buffer]
      return print("[zchat] no target for action") if target.nil? || target == "status"
      __exec(target, "/me #{text}")
    end
    def join(channel)        = __send_raw("JOIN #{channel}")
    def part(channel, why = nil) = __send_raw(why ? "PART #{channel} :#{why}" : "PART #{channel}")
    def raw(line)            = __send_raw(line.to_s)
    # Run any zchat command as if typed, e.g. Zchat.exec("/whois bob").
    def exec(line, buffer: nil) = __exec(buffer, line.to_s)
    def network              = @context[:network]
    def nick                 = @context[:nick]
    def current_buffer       = @context[:buffer]

    # ---- Host entry points (called from Rust) ---------------------------
    def __set_context(buffer, nick, network = nil, net = 0)
      @context[:buffer] = buffer
      @context[:nick] = nick
      @context[:network] = network
      @context[:net] = net
    end

    def __menu_items(context)
      @menus[context].map { |i| [i[:id], i[:label]] }
    end

    def __run_menu(id, data)
      item = @menus.values.flatten.find { |i| i[:id] == id }
      return false unless item
      begin
        item[:block].call(data)
      rescue Exception => e
        __print(nil, "[script error in menu '#{item[:label]}'] #{e.class}: #{e.message}")
      end
      true
    end

    # Returns true if any handler asked to :eat the event.
    def __dispatch(event, data)
      eaten = false
      @handlers[event].dup.each do |h|
        begin
          eaten = true if h.call(data) == :eat
        rescue Exception => e
          __print(nil, "[script error in #{event} handler] #{e.class}: #{e.message}")
        end
      end
      eaten
    end

    # Returns true if the command was handled by a script.
    def __run_command(name, args)
      cmd = @commands[name.downcase]
      return false unless cmd
      begin
        cmd[:block].call(args, @context.dup)
      rescue Exception => e
        __print(nil, "[script error in /#{name}] #{e.class}: #{e.message}")
      end
      true
    end

    def __load(path)
      load(path)
      true
    rescue Exception => e
      __print(nil, "[script load error] #{File.basename(path)}: #{e.class}: #{e.message}")
      false
    end
  end
end

# --- theming ---------------------------------------------------------------
# Native: __theme_info, __theme_list, __theme_exists, __define_theme,
# __add_css, __remove_css (src/scripting/theme_api.rs).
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
