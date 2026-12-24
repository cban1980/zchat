"""Fuzz: a query must keep all its lines and show its end after switching back.

Drives a broadway-hosted zchat (bouncer mode via a fake ssh -> local zchat-core -> fakeircd)
through randomized rounds; parses DBGVIEW lines (ZCHAT_DBG_VIEW=1 builds only) and flags BAD rounds.

usage: query_view_fuzz.py --family basic|big|backlog|switch|scripts|reattach|idle|multiq|mixed
                          --rounds N --seed S --display 90 [--size 1894x1028] [--browser] [--out DIR]
"""
import argparse, json, os, random, re, shutil, subprocess, sys, time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "tests/integration"))
sys.path.insert(0, str(REPO / "tools/fakeircd"))
sys.path.insert(0, str(REPO / "tools/smoke"))
from harness import Sandbox, CoreProcess, config_toml  # noqa
from fakeircd import FakeIrcd  # noqa
import smoke  # noqa

ap = argparse.ArgumentParser()
ap.add_argument("--family", default="basic")
ap.add_argument("--rounds", type=int, default=100)
ap.add_argument("--seed", type=int, default=1)
ap.add_argument("--display", type=int, default=90)
ap.add_argument("--size", default="1894x1028")
ap.add_argument("--browser", action="store_true", help="keep a headless browser attached to the broadway display")
ap.add_argument("--out", default=None)
ap.add_argument("--max-minutes", type=float, default=0)
A = ap.parse_args()
FAM = A.family
random.seed(A.seed)
OUT = Path(A.out or f"/home/andreas/.claude/jobs/f2b419af/tmp/agent-fuzz/run-{FAM}-s{A.seed}-d{A.display}")
shutil.rmtree(OUT, ignore_errors=True); OUT.mkdir(parents=True)
T0 = time.time()
def log(*a):
    print(f"{time.time()-T0:7.1f}s", *a, flush=True)

NET = "DALnet"
R = random.Random(A.seed)
chatters = [f"chat{i}" for i in range(8)]
irc = FakeIrcd(log_path=str(OUT / "irc.jsonl"))
net = irc.add_network(NET, [("127.0.0.1", 0, False)], channels=[
    {"name": "#busy", "topic": "busy", "members": ["@smokebot", "livet", *chatters]},
    {"name": "#quiet", "topic": "quiet", "members": ["bob"]},
])
irc.start()
port = net.ports[0]
PARTNER = "livet"

# ---- content generators -------------------------------------------------------
WORDS = "blah foo lorem ipsum dolor sit amet nattens hej tjena kul idag \u00e5\u00e4\u00f6 server channel".split()
EMOJI = ["\U0001F600", "\U0001F44D", "\u2764\ufe0f", "\U0001F9D1\u200d\U0001F4BB", "\U0001F1F8\U0001F1EA", "\u2705", "\U0001F525"]
def junk(kind=None, long=False):
    kind = kind or R.choice(["plain", "plain", "long", "emoji", "color", "url", "mix"])
    n = R.randint(40, 260) if (long or kind == "long") else R.randint(1, 18)
    t = " ".join(R.choice(WORDS) for _ in range(n))
    if kind == "emoji": t += " " + "".join(R.choice(EMOJI) for _ in range(R.randint(1, 6)))
    if kind == "color": t = f"\x0304{t[:30]}\x03 \x02bold\x02 \x0312,01{t[30:60]}\x0f {t[60:]}"
    if kind == "url": t += " https://example.com/" + "x" * R.randint(5, 80) + "?q=1"
    if kind == "mix": t = f"\x0303{t[:20]}\x03 {R.choice(EMOJI)} https://a.b/{R.randint(1,99999)} \x1ditalic\x1d {t[20:]}"
    return t[:430]

def prefill(n):
    """n channel lines into #busy, as fast as the fake server can."""
    for i in range(n):
        net.user_msg(R.choice(chatters), "#busy", f"pre{i} " + junk())

