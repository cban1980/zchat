# nowplaying.rb — /np announces the current track using playerctl.

require "open3"

Zchat.command("np", "/np — announce the track playing in your media player") do |_args, _ctx|
  begin
    out, status = Open3.capture2("playerctl", "metadata", "--format", "{{artist}} - {{title}}")
    text = out.strip
    if status.success? && !text.empty?
      Zchat.action("is listening to #{text}")
    else
      Zchat.print("[np] nothing is playing")
    end
  rescue Errno::ENOENT
    Zchat.print("[np] playerctl is not installed")
  end
end
