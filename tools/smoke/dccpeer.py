"""The other side of DCC for the smoke runner: a peer that offers files to
zchat, takes files from it (active and passive), resumes and chats, over
real sockets on this machine's LAN address (zchat refuses offers that
point at loopback). Steps (in a scenario's "steps"):

    peer:offer:NAME:SIZE[:passive]  offer zchat a file (we listen, or passive: zchat will)
    peer:serve-passive:NAME         zchat answered our passive offer: connect and send
    peer:partial:NAME:SIZE:N        leave the first N bytes of that file as NAME.part in the download dir
    peer:resume-ok                  answer zchat's DCC RESUME with ACCEPT
    peer:check:NAME:SIZE            the received file in the download dir is the offered one
    peer:mkfile:NAME:SIZE           make a file in the sandbox for /dcc send
    peer:take:NAME[:resume=N]       take zchat's offer of NAME (ACCEPT active/passive alike)
    peer:chat-offer                 offer zchat a chat (we listen)
    peer:chat-say:TEXT              say a line in the chat
    peer:chat-wait:TEXT             wait for zchat to say a line containing TEXT
"""

from __future__ import annotations

import re
import socket
import struct
import threading
import time
from pathlib import Path


def lan_ip() -> str:
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        s.connect(("192.0.2.1", 9))  # no packet is sent
        return s.getsockname()[0]
    finally:
        s.close()