# ---- pre-attach history (comes through the bouncer replay) --------------------
core_sb = Sandbox("zchat-fuzz-core-")
BACKLOG = 1000
core_cfg = config_toml(identity={"nick": "zq", "username": "zqu"}, networks=[{
    "name": NET, "autoconnect": True, "auto_reconnect": True, "autojoin_delay_secs": 0,
    "autojoin": ["#busy", "#quiet"], "flood_burst": 50, "flood_interval_ms": 10,
    "servers": [{"host": "127.0.0.1", "port": port, "tls": False}]}])
core = CoreProcess(core_sb, core_cfg).start()
net.wait_registered(timeout=15)
net.wait_sent(r"^JOIN .*#busy", timeout=10)
import datetime
def ts(days_ago, sec):
    d = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(days=days_ago, seconds=-sec)
    return d.strftime("%Y-%m-%dT%H:%M:%S.000Z")
yday = A.family in ("backlog", "mixed", "big")
for i in range(8):
    tg = {"time": ts(1, -3600 + i * 60)} if yday else None
    net.user_msg(PARTNER, "zq", f"old pm {i} from {PARTNER} (yesterday)" if yday else f"old pm {i}", tags=tg)
    if i % 3 == 0:
        net.user_msg("zq", PARTNER, "x") if False else None
if A.family in ("backlog", "big", "mixed"):
    prefill(R.choice([1200, 2500]))
for i in range(5):
    net.user_msg(PARTNER, "zq", f"pre-attach pm {i}")
    net.user_msg(R.choice(chatters), "#busy", f"old chatter {i}")
time.sleep(1.0)

