# highlight_logger.rb — append every message mentioning your nick to
# ~/.local/share/zchat/highlights.log

require "fileutils"

HIGHLIGHT_LOG = File.join(Dir.home, ".local", "share", "zchat", "highlights.log")

Zchat.on(:privmsg) do |ev|
  me = Zchat.nick
  if me && !me.empty? && ev[:text].downcase.include?(me.downcase)
    begin
      FileUtils.mkdir_p(File.dirname(HIGHLIGHT_LOG))
      File.open(HIGHLIGHT_LOG, "a") do |f|
        f.puts "#{Time.now.strftime('%Y-%m-%d %H:%M:%S')} #{ev[:target]} <#{ev[:from]}> #{ev[:text]}"
      end
    rescue SystemCallError => e
      Zchat.print("[highlight_logger] #{e.message}")
    end
  end
  nil
end
