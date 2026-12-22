# slap.rb — /slap <nick> sends a classic IRC action to the current buffer.

Zchat.command("slap", "/slap <nick> — slap someone with a large trout") do |args, _ctx|
  target = args.to_s.strip
  if target.empty?
    Zchat.print("usage: /slap <nick>")
  else
    Zchat.action("slaps #{target} around a bit with a large trout")
  end
end
