# autogreet.rb — greet people who join channels you list below.
# Copy to ~/.config/zchat/scripts/ and /reload.

GREET_CHANNELS = %w[#zchat].freeze
GREETING = "Welcome to %<channel>s, %<who>s!"

Zchat.on(:join) do |ev|
  next unless GREET_CHANNELS.any? { |c| c.casecmp?(ev[:channel]) }
  next if ev[:who] == Zchat.nick # don't greet ourselves

  Zchat.say(format(GREETING, who: ev[:who], channel: ev[:channel]), to: ev[:channel])
  nil # don't eat the event; zchat still shows the join
end
