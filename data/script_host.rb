# zchat external script host (scripting.backend = "external").
#
# Run by zchat as:  <scripting.ruby> script_host.rb prelude.rb
# Speaks line-delimited JSON on the original stdin/stdout (see
# src/scripting/external.rs). Scripts' own stdout/stderr go to zchat's
# script console. Must stay compatible with Ruby 3.0+.

require "json"

PROTO_OUT = STDOUT.dup
PROTO_IN = STDIN.dup
PROTO_OUT.sync = true
# Keep the protocol pipes to ourselves: anything scripts (or programs they
# start) print lands in the console log instead.
STDOUT.reopen(STDERR)
STDIN.reopen(File::NULL)
STDERR.sync = true
STDOUT.sync = true

module Zchat
  @io_lock = Mutex.new
  @pending = []
  @query_seq = 0

  class << self
    def __send_msg(msg)
      line = begin
        JSON.generate(msg)
      rescue JSON::GeneratorError, Encoding::UndefinedConversionError
        JSON.generate(__scrub(msg))
      end
      @io_lock.synchronize { PROTO_OUT.write(line, "\n") }
      nil
    end

    def __scrub(v)
      case v
      when String then v.dup.force_encoding(Encoding::UTF_8).scrub
      when Array then v.map { |x| __scrub(x) }
      when Hash then v.to_h { |k, x| [__scrub(k.to_s), __scrub(x)] }
      else v
      end
    end

    # Fire-and-forget primitive (see prelude.rb).
    def __emit(op, *args)
      __send_msg({ t: "emit", op: op, a: args })
    end

    # Synchronous query: ask zchat and wait for the answer, queueing any
    # calls that arrive meanwhile.
    def __host(name, *args)
      raise Zchat::Error, "zchat state can only be queried from the main thread" unless Thread.current == Thread.main
      id = (@query_seq += 1)
      __send_msg({ t: "query", id: id, m: name, a: args })
      loop do
        msg = __read
        exit!(0) unless msg # zchat went away
        return msg[:v] if msg[:t] == "res" && msg[:id] == id
        @pending << msg
      end
    end

    def __read
      loop do
        line = PROTO_IN.gets
        return nil unless line
        begin
          return JSON.parse(line, symbolize_names: true)
        rescue JSON::ParserError => e
          __emit("log", "error", "zchat", "bad message from zchat: #{e.message}")
        end
      end
    end

    def __serve
      __send_msg({ t: "hello", ruby: RUBY_DESCRIPTION, pid: Process.pid })
      loop do
        msg = @pending.shift || __read
        break unless msg
        case msg[:t]
        when "call"
          begin
            v = public_send(msg[:m], *msg[:a])
            __send_msg({ t: "ret", id: msg[:id], v: v })
          rescue Exception => e # rubocop:disable Lint/RescueException
            __send_msg({ t: "ret", id: msg[:id], err: "#{msg[:m]}: #{e.class}: #{e.message}" })
          end
        when "cast"
          begin
            public_send(msg[:m], *msg[:a])
          rescue Exception => e # rubocop:disable Lint/RescueException
            __emit("log", "error", "zchat", "#{msg[:m]}: #{e.class}: #{e.message}")
          end
        end
      end
    end
  end
end

prelude = ARGV.fetch(0) { abort "usage: script_host.rb prelude.rb" }
eval(File.read(prelude), TOPLEVEL_BINDING, "(zchat prelude)", 1) # rubocop:disable Security/Eval
Zchat.__serve
