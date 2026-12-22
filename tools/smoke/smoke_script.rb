# Smoke-test driver script, loaded by zchat from the sandbox scripts dir.
# The smoke runner (tools/smoke/smoke.py) sends "!smoke <n> <command>" from
# the fake server as smokebot; this runs the command and acknowledges with a
# NOTICE so the runner knows when to take the screenshot.
#
#   !smoke 3 /prefs appearance      run a zchat command in the current buffer
#   !smoke 4 rb:RUBY_VERSION        eval Ruby, reply with the inspected result

Zchat.on(:privmsg) do |ev|
  text = ev[:text].to_s
  next unless ev[:from].to_s == "smokebot" && text.start_with?("!smoke ")
  _, seq, cmd = text.split(" ", 3)
  cmd = cmd.to_s
  result =
    begin
      if cmd.start_with?("rb:")
        eval(cmd.sub("rb:", "")).inspect
      else
        Zchat.exec(cmd)
        "ok"
      end
    rescue Exception => e
      "error #{e.class}: #{e.message}"
    end
  Zchat.raw("NOTICE smokebot :ack #{seq} #{result.to_s.gsub(/[\r\n]+/, ' ')[0, 380]}")
  :eat
end

Zchat.command("smokeinfo", "smoke test: report scripting environment") do |_args, _ctx|
  Zchat.print("ruby #{RUBY_VERSION} #{RUBY_PLATFORM} zchat-api #{Zchat::VERSION}")
end
