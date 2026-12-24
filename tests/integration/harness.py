"""Shared helpers for zchat's Python integration tests.

* ``Sandbox``     — temp HOME / XDG dirs (never touches the real ~/.config/zchat)
* ``CoreProcess`` — runs ``zchat-core serve`` inside a sandbox
* ``CoreClient``  — speaks the JSON line protocol (src/core/proto.rs) on the
  core's Unix socket, like ``zchat-core attach`` does over SSH.

The core doubles as a headless driver for zchat's IRC engine
(``src/irc/client.rs`` is the same code the GUI uses), so protocol features
(CAP, SASL, TLS trust modes, IPv6, encodings, …) are tested through it.
"""

from __future__ import annotations

import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "fakeircd"))

from fakeircd import FakeIrcd, make_cert  # noqa: E402,F401

PROTOCOL = 1


def core_binary() -> Path:
    p = Path(os.environ.get("ZCHAT_CORE_BIN", ROOT / "target" / "debug" / "zchat-core"))
    if not p.exists():
        raise RuntimeError(f"{p} missing — run `cargo build --no-default-features --bin zchat-core` first")
    return p


def toml_value(v) -> str:
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (int, float)):
        return str(v)
    if isinstance(v, str):
        return json.dumps(v)  # TOML basic strings accept JSON escapes
    if isinstance(v, list):
        return "[" + ", ".join(toml_value(x) for x in v) + "]"
    raise TypeError(v)


def network_toml(net: dict) -> str:
    """Render one [[networks]] table (with nested servers / auto_modes / behavior)."""
    out = ["[[networks]]"]
    nested = {}
    for k, v in net.items():
        if isinstance(v, dict) or (isinstance(v, list) and v and isinstance(v[0], dict)):
            nested[k] = v
        else:
            out.append(f"{k} = {toml_value(v)}")
    for k, v in nested.items():
        if isinstance(v, dict):
            out.append(f"[networks.{k}]")
            out += [f"{kk} = {toml_value(vv)}" for kk, vv in v.items()]
        else:
            for item in v:
                out.append(f"[[networks.{k}]]")
                out += [f"{kk} = {toml_value(vv)}" for kk, vv in item.items()]
    return "\n".join(out) + "\n"


def config_toml(identity=None, behavior=None, networks=(), extra="", identd_port=0) -> str:
    parts = []
    if identity:
        parts.append("[identity]\n" + "".join(f"{k} = {toml_value(v)}\n" for k, v in identity.items()))
    if behavior:
        parts.append("[behavior]\n" + "".join(f"{k} = {toml_value(v)}\n" for k, v in behavior.items()))
    # Port 113 needs permission: off unless a test asks for an unprivileged port.
    parts.append(f"[identd]\nenabled = {toml_value(identd_port > 0)}\nport = {identd_port or 113}\n")
    if extra:
        parts.append(extra)
    parts += [network_toml(n) for n in networks]
    return "\n".join(parts)


def fake_network(name, port, host="127.0.0.1", tls=False, **kw) -> dict:
    d = {"name": name, "autoconnect": True, "auto_reconnect": False, "autojoin_delay_secs": 0,
         "flood_burst": 50, "flood_interval_ms": 10}
    d.update(kw)
    d["servers"] = [{"host": host, "port": port, "tls": tls}]
    return d


class Sandbox:
    """Isolated HOME + XDG dirs in a temp directory."""

    def __init__(self, prefix="zchat-test-"):
        base = os.environ.get("ZCHAT_TEST_TMP")
        self.root = Path(tempfile.mkdtemp(prefix=prefix, dir=base))
        self.home = self.root / "home"
        self.config = self.root / "config"
        self.data = self.root / "data"
        self.runtime = self.root / "runtime"
        self.cache = self.root / "cache"
        for d in (self.home, self.config, self.data, self.runtime, self.cache):
            d.mkdir(mode=0o700)

    def env(self, **extra) -> dict:
        e = dict(os.environ)
        e.update({
            "HOME": str(self.home),
            "XDG_CONFIG_HOME": str(self.config),
            "XDG_DATA_HOME": str(self.data),
            "XDG_RUNTIME_DIR": str(self.runtime),
            "XDG_CACHE_HOME": str(self.cache),
            "RUST_LOG": os.environ.get("ZCHAT_TEST_RUST_LOG", "info"),
        })
        e.update(extra)
        return e

    def cleanup(self):
        if not os.environ.get("ZCHAT_KEEP_TMP"):
            shutil.rmtree(self.root, ignore_errors=True)


