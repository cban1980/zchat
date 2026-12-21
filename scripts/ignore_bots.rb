# ignore_bots.rb — hide channel/private messages from a list of nicks.

IGNORED_BOTS = %w[ChanServ NickServ MemoServ BotSnack].map(&:downcase).freeze

Zchat.on(:privmsg) do |ev|
  IGNORED_BOTS.include?(ev[:from].to_s.downcase) ? :eat : nil
end
