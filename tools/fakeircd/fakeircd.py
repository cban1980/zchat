#!/usr/bin/env python3
"""fakeircd — a small, scriptable fake IRC server for zchat's test harness.

Python 3 standard library only. Use it in-process from tests::

    from fakeircd import FakeIrcd, make_cert
    srv = FakeIrcd()
    net = srv.add_network("alpha", listen=[("127.0.0.1", 0, False)])
    srv.start()
    port = net.ports[0]
    ...
    net.wait_sent(r"^JOIN #test")       # what the client sent
    net.inject(":bob!b@h PRIVMSG #test :hi")
    srv.stop()

or as a standalone program with a JSON control socket (see ``main``)::

    fakeircd.py --config scenario.json --ready ready.json --control ctl.sock --log log.jsonl

Features: CAP LS 302 / REQ / ACK / END with configurable caps, ISUPPORT,
SASL PLAIN + EXTERNAL + SCRAM-SHA-256, TLS (self-signed cert generated with the openssl CLI),
several networks on different ports, IPv6 listeners (``::1``), channels with
scripted members (NAMES / WHO / WHOX-less 352), MODE query (324/329) and ban
lists (367/368), WHOIS / WHOWAS, ISON, AWAY, MONITOR (730/731), LINKS,
CHATHISTORY (draft/chathistory inside a BATCH), LIST, CTCP injection, raw byte
injection (latin-1 etc.), long lines, netsplits, nick collisions (433) and an
assertion log of every line in both directions.
"""

from __future__ import annotations

import base64
import hashlib
import hmac
import json
import os
import re
import select
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from dataclasses import dataclass, field

SERVER_NAME = "fake.irc.test"


# --------------------------------------------------------------------------
# TLS helpers
# --------------------------------------------------------------------------

