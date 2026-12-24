"""Bouncer reattach lab: fake IRC server + local core + fake ssh (through a stallable relay) + offscreen (broadway) GUI client.
See scenarios.py. Needs `cargo build && cargo build --no-default-features --bin zchat-core` first."""
import os, random, re, shutil, signal, socket, subprocess, sys, time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
HERE = Path(__file__).parent
sys.path.insert(0, str(REPO / "tests/integration")); sys.path.insert(0, str(REPO / "tools/fakeircd")); sys.path.insert(0, str(REPO / "tools/smoke"))
from harness import Sandbox, CoreProcess, config_toml  # noqa
from fakeircd import FakeIrcd  # noqa
import smoke  # noqa

def free_display():
    for n in range(int(os.environ.get("ZREPRO_DISP_LO", 40)), int(os.environ.get("ZREPRO_DISP_HI", 99))):
        s = socket.socket()
        try:
            s.bind(("127.0.0.1", 8080 + n)); return n
        except OSError: continue
        finally: s.close()
    raise RuntimeError("no free broadway display")

class Lab:
    def __init__(self, name, backlog_lines=1000, extra_script=None, seed=1):
        random.seed(seed)
        self.name = name; self.T0 = time.time()
        self.out = Path(os.environ.get("ZREPRO_OUT", "/tmp/zchat-bouncer-repro")) / name
        shutil.rmtree(self.out, ignore_errors=True); self.out.mkdir(parents=True)
        self.ctl_dir = self.out / "ctl"; self.ctl_dir.mkdir()
        self.chatters = [f"chat{i}" for i in range(8)]
        self.irc = FakeIrcd(log_path=str(self.out / "irc.jsonl"))
        self.net = self.irc.add_network("dal", [("127.0.0.1", 0, False)], channels=[
            {"name": "#busy", "topic": "busy", "members": ["@smokebot", "alice", *self.chatters]},
            {"name": "#quiet", "topic": "quiet", "members": ["bob"]}])
        self.irc.start(); port = self.net.ports[0]
        self.core_sb = Sandbox("zchat-lab-core-")
        self.core_cfg = config_toml(identity={"nick": "zq", "username": "zqu"}, networks=[{
            "name": "dal", "autoconnect": True, "auto_reconnect": True, "autojoin_delay_secs": 0,
            "autojoin": ["#busy", "#quiet"], "flood_burst": 500, "flood_interval_ms": 1,
            "servers": [{"host": "127.0.0.1", "port": port, "tls": False}]}])
        self.core = CoreProcess(self.core_sb, self.core_cfg).start()
        self.net.wait_registered(timeout=15); self.net.wait_sent(r"^JOIN .*#busy", timeout=10)
        self.backlog_lines = backlog_lines
        self.extra_script = extra_script
        self.client = None; self.bwd = None; self.seq = 0

    def log(self, *a): print(f"{time.time()-self.T0:7.1f}s", *a, flush=True)

    def start_client(self):
        o = self.out
        bindir = o / "bin"; bindir.mkdir(exist_ok=True)
        ce = self.core_sb.env()
        envs = " ".join(f"{k}={v}" for k, v in ce.items() if k in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR", "XDG_CACHE_HOME"))
        (bindir / "ssh").write_text(f"""#!/bin/bash
while [ $# -gt 0 ] && [ "$1" != "--" ]; do shift; done
shift 2
exec env {envs} python3 {HERE}/relay.py {self.ctl_dir} -- sh -c "$*"
""")
        (bindir / "ssh").chmod(0o755)
        core_bin = REPO / "target/debug/zchat-core"
        sb = Path(Sandbox("zchat-lab-client-").root); self.sb = sb
        for d in ("home", "config/zchat", "data", "cache", "runtime", "scripts", "logs"):
            (sb / d).mkdir(parents=True, exist_ok=True)
        os.chmod(sb / "runtime", 0o700)
        shutil.copy(REPO / "tools/smoke/smoke_script.rb", sb / "scripts" / "smoke.rb")
        if self.extra_script: (sb / "scripts" / "extra.rb").write_text(self.extra_script)
        (sb / "config/zchat/config.toml").write_text(f"""[identity]
nick = "zq"
username = "zqu"
[appearance]
theme = "dark"
[behavior]
tray_icon = false
close_to_tray = false
notify_on_highlight = false
notify_on_private = false
beep_on_highlight = false
open_query_on_privmsg = true
[logging]
enabled = false
[scripting]
enabled = true
autoload = true
directory = "{sb / 'scripts'}"
[identd]
enabled = false
[core]
enabled = true
host = "fakehost"
port = 22
user = ""
auth = "key"
remote_path = "{core_bin}"
backlog_lines = {self.backlog_lines}
setup_hint = false
""")
        env = dict(os.environ)
        for k in ("WAYLAND_DISPLAY", "DISPLAY", "WAYLAND_SOCKET", "HYPRLAND_INSTANCE_SIGNATURE", "DBUS_SESSION_BUS_ADDRESS"):
            env.pop(k, None)
        disp = free_display(); self.disp = disp
        env.update({"HOME": str(sb / "home"), "XDG_CONFIG_HOME": str(sb / "config"), "XDG_DATA_HOME": str(sb / "data"),
                    "XDG_CACHE_HOME": str(sb / "cache"), "XDG_RUNTIME_DIR": str(sb / "runtime"),
                    "GDK_BACKEND": "broadway", "BROADWAY_DISPLAY": f":{disp}", "RUST_LOG": "info",
                    "GDK_DEBUG": "no-portals", "GTK_A11Y": "none", "NO_AT_BRIDGE": "1", "GSETTINGS_BACKEND": "memory",
                    "PATH": f"{bindir}:{env['PATH']}", "ZCHAT_DBG_VIEW": "1"})
        self.bwd = subprocess.Popen([shutil.which("gtk4-broadwayd"), f":{disp}"], env=env, stdout=subprocess.DEVNULL,
                                    stderr=subprocess.DEVNULL, start_new_session=True)
        time.sleep(1.0)
        (sb / "bus.conf").write_text(smoke.PRIVATE_BUS_CONF)
        self.errp = o / "client.stderr.log"
        self.client = subprocess.Popen(["dbus-run-session", f"--config-file={sb/'bus.conf'}", "--", str(REPO / "target/debug/zchat")],
                                       env=env, stdin=subprocess.DEVNULL, stdout=open(self.errp, "wb"), stderr=subprocess.STDOUT,
                                       start_new_session=True)
        self.wait_ready()

    def stderr(self): return self.errp.read_text(errors="replace")
    def mark_err(self): return len(self.stderr())

    def ctl(self, cmd, settle=0.3, timeout=15):
        self.seq += 1
        m = self.net.mark()
        self.net.user_msg("smokebot", "#busy", f"!smoke {self.seq} {cmd}")
        self.net.wait_sent(rf"^NOTICE smokebot :ack {self.seq} ", timeout=timeout, since=m)
        time.sleep(settle)

    def wait_ready(self, timeout=60):
        end = time.time() + timeout
        while True:
            try:
                self.ctl("rb::ready", 0.5, timeout=4); return
            except AssertionError:
                if time.time() > end or self.client.poll() is not None:
                    raise SystemExit("client never answered\n" + self.stderr()[-3000:])

    def pm(self, text, nick="alice"): self.net.user_msg(nick, "zq", text)
    def chatter(self, n, tag="x"):
        for i in range(n):
            self.net.user_msg(random.choice(self.chatters), "#busy", f"chatter {tag} {i} " + "blah " * random.randint(1, 20))

    def link_pid(self):
        try: return int((self.ctl_dir / "link.pid").read_text())
        except Exception: return None
    def kill_link(self):
        pid = self.link_pid()
        if pid:
            try: os.kill(pid, signal.SIGKILL)
            except ProcessLookupError: pass
            self.log("link killed", pid)
    def flag(self, name, on=True):
        p = self.ctl_dir / name
        if on: p.write_text("1")
        else: p.unlink(missing_ok=True)
    def restart_core(self, down=0.5):
        self.core.stop(); time.sleep(down)
        self.core = CoreProcess(self.core_sb).start()
        self.log("core restarted")

    def last_text(self, key="1:alice", since=0):
        ms = re.findall(rf"DBGVIEW \S+ text {re.escape(key)} n=(\d+) :: (.*)", self.stderr()[since:])
        return (int(ms[-1][0]), ms[-1][1]) if ms else (None, "")
    def attaches(self):
        return sum(len(re.findall(r"client \d+ attached \(zchat", p.read_text(errors="replace"))) for p in self.core_sb.root.glob("core-stderr-*.log"))
    def wait_attach(self, n, timeout=60):
        end = time.time() + timeout
        while time.time() < end:
            if self.attaches() >= n: return
            time.sleep(0.3)
        raise SystemExit(f"no attach #{n}")

    def close(self):
        for p in (self.client, self.bwd):
            try: os.killpg(p.pid, 15)
            except Exception: pass
        try: self.core.stop()
        except Exception: pass
        self.irc.stop()
