# The zchat bouncer

## What it is

A **bouncer** is a small program that runs on a server and stays connected
to IRC for you. While zchat is closed, the bouncer keeps your nick online,
stays in your channels and stores what was said. When you open zchat again it
attaches to the bouncer and shows what you missed: the recent backlog, plus a
list of mentions and private messages. Quassel's "core" works the same way.

zchat's bouncer is called **zchat-core**. zchat talks to it **over SSH**, so
no port has to be opened and nothing new is exposed to the internet. If you
can log in to the server with `ssh`, you can run a bouncer there.

## What you need

- A Linux server you can log in to with SSH, with a password or a key. Root
  is not needed. A small VPS, a home server or a Raspberry Pi all work.
- systemd user services on that server (most distributions have them). Without
  systemd, setup adds an `@reboot` crontab entry instead, so the core still
  comes back after a reboot if the server runs cron.
- A server architecture that zchat ships a core for: **x86_64**, **aarch64**
  (64-bit ARM), **armv7** (32-bit ARM), **riscv64**, **ppc64le**,
  **loongarch64** or **s390x**. Every zchat package includes all of them. The
  core is a single static file, so the server's distribution doesn't matter.

## Setting it up with the assistant

Open the assistant from any of these:

- the hint in the status buffer, or the "Set Up…" button on the toast shown
  on first start,
- main menu → **Bouncer…**,
- **Preferences → Bouncer → Set Up…**,
- the `/core` command.

### 1. Server

Type the server's address in the one field. Any of these forms work:

```
example.org
me@example.org
example.org:2222
ssh://me@example.org:2222
```

The port defaults to 22. The user defaults to your local user name, or to
whatever `~/.ssh/config` says for that host. You only need **Advanced** if
you want to change where the core is installed (`~/.local/bin/zchat-core`),
how much backlog zchat fetches when it attaches, or to pass extra ssh options,
for example `-J jumphost`.

Press **Next**.

### 2. Log in

zchat contacts the server first.

- **First connection:** zchat shows the server's fingerprint and asks whether
  to trust it. Ideally compare it with the server's real one: run
  `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` on the server, or ask its
  admin. zchat connects only if you click **Trust and Connect**; pressing
  Enter cancels. Once trusted, the key is saved to `~/.ssh/known_hosts` as
  usual.
- zchat then tries the keys you already have: your ssh agent and `~/.ssh/id_*`.
  If one of them logs in, it is offered and selected for you.

Choose one of these:

| Choice | When to use it |
|---|---|
| **Use \<your key\>** | Shown only when one of your keys already works. Nothing else to do. |
| **Let zchat create a key for me** (recommended otherwise) | zchat creates `~/.config/zchat/ssh/id_ed25519`, a key used only by zchat. It asks for your server password once and adds the key to `~/.ssh/authorized_keys` on the server, the same way `ssh-copy-id` does. Later connections don't need the password. |
| **Use a key file…** | Pick a private key. If the server doesn't know that key yet, zchat offers to install it with your password. |
| **Use my password** | zchat asks for the password each time it connects. Turn on **Keyring** to keep it in your desktop keyring (GNOME Keyring or KWallet, through `secret-tool`). Without the keyring, zchat remembers the password only until it quits. |

If the server accepts only keys and none of yours works, the assistant says
so. Add your public key on the server, or pick the right key file.

### 3. Logging in

zchat logs in and checks the server: its architecture, whether zchat-core is
already installed (and which version), the service state, and lingering. If
you chose a password, the password dialog appears here.

### 4. Install the core

The page shows what was found and offers **Install**, or **Update** when the
installed core is older or newer than this zchat's. When it is already up to
date, press **Next** (or **Reinstall**). Installing:

1. uploads the core to `~/.local/bin/zchat-core` and checks that it runs,
2. writes the systemd user service `~/.config/systemd/user/zchat-core.service`,
   then enables and starts it,
3. tries to turn on **lingering**: `loginctl enable-linger`.