class CoreProcess:
    def __init__(self, sandbox: Sandbox, config_text: str | None = None):
        self.sb = sandbox
        self.proc = None
        self.stderr_path = sandbox.root / f"core-stderr-{int(time.time() * 1000)}.log"
        if config_text is not None:
            self.write_config(config_text)

    @property
    def config_path(self) -> Path:
        return self.sb.config / "zchat-core" / "config.toml"

    @property
    def data_dir(self) -> Path:
        return self.sb.data / "zchat-core"

    @property
    def socket(self) -> Path:
        return self.data_dir / "core.sock"

    def write_config(self, text: str):
        self.config_path.parent.mkdir(parents=True, exist_ok=True)
        self.config_path.write_text(text)

    def start(self, timeout=10.0):
        self._err = open(self.stderr_path, "ab")
        self.proc = subprocess.Popen([str(core_binary()), "serve"], env=self.sb.env(),
                                     stdin=subprocess.DEVNULL, stdout=self._err, stderr=self._err)
        deadline = time.time() + timeout
        while time.time() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError(f"zchat-core exited {self.proc.returncode}: {self.stderr()}")
            if self.socket.exists():
                try:
                    s = socket.socket(socket.AF_UNIX)
                    s.connect(str(self.socket))
                    s.close()
                    return self
                except OSError:
                    pass
            time.sleep(0.05)
        raise RuntimeError(f"zchat-core socket never appeared: {self.stderr()}")

    def stop(self, sig=signal.SIGTERM, timeout=10.0):
        if self.proc and self.proc.poll() is None:
            self.proc.send_signal(sig)
            try:
                self.proc.wait(timeout)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
        if getattr(self, "_err", None):
            self._err.close()
            self._err = None

    def stderr(self) -> str:
        try:
            return self.stderr_path.read_text(errors="replace")
        except OSError:
            return ""

    def attach(self, backlog=100, client="test", revision=0) -> "CoreClient":
        return CoreClient(self.socket, backlog=backlog, client=client, revision=revision)


class CoreClient:
    """A protocol client on the core's Unix socket. Collects every message."""

    def __init__(self, path, backlog=100, client="test", hello=True, protocol=PROTOCOL, revision=0):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(str(path))
        self.msgs: list = []
        self.cond = threading.Condition()
        self.closed = False
        self._t = threading.Thread(target=self._reader, daemon=True)
        self._t.start()
        if hello:
            hello_msg = {"t": "Hello", "protocol": protocol, "client": client, "backlog": backlog}
            if revision:  # absent from clients older than revision 1
                hello_msg["revision"] = revision
            self.send(hello_msg)

    def _reader(self):
        f = self.sock.makefile("rb")
        try:
            for raw in f:
                try:
                    m = json.loads(raw)
                except ValueError:
                    m = {"t": "_unparsable", "raw": raw.decode(errors="replace")}
                with self.cond:
                    self.msgs.append(m)
                    self.cond.notify_all()
        except OSError:
            pass
        with self.cond:
            self.closed = True
            self.cond.notify_all()

    def send(self, obj):
        self.sock.sendall((json.dumps(obj) + "\n").encode())

    def cmd(self, net: int, cmd):
        """cmd: a ClientCommand in serde's externally tagged form,
        e.g. {"Join": "#x"}, {"Privmsg": {"target": "#x", "text": "hi"}}, "Disconnect"."""
        self.send({"t": "Cmd", "net": net, "cmd": cmd})

    def raw(self, net: int, line: str):
        self.cmd(net, {"Raw": line})

    def close(self):
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self.sock.close()

    def wait(self, pred, timeout=10.0, since=0, what="message"):
        deadline = time.time() + timeout
        with self.cond:
            while True:
                for m in self.msgs[since:]:
                    if pred(m):
                        return m
                left = deadline - time.time()
                if left <= 0 or (self.closed and not any(pred(m) for m in self.msgs[since:])):
                    if left > 0 and self.closed:
                        raise AssertionError(f"connection closed before {what}; got {self.msgs[-5:]}")
                    if left <= 0:
                        tail = json.dumps(self.msgs[-8:], ensure_ascii=False)[:3000]
                        raise AssertionError(f"timed out waiting for {what}; last: {tail}")
                self.cond.wait(min(left, 0.5))

    def mark(self) -> int:
        with self.cond:
            return len(self.msgs)

    def welcome(self, timeout=10.0) -> dict:
        return self.wait(lambda m: m.get("t") == "Welcome", timeout, what="Welcome")

    def backlog_done(self, timeout=10.0):
        return self.wait(lambda m: m.get("t") == "BacklogDone", timeout, what="BacklogDone")

    def events(self, kind=None, t="Event"):
        """(net, ev) pairs of live events (or Backlog with t='Backlog')."""
        with self.cond:
            out = []
            for m in self.msgs:
                if m.get("t") != t:
                    continue
                ev = m["ev"]
                k = ev if isinstance(ev, str) else next(iter(ev))
                if kind is None or k == kind:
                    out.append((m["net"], ev))
            return out

    def wait_event(self, kind, pred=lambda body: True, timeout=10.0, since=0, t="Event"):
        def match(m):
            if m.get("t") != t:
                return False
            ev = m["ev"]
            if isinstance(ev, str):
                return ev == kind and pred(None)
            return kind in ev and pred(ev[kind])
        return self.wait(match, timeout, since, what=f"{t} {kind}")


def wait_until(fn, timeout=10.0, interval=0.05, what="condition"):
    deadline = time.time() + timeout
    while time.time() < deadline:
        v = fn()
        if v:
            return v
        time.sleep(interval)
    raise AssertionError(f"timed out waiting for {what}")