def data(n: int, seed: int = 7) -> bytes:
    return bytes((i * seed + i // 251) % 256 for i in range(n))


def ip_num(ip: str) -> int:
    return struct.unpack("!I", socket.inet_aton(ip))[0]


class Peer:
    def __init__(self, net, sandbox: Path, nick: str = "alice"):
        self.net = net
        self.sb = sandbox
        self.nick = nick
        self.ip = lan_ip()
        self.errors: list[str] = []
        self.threads: list[threading.Thread] = []
        self.offers: dict[str, bytes] = {}
        self.chat_lines: list[str] = []
        self.chat_sock: socket.socket | None = None
        self.listeners: dict[str, socket.socket] = {}

    # -- helpers -------------------------------------------------------------
    def inject(self, ctcp: str):
        self.net.inject(f":{self.nick}!a@peer.test PRIVMSG zq :\x01{ctcp}\x01")

    def spawn(self, f, *a):
        def run():
            try:
                f(*a)
            except Exception as e:  # noqa: BLE001 - recorded, checked by the runner
                self.errors.append(f"{f.__name__}: {e!r}")
        t = threading.Thread(target=run, daemon=True)
        t.start()
        self.threads.append(t)

    def listen(self) -> socket.socket:
        ls = socket.socket()
        ls.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        ls.bind(("0.0.0.0", 0))
        ls.listen(1)
        ls.settimeout(20)
        return ls

    def serve(self, s: socket.socket, body: bytes, start: int = 0):
        """Send body[start:] and wait for the final ack."""
        s.settimeout(20)
        s.sendall(body[start:])
        want = len(body) & 0xFFFFFFFF
        got = b""
        deadline = time.time() + 20
        while time.time() < deadline:
            chunk = s.recv(4096)
            if not chunk:
                break
            got += chunk
            if len(got) >= 4 and struct.unpack("!I", got[-4:])[0] == want:
                break
        s.close()

    def receive(self, s: socket.socket, size: int, start: int = 0) -> bytes:
        s.settimeout(20)
        out = b""
        while start + len(out) < size:
            chunk = s.recv(65536)
            if not chunk:
                break
            out += chunk
            s.sendall(struct.pack("!I", (start + len(out)) & 0xFFFFFFFF))
        s.close()
        return out

    # -- steps ---------------------------------------------------------------
    def step(self, cmd: str, settle: float, since: int) -> str | None:
        """Run one peer: step; returns an error or None."""
        op, *args = cmd.split(":")
        try:
            return getattr(self, "do_" + op.replace("-", "_"))(settle, since, *args)
        except AssertionError as e:
            return str(e)

    def do_offer(self, settle, since, name, size, *mode):
        body = data(int(size))
        self.offers[name] = body
        if mode and mode[0] == "passive":
            self.inject(f"DCC SEND {name} {ip_num(self.ip)} 0 {len(body)} 4242")
            time.sleep(settle)
            return None
        ls = self.listen()
        self.listeners[name] = ls
        port = ls.getsockname()[1]
        self.offers["port:" + name] = str(port).encode()

        def accept_and_serve():
            s, _ = ls.accept()
            start = int(self.offers.get("resume:" + name, b"0"))
            self.serve(s, body, start)
            ls.close()
        self.spawn(accept_and_serve)
        self.inject(f"DCC SEND {name} {ip_num(self.ip)} {port} {len(body)}")
        time.sleep(settle)
        return None

    def do_serve_passive(self, settle, since, name):
        """zchat accepted our passive offer: it listens and says where."""
        body = self.offers[name]
        line = self.net.wait_sent(rf"^PRIVMSG {self.nick} :\x01DCC SEND {re.escape(name)} \d+ \d+ {len(body)} 4242\x01",
                                  timeout=max(settle, 5), since=since)
        f = line.split("\x01")[1].split()
        addr = socket.inet_ntoa(struct.pack("!I", int(f[3])))
        s = socket.create_connection((addr, int(f[4])), timeout=10)
        self.spawn(self.serve, s, body)
        return None

    def do_partial(self, settle, since, name, size, n):
        (self.sb / "dl").mkdir(exist_ok=True)
        (self.sb / "dl" / (name + ".part")).write_bytes(data(int(size))[: int(n)])
        return None

    def do_resume_ok(self, settle, since):
        line = self.net.wait_sent(rf"^PRIVMSG {self.nick} :\x01DCC RESUME ", timeout=max(settle, 5), since=since)
        body = line.split("\x01")[1].split()
        name, port, pos = body[2], body[3], body[4]
        self.offers["resume:" + name] = pos.encode()
        self.inject(f"DCC ACCEPT {name} {port} {pos}")
        time.sleep(1.0)
        return None

    def do_check(self, settle, since, name, size):
        p = self.sb / "dl" / name
        deadline = time.time() + max(settle, 5)
        want = self.offers.get(name) or data(int(size))
        while time.time() < deadline:
            if p.exists() and p.read_bytes() == want and not p.with_name(p.name + ".part").exists():
                return None
            time.sleep(0.2)
        got = p.stat().st_size if p.exists() else None
        return f"{p.name}: expected {len(want)} matching bytes, have {got}"

    def do_mkfile(self, settle, since, name, size):
        (self.sb / "send").mkdir(exist_ok=True)
        (self.sb / "send" / name).write_bytes(data(int(size), seed=13))
        return None

    def do_take(self, settle, since, name, *opts):
        resume = 0
        for o in opts:
            if o.startswith("resume="):
                resume = int(o.split("=", 1)[1])
        line = self.net.wait_sent(rf"^PRIVMSG {self.nick} :\x01DCC SEND {re.escape(name)} ",
                                  timeout=max(settle, 5), since=since)
        f = line.split("\x01")[1].split()
        ip, port, size = int(f[3]), int(f[4]), int(f[5])
        token = f[6] if len(f) > 6 else None
        want = data(size, seed=13)
        if resume:
            self.inject(f"DCC RESUME {name} {port} {resume}" + (f" {token}" if token else ""))
            self.net.wait_sent(rf"^PRIVMSG {self.nick} :\x01DCC ACCEPT {re.escape(name)} {port} {resume}",
                               timeout=5, since=since)
        if port == 0:
            assert token, "a passive offer without a token"
            ls = self.listen()
            self.inject(f"DCC SEND {name} {ip_num(self.ip)} {ls.getsockname()[1]} {size} {token}")
            s, _ = ls.accept()
            ls.close()
        else:
            addr = socket.inet_ntoa(struct.pack("!I", ip))
            s = socket.create_connection((addr, port), timeout=10)
        got = self.receive(s, size, resume)
        assert got == want[resume:], f"received {len(got)} bytes, {'' if got[:64] == want[resume:resume + 64] else 'different '}data"
        return None

    def do_chat_offer(self, settle, since):
        ls = self.listen()
        port = ls.getsockname()[1]

        def run():
            s, _ = ls.accept()
            ls.close()
            self.chat_sock = s
            buf = b""
            s.settimeout(None)
            while True:
                chunk = s.recv(4096)
                if not chunk:
                    break
                buf += chunk
                while b"\n" in buf:
                    line, buf = buf.split(b"\n", 1)
                    self.chat_lines.append(line.decode(errors="replace").rstrip("\r"))
        self.spawn(run)
        self.inject(f"DCC CHAT chat {ip_num(self.ip)} {port}")
        time.sleep(settle)
        return None

    def do_chat_say(self, settle, since, *text):
        deadline = time.time() + 5
        while self.chat_sock is None and time.time() < deadline:
            time.sleep(0.1)
        assert self.chat_sock, "zchat never connected to the chat"
        self.chat_sock.sendall((":".join(text) + "\r\n").encode())
        time.sleep(settle)
        return None

    def do_chat_wait(self, settle, since, *text):
        t = ":".join(text)
        deadline = time.time() + max(settle, 5)
        while time.time() < deadline:
            if any(t in l for l in self.chat_lines):
                return None
            time.sleep(0.1)
        return f"chat: zchat never said {t!r} (got {self.chat_lines!r})"

    def close(self):
        if self.chat_sock:
            try:
                self.chat_sock.close()
            except OSError:
                pass