**Lingering** lets your user services keep running when you are not logged in
to the server, and start at boot. On many servers you can enable it
yourself. If yours needs root, the assistant shows the exact command, for
example:

```
sudo loginctl enable-linger me
```

Run it on the server (or ask the admin to), then press **Check Again**.

### 5. Your networks

**Copy my nick and networks to the bouncer** is on by default. It sends your
identity, network list and behaviour settings to the core, which connects to
them from then on. If the core already had networks, the switch's subtitle
says that they will be replaced. Turn it off to keep the core's own list.

### 6. Done

Leave **Use the bouncer** on and press **Finish**. zchat offers to restart,
then attaches to the core instead of connecting to IRC itself.

## Daily use

- **Attaching** happens automatically when zchat starts. The status buffer
  says *Attached to zchat-core X on host*, the backlog is replayed into
  your buffers (`backlog_lines` per channel or query, default 1000), and
  channels, open queries, members and topics are restored. Mentions and
  private messages from while you were away are listed separately.
- **Re-attaching** (after a dropped link or a bouncer restart) keeps your
  buffers, drafts and scroll position and only adds what you missed, marked
  unread.
- **Closed queries** are remembered by the bouncer: they stay closed on every
  client and after restarts, until a new message arrives or you open them
  again with `/query`.
- **Detaching:** close zchat, type `/detach`, or press **Detach** in
  Preferences → Bouncer. The core stays connected and,
  with `behavior.away_on_detach`, marks you away until you return.
- **Editing networks:** while attached, changes in Preferences → Networks are
  sent to the core.
- **Status:** Preferences → Bouncer shows whether you are attached, the core
  version, how many networks are connected and for how long. **Check** looks
  at the server (service state, version, lingering).
- **Updating the core:** when zchat attaches to a core whose version differs
  from its own, a notice with **Update Core** appears. You can also use
  Preferences → Bouncer → **Update**. zchat uploads the new core and restarts
  the service, and reattaches by itself.
- **Service and log:** Preferences → Bouncer has Start/Stop/Restart buttons
  and **Core log**, which shows the last 200 lines of
  `journalctl --user -u zchat-core`.
- **If the link drops**, zchat reconnects with a backoff. After a refused
  login (wrong password, unknown key, untrusted host key) it **stops
  retrying** instead of asking again and again. Fix the login in
  Preferences → Bouncer, then press **Reconnect**.
- **Going back to direct connections:** turn off **Use the bouncer** in
  Preferences → Bouncer. zchat restarts and connects by itself. The core keeps
  running until you stop it.

### NickServ

The bouncer identifies to NickServ itself, so it keeps working while zchat is
closed: after it connects, whenever NickServ asks, and after taking your nick
back with GHOST (or RELEASE when services hold it). Set the password in
Preferences → Networks → the network → **NickServ** (`nickserv_password`); it
is sent to the bouncer with your other network settings. Networks with SASL
(Libera, OFTC) don't need it: SASL logs you in before you even register.

### Ident

The IRC connections leave from the server, so IRC servers send their ident query (port 113) to the server, and the bouncer's built-in ident server answers it, not zchat on your computer. It uses `[identd]` in the bouncer's own config (`~/.config/zchat-core/config.toml` on the server; on by default, port 113). To let a normal user open port 113 there, run `sudo sysctl net.ipv4.ip_unprivileged_port_start=113` on the server (put it in `/etc/sysctl.d/` to keep it) and restart the bouncer; otherwise the bouncer log says it can't listen and IRC works without ident.

### What the core does by itself

Besides staying connected and keeping backlog, the core:

- applies the per-channel auto-op lists (see
  [Channel settings and auto-op](configuration.md#channel-settings-and-auto-op)),
- marks you away while no client is attached (`behavior.away_on_detach`),
- regains your nick when it frees up (`behavior.keep_nick`),
- answers CTCP while detached, runs connect commands and writes chat logs,
- remembers your away message across reconnects (an `AWAY :…` you sent is
  set again after the next registration).

Typing notifications are relayed live but never kept in the backlog;
reactions are. Clients older than core protocol revision 3 don't get
either.

Ruby scripts run in the client only.

## zchat-core on the server

On the server, `zchat-core` has these subcommands:

| Subcommand | |
|---|---|
| `status` | Show what the core is doing |
| `start`, `stop`, `restart` | Control the service |
| `log [N]` | The last N lines of the log |
| `install` | Set up the service: a systemd user unit, or an `@reboot` crontab entry without systemd |
| `import-config` | Read a client `config.toml` on stdin and adopt its identity and networks |
| `version` | Print the version and git commit |
| `serve`, `attach` | Used by the service and by zchat over SSH |

With systemd, `systemctl --user status zchat-core` works too. The core's
config is `~/.config/zchat-core/config.toml`; state and backlog are in
`~/.local/share/zchat-core/`.

The packages also ship a `zchat-core@user` systemd template for running the
core as a system service (`sudo systemctl enable --now zchat-core@alice`), see
[packaging/README.md](../packaging/README.md).

## Supported server architectures

The core is a static Linux binary, so it runs on any distribution. zchat
picks the build matching the server's `uname -m`:

| Server | Core |
|---|---|
| x86_64 PCs, VPSes | `zchat-core-x86_64` |
| 64-bit ARM (`aarch64`): Raspberry Pi 3/4/5 with a 64-bit OS, ARM VPSes | `zchat-core-aarch64` |
| 32-bit ARM (`armv7l`): Raspberry Pi 2/3/4 with a 32-bit OS | `zchat-core-armv7` |
| RISC-V (`riscv64`) | `zchat-core-riscv64` |
| POWER (`ppc64le`) | `zchat-core-ppc64le` |
| LoongArch (`loongarch64`) | `zchat-core-loongarch64` |
| IBM Z (`s390x`, glibc ≥ 2.17) | `zchat-core-s390x` |

Every package includes all seven, in `/usr/lib/zchat/`. Each release also has
them as separate files (`zchat-core-<ver>-linux-<arch>`) and together in
`zchat-cores-<ver>-linux.tar.gz`, for copying to a server by hand.

Anything else, such as ARMv6 (Pi Zero, Pi 1): build `zchat-core` there or
cross-compile it, and point `ZCHAT_CORE_BINARY` at it (see
[Manual and command-line setup](#manual-and-command-line-setup)).

On a server that isn't Linux, build `zchat-core` there
(`cargo build --release --no-default-features --bin zchat-core`) or install
it from the server's package manager, and put it on the PATH. The setup
assistant then uses it instead of uploading one.

## Troubleshooting

| Message | What to do |
|---|---|
| *Connection refused on port 22 — is SSH running on the server, or does it use another port?* | Check that sshd is running. If the server uses another port, write it as `host:port`. |
| *The server did not answer on port …* | The address is wrong, the server is offline, or a firewall blocks the port. |
| *Unknown host name* | Check the address for typos. |
| *Permission denied — wrong user name or password, or that kind of login is disabled on the server* | Check the user name (`user@host`) and the password. If the server has `PasswordAuthentication no`, choose a key instead. |
| *Permission denied — the server only accepts keys, and the key wasn't accepted* | Add your public key (`~/.ssh/id_ed25519.pub`, or `~/.config/zchat/ssh/id_ed25519.pub`) to `~/.ssh/authorized_keys` on the server, or pick another key. |
| *The server's identity (host key) was not confirmed* | You pressed Cancel on the fingerprint dialog. Run the assistant again and click **Trust and Connect**. |
| *WARNING: the server's identity key changed* | The server's host key differs from the saved one. If the server was reinstalled, remove the old key with `ssh-keygen -R host` (for a non-standard port: `ssh-keygen -R "[host]:port"`) and connect again. Otherwise, don't connect: someone may be intercepting the connection. |
| *Too many authentication failures* | Your ssh agent offers too many keys. Choose a single key file. |
| *No zchat-core build for \<arch\>* | Your zchat package doesn't include a core for the server's CPU. Build one (see below) and set `ZCHAT_CORE_BINARY`. |
| *zchat-core is not installed on the server yet* | Run the assistant, or Preferences → Bouncer → **Update**. |
| The core stops when you log out of the server | Lingering is off. Run `sudo loginctl enable-linger <user>` on the server. |
| *Not attached: … not retrying* | The last login was refused. Fix it in Preferences → Bouncer, then press **Reconnect**. |

On the server, `zchat-core status` and `systemctl --user status zchat-core`
show what the core is doing, and `journalctl --user -u zchat-core` shows its
log.

## Removing it from the server

On the server:

```sh
systemctl --user disable --now zchat-core.service
rm ~/.config/systemd/user/zchat-core.service
systemctl --user daemon-reload
rm ~/.local/bin/zchat-core
rm -r ~/.config/zchat-core ~/.local/share/zchat-core   # config, backlog, chat logs
# optional: turn lingering back off (only if nothing else needs it)
loginctl disable-linger
```

If zchat created a key for you, remove its line (comment `zchat@<your
machine>`) from `~/.ssh/authorized_keys` on the server. Then delete
`~/.config/zchat/ssh/` on your computer.

In zchat, turn off **Use the bouncer**. If you saved a password, press
**Forget** next to *Remember the password in the keyring*.

## Manual and command-line setup

The same steps without the assistant. First set the connection in
`~/.config/zchat/config.toml`:

```toml
[core]
enabled = true
host = "example.org"
port = 22
user = "me"
auth = "key"            # or "password"
identity_file = "~/.config/zchat/ssh/id_ed25519"   # empty = ssh agent / ~/.ssh/config
save_password = false   # password auth: keep it in the keyring
remote_path = "~/.local/bin/zchat-core"
backlog_lines = 1000
ssh_args = ""           # e.g. "-J jumphost"; these override zchat's own ssh options
```

Then, from a terminal:

```sh
zchat --setup-core --copy-networks   # upload, copy networks, install the service
zchat --setup-core --password        # the same, logging in with a password
zchat --test-core                    # just check the connection and the core
```

In a terminal, ssh asks for passwords and new host keys itself. zchat keeps a
single connection open for all the steps, so you type the password once.

Or entirely by hand:

```sh
scp /usr/lib/zchat/zchat-core-x86_64 me@example.org:.local/bin/zchat-core   # or your own build
ssh me@example.org '~/.local/bin/zchat-core install'          # service + lingering
zchat --setup-core --copy-networks                            # optional: copy networks
```

To build a core yourself (for example for another architecture):

```sh
rustup target add aarch64-unknown-linux-musl     # once; needs clang too
packaging/build-cores.sh aarch64                 # or: x86_64 aarch64 armv7
```

A zchat run from the same source checkout finds these builds by itself; for a
build elsewhere, point `ZCHAT_CORE_BINARY` at it. riscv64, ppc64le,
loongarch64 and s390x cores are built with `cargo zigbuild` (see the release
workflow's `cores` job and [packaging/README.md](../packaging/README.md)).

## How passwords and keys are handled

- Passwords never appear on a command line, in a file or in the config. ssh
  asks zchat for them through `SSH_ASKPASS`. zchat starts itself as the
  helper, and the helper forwards the question over a private socket in
  `$XDG_RUNTIME_DIR/zchat/` (a 0700 directory). Each request must carry a
  random token, so only ssh processes started by this zchat get an answer.
- Typed passwords are kept in memory until zchat quits. If the server refuses
  one, zchat forgets it and asks again. The keyring is used only if you turn it
  on. `secret-tool` receives the password on its standard input.
- The key zchat creates is an ed25519 key without a passphrase, in
  `~/.config/zchat/ssh/` (directory 0700, key file 0600). It is installed on
  the server only once you agree, with `~/.ssh` 0700 and `authorized_keys`
  0600. Installing the same key twice does not add it twice.
- With key logins, zchat turns off ssh's password prompts, so a reconnect can
  never pop up a password dialog. A new host key is trusted only after you
  saw its fingerprint and clicked **Trust and Connect**.
