# Built-in commands

Type `/help` in the app for the list. Anything not recognized as a built-in or script command is sent to the server as a raw IRC command, as in HexChat. Use `//text` to send a literal line starting with `/`.

| Command | Description |
|---|---|
| `/server`, `/newserver`, `/connect`, `/networks`, `/reconnect`, `/disconnect`, `/editnet` | Network management, see [Networks](networks.md) |
| `/trustcert [fingerprint]`, `/certfp` | TLS certificate pinning / client certificate fingerprint |
| `/join #chan [key]` (`/j`) | Join a channel |
| `/part [#chan] [reason]` (`/leave`) | Leave a channel |
| `/cycle [#chan]` (`/rejoin`) | Part and rejoin |
| `/msg <target>[,target…] <text>` (`/privmsg`), `/say <text>` | Send a message (`/say` even if the text starts with `/`). `@#chan` / `+#chan` (where the server has STATUSMSG) reaches only the channel's ops / voiced users; it is shown in `#chan` marked `[@]`. Several targets are sent as many per line as the server's TARGMAX allows |
| `/query <nick> [text]` | Open a private buffer |
| `/me <action>` (`/action`), `/notice <target> <text>` | Action / notice |
| `/ctcp <nick> <cmd> [args]` | CTCP request (VERSION, PING, TIME…) |
| `/nick <newnick>` | Change nickname |
| `/away [message]`, `/back` | Set or clear away status (cut to the server's AWAYLEN, with a note) |
| `/topic [text]` | Show or set the topic (cut to TOPICLEN, with a note) |
| `/mode [target] <modes>`, `/umode <modes>` | Channel / user modes |
| `/op /deop /voice /devoice /hop /dehop <nicks…>` | Change member status (as many per MODE line as the server's MODES allows) |
| `/kick <nick> [reason]` (`/k`), `/ban <nick\|mask> [type]`, `/unban <mask>`, `/kickban <nick> [type] [reason]` (`/kb`) | Moderation. A nick is banned by the `user@host` zchat knows (from JOIN/WHO): type `host` (default, `*!*@host`), `user` (`*!*user@host`), `domain` (`*!*@*.domain`), `nick` (`nick!*@*`) or `full` (`nick!user@host`); with no known host, `nick!*@*` |
| `/quiet <nick\|mask> [type]`, `/unquiet <nick\|mask>` | Quiet (can stay, can't speak): `+q` where the server has it as a list mode, otherwise its mute extban from EXTBAN (`m:mask`, `~q:mask` on UnrealIRCd); an error if it has neither. `/quiet` alone lists quiets |
| `/invite <nick> [#chan]` | Invite someone |
| `/whois <nick>` (`/wi`), `/whowas <nick>`, `/who <mask>` | Look someone up |
| `/names [#chan]` | List members |
| `/list [args]` | Channel browser (filter, sort by users, double-click to join) |
| `/find [text]` (`/search`), `/lastlog <text>` | Search the buffer / print matching lines |
| `/urls` (`/links`) | Links in the current buffer |
| `/allread` | Mark all buffers as read |
| `/buffer notify [all\|highlights\|mute]`, `/mute`, `/unmute` | Per-buffer notification level |
| `/filter [on\|off\|default]` | Smart join/part filter for this buffer |
| `/alias [name [commands]]`, `/unalias <name>` | Your own commands: `$1`…`$9`, `$2-`, `$*`, `$nick`, `$chan`, `$network`; `;` separates commands |
| `/notify [list\|add\|del] [nick…]` | This network's notify list (MONITOR, ISON fallback); `/notify nick` adds |
| `/ignore [mask]`, `/unignore <mask>` | Manage the ignore list |
| `/quit [reason]` | Quit IRC |
| `/raw <line>` (`/quote`) | Send a raw IRC line |
| `/close`, `/clear` | Close / clear the current buffer |
| `/buffer <n\|name>` (`/buf`), `/buffer move <n>` | Jump to a buffer / move the current one |
| `/chanset [#chan] [members\|autoop\|bans\|exceptions]` (`/cs`, `/channelsettings`) | Channel settings window |
| `/autoop [list\|add\|del] [#chan]` (`/aop`) | Per-channel auto-op list |
| `/core` (`/bouncer`), `/detach` | Bouncer core settings / close and leave the core connected |
| `/copy <text>`, `/openurl [-browser] <url>` (`/url`) | Copy to clipboard / open a link (with its [link handler](configuration.md#opening-links-with-apps); `-browser`: in the browser) |
| `/prefs [page]` (`/preferences`, `/settings`) | Open Preferences (optionally on `interface`, `notifications`, `networks`, …) |
| `/rb <ruby code>` (`/ruby`) | Evaluate Ruby |
| `/scripts`, `/script [list\|load\|unload\|reload\|enable\|disable\|install\|edit] [name]` | Script Manager / manage scripts from the input line |
| `/load <file.rb>`, `/reload` | Load a script file / reload all scripts |
| `/help` | List commands, including script commands |
