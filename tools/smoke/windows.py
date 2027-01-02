#!/usr/bin/env python3
"""Test the Windows installer and the installed client on a throwaway machine.

    python tools/smoke/windows.py zchat-<ver>-windows-x64-setup.exe --out DIR

Silently installs zchat with its prerequisites, runs it against fakeircd
(driven by smoke_script.rb, like tools/smoke/smoke.py), and uninstalls it.
It writes to the real user profile, so it only runs on CI or with
ZCHAT_SMOKE_THROWAWAY=1. Needs pillow for the screenshots.
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from smoke import CHANNELS, HL_TEST, SCRIPT, WARN_RX, FakeIrcd, free_port, zchat_config  # noqa: E402

APP = Path(os.environ.get("LOCALAPPDATA", "")) / "Programs" / "zchat"
CONFIG = Path(os.environ.get("APPDATA", "")) / "zchat" / "config.toml"
TRAY = "zchat-tray"


class Failed(Exception):
    pass


def check(ok, what):
    print(("ok    " if ok else "FAIL  ") + what, flush=True)
    if not ok:
        raise Failed(what)


def until(f, timeout=15.0):
    end = time.time() + timeout
    while time.time() < end:
        v = f()
        if v:
            return v
        time.sleep(0.2)
    return f()


def find_window(cls=None, title=None):
    return ctypes.windll.user32.FindWindowW(cls, title)


def close_windows(pid):
    """Ask every visible window of the process to close, like its X button."""
    user32 = ctypes.windll.user32
    proto = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)

    def each(hwnd, _):
        owner = ctypes.c_ulong()
        user32.GetWindowThreadProcessId(ctypes.c_void_p(hwnd), ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(ctypes.c_void_p(hwnd)):
            user32.PostMessageW(ctypes.c_void_p(hwnd), 0x10, 0, 0)  # WM_CLOSE
        return True

    user32.EnumWindows(proto(each), None)


def shot(out: Path, name: str):
    from PIL import ImageGrab
    time.sleep(1)
    ImageGrab.grab().save(out / f"{name}.png")


def install(setup: Path, out: Path):
    r = subprocess.run([str(setup), "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/PREREQS=ruby,ssh",
                        f"/LOG={out / 'install.log'}"], timeout=600)
    check(r.returncode == 0, f"installer exits with 0 (got {r.returncode})")
    check((APP / "bin" / "zchat.exe").is_file(), f"zchat is in {APP}")
    rubies = list(Path("C:/").glob("Ruby3*/bin/ruby.exe"))
    check(rubies, f"the installer got Ruby: {rubies}")


def drive(out: Path, sb: Path):
    for d in ("scripts", "logs", "dl"):
        (sb / d).mkdir()
    shutil.copy(SCRIPT, sb / "scripts" / "smoke.rb")
    irc = FakeIrcd(log_path=str(sb / "irc.jsonl"))
    alpha = irc.add_network("alpha", [("127.0.0.1", 0, False)], channels=CHANNELS)
    beta = irc.add_network("beta", [("127.0.0.1", 0, False)], channels=[])
    irc.start()
    CONFIG.parent.mkdir(parents=True, exist_ok=True)
    over = {"behavior": {"tray_icon": True, "notify_on_highlight": True}, "core": {"setup_hint": False}}
    CONFIG.write_text(zchat_config(sb, alpha.ports[0], beta.ports[0], "127.0.0.1", over, free_port()),
                      encoding="utf-8")
    exe = str(APP / "bin" / "zchat.exe")
    err = open(out / "stderr.log", "wb")
    p = subprocess.Popen([exe], stdin=subprocess.DEVNULL, stdout=err, stderr=err)
    seq = 0

    def cmd(line, settle=0.5):
        nonlocal seq
        seq += 1
        m = alpha.mark()
        alpha.user_msg("smokebot", "#test", f"!smoke {seq} {line}")
        ack = alpha.wait_sent(rf"^NOTICE smokebot :ack {seq} ", timeout=10, since=m)
        time.sleep(settle)
        return ack.split(f"ack {seq} ", 1)[1]

    try:
        alpha.wait_registered(timeout=60)
        alpha.wait_sent(r"^JOIN .*#test", timeout=15)
        check(True, "zchat starts and joins a channel")
        time.sleep(3)
        shot(out, "started")
        got = cmd("rb:[RUBY_VERSION, RUBY_PLATFORM]")
        check("mingw" in got, f"scripts run in the installed Ruby: {got}")
        cmd("/buffer #test")
        alpha.user_msg("alice", "#test", "hello zq! ✨ åäö 🦀 https://example.org")
        alpha.user_msg("bob", "#test", "\x02bold\x02 \x0304red\x03 \x1ditalic\x1d")
        shot(out, "channel")
        check(find_window(TRAY), "the tray icon's window exists")

        # A mention while another window has the focus, then back: the same as
        # smoke.py's mention-refocus, and a second launch must not open a
        # second zchat.
        check(cmd("rb:" + HL_TEST) == "[true, 0]", "no highlight yet")
        cmd("/dcc", 1.5)
        alpha.user_msg("carol", "#test", "zq: are you there?")
        time.sleep(1)
        shot(out, "mentioned")
        check(cmd("rb:" + HL_TEST) == "[true, 1]", "a mention marks the buffer")
        second = subprocess.Popen([exe], stdin=subprocess.DEVNULL, stdout=err, stderr=err)
        try:
            code = second.wait(timeout=20)
        except subprocess.TimeoutExpired:
            second.kill()
            code = None
        check(code == 0, f"a second launch hands over to the first (exit {code})")
        check(len(alpha.registered_clients()) == 1, "still one connection")
        check(until(lambda: cmd("rb:" + HL_TEST) == "[true, 0]"), "coming back clears the mark")

        cmd("/prefs notifications", 1.5)
        shot(out, "preferences")
        cmd("/scripts", 1.5)
        shot(out, "scripts")

        # Names Windows can't store.
        alpha.user_msg("con", "zq", "hi from a device name")
        check(until(lambda: list((sb / "logs").rglob("_con.log"))), "a nick named like a device is logged")
        check(list((sb / "logs").rglob("#test.log")), "the channel is logged")

        close_windows(p.pid)
        check(until(lambda: p.poll() is not None, 20), "closing the window ends zchat")
        check(p.returncode == 0, f"with exit code 0 (got {p.returncode})")
        check(not find_window(TRAY), "and takes its tray icon along")
    except AssertionError as e:
        shot(out, "failure")
        raise Failed(str(e)[:3000]) from e
    except Failed:
        shot(out, "failure")
        raise
    finally:
        if p.poll() is None:
            p.kill()
            p.wait()
        err.close()
        irc.stop()
        (out / "irc.jsonl").write_bytes((sb / "irc.jsonl").read_bytes())
    text = (out / "stderr.log").read_text(encoding="utf-8", errors="replace")
    bad = [line for line in text.splitlines() if WARN_RX.search(line)]
    print("\n".join(["stderr warnings:", *bad[:40]]) if bad else "ok    no warnings on stderr")
    check(not any("panicked" in line or "CRITICAL" in line for line in bad), "no panics or criticals")


def uninstall():
    subprocess.run([str(APP / "unins000.exe"), "/VERYSILENT", "/SUPPRESSMSGBOXES"], timeout=120)
    check(until(lambda: not (APP / "bin").exists(), 30), "uninstalling removes the program")
    check(CONFIG.is_file(), "and keeps the settings")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("setup", type=Path)
    ap.add_argument("--out", type=Path, default=Path("smoke-out"))
    a = ap.parse_args()
    sys.stdout.reconfigure(encoding="utf-8")
    if not (os.environ.get("CI") or os.environ.get("ZCHAT_SMOKE_THROWAWAY")):
        sys.exit("windows.py: this changes the user's real settings; only for throwaway machines (see --help)")
    a.out.mkdir(parents=True, exist_ok=True)
    out = a.out.resolve()
    sb = Path(tempfile.mkdtemp(prefix="zchat-smoke-"))
    try:
        install(a.setup.resolve(), out)
        drive(out, sb)
        uninstall()
    except Failed as e:
        print(json.dumps({"status": "fail", "why": str(e)}))
        return 1
    print(json.dumps({"status": "ok"}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
