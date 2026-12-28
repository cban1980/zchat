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
| `/dcc [send\|get\|chat\|close\|list] …` | File transfers and DCC chat; `/dcc` alone opens the File Transfers window. See [DCC](dcc.md#commands) |
| `/nick <newnick>` | Change nickname |
| `/away [message]`, `/back` | Set or clear away status (cut to the server's AWAYLEN, with a note) |
| `/topic [#chan] [text]` | Show or set the topic (another channel's is shown in the current buffer; cut to TOPICLEN, with a note) |
| `/mode [target] <modes>`, `/umode <modes>` | Channel / user modes |
| `/op /deop /voice /devoice /hop /dehop <nicks…>` | Change member status (as many per MODE line as the server's MODES allows) |
| `/kick <nick> [reason]` (`/k`), `/ban <nick\|mask> [type]`, `/unban <mask>`, `/kickban <nick> [type] [reason]` (`/kb`) | Moderation. A nick is banned by the `user@host` zchat knows (from JOIN/WHO): type `host` (default, `*!*@host`), `user` (`*!*user@host`), `domain` (`*!*@*.domain`), `nick` (`nick!*@*`) or `full` (`nick!user@host`); with no known host, `nick!*@*` |
| `/quiet <nick\|mask> [type]`, `/unquiet <nick\|mask>` | Quiet (can stay, can't speak): `+q` where the server has it as a list mode, otherwise its mute extban from EXTBAN (`m:mask`, `~q:mask` on UnrealIRCd); an error if it has neither. `/quiet` alone lists quiets |
| `/invite <nick> [#chan]` | Invite someone |
| `/whois <nick>` (`/wi`), `/whowas <nick>`, `/who <mask>` | Look someone up (the reply is shown in the buffer you typed it in) |
| `/names [#chan]` | List a channel's members, with their status prefixes (also of channels you're not in) |
| `/list [args]` | Channel browser (filter, sort by users, double-click to join) |
| `/find [text]` (`/search`), `/lastlog <text>` | Search the buffer / print matching lines |
| `/urls` | Links posted in the current buffer |
| `/preview` | Show or hide the newest [link preview](configuration.md#link-previews) in the current buffer |
| `/allread` | Mark all buffers as read |
| `/buffer notify [all\|highlights\|mute]`, `/mute`, `/unmute` | Per-buffer notification level |
| `/filter [on\|off\|default]` | Smart join/part filter for this buffer |
| `/alias [name [commands]]`, `/unalias <name>` | Your own commands: `$1`…`$9`, `$2-`, `$*`, `$nick`, `$chan`, `$network`; `;` separates commands |
| `/notify [list\|add\|del] [nick…]` | This network's notify list (MONITOR, ISON fallback); `/notify nick` adds |
| `/ignore [mask]`, `/unignore <mask>` | Manage the ignore list |
| `/quit [reason]` | Quit IRC |
| `/links [mask]` | The network's servers (IRC `LINKS`) |
| `/motd [server]`, `/lusers` | Message of the day / user counts (shown in the status buffer) |
| `/time [server]`, `/version [server]`, `/admin [server]`, `/info [server]` | Ask the server its time, software version, administrator, software info |
| `/stats <letter> [server]`, `/map` | Server statistics (`u` uptime, `o` operators…) / the network's server tree |
| `/knock <#chan> [message]` | Ask to be let into an invite-only channel |
| `/setname <real name>` | Change your real name (servers with the `setname` capability) |
| `/ison <nick…>`, `/userhost <nick…>` | Which nicks are online / their user@host (up to 5) |
| `/monitor <+\|-> <nick,…>`, `/monitor L\|S\|C` | Raw MONITOR list (prefer `/notify`, which zchat restores on reconnect) |
| `/silence [+mask\|-mask]`, `/accept [nick\|-nick,…]` | Server-side ignore list / who may message you while you're `+g` (caller ID) |
| `/oper <name> <password>`, `/kill <nick> [reason]`, `/wallops <text>` | IRC operator commands (more [below](#irc-operator-commands)) |
| `/snfilter [list\|add\|del\|up\|down]` | Server notice filter rules, see [Server notices](configuration.md#server-notices) |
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

## IRC operator commands

These send one IRC line each; the server decides whether you may. Anything not covered (or spelled differently on your server) works with `/quote`.

| Command | Sends |
|---|---|
| `/kline [duration] <nick\|user@host> [reason]`, `/unkline <nick\|mask>` | A server ban / its removal |
| `/gline …`, `/ungline …` | A network-wide ban (hybrid, UnrealIRCd, InspIRCd) |
| `/zline [duration] <nick\|ip[/cidr]> [reason]`, `/unzline …` (also `/dline`, `/undline`) | An IP ban: `DLINE` on Solanum/charybdis/hybrid, `ZLINE` on UnrealIRCd/InspIRCd |
| `/shun …`, `/unshun …` | Let a user stay connected but do nothing (UnrealIRCd, InspIRCd) |
| `/testline <mask>`, `/testmask <mask>` | Which ban matches / how many users match (Solanum, charybdis) |
| `/rehash [what]` | `REHASH` |
| `/squit <server> [reason]`, `/sconnect <server> [port] [remote]` | Unlink / link a server (`/connect` is zchat's own, so IRC `CONNECT` is `/sconnect`) |
| `/samode <target> <modes>`, `/sajoin <nick> <#chan>`, `/sapart <nick> <#chan> [reason]`, `/sanick <nick> <new>` | Act as the server |
| `/chghost`, `/chgident`, `/chgname <nick> <value>` | Change a user's host, ident or real name (UnrealIRCd, InspIRCd) |
| `/locops`, `/globops`, `/operwall <text>` | Message the operators of this server / of the network |
| `/trace [target]`, `/etrace [args]`, `/opermotd` | `TRACE`, `ETRACE`, `OPERMOTD` |
| `/die -yes [args]`, `/restart -yes [args]` | Shut down / restart the server; without `-yes` zchat only says how (whatever follows `-yes`, e.g. the server name or a password, is passed on) |

**Ban syntax.** The ircds disagree on the order of the arguments, so zchat picks it from the server software named in the server's welcome (RPL_MYINFO) or a `/version` reply:

| Server | `/kline 1d *@bad.example spam` sends | `/unkline *@bad.example` sends |
|---|---|---|
| Solanum, charybdis, ircd-seven, hybrid, ratbox, Bahamut (the default) | `KLINE 1440 *@bad.example :spam` | `UNKLINE *@bad.example` |
| UnrealIRCd | `KLINE *@bad.example 1d :spam` | `KLINE -*@bad.example` |
| InspIRCd | `KLINE *@bad.example 1d :spam` | `KLINE *@bad.example` |

- The duration may come before or after the mask. With units (`30m`, `2h`, `1d`, `1w`, combined as `1d12h`) it is converted to minutes for the default family; a plain number is passed on as typed (minutes there, seconds on UnrealIRCd/InspIRCd). No duration: permanent (`0` where the server needs one).
- A nick instead of a mask bans `*@` its host: the one zchat knows from the channels you share, else it asks the server (`USERHOST`) first and then sends the ban, printing the mask it used. IP bans (`/zline`, `/dline`) need an IP address: if the host is a name, zchat says so.
- In bouncer mode the server software is only known after a reconnect or a `/version`; until then the default syntax is used.