def make_cert(directory: str, cn: str = "localhost") -> dict:
    """Create a self-signed EC certificate with the openssl CLI.

    Returns {"cert": path, "key": path, "fingerprint": "AA:BB:..."} (SHA-256).
    """
    os.makedirs(directory, exist_ok=True)
    cert = os.path.join(directory, f"{cn}.crt")
    key = os.path.join(directory, f"{cn}.key")
    subprocess.run(
        [
            "openssl", "req", "-x509", "-newkey", "ec",
            "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes",
            "-keyout", key, "-out", cert, "-days", "2", "-subj", f"/CN={cn}",
            "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1,IP:::1",
        ],
        check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    out = subprocess.run(
        ["openssl", "x509", "-in", cert, "-noout", "-fingerprint", "-sha256"],
        check=True, capture_output=True, text=True,
    ).stdout
    fp = out.strip().split("=", 1)[1]
    return {"cert": cert, "key": key, "fingerprint": fp}


def make_ca_and_leaf(directory: str) -> dict:
    """A private CA plus a localhost leaf signed by it (for tls_ca_file tests).

    Returns {"ca": path, "cert": leaf path, "key": leaf key, "fingerprint": leaf SHA-256}.
    """
    os.makedirs(directory, exist_ok=True)
    j = lambda n: os.path.join(directory, n)  # noqa: E731
    run = lambda *a: subprocess.run(list(a), check=True, stdout=subprocess.DEVNULL,  # noqa: E731
                                    stderr=subprocess.DEVNULL)
    run("openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
        "-nodes", "-keyout", j("ca.key"), "-out", j("ca.crt"), "-days", "2", "-subj", "/CN=Fake Test CA",
        "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    run("openssl", "req", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes",
        "-keyout", j("leaf.key"), "-out", j("leaf.csr"), "-subj", "/CN=localhost")
    with open(j("leaf.ext"), "w") as f:
        f.write("basicConstraints=CA:FALSE\nkeyUsage=digitalSignature\nextendedKeyUsage=serverAuth\n"
                "subjectAltName=DNS:localhost,IP:127.0.0.1,IP:::1\n")
    run("openssl", "x509", "-req", "-in", j("leaf.csr"), "-CA", j("ca.crt"), "-CAkey", j("ca.key"),
        "-CAcreateserial", "-out", j("leaf.crt"), "-days", "2", "-extfile", j("leaf.ext"))
    out = subprocess.run(["openssl", "x509", "-in", j("leaf.crt"), "-noout", "-fingerprint", "-sha256"],
                         check=True, capture_output=True, text=True).stdout
    return {"ca": j("ca.crt"), "cert": j("leaf.crt"), "key": j("leaf.key"),
            "fingerprint": out.strip().split("=", 1)[1]}


# --------------------------------------------------------------------------
# Model
# --------------------------------------------------------------------------

@dataclass
class Member:
    nick: str
    user: str = "user"
    host: str = "host.test"
    prefix: str = ""  # "@", "+", "%", "@+" ...
    realname: str = "Fake User"
    account: str = ""  # services account ("" = not logged in)

    @property
    def mask(self) -> str:
        return f"{self.nick}!{self.user}@{self.host}"


@dataclass
class Channel:
    name: str
    topic: str = ""
    topic_by: str = "ChanServ"
    modes: str = "+nt"
    key: str = ""
    limit: int = 0
    members: dict = field(default_factory=dict)  # lower nick -> Member
    bans: list = field(default_factory=list)  # (mask, setter, ts)
    excepts: list = field(default_factory=list)  # +e, same shape
    invex: list = field(default_factory=list)  # +I
    quiets: list = field(default_factory=list)  # +q (when q is a list mode)
    op_joiner: bool = True  # the (first) joining client gets @
    history: list = field(default_factory=list)  # (ts, source, text) for CHATHISTORY


@dataclass
class LogEntry:
    ts: float
    net: str
    conn: int
    dir: str  # "in" = client -> server, "out" = server -> client, "event"
    raw: bytes

    @property
    def line(self) -> str:
        return self.raw.decode("utf-8", "replace")

    def to_json(self) -> str:
        return json.dumps({
            "ts": round(self.ts, 3), "net": self.net, "conn": self.conn,
            "dir": self.dir, "line": self.line,
            "hex": self.raw.hex() if not _is_utf8(self.raw) else None,
        })


def _is_utf8(b: bytes) -> bool:
    try:
        b.decode("utf-8")
        return True
    except UnicodeDecodeError:
        return False


def parse(line: str):
    """Parse an IRC line -> (tags, prefix, command, params)."""
    tags = {}
    if line.startswith("@"):
        t, _, line = line.partition(" ")
        for kv in t[1:].split(";"):
            k, _, v = kv.partition("=")
            tags[k] = v
    prefix = ""
    if line.startswith(":"):
        prefix, _, line = line.partition(" ")
        prefix = prefix[1:]
    trailing = None
    if " :" in line:
        line, _, trailing = line.partition(" :")
    elif line.startswith(":"):
        trailing = line[1:]
        line = ""
    params = line.split()
    cmd = params.pop(0).upper() if params else ""
    if trailing is not None:
        params.append(trailing)
    return tags, prefix, cmd, params


class Conn:
    def __init__(self, net: "Network", sock, addr, cid: int, tls: bool):
        self.net = net
        self.sock = sock
        self.addr = addr
        self.id = cid
        self.tls = tls
        self.buf = b""
        self.nick = ""
        self.user = ""
        self.realname = ""
        self.password = None
        self.registered = False
        self.cap_negotiating = False
        self.caps: set = set()
        self.account = None
        self.sasl_mech = None
        self.sasl_buf = ""
        self.scram = None  # SCRAM-SHA-256 server state
        self.away = None
        self.monitor: set = set()
        self.modes = ""
        self.closed = False
        self.lock = threading.Lock()

    @property
    def host(self):
        return "client.host.test"

    @property
    def mask(self):
        return f"{self.nick}!{self.user or 'u'}@{self.host}"

    def send_raw(self, data: bytes):
        if self.closed:
            return
        if not data.endswith(b"\r\n"):
            data += b"\r\n"
        self.net.log("out", self.id, data.rstrip(b"\r\n"))
        try:
            with self.lock:
                self.sock.sendall(data)
        except OSError:
            self.closed = True

    def send(self, line: str):
        self.send_raw(line.encode("utf-8"))

    def num(self, code: str, *params: str):
        """Send a numeric; the last param is sent as trailing."""
        ps = list(params)
        if ps:
            ps[-1] = ":" + ps[-1]
        self.send(f":{SERVER_NAME} {code} {self.nick or '*'} " + " ".join(ps))

    def close(self):
        self.closed = True
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        try:
            self.sock.close()
        except OSError:
            pass


# --------------------------------------------------------------------------
# Network
# --------------------------------------------------------------------------

DEFAULT_CAPS = [
    "multi-prefix", "server-time", "away-notify", "account-notify",
    "extended-join", "chghost", "invite-notify", "userhost-in-names",
    "cap-notify", "setname", "message-tags", "batch", "echo-message",
    "draft/chathistory", "sasl=PLAIN,EXTERNAL",
]

DEFAULT_ISUPPORT = [
    "NETWORK={name}", "CASEMAPPING=rfc1459", "CHANTYPES=#&", "PREFIX=(qaohv)~&@%+",
    "CHANMODES=beI,k,l,imnpstCR", "MODES=4", "NICKLEN=30", "CHANNELLEN=50",
    "TOPICLEN=390", "AWAYLEN=200", "MONITOR=100", "CHATHISTORY=100",
    "EXCEPTS", "INVEX", "STATUSMSG=@+", "TARGMAX=PRIVMSG:4,NOTICE:4",
]


class Network:
    """One fake IRC network: shared state, any number of listeners."""

    def __init__(self, server: "FakeIrcd", name: str, listen, caps=None, isupport=None,
                 sasl_accounts=None, taken_nicks=None, online_nicks=None, channels=None,
                 motd=None, cert=None, sts_port=None, require_pass=None,
                 cap_ls_multiline=False, whois=None, on_register=None,
                 sasl_mechs=("PLAIN", "EXTERNAL"), scram_bad_signature=False):
        self.server = server
        self.name = name
        self.listen_spec = list(listen)
        self.caps = list(caps if caps is not None else DEFAULT_CAPS)
        if sts_port:
            self.caps.append(f"sts=port={sts_port},duration=60")
        self.isupport = [s.format(name=name) for s in (isupport or DEFAULT_ISUPPORT)]
        self.sasl_accounts = dict(sasl_accounts or {"zuser": "zpass"})
        # Mechanisms AUTHENTICATE accepts (and 908 lists); add
        # "SCRAM-SHA-256" to test SCRAM. scram_bad_signature makes the server
        # sign with a wrong key (an impostor that doesn't know the password).
        self.sasl_mechs = [m.upper() for m in sasl_mechs]
        self.scram_bad_signature = scram_bad_signature
        self.taken_nicks = {n.lower() for n in (taken_nicks or [])}
        self.online_nicks = {n.lower() for n in (online_nicks or [])}
        self.channels: dict = {}
        for c in channels or []:
            self.add_channel(**c)
        self.motd = motd or ["Welcome to the fake IRC network.", "Have fun."]
        self.cert = cert
        self.require_pass = require_pass
        self.cap_ls_multiline = cap_ls_multiline
        self.whois = whois or {}
        self.on_register = list(on_register or [])  # raw lines sent after 001..MOTD
        self.ports: list = []
        self.listeners: list = []  # (sock, tls)
        self.conns: dict = {}
        self.entries: list = []
        self.cond = threading.Condition()
        self.next_conn = 1
        self.peer_addrs: list = []

    # ---- state helpers ---------------------------------------------------

    def add_channel(self, name, topic="", members=None, bans=None, modes="+nt", op_joiner=True,
                    history=None, key="", limit=0, excepts=None, invex=None, quiets=None):
        ch = Channel(name=name, topic=topic, modes=modes, op_joiner=op_joiner, key=key, limit=limit)
        for m in members or []:
            if isinstance(m, str):
                pfx = ""
                while m and m[0] in "~&@%+":
                    pfx += m[0]
                    m = m[1:]
                m = Member(nick=m, user=m.lower()[:8], host=f"{m.lower()}.users.test", prefix=pfx)
            elif isinstance(m, dict):
                m = Member(**m)
            ch.members[m.nick.lower()] = m
        for lst, items in ((ch.bans, bans), (ch.excepts, excepts), (ch.invex, invex), (ch.quiets, quiets)):
            for b in items or []:
                if isinstance(b, str):
                    b = (b, "op!o@ops.test", int(time.time()) - 3600)
                lst.append(tuple(b))
        for h in history or []:
            ch.history.append(tuple(h))
        self.channels[name.lower()] = ch
        return ch

    def log(self, direction: str, cid: int, raw: bytes):
        e = LogEntry(time.time(), self.name, cid, direction, raw)
        with self.cond:
            self.entries.append(e)
            self.cond.notify_all()
        self.server._log(e)

    def clients(self):
        return [c for c in list(self.conns.values()) if not c.closed]

    def registered_clients(self):
        return [c for c in self.clients() if c.registered]

    # ---- assertion API ---------------------------------------------------

    def sent(self, direction="in"):
        """Lines the client(s) sent (direction='in') or the server sent ('out')."""
        with self.cond:
            return [e.line for e in self.entries if e.dir == direction]

    def sent_raw(self, direction="in"):
        with self.cond:
            return [e.raw for e in self.entries if e.dir == direction]

    def wait_sent(self, pattern, timeout=10.0, direction="in", since=0, raw=False):
        """Wait until a line matching regex `pattern` appears; return it (str or bytes).

        `since` is an index into the log (see ``mark()``) to ignore older lines.
        """
        rx = re.compile(pattern.encode() if raw and isinstance(pattern, str) else pattern)
        deadline = time.time() + timeout
        with self.cond:
            while True:
                for e in self.entries[since:]:
                    if e.dir != direction:
                        continue
                    subject = e.raw if raw else e.line
                    if rx.search(subject):
                        return subject
                left = deadline - time.time()
                if left <= 0:
                    tail = "\n  ".join(e.line for e in self.entries[-25:] if e.dir == direction)
                    raise AssertionError(
                        f"[{self.name}] no {direction} line matching {pattern!r} within {timeout}s;"
                        f" last lines:\n  {tail}")
                self.cond.wait(left)

    def assert_not_sent(self, pattern, within=2.0, direction="in", since=0):
        try:
            got = self.wait_sent(pattern, timeout=within, direction=direction, since=since)
        except AssertionError:
            return
        raise AssertionError(f"[{self.name}] unexpected line matching {pattern!r}: {got!r}")

    def mark(self) -> int:
        with self.cond:
            return len(self.entries)

    def wait_registered(self, timeout=10.0) -> "Conn":
        deadline = time.time() + timeout
        while time.time() < deadline:
            regs = self.registered_clients()
            if regs:
                return regs[-1]
            time.sleep(0.05)
        raise AssertionError(f"[{self.name}] no client registered within {timeout}s;"
                             f" log tail: {[e.line for e in self.entries[-15:]]}")

    # ---- scripted server-side actions ------------------------------------

    def inject(self, line, conns=None):
        """Send a raw line (str or bytes) to all (or given) registered clients."""
        data = line if isinstance(line, bytes) else line.encode("utf-8")
        for c in conns or self.registered_clients():
            c.send_raw(data)

    def user_join(self, nick, channel, user=None, host=None, prefix="", realname="Fake User",
                  account=""):
        ch = self.channels.get(channel.lower()) or self.add_channel(channel)
        m = Member(nick=nick, user=user or nick.lower()[:8], host=host or f"{nick.lower()}.users.test",
                   prefix=prefix, realname=realname, account=account)
        ch.members[nick.lower()] = m
        for c in self._in_channel(ch):
            tag = f"@account={account} " if account and "account-tag" in c.caps else ""
            if "extended-join" in c.caps:
                c.send(f"{tag}:{m.mask} JOIN {ch.name} {account or '*'} :{realname}")
            else:
                c.send(f"{tag}:{m.mask} JOIN {ch.name}")
        return m

    def user_account(self, nick, account):
        """account-notify: `nick` logged in to `account` ("" = logged out)."""
        m = self._find_member(nick)
        if m is None:
            return
        m.account = account
        for c in self.registered_clients():
            if "account-notify" in c.caps:
                c.send(f":{m.mask} ACCOUNT {account or '*'}")

    def user_tagmsg(self, nick, target, tags):
        """A TAGMSG (typing, reactions) from `nick`, to clients with message-tags."""
        m = self._find_member(nick) or Member(nick=nick, user=nick.lower()[:8], host=f"{nick.lower()}.users.test")
        tag = ";".join(f"{k}={v}" if v is not None else k for k, v in tags.items())
        for c in self.registered_clients():
            if "message-tags" in c.caps:
                c.send(f"@{tag} :{m.mask} TAGMSG {target}")

    def user_setname(self, nick, realname):
        """SETNAME from `nick`, to clients with the setname capability."""
        m = self._find_member(nick)
        if m is None:
            return
        m.realname = realname
        for c in self.registered_clients():
            if "setname" in c.caps:
                c.send(f":{m.mask} SETNAME :{realname}")

    def user_part(self, nick, channel, reason="bye"):
        ch = self.channels[channel.lower()]
        m = ch.members.pop(nick.lower())
        for c in self._in_channel(ch, extra=[]):
            c.send(f":{m.mask} PART {ch.name} :{reason}")

    def user_quit(self, nick, reason="Quit: bye"):
        targets = set()
        mask = None
        for ch in self.channels.values():
            m = ch.members.pop(nick.lower(), None)
            if m:
                mask = m.mask
                targets.update(self._in_channel(ch))
        if mask:
            for c in targets:
                c.send(f":{mask} QUIT :{reason}")

    def user_msg(self, nick, target, text, command="PRIVMSG", tags=None):
        m = self._find_member(nick) or Member(nick=nick, user=nick.lower()[:8], host=f"{nick.lower()}.users.test")
        for c in self.registered_clients():
            t = dict(tags or {}) if "message-tags" in c.caps else {}
            if m.account and "account-tag" in c.caps:
                t.setdefault("account", m.account)
            tag = "@" + ";".join(f"{k}={v}" for k, v in t.items()) + " " if t else ""
            c.send(f"{tag}:{m.mask} {command} {target} :{text}")

    def user_ctcp(self, nick, target, ctcp):
        self.user_msg(nick, target, f"\x01{ctcp}\x01")

    def user_nick(self, old, new):
        mask = None
        for ch in self.channels.values():
            m = ch.members.pop(old.lower(), None)
            if m:
                mask = m.mask
                m.nick = new
                ch.members[new.lower()] = m
        if mask:
            for c in self.registered_clients():
                c.send(f":{mask} NICK :{new}")

    def netsplit(self, nicks=None, servers=("hub.fake.test", "leaf.fake.test")):
        """QUIT all (or given) fake members with a netsplit reason. Returns the nicks."""
        victims = set()
        for ch in self.channels.values():
            for m in list(ch.members.values()):
                if nicks is None or m.nick.lower() in {n.lower() for n in nicks}:
                    victims.add(m.nick)
        for n in sorted(victims):
            self.user_quit(n, f"{servers[0]} {servers[1]}")
        return sorted(victims)

    def set_mode(self, channel, modes, by="ChanServ!ChanServ@services.test"):
        ch = self.channels[channel.lower()]
        self._apply_mode(ch, modes.split())
        for c in self._in_channel(ch):
            c.send(f":{by} MODE {ch.name} {modes}")

    def release_nick(self, nick):
        self.taken_nicks.discard(nick.lower())
        self.online_nicks.discard(nick.lower())
        for c in self.registered_clients():
            if nick.lower() in c.monitor:
                c.num("731", nick)

    def take_nick(self, nick):
        self.taken_nicks.add(nick.lower())
        self.online_nicks.add(nick.lower())
        for c in self.registered_clients():
            if nick.lower() in c.monitor:
                c.num("730", f"{nick}!x@y")

    def drop_clients(self, error="Closing Link: test"):
        for c in self.clients():
            c.send(f"ERROR :{error}")
            c.close()

    def long_line(self, target="#test", nick="longuser", total_bytes=1024):
        """Send a PRIVMSG longer than the 512-byte IRC limit."""
        prefix = f":{nick}!l@long.test PRIVMSG {target} :"
        body = ("x" * (total_bytes - len(prefix) - 2))
        self.inject(prefix + body)
        return body

    # ---- internals -------------------------------------------------------

    def _find_member(self, nick):
        for ch in self.channels.values():
            m = ch.members.get(nick.lower())
            if m:
                return m
        return None

    def _list_mode(self, m):
        """Is `m` a CHANMODES type A (list) mode in this network's ISUPPORT?"""
        for tok in self.isupport:
            if tok.startswith("CHANMODES="):
                return m in tok.split("=", 1)[1].split(",")[0]
        return False

    def _in_channel(self, ch, extra=None):
        return [c for c in self.registered_clients() if c.nick.lower() in ch.members]

    def _apply_mode(self, ch, params):
        if not params:
            return
        modes, args = params[0], params[1:]
        sign = "+"
        prefixes = {"q": "~", "a": "&", "o": "@", "h": "%", "v": "+"}
        flags = set(ch.modes.lstrip("+"))
        for m in modes:
            if m in "+-":
                sign = m
                continue
            if m in prefixes and args:
                who = args.pop(0)
                mem = ch.members.get(who.lower())
                if mem:
                    p = prefixes[m]
                    if sign == "+" and p not in mem.prefix:
                        mem.prefix = "".join(sorted(mem.prefix + p, key="~&@%+".index))
                    elif sign == "-":
                        mem.prefix = mem.prefix.replace(p, "")
            elif m == "b" and args:
                mask = args.pop(0)
                if sign == "+":
                    ch.bans.append((mask, "op!o@ops.test", int(time.time())))
                else:
                    ch.bans = [b for b in ch.bans if b[0] != mask]
            elif m == "k":
                ch.key = args.pop(0) if args else ""
                if sign == "-":
                    ch.key = ""
            elif m == "l":
                if sign == "+" and args:
                    ch.limit = int(args.pop(0))
                else:
                    ch.limit = 0
            else:
                if sign == "+":
                    flags.add(m)
                else:
                    flags.discard(m)
        ch.modes = "+" + "".join(sorted(flags))

    def _welcome(self, c: Conn):
        c.registered = True
        self.online_nicks.add(c.nick.lower())
        c.num("001", f"Welcome to the {self.name} fake IRC network {c.mask}")
        c.num("002", f"Your host is {SERVER_NAME}, running version fakeircd-1")
        c.num("003", "This server was created today")
        c.send(f":{SERVER_NAME} 004 {c.nick} {SERVER_NAME} fakeircd-1 iowx beIklmnopstv")
        isup = list(self.isupport)
        while isup:
            chunk, isup = isup[:12], isup[12:]
            c.send(f":{SERVER_NAME} 005 {c.nick} {' '.join(chunk)} :are supported by this server")
        c.num("251", "There are 3 users and 0 invisible on 1 servers")
        c.num("375", f"- {SERVER_NAME} Message of the day -")
        for l in self.motd:
            c.num("372", f"- {l}")
        c.num("376", "End of /MOTD command.")
        for l in self.on_register:
            c.send(l.replace("$nick", c.nick))

    def _try_register(self, c: Conn):
        if c.registered or c.cap_negotiating or not c.nick or not c.user:
            return
        if self.require_pass is not None and c.password != self.require_pass:
            c.num("464", "Password incorrect")
            c.send("ERROR :Closing Link: bad password")
            c.close()
            return
        self._welcome(c)

    def handle(self, c: Conn, raw: bytes):
        self.log("in", c.id, raw)
        try:
            line = raw.decode("utf-8")
        except UnicodeDecodeError:
            line = raw.decode("latin-1")
        tags, _prefix, cmd, p = parse(line)
        h = getattr(self, "cmd_" + cmd.replace("-", "_"), None)
        if h:
            h(c, p, tags)
        elif c.registered:
            c.num("421", cmd or "?", "Unknown command")

    # ---- command handlers ------------------------------------------------

    def cmd_CAP(self, c, p, tags):
        sub = (p[0] if p else "").upper()
        if sub == "LS":
            if not c.registered:
                c.cap_negotiating = True
            caps = list(self.caps)
            if self.cap_ls_multiline and len(caps) > 3:
                half = len(caps) // 2
                c.send(f":{SERVER_NAME} CAP {c.nick or '*'} LS * :{' '.join(caps[:half])}")
                caps = caps[half:]
            c.send(f":{SERVER_NAME} CAP {c.nick or '*'} LS :{' '.join(caps)}")
        elif sub == "REQ":
            want = (p[1] if len(p) > 1 else "").split()
            names = {x.split("=")[0] for x in self.caps}
            if all(w.lstrip("-") in names for w in want):
                for w in want:
                    if w.startswith("-"):
                        c.caps.discard(w[1:])
                    else:
                        c.caps.add(w)
                c.send(f":{SERVER_NAME} CAP {c.nick or '*'} ACK :{' '.join(want)}")
            else:
                c.send(f":{SERVER_NAME} CAP {c.nick or '*'} NAK :{' '.join(want)}")
        elif sub == "LIST":
            c.send(f":{SERVER_NAME} CAP {c.nick or '*'} LIST :{' '.join(sorted(c.caps))}")
        elif sub == "END":
            c.cap_negotiating = False
            self._try_register(c)

    def cmd_PASS(self, c, p, tags):
        c.password = p[0] if p else ""

    def cmd_NICK(self, c, p, tags):
        if not p:
            c.num("431", "No nickname given")
            return
        new = p[0]
        if not re.match(r"^[A-Za-z\[\]\\`_^{|}][A-Za-z0-9\[\]\\`_^{|}-]*$", new):
            c.num("432", new, "Erroneous nickname")
            return
        if new.lower() in self.taken_nicks and new.lower() != c.nick.lower():
            c.num("433", new, "Nickname is already in use")
            return
        old = c.nick
        if c.registered:
            self.online_nicks.discard(old.lower())
            self.online_nicks.add(new.lower())
            c.send(f":{c.mask} NICK :{new}")
            for ch in self.channels.values():
                m = ch.members.pop(old.lower(), None)
                if m:
                    m.nick = new
                    ch.members[new.lower()] = m
        c.nick = new
        self._try_register(c)

    def cmd_USER(self, c, p, tags):
        if len(p) < 4:
            c.num("461", "USER", "Not enough parameters")
            return
        c.user, c.realname = p[0], p[3]
        self._try_register(c)

    def cmd_AUTHENTICATE(self, c, p, tags):
        arg = p[0] if p else ""
        if c.sasl_mech is None:
            mech = arg.upper()
            if mech not in self.sasl_mechs:
                c.num("908", ",".join(self.sasl_mechs), "are available SASL mechanisms")
                c.num("904", "SASL authentication failed")
                return
            c.sasl_mech = mech
            c.sasl_buf = ""
            c.scram = None
            c.send("AUTHENTICATE +")
            return
        if arg == "*":
            c.sasl_mech = None
            c.num("906", "SASL authentication aborted")
            return
        if arg != "+":
            c.sasl_buf += arg
            if len(arg) == 400:
                return
        if c.sasl_mech == "SCRAM-SHA-256":
            data, c.sasl_buf = c.sasl_buf, ""
            self._scram(c, data)
            return
        mech, c.sasl_mech = c.sasl_mech, None
        if mech == "PLAIN":
            try:
                authzid, authcid, pw = base64.b64decode(c.sasl_buf).decode().split("\0")
            except Exception:
                c.num("904", "SASL authentication failed")
                return
            if self.sasl_accounts.get(authcid) == pw:
                c.account = authcid
                c.num("900", f"{c.nick or '*'}!u@h", authcid, f"You are now logged in as {authcid}")
                c.num("903", "SASL authentication successful")
            else:
                c.num("904", "SASL authentication failed")
        else:  # EXTERNAL
            peer = None
            if c.tls:
                try:
                    peer = c.sock.getpeercert(binary_form=True)
                except Exception:
                    peer = None
            if peer:
                c.account = "certuser"
                c.num("900", f"{c.nick or '*'}!u@h", "certuser", "You are now logged in as certuser")
                c.num("903", "SASL authentication successful")
            else:
                c.num("904", "SASL authentication failed (no client certificate)")

    def _scram(self, c, data):
        """Server side of SCRAM-SHA-256 (RFC 5802 / 7677)."""
        def fail(why="SASL authentication failed"):
            c.sasl_mech, c.scram = None, None
            c.num("904", why)

        def hm(k, d):
            return hmac.new(k, d, hashlib.sha256).digest()

        try:
            msg = base64.b64decode(data).decode() if data else ""
        except Exception:
            return fail()
        st = c.scram
        if st is None:  # client-first: "n,,n=user,r=nonce"
            if not msg.startswith("n,,"):
                return fail()
            bare = msg[3:]
            attrs = dict(a.split("=", 1) for a in bare.split(",") if "=" in a)
            user = attrs.get("n", "").replace("=2C", ",").replace("=3D", "=")
            pw = self.sasl_accounts.get(user)
            if pw is None or "r" not in attrs:
                return fail()
            salt, iters = b"fakeircd-salt", 4096
            nonce = attrs["r"] + "fakeircdNONCE"
            first = f"r={nonce},s={base64.b64encode(salt).decode()},i={iters}"
            c.scram = {"user": user, "pw": pw, "bare": bare, "first": first, "nonce": nonce,
                       "salted": hashlib.pbkdf2_hmac("sha256", pw.encode(), salt, iters)}
            c.send("AUTHENTICATE " + base64.b64encode(first.encode()).decode())
            return
        if "final" in st:  # the client's "+" after our server-final
            c.account = st["user"]
            c.sasl_mech, c.scram = None, None
            c.num("900", f"{c.nick or '*'}!u@h", st["user"], f"You are now logged in as {st['user']}")
            c.num("903", "SASL authentication successful")
            return
        # client-final: "c=biws,r=nonce,p=proof"
        without, _, proof = msg.rpartition(",p=")
        if f"r={st['nonce']}" not in without.split(","):
            return fail()
        auth = f"{st['bare']},{st['first']},{without}".encode()
        ck = hm(st["salted"], b"Client Key")
        sig = hm(hashlib.sha256(ck).digest(), auth)
        expect = bytes(a ^ b for a, b in zip(ck, sig))
        try:
            got = base64.b64decode(proof)
        except Exception:
            return fail()
        if got != expect:
            return fail()
        sk = hm(st["salted"], b"Server Key")
        if self.scram_bad_signature:
            sk = hm(b"not the password", b"Server Key")
        st["final"] = True
        c.send("AUTHENTICATE " + base64.b64encode(b"v=" + base64.b64encode(hm(sk, auth))).decode())

    def cmd_TAGMSG(self, c, p, tags):
        """Accepted and dropped (the log keeps what the client sent)."""

    def cmd_PING(self, c, p, tags):
        c.send(f":{SERVER_NAME} PONG {SERVER_NAME} :{p[0] if p else ''}")

    def cmd_PONG(self, c, p, tags):
        pass

    def cmd_QUIT(self, c, p, tags):
        c.send(f"ERROR :Closing Link: {c.nick} (Quit: {p[0] if p else ''})")
        for ch in self.channels.values():
            ch.members.pop(c.nick.lower(), None)
        self.online_nicks.discard(c.nick.lower())
        c.close()

    def _names(self, c, ch):
        multi = "multi-prefix" in c.caps
        uhn = "userhost-in-names" in c.caps
        items = []
        for m in ch.members.values():
            pfx = m.prefix if multi else m.prefix[:1]
            items.append(pfx + (m.mask if uhn else m.nick))
        # Several 353 lines, like real servers do for big channels.
        while items:
            chunk, items = items[:20], items[20:]
            c.send(f":{SERVER_NAME} 353 {c.nick} = {ch.name} :{' '.join(chunk)}")
        c.num("366", ch.name, "End of /NAMES list.")

    def cmd_JOIN(self, c, p, tags):
        if not p:
            return
        keys = p[1].split(",") if len(p) > 1 else []
        for i, name in enumerate(p[0].split(",")):
            if name == "0":
                continue
            ch = self.channels.get(name.lower())
            if ch is None:
                ch = self.add_channel(name)
            if ch.key and (i >= len(keys) or keys[i] != ch.key):
                c.num("475", ch.name, "Cannot join channel (+k)")
                continue
            first = not ch.members
            pfx = "@" if (ch.op_joiner or first) else ""
            ch.members[c.nick.lower()] = Member(nick=c.nick, user=c.user, host=c.host, prefix=pfx,
                                                realname=c.realname)
            for o in self._in_channel(ch):
                if "extended-join" in o.caps:
                    o.send(f":{c.mask} JOIN {ch.name} {c.account or '*'} :{c.realname}")
                else:
                    o.send(f":{c.mask} JOIN {ch.name}")
            if ch.topic:
                c.num("332", ch.name, ch.topic)
                c.send(f":{SERVER_NAME} 333 {c.nick} {ch.name} {ch.topic_by} {int(time.time()) - 600}")
            self._names(c, ch)

    def cmd_PART(self, c, p, tags):
        if not p:
            return
        for name in p[0].split(","):
            ch = self.channels.get(name.lower())
            if not ch or c.nick.lower() not in ch.members:
                c.num("442", name, "You're not on that channel")
                continue
            reason = p[1] if len(p) > 1 else ""
            for o in self._in_channel(ch):
                o.send(f":{c.mask} PART {ch.name} :{reason}")
            ch.members.pop(c.nick.lower(), None)

    def cmd_PRIVMSG(self, c, p, tags, command="PRIVMSG"):
        if len(p) < 2:
            return
        if "echo-message" in c.caps:
            c.send(f":{c.mask} {command} {p[0]} :{p[1]}")

    def cmd_NOTICE(self, c, p, tags):
        self.cmd_PRIVMSG(c, p, tags, command="NOTICE")

    def cmd_TAGMSG(self, c, p, tags):
        pass

    def cmd_TOPIC(self, c, p, tags):
        if not p:
            return
        ch = self.channels.get(p[0].lower())
        if not ch:
            c.num("403", p[0], "No such channel")
            return
        if len(p) == 1:
            if ch.topic:
                c.num("332", ch.name, ch.topic)
                c.send(f":{SERVER_NAME} 333 {c.nick} {ch.name} {ch.topic_by} {int(time.time()) - 600}")
            else:
                c.num("331", ch.name, "No topic is set")
            return
        ch.topic = p[1]
        ch.topic_by = c.nick
        for o in self._in_channel(ch):
            o.send(f":{c.mask} TOPIC {ch.name} :{ch.topic}")

    def cmd_NAMES(self, c, p, tags):
        if not p:
            return
        ch = self.channels.get(p[0].lower())
        if ch:
            self._names(c, ch)
        else:
            c.num("366", p[0], "End of /NAMES list.")

    def cmd_WHO(self, c, p, tags):
        if not p:
            return
        target = p[0]
        ch = self.channels.get(target.lower())
        members = list(ch.members.values()) if ch else ([self._find_member(target)] if self._find_member(target) else [])
        for m in members:
            flags = "H" + (m.prefix[:1] if m.prefix else "")
            c.send(f":{SERVER_NAME} 352 {c.nick} {ch.name if ch else '*'} {m.user} {m.host} {SERVER_NAME} "
                   f"{m.nick} {flags} :0 {m.realname}")
        c.num("315", target, "End of /WHO list.")

    def cmd_WHOIS(self, c, p, tags):
        if not p:
            return
        nick = p[-1]
        info = self.whois.get(nick.lower())
        m = self._find_member(nick)
        if info is None and m is None:
            c.num("401", nick, "No such nick/channel")
            c.num("318", nick, "End of /WHOIS list.")
            return
        info = dict(info or {})
        user = info.get("user", m.user if m else "user")
        host = info.get("host", m.host if m else "host.test")
        real = info.get("realname", m.realname if m else "Fake User")
        c.send(f":{SERVER_NAME} 311 {c.nick} {nick} {user} {host} * :{real}")
        chans = [(mm.prefix[:1] + ch.name) for ch in self.channels.values()
                 for mm in [ch.members.get(nick.lower())] if mm]
        if chans:
            c.num("319", nick, " ".join(chans))
        c.num("312", nick, SERVER_NAME, "Fake server")
        if info.get("account"):
            c.num("330", nick, info["account"], "is logged in as")
        if info.get("secure", True):
            c.num("671", nick, "is using a secure connection")
        c.num("317", nick, "42", str(int(time.time()) - 3600), "seconds idle, signon time")
        c.num("318", nick, "End of /WHOIS list.")

    def cmd_WHOWAS(self, c, p, tags):
        if not p:
            return
        nick = p[0]
        c.send(f":{SERVER_NAME} 314 {c.nick} {nick} olduser old.host.test * :Was Here")
        c.num("312", nick, SERVER_NAME, "Mon Jan 1 00:00:00 2026")
        c.num("369", nick, "End of WHOWAS")

    def cmd_ISON(self, c, p, tags):
        nicks = " ".join(p).split()
        on = [n for n in nicks if n.lower() in self.online_nicks or n.lower() in self.taken_nicks
              or self._find_member(n)]
        c.num("303", " ".join(on))

    def cmd_USERHOST(self, c, p, tags):
        out = []
        for n in " ".join(p).split():
            m = self._find_member(n)
            if m:
                out.append(f"{m.nick}=+{m.user}@{m.host}")
        c.num("302", " ".join(out))

    def cmd_AWAY(self, c, p, tags):
        if p and p[0]:
            c.away = p[0]
            c.num("306", "You have been marked as being away")
        else:
            c.away = None
            c.num("305", "You are no longer marked as being away")

    def cmd_MODE(self, c, p, tags):
        if not p:
            return
        target = p[0]
        if target.lower() == c.nick.lower():
            if len(p) > 1:
                c.modes = p[1]
                c.send(f":{c.mask} MODE {c.nick} :{p[1]}")
            else:
                c.num("221", c.modes or "+i")
            return
        ch = self.channels.get(target.lower())
        if not ch:
            c.num("403", target, "No such channel")
            return
        if len(p) == 1:
            modes = ch.modes
            args = []
            if ch.key:
                modes += "k"
                args.append(ch.key)
            if ch.limit:
                modes += "l"
                args.append(str(ch.limit))
            c.send(f":{SERVER_NAME} 324 {c.nick} {ch.name} {modes}{(' ' + ' '.join(args)) if args else ''}")
            c.send(f":{SERVER_NAME} 329 {c.nick} {ch.name} {int(time.time()) - 86400}")
            return
        if p[1] in ("b", "+b") and len(p) == 2:
            for mask, setter, ts in ch.bans:
                c.send(f":{SERVER_NAME} 367 {c.nick} {ch.name} {mask} {setter} {ts}")
            c.num("368", ch.name, "End of channel ban list")
            return
        if p[1] in ("e", "+e", "I", "+I") and len(p) == 2:
            exc = "e" in p[1]
            for mask, setter, ts in (ch.excepts if exc else ch.invex):
                c.send(f":{SERVER_NAME} {'348' if exc else '346'} {c.nick} {ch.name} {mask} {setter} {ts}")
            c.num("349" if exc else "347", ch.name, "End of list")
            return
        # Quiet list (charybdis 728/729), only where q is a list mode.
        if p[1] in ("q", "+q") and len(p) == 2 and self._list_mode("q"):
            for mask, setter, ts in ch.quiets:
                c.send(f":{SERVER_NAME} 728 {c.nick} {ch.name} q {mask} {setter} {ts}")
            c.send(f":{SERVER_NAME} 729 {c.nick} {ch.name} q :End of Channel Quiet List")
            return
        me = ch.members.get(c.nick.lower())
        if not me or not any(x in me.prefix for x in "~&@%"):
            c.num("482", ch.name, "You're not channel operator")
            return
        self._apply_mode(ch, p[1:])
        line = " ".join(p[1:])
        for o in self._in_channel(ch):
            o.send(f":{c.mask} MODE {ch.name} {line}")

    def cmd_KICK(self, c, p, tags):
        if len(p) < 2:
            return
        ch = self.channels.get(p[0].lower())
        if not ch:
            return
        m = ch.members.get(p[1].lower())
        if not m:
            c.num("441", p[1], ch.name, "They aren't on that channel")
            return
        reason = p[2] if len(p) > 2 else c.nick
        for o in self._in_channel(ch):
            o.send(f":{c.mask} KICK {ch.name} {m.nick} :{reason}")
        ch.members.pop(p[1].lower(), None)

    def cmd_INVITE(self, c, p, tags):
        if len(p) >= 2:
            c.send(f":{SERVER_NAME} 341 {c.nick} {p[0]} {p[1]}")

    def cmd_LIST(self, c, p, tags):
        c.send(f":{SERVER_NAME} 321 {c.nick} Channel :Users  Name")
        for ch in self.channels.values():
            c.send(f":{SERVER_NAME} 322 {c.nick} {ch.name} {len(ch.members)} :{ch.topic}")
        c.num("323", "End of /LIST")

    def cmd_LINKS(self, c, p, tags):
        c.num("364", SERVER_NAME, SERVER_NAME, "0 Fake test server")
        c.num("364", "leaf.fake.test", SERVER_NAME, "1 Fake leaf server")
        c.num("365", "*", "End of /LINKS list.")

    def cmd_MONITOR(self, c, p, tags):
        if not p:
            return
        sub = p[0]
        if sub == "+" and len(p) > 1:
            on, off = [], []
            for n in p[1].split(","):
                c.monitor.add(n.lower())
                (on if (n.lower() in self.online_nicks or self._find_member(n)) else off).append(n)
            if on:
                c.num("730", ",".join(f"{n}!u@h" for n in on))
            if off:
                c.num("731", ",".join(off))
        elif sub == "-" and len(p) > 1:
            for n in p[1].split(","):
                c.monitor.discard(n.lower())
        elif sub.upper() == "C":
            c.monitor.clear()
        elif sub.upper() == "L":
            if c.monitor:
                c.num("732", ",".join(sorted(c.monitor)))
            c.num("733", "End of MONITOR list")
        elif sub.upper() == "S":
            for n in sorted(c.monitor):
                c.num("730" if n in self.online_nicks else "731", n)

    def cmd_CHATHISTORY(self, c, p, tags):
        if len(p) < 2:
            return
        target = p[1]
        ch = self.channels.get(target.lower())
        ref = f"hist{int(time.time() * 1000) % 100000}"
        c.send(f":{SERVER_NAME} BATCH +{ref} chathistory {target}")
        for ts, src, text in (ch.history if ch else []):
            stamp = time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime(ts))
            c.send(f"@batch={ref};time={stamp} :{src} PRIVMSG {target} :{text}")
        c.send(f":{SERVER_NAME} BATCH -{ref}")

    def cmd_SETNAME(self, c, p, tags):
        if p:
            c.realname = p[0]
            c.send(f":{c.mask} SETNAME :{p[0]}")