# ---- fake ssh ------------------------------------------------------------------
bindir = OUT / "bin"; bindir.mkdir()
core_env = core_sb.env()
envs = " ".join(f"{k}={v}" for k, v in core_env.items() if k in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR", "XDG_CACHE_HOME"))
(bindir / "ssh").write_text(f"""#!/bin/bash
while [ $# -gt 0 ] && [ "$1" != "--" ]; do shift; done
shift 2
exec env {envs} sh -c "$*"
""")
(bindir / "ssh").chmod(0o755)
core_bin = REPO / "target/debug/zchat-core"

# ---- client ----------------------------------------------------------------------
sb = Path(Sandbox("zchat-fuzz-client-").root)
for d in ("home", "config/zchat", "data", "cache", "runtime", "scripts", "logs"):
    (sb / d).mkdir(parents=True, exist_ok=True)
os.chmod(sb / "runtime", 0o700)
shutil.copy(REPO / "tools/smoke/smoke_script.rb", sb / "scripts" / "smoke.rb")
USER_SCRIPTS = A.family in ("scripts", "mixed")
if USER_SCRIPTS:
    for s in ("ai.rb", "dalnet.rb"):
        shutil.copy(Path.home() / ".local/share/zchat/scripts" / s, sb / "scripts" / s)
W, H = A.size.split("x")
(sb / "config/zchat/config.toml").write_text(f"""[identity]
nick = "zq"
username = "zqu"
[appearance]
theme = "dark"
[interface]
remember_window_size = true
window_width = {W}
window_height = {H}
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
backlog_lines = {BACKLOG}
setup_hint = false
""")
env = dict(os.environ)
for k in ("WAYLAND_DISPLAY", "DISPLAY", "WAYLAND_SOCKET", "HYPRLAND_INSTANCE_SIGNATURE", "DBUS_SESSION_BUS_ADDRESS"):
    env.pop(k, None)
disp = A.display
assert 90 <= disp <= 98
import socket
for _try in range(40):
    s_ = socket.socket()
    try: s_.bind(("127.0.0.1", 8080 + disp)); s_.close(); break
    except OSError: s_.close(); time.sleep(3)
else:
    core.stop(); irc.stop(); raise SystemExit(f"display {disp} busy")
env.update({"HOME": str(sb / "home"), "XDG_CONFIG_HOME": str(sb / "config"), "XDG_DATA_HOME": str(sb / "data"),
            "XDG_CACHE_HOME": str(sb / "cache"), "XDG_RUNTIME_DIR": str(sb / "runtime"),
            "GDK_BACKEND": "broadway", "BROADWAY_DISPLAY": f":{disp}", "RUST_LOG": "info",
            "GDK_DEBUG": "no-portals", "GTK_A11Y": "none", "NO_AT_BRIDGE": "1", "GSETTINGS_BACKEND": "memory",
            "PATH": f"{bindir}:/usr/bin:/bin", "ZCHAT_DBG_VIEW": "1"})
bwd = subprocess.Popen([shutil.which("gtk4-broadwayd"), f":{disp}"], env=env, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, start_new_session=True)
time.sleep(1.0)
buscfg = sb / "bus.conf"; buscfg.write_text(smoke.PRIVATE_BUS_CONF)
errp = OUT / "client.stderr.log"
client = subprocess.Popen(["dbus-run-session", f"--config-file={buscfg}", "--", str(REPO / "target/debug/zchat")],
                          env=env, stdin=subprocess.DEVNULL, stdout=open(errp, "wb"), stderr=subprocess.STDOUT,
                          start_new_session=True)
browser = None
def start_browser():
    global browser
    b = smoke.find_browser()
    if not b: log("no browser"); return
    prof = Path(subprocess.check_output(["mktemp", "-d", "/home/andreas/.claude/jobs/f2b419af/tmp/agent-fuzz/br-XXXX"], text=True).strip())
    browser = subprocess.Popen([b, "--headless=new", "--disable-gpu", "--no-first-run", f"--user-data-dir={prof}",
                                f"--window-size={W},{H}", f"http://127.0.0.1:{8080+disp}/"],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
if A.browser: start_browser()

def stderr(): return errp.read_text(errors="replace")
seq = 0
def ctl(cmd, settle=0.3, timeout=20):
    global seq
    seq += 1
    m = net.mark()
    net.user_msg("smokebot", "#busy", f"!smoke {seq} {cmd}")
    net.wait_sent(rf"^NOTICE smokebot :ack {seq} ", timeout=timeout, since=m)
    time.sleep(settle)
def rb(code, settle=0.2): ctl("rb:" + code, settle)
def pm(text, nick=PARTNER, cmd="PRIVMSG"): net.user_msg(nick, "zq", text, command=cmd)

def wait_ready(limit=90):
    end = time.time() + limit
    while True:
        try:
            ctl("rb::ready", 0.5, timeout=6); return
        except AssertionError:
            if time.time() > end or client.poll() is not None:
                raise

stats = {"rounds": 0, "bad": 0, "noview": 0}
def cleanup():
    for p in (client, bwd, browser):
        if p is None: continue
        try: os.killpg(p.pid, 9)
        except Exception: pass
    try: core.stop()
    except Exception: pass
    irc.stop()

try:
    deadline = time.time() + 90
    while True:
        try:
            ctl("rb::ready", 0.5); break
        except AssertionError:
            if time.time() > deadline or client.poll() is not None:
                raise SystemExit("client never answered\n" + stderr()[-3000:])
    log("attached; scripting works", FAM)
    if A.family in ("big", "mixed", "scripts", "backlog"):
        prefill(R.choice([5200, 6000]))
        ctl("rb::sync", 1.0, timeout=60)
    time.sleep(2)
    ctl(f"/buffer {PARTNER}", 1.0)
    base = stderr()
    qkeys = set(re.findall(r"ensure_buffer NEW (\S+)", base))
    log("buffers:", sorted(qkeys))
    QK = None
    for k in qkeys:
        if k.endswith(":" + PARTNER): QK = k
    QK = QK or f"1:{PARTNER}"

    def view(key, since, tag="after1200"):
        ms = re.findall(rf"DBGVIEW \S+ {tag} {re.escape(key)} lines=(\d+) top=(\d+) bot=(\d+) val=(\S+) upper=(\S+) page=(\S+)", stderr()[since:])
        return ms[-1] if ms else None

    prev = {}
    extra_queries = [f"bob{i}" for i in range(12)]
    def partner_nick():
        return R.choice([PARTNER, PARTNER, PARTNER, PARTNER.capitalize()]) if FAM in ("multiq", "mixed") else PARTNER

    def switch_cmd(target):
        m = R.random()
        if m < 0.6: return f"/buffer {target}"
        if m < 0.8: return f"/query {target}" if not target.startswith(("#", "status")) else f"/buffer {target}"
        return f"/buf {target}"

    def away_step():
        away = R.choice(["#busy", "#busy", "#quiet", "status", "dalnet" if USER_SCRIPTS else "#busy"] + (extra_queries[:3] if FAM in ("multiq", "mixed", "switch") else []))
        ctl(switch_cmd(away), R.choice([0.0, 0.05, 0.3, 1.0]))
        return away

    def traffic(nmax):
        for i in range(R.randint(0, nmax)):
            c = R.random()
            if c < 0.55:
                net.user_msg(R.choice(chatters), "#busy", f"chatter {i} " + junk())
            elif c < 0.62:
                net.user_ctcp(R.choice(chatters), "#busy", "ACTION " + junk("plain")) if hasattr(net, "user_ctcp") else None
            elif c < 0.68:
                net.user_msg(R.choice(chatters), "#busy", f"zq: highlight {junk('plain')}")
            elif c < 0.75:
                net.user_msg(PARTNER, "#busy", f"{PARTNER} in channel {i} " + junk())
            elif c < 0.9:
                pn = partner_nick()
                k = R.random()
                if k < 0.7: pm(f"pm while away {i} " + junk(), pn)
                elif k < 0.8: net.user_ctcp(pn, "zq", "ACTION " + junk("plain"))
                elif k < 0.9: pm(f"notice {i} " + junk("plain"), pn, "NOTICE")
                else: pm(junk("long"), pn)
            elif FAM in ("multiq", "mixed", "switch"):
                pm(f"hi from other {i} " + junk("plain"), R.choice(extra_queries))
            if R.random() < 0.2:
                time.sleep(R.choice([0.01, 0.05, 0.2]))

    T_END = time.time() + A.max_minutes * 60 if A.max_minutes else None
    def one_round(r, mark, steps):
        ctl(switch_cmd(PARTNER), R.choice([0.1, 0.3, 0.8])); steps.append("enter")
        for i in range(R.randint(1, 4)):
            ctl(f"/msg {PARTNER} round {r} my line {i} " + junk("plain"), R.choice([0.05, 0.2]))
            if R.random() < 0.4: pm(f"round {r} reply {i} " + junk("plain"), partner_nick())
            if R.random() < 0.1: ctl("/me waves", 0.1)
        if USER_SCRIPTS and R.random() < 0.5:
            rb(f'Zchat.popup("answer #{r}\\nline two", title: "AI", id: "ai:{NET}:{PARTNER}", buffer: "{PARTNER}", network: "{NET}")', 0.2); steps.append("popup-in-query")
        if FAM == "idle" or (FAM == "mixed" and R.random() < 0.05):
            g = R.choice([5, 20, 70, 130]) if FAM == "idle" else 5
            steps.append(f"idle{g}"); time.sleep(g)
        away = away_step(); steps.append("away:" + away)
        if USER_SCRIPTS and R.random() < 0.5:
            rb(f'Zchat.popup("elsewhere {r}", title: "AI", id: "ai:{NET}:x{r%3}", buffer: "{away}", network: "{NET}")', 0.1); steps.append("popup-away")
        if USER_SCRIPTS and R.random() < 0.3:
            net.user_msg("NickServ", "zq", "services notice " + junk("plain"), command="NOTICE")
        if FAM in ("switch", "mixed") and R.random() < 0.5:
            # same main-loop iteration: switches interleaved with prints
            seqs = [R.choice(["#busy", PARTNER, "#quiet", "status", extra_queries[0]]) for _ in range(R.randint(2, 6))]
            body = ";".join(f'Zchat.exec("/buffer {b}");Zchat.print("line #{r}", buffer: "{PARTNER}", network: "{NET}")' if R.random() < 0.4 else f'Zchat.exec("/buffer {b}")' for b in seqs)
            rb(body, 0.2); steps.append("burst:" + ",".join(seqs))
        traffic(R.choice([5, 40, 150]) if FAM in ("big", "mixed") else 40)
        for i in range(R.randint(1, 4)):
            pm(f"round {r} pm while away tail {i} " + junk("plain"), partner_nick())
            time.sleep(R.choice([0.0, 0.05, 0.3]))
        if FAM in ("reattach", "mixed") and R.random() < (0.6 if FAM == "reattach" else 0.08):
            kids = [p for p in smoke.descendants(client.pid) if True]
            killed = 0
            for p in kids:
                try:
                    cmd = Path(f"/proc/{p}/cmdline").read_bytes().replace(b"\0", b" ").decode()
                except Exception: continue
                if "zchat-core" in cmd and "attach" in cmd:
                    os.kill(p, 15); killed += 1
            steps.append(f"reattach-kill{killed}"); time.sleep(R.choice([0.2, 1.0, 3.0]))
            wait_ready(); prev.clear()
            if R.random() < 0.5:
                pm(f"during reattach {r}", partner_nick())
        if FAM in ("switch", "mixed") and R.random() < 0.3:
            rb(f'Zchat.exec("/buffer {PARTNER}");Zchat.exec("/buffer #busy");Zchat.exec("/buffer {PARTNER}")', 0.0); steps.append("quick-back-forth")
        ctl(switch_cmd(PARTNER), 1.6); steps.append("back")
        if USER_SCRIPTS and R.random() < 0.4:
            rb(f'Zchat.popup_close("ai:{NET}:{PARTNER}")', 0.3)
        res = view(QK, mark)
        stats["rounds"] += 1
        if not res:
            stats["noview"] += 1
            log(f"round {r}: no DBGVIEW for {QK}; steps={steps}")
            return
        lines, top, bot, val, upper, page = int(res[0]), int(res[1]), int(res[2]), float(res[3]), float(res[4]), float(res[5])
        ok_end = bot >= lines - 1
        ok_top = upper > page + 1 or top == 0
        shrank = QK in prev and lines < prev[QK]
        # a few lines must always be on screen when there are many
        mx = max(0.0, upper - page)
        ok_vis = abs(val - mx) <= 25  # scrolled exactly to the end
        status = "OK" if ok_end and ok_top and not shrank and ok_vis else "BAD"
        # also the 300ms view (informational)
        r3 = view(QK, mark, "after300")
        if r % 10 == 0 or status == "BAD":
            log(f"round {r}: {' '.join(steps)} lines={lines} top={top} bot={bot} val={val:.0f} upper={upper:.0f} page={page:.0f} {status}")
        if status == "BAD":
            stats["bad"] += 1
            d = OUT / f"bad-round-{r}"; d.mkdir()
            (d / "stderr-since-round.log").write_text(stderr()[mark:])
            (d / "steps.txt").write_text(f"{steps}\nview={res}\nview300={r3}\nprev={prev.get(QK)}\n")
            shutil.copy(OUT / "irc.jsonl", d / "irc.jsonl")
            log("  BAD saved to", d)
        prev[QK] = lines
        # clear shrink baseline if scrollback trim logic could legitimately shrink
        if "trim " in stderr()[mark:] or "/clear" in stderr()[mark:]:
            prev.pop(QK, None)
        if r % 25 == 0:
            (OUT / "stats.json").write_text(json.dumps(stats))

    for r in range(1, A.rounds + 1):
        if T_END and time.time() > T_END: break
        if client.poll() is not None:
            log("CLIENT DIED"); (OUT / "client-died.log").write_text(stderr()[-20000:]); break
        mark = len(stderr())
        steps = []
        try:
          one_round(r, mark, steps)
        except AssertionError as e:
            stats["err"] = stats.get("err", 0) + 1
            log(f"round {r}: control error {str(e)[:120]!r}; steps={steps}; recovering")
            try: wait_ready(60); prev.clear()
            except AssertionError:
                log("unrecoverable"); (OUT / "client-tail.log").write_text(stderr()[-20000:]); break
    log("done", stats)
    (OUT / "stats.json").write_text(json.dumps(stats))
finally:
    (OUT / "stats.json").write_text(json.dumps(stats))
    cleanup()
