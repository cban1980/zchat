# File transfers and DCC chat

DCC sends files and chats straight between two IRC clients. The offer goes over IRC, and the data goes over a direct connection between the two clients. zchat works with mIRC, HexChat, irssi, WeeChat and other clients that speak DCC SEND and DCC CHAT, including passive ("reverse") DCC and resuming.

In bouncer mode, DCC runs in the desktop client, not in the core. Offers still travel through the core, but the files go to and from the machine you're sitting at. Offers that arrive while no client is attached are not kept.

## Receiving files

When someone offers you a file, zchat shows the offer in the status buffer and in the buffer you're in, and sends a desktop notification. Then you can:

- accept it with `/dcc get <nick>`, or with **Accept** in **Main menu → File Transfers…** (`/dcc` opens the same window)
- refuse it with `/dcc close <nick>`

Files are saved in your Downloads folder unless you set another one. A file name from the other side is cleaned first: directories, hidden-file dots and control characters are removed. While a file arrives it is written as `name.part`, and it gets its real name when it is complete. If a transfer breaks off, the `.part` file stays; accept the same file again and zchat asks the sender to resume from where it ended. A file that already exists is never added to: the new one is saved as `name (1).ext`.

zchat refuses an offer that points at your own machine (loopback), an unspecified or multicast address, or a port below 1024. Such an offer would make zchat connect to a local service. Addresses on your LAN are fine.

Files are only accepted automatically if you turn that on, optionally only from some nicks.

## Sending files

- Right-click a nick and choose **Send File…**, or
- type `/dcc send <nick> [file]`. Without a file, a file dialog opens.

Spaces in a file name are sent as underscores, the way most clients expect them.

## Chat

- `/dcc chat <nick>` (or **DCC Chat** in the nick menu) offers a chat, or accepts the one they offered.
- The chat opens in a buffer called `=nick`. Type there as in a query; `/me` works.
- `/close` in that buffer ends the chat.

## Behind NAT

For an active transfer, one side listens and the other connects. If you are behind a router, others can't connect to you unless the port is forwarded. zchat handles this in two ways:

- **Passive DCC.** When the only address zchat can offer is private, it offers passively: the other side listens, and zchat connects to it. That works as long as the other side can be reached. You can also choose passive always or never.
- **Your address and ports.** If you forward a port range in your router, set the range and your public address (or a dynamic DNS name). zchat then offers that address and listens on those ports.

zchat looks for the address to offer in this order:

1. the address you set
2. the address the IRC server sees you as, if it's an IP address and not a cloak (not in bouncer mode, where that address belongs to the server)
3. the address of this machine's network interface

## Settings

These are in **Preferences → Behavior → File Transfers (DCC)**, or in the `[dcc]` section of `config.toml`:

| Key | Default | What it does |
|---|---|---|
| `download_dir` | empty (your Downloads folder) | Where received files go |
| `auto_accept` | `false` | Accept file offers without asking |
| `auto_accept_nicks` | `[]` | Only accept automatically from these nicks (empty = anyone) |
| `auto_resume` | `true` | Resume a partial file of the same name |
| `ip` | empty (found out) | The address offered to others: an IP address or a host name |
| `port_min`, `port_max` | `0`, `0` (any port) | Ports to listen on |
| `passive` | `auto` | `auto` (when your address is private), `always` or `never` |
| `timeout_secs` | `180` | How long an offer of yours waits for the other side (applies after a restart) |

## Commands

| Command | |
|---|---|
| `/dcc` | Open the File Transfers window |
| `/dcc send <nick> [file]` | Offer a file |
| `/dcc get [nick\|id] [file]` | Accept a file offer (the newest one if no nick is given) |
| `/dcc chat <nick>` | Offer a chat, or accept theirs |
| `/dcc close <id\|nick>` | Refuse an offer, cancel a transfer or end a chat |
| `/dcc list` | List transfers and chats with their ids |

Not supported: DCC XMIT, TSEND, SSEND and SCHAT (DCC over TLS), and file servers (fserve).