# --------------------------------------------------------------------------
# Server
# --------------------------------------------------------------------------

class FakeIrcd:
    def __init__(self, log_path=None, verbose=False):
        self.networks: dict = {}
        self.log_path = log_path
        self.verbose = verbose
        self._log_file = open(log_path, "a", encoding="utf-8") if log_path else None
        self._log_lock = threading.Lock()
        self._stop = threading.Event()
        self._thread = None
        self._wake_r, self._wake_w = os.pipe()

    def add_network(self, name, listen, **kw) -> Network:
        net = Network(self, name, listen, **kw)
        self.networks[name] = net
        return net

    def _log(self, e: LogEntry):
        if self.verbose:
            arrow = {"in": "<-", "out": "->"}.get(e.dir, "--")
            print(f"[{e.net}#{e.conn}] {arrow} {e.line}", file=sys.stderr)
        if self._log_file:
            with self._log_lock:
                self._log_file.write(e.to_json() + "\n")
                self._log_file.flush()

    def start(self):
        for net in self.networks.values():
            for spec in net.listen_spec:
                host, port, tls = spec[0], spec[1], spec[2] if len(spec) > 2 else False
                fam = socket.AF_INET6 if ":" in host else socket.AF_INET
                s = socket.socket(fam, socket.SOCK_STREAM)
                s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                if fam == socket.AF_INET6:
                    s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
                s.bind((host, port))
                s.listen(16)
                s.setblocking(False)
                net.listeners.append((s, tls))
                net.ports.append(s.getsockname()[1])
        self._thread = threading.Thread(target=self._loop, name="fakeircd", daemon=True)
        self._thread.start()
        return self

    def stop(self):
        self._stop.set()
        os.write(self._wake_w, b"x")
        if self._thread:
            self._thread.join(5)
        for net in self.networks.values():
            for c in net.clients():
                c.close()
            for s, _ in net.listeners:
                s.close()
        if self._log_file:
            self._log_file.close()

    def __enter__(self):
        return self.start()

    def __exit__(self, *a):
        self.stop()

    def _ssl_ctx(self, net):
        if not net.cert:
            raise RuntimeError(f"network {net.name} has a TLS listener but no cert")
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(net.cert["cert"], net.cert["key"])
        # Accept (not require) client certificates for SASL EXTERNAL / CertFP.
        ctx.verify_mode = ssl.CERT_OPTIONAL
        ctx.load_verify_locations(net.cert.get("client_ca", net.cert["cert"]))
        return ctx

    def _loop(self):
        lmap = {}
        for net in self.networks.values():
            for s, tls in net.listeners:
                lmap[s] = (net, tls)
        cmap = {}
        while not self._stop.is_set():
            rlist = [self._wake_r] + list(lmap) + [c.sock for c in cmap.values() if not c.closed]
            try:
                ready, _, _ = select.select(rlist, [], [], 0.5)
            except (OSError, ValueError):
                cmap = {k: v for k, v in cmap.items() if not v.closed}
                continue
            for r in ready:
                if r == self._wake_r:
                    os.read(self._wake_r, 64)
                    continue
                if r in lmap:
                    net, tls = lmap[r]
                    try:
                        sock, addr = r.accept()
                    except OSError:
                        continue
                    sock.setblocking(True)
                    if tls:
                        try:
                            sock.settimeout(5)
                            sock = self._ssl_ctx(net).wrap_socket(sock, server_side=True)
                            sock.settimeout(None)
                        except (ssl.SSLError, OSError) as e:
                            net.log("event", 0, f"TLS handshake failed: {e}".encode())
                            try:
                                sock.close()
                            except OSError:
                                pass
                            continue
                    cid = net.next_conn
                    net.next_conn += 1
                    c = Conn(net, sock, addr, cid, tls)
                    net.conns[cid] = c
                    net.peer_addrs.append(addr[0])
                    net.log("event", cid, f"connect from {addr[0]} tls={tls}".encode())
                    cmap[sock] = c
                    continue
                c = cmap.get(r)
                if c is None or c.closed:
                    continue
                try:
                    data = r.recv(65536)
                except ssl.SSLWantReadError:
                    continue
                except OSError:
                    data = b""
                if not data:
                    c.net.log("event", c.id, b"disconnect")
                    c.close()
                    for ch in c.net.channels.values():
                        ch.members.pop(c.nick.lower(), None)
                    cmap.pop(r, None)
                    continue
                c.buf += data
                # TLS sockets may hold more decrypted data than select() sees.
                while isinstance(r, ssl.SSLSocket) and r.pending():
                    c.buf += r.recv(r.pending())
                while b"\n" in c.buf:
                    raw, c.buf = c.buf.split(b"\n", 1)
                    raw = raw.rstrip(b"\r")
                    if raw:
                        try:
                            c.net.handle(c, raw)
                        except Exception as e:  # keep serving; record the bug
                            c.net.log("event", c.id, f"handler error: {e!r}".encode())
            cmap = {k: v for k, v in cmap.items() if not v.closed}


