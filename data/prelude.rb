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