# --------------------------------------------------------------------------
# Standalone mode with a JSON control socket
# --------------------------------------------------------------------------

def _control_loop(srv: FakeIrcd, path: str):
    """One JSON object per line on a Unix socket; one JSON reply per request.

    {"op":"inject","net":"alpha","line":"..."}            raw line (or "hex": "...")
    {"op":"join"|"part"|"quit"|"msg"|"ctcp"|"nick"|"mode"|"netsplit"|"release_nick"|
         "take_nick"|"drop"|"long_line", "net":..., ...kwargs}
    {"op":"sent","net":"alpha"}                            client->server lines
    {"op":"wait","net":"alpha","pattern":"^JOIN","timeout":10}
    {"op":"stop"}
    """
    if os.path.exists(path):
        os.unlink(path)
    ls = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    ls.bind(path)
    ls.listen(4)
    ops = {
        "join": lambda n, a: n.user_join(a["nick"], a["channel"], a.get("user"), a.get("host"), a.get("prefix", "")) and None,
        "part": lambda n, a: n.user_part(a["nick"], a["channel"], a.get("reason", "bye")),
        "quit": lambda n, a: n.user_quit(a["nick"], a.get("reason", "Quit")),
        "msg": lambda n, a: n.user_msg(a["nick"], a["target"], a["text"], a.get("command", "PRIVMSG")),
        "ctcp": lambda n, a: n.user_ctcp(a["nick"], a["target"], a["ctcp"]),
        "nick": lambda n, a: n.user_nick(a["old"], a["new"]),
        "mode": lambda n, a: n.set_mode(a["channel"], a["modes"]),
        "netsplit": lambda n, a: n.netsplit(a.get("nicks")),
        "release_nick": lambda n, a: n.release_nick(a["nick"]),
        "take_nick": lambda n, a: n.take_nick(a["nick"]),
        "drop": lambda n, a: n.drop_clients(),
        "long_line": lambda n, a: n.long_line(a.get("target", "#test")) and None,
        "sent": lambda n, a: n.sent(a.get("direction", "in")),
        "wait": lambda n, a: n.wait_sent(a["pattern"], a.get("timeout", 10), a.get("direction", "in")),
    }
    while not srv._stop.is_set():
        conn, _ = ls.accept()
        f = conn.makefile("rwb")
        for raw in f:
            try:
                a = json.loads(raw)
                if a["op"] == "stop":
                    f.write(b'{"ok":true}\n')
                    f.flush()
                    srv.stop()
                    return
                net = srv.networks[a.get("net") or next(iter(srv.networks))]
                if a["op"] == "inject":
                    data = bytes.fromhex(a["hex"]) if "hex" in a else a["line"].encode()
                    net.inject(data)
                    res = None
                else:
                    res = ops[a["op"]](net, a)
                f.write((json.dumps({"ok": True, "result": res}) + "\n").encode())
            except Exception as e:
                f.write((json.dumps({"ok": False, "error": str(e)}) + "\n").encode())
            f.flush()
        conn.close()


def main(argv=None):
    import argparse
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--config", help="JSON: {\"networks\":[{\"name\":..,\"listen\":[[host,port,tls]],...}]}")
    ap.add_argument("--port", type=int, default=0, help="single plaintext network on 127.0.0.1:PORT")
    ap.add_argument("--ready", help="write {name: {ports: [...], fingerprint}} here when listening")
    ap.add_argument("--control", help="Unix socket path for the JSON control protocol")
    ap.add_argument("--log", help="append a JSONL assertion log here")
    ap.add_argument("--certdir", help="where to create TLS certs (default: a temp dir)")
    ap.add_argument("-v", "--verbose", action="store_true")
    a = ap.parse_args(argv)
    cfg = {"networks": [{"name": "fakenet", "listen": [["127.0.0.1", a.port, False]],
                         "channels": [{"name": "#test", "topic": "Fake topic",
                                       "members": ["@ChanServ", "alice", "+bob"]}]}]}
    if a.config:
        with open(a.config) as f:
            cfg = json.load(f)
    srv = FakeIrcd(log_path=a.log, verbose=a.verbose)
    certdir = a.certdir or tempfile.mkdtemp(prefix="fakeircd-cert-")
    cert = None
    for n in cfg["networks"]:
        n = dict(n)
        if any(len(l) > 2 and l[2] for l in n["listen"]) and "cert" not in n:
            cert = cert or make_cert(certdir)
            n["cert"] = cert
        name = n.pop("name")
        listen = [tuple(l) for l in n.pop("listen")]
        srv.add_network(name, listen, **n)
    srv.start()
    ready = {name: {"ports": net.ports, "fingerprint": (net.cert or {}).get("fingerprint")}
             for name, net in srv.networks.items()}
    if a.ready:
        tmp = a.ready + ".tmp"
        with open(tmp, "w") as f:
            json.dump(ready, f)
        os.replace(tmp, a.ready)
    print(json.dumps(ready), flush=True)
    try:
        if a.control:
            _control_loop(srv, a.control)
        else:
            while True:
                time.sleep(3600)
    except KeyboardInterrupt:
        pass
    finally:
        srv.stop()


if __name__ == "__main__":
    main()
