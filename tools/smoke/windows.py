#!/usr/bin/env python3
"""Test the Windows installer and the installed client on a throwaway machine.

    python tools/smoke/windows.py zchat-<ver>-windows-x64-setup.exe --out DIR

Silently installs zchat with its prerequisites, runs it against fakeircd
(driven by smoke_script.rb, like tools/smoke/smoke.py), and uninstalls it.
It writes to the real user profile, so it only runs on CI or with
ZCHAT_SMOKE_THROWAWAY=1. Needs pillow (screenshots) and asyncssh (a server to log in to).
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
SSH = Path(r"C:\Windows\System32\OpenSSH\ssh.exe")


POWERSHELL = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
CONTROL_BALLOON = """Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$n = New-Object System.Windows.Forms.NotifyIcon
$n.Icon = [System.Drawing.SystemIcons]::Information; $n.Visible = $true
$n.ShowBalloonTip(5000, 'Control', 'Not from zchat', 'Info')
$end = (Get-Date).AddSeconds(8)
while ((Get-Date) -lt $end) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 50 }
$n.Dispose()"""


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


def window_texts():
    """The texts of all visible windows and their controls."""
    user32 = ctypes.windll.user32
    proto = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
    texts = []

    def each(hwnd, _):
        h = ctypes.c_void_p(hwnd)
        if user32.IsWindowVisible(h):
            buf = ctypes.create_unicode_buffer(512)
            user32.GetWindowTextW(h, buf, 512)
            texts.append(buf.value)
            user32.EnumChildWindows(h, cb, None)
        return True

    cb = proto(each)
    user32.EnumWindows(cb, None)
    return texts


def key(*codes):
    """Press keys together, e.g. Alt+A."""
    for c in codes:
        ctypes.windll.user32.keybd_event(c, 0, 0, 0)
    for c in reversed(codes):
        ctypes.windll.user32.keybd_event(c, 0, 2, 0)


def wizard(setup: Path, out: Path):
    """Walk the visible installer to its question about Ruby and OpenSSH, then cancel."""
    p = subprocess.Popen([str(setup), "/CURRENTUSER"])
    try:
        check(until(lambda: "License Agreement" in window_texts(), 30), "the installer shows the license")
        time.sleep(1)
        key(0x12, ord("A"))  # Alt+A: accept
        page = "Additional Software"
        for _ in range(5):
            if page in window_texts():
                break
            key(0x0D)
            time.sleep(1.5)
        shot(out, "installer-question")
        check(page in window_texts(), "and asks about additional software")
        key(0x0D)
        time.sleep(1.5)
        shot(out, "installer-ready")
    finally:
        subprocess.run(["taskkill", "/F", "/T", "/PID", str(p.pid)], capture_output=True)
        time.sleep(1)


def install(setup: Path, out: Path):
    start = time.time()
    p = subprocess.Popen([str(setup), "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/PREREQS=ruby,ssh",
                          f"/LOG={out / 'install.log'}"])
    try:
        code = p.wait(timeout=1500)  # Windows can take many minutes to add OpenSSH
    except subprocess.TimeoutExpired:
        shot(out, "install-stuck")
        subprocess.run([POWERSHELL, "-NoProfile", "-Command",
                        "Get-CimInstance Win32_Process | Sort-Object CreationDate | Select-Object -Last 25 | "
                        "Format-List ProcessId, ParentProcessId, CreationDate, CommandLine; "
                        "Get-Content C:\\Windows\\Logs\\DISM\\dism.log -Tail 40"], timeout=60)
        subprocess.run(["taskkill", "/F", "/T", "/PID", str(p.pid)], capture_output=True)
        raise Failed("the installer did not finish") from None
    check(code == 0, f"installer exits with 0 (got {code}) after {time.time() - start:.0f} s")
    check((APP / "bin" / "zchat.exe").is_file(), f"zchat is in {APP}")
    rubies = list(Path("C:/").glob("Ruby3*/bin/ruby.exe"))
    check(rubies, f"the installer got Ruby: {rubies}")
    check(SSH.is_file(), "the installer added the OpenSSH Client")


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

        # By eye: a balloon, and what this desktop does with anyone's balloon.
        subprocess.run([POWERSHELL, "-NoProfile", "-Command",
                        "Get-Service Wpn* | Set-Service -StartupType Automatic; Get-Service Wpn* | Start-Service; "
                        "Get-Service Wpn* | Format-Table Name, Status, StartType; "
                        "Get-ItemProperty HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\PushNotifications, "
                        "HKCU:\\Software\\Policies\\Microsoft\\Windows\\Explorer, "
                        "HKLM:\\Software\\Policies\\Microsoft\\Windows\\Explorer -ErrorAction SilentlyContinue"],
                       timeout=60)
        # The runners have "do not disturb" on; its button has the focus when
        # the notification center opens.
        key(0x5B, ord("N"))
        time.sleep(3)
        key(0x20)
        time.sleep(1)
        shot(out, "do-not-disturb")
        key(0x1B)
        time.sleep(1)
        cmd("rb:Zchat.notify('Balloon title', 'from a script åäö'); :ok", 0)
        shot(out, "balloon-1")
        time.sleep(2)
        shot(out, "balloon-2")
        subprocess.Popen([POWERSHELL, "-NoProfile", "-Command", CONTROL_BALLOON], creationflags=0x08000000)
        time.sleep(4)
        shot(out, "balloon-control")
        key(0x5B, ord("N"))
        time.sleep(3)
        shot(out, "notification-center")
        key(0x1B)
        time.sleep(1)

        cmd("/prefs notifications", 1.5)
        shot(out, "preferences")
        cmd("/scripts", 1.5)
        shot(out, "scripts")

        # Names Windows can't store.
        alpha.user_msg("con", "zq", "hi from a device name")
        check(until(lambda: list((sb / "logs").rglob("_con.log"))), "a nick named like a device is logged")
        check(list((sb / "logs").rglob("#test.log")), "the channel is logged")


        def closed():
            close_windows(p.pid)  # an open dialog closes first
            time.sleep(0.5)
            return p.poll() is not None
        check(until(closed, 20), "closing the window ends zchat")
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


def save_password(target: str, password: str):
    """Put it where zchat's "save password" does (src/windows/keyring.rs)."""
    class Credential(ctypes.Structure):
        _fields_ = [("Flags", ctypes.c_ulong), ("Type", ctypes.c_ulong), ("TargetName", ctypes.c_wchar_p),
                    ("Comment", ctypes.c_wchar_p), ("LastWritten", ctypes.c_ulonglong),
                    ("BlobSize", ctypes.c_ulong), ("Blob", ctypes.c_char_p), ("Persist", ctypes.c_ulong),
                    ("AttributeCount", ctypes.c_ulong), ("Attributes", ctypes.c_void_p),
                    ("TargetAlias", ctypes.c_wchar_p), ("UserName", ctypes.c_wchar_p)]
    blob = password.encode()
    c = Credential(Type=1, TargetName=f"zchat-core:{target}", BlobSize=len(blob), Blob=blob, Persist=1,
                   UserName=target)
    check(ctypes.windll.advapi32.CredWriteW(ctypes.byref(c), 0), "a password is in the Credential Manager")


def bouncer(setup: Path, out: Path, sb: Path):
    """Bouncer mode: zchat starts ssh.exe, which asks zchat for the password."""
    import asyncio
    import threading

    import asyncssh
    password = "pä ss\"word"
    seen = {"passwords": [], "commands": [], "hello": []}

    class Server(asyncssh.SSHServer):
        def begin_auth(self, username):
            return True

        def password_auth_supported(self):
            return True

        def validate_password(self, username, pw):
            seen["passwords"].append((username, pw))
            return pw == password

    async def session(process):
        seen["commands"].append(process.command)
        seen["hello"].append(await process.stdin.readline())
        process.exit(0)

    key_ = asyncssh.generate_private_key("ssh-ed25519")
    loop = asyncio.new_event_loop()
    threading.Thread(target=loop.run_forever, daemon=True).start()

    async def listen():
        return await asyncssh.create_server(Server, "127.0.0.1", 0, server_host_keys=[key_],
                                            process_factory=session)

    server = asyncio.run_coroutine_threadsafe(listen(), loop).result(20)
    port = server.sockets[0].getsockname()[1]
    known = Path.home() / ".ssh" / "known_hosts"
    known.parent.mkdir(exist_ok=True)
    with known.open("a", encoding="ascii") as f:
        f.write(f"[127.0.0.1]:{port} {key_.export_public_key().decode().strip()}\n")
    save_password(f"me@127.0.0.1:{port}", password)
    over = {"core": {"enabled": True, "host": "127.0.0.1", "port": port, "user": "me", "auth": "password",
                     "save_password": True}}
    CONFIG.write_text(zchat_config(sb, 1, 1, "127.0.0.1", over, 0), encoding="utf-8")
    with open(out / "bouncer.stderr.log", "wb") as err:
        p = subprocess.Popen([str(APP / "bin" / "zchat.exe")], stdin=subprocess.DEVNULL, stdout=err, stderr=err)
        try:
            until(lambda: seen["hello"], 40)
            shot(out, "bouncer")
            code = update(setup, out)
            check(code != 0 and p.poll() is None, f"an update doesn't touch a running zchat (exit {code})")
            remove(out)
            time.sleep(5)
            check((APP / "bin" / "zchat.exe").is_file() and p.poll() is None, "nor does an uninstall")
        finally:
            p.kill()
            p.wait()
    print(seen)
    check(seen["passwords"][:1] == [("me", password)], "ssh got the saved password through zchat")
    check(seen["commands"] and "zchat-core" in seen["commands"][0], "and ran the core's attach command")
    check('"hello"' in "".join(seen["hello"]).lower(), "and zchat's greeting reached it")


def app_processes():
    """What runs from the program's folder."""
    return subprocess.run([POWERSHELL, "-NoProfile", "-Command",
                           f"Get-CimInstance Win32_Process | Where-Object ExecutablePath -Like '{APP}\\*' | "
                           "ForEach-Object { \"$($_.ProcessId) $($_.CommandLine)\" }"],
                          capture_output=True, text=True, timeout=60).stdout.strip()


def update(setup: Path, out: Path) -> int:
    return subprocess.run([str(setup), "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART",
                           f"/LOG={out / 'update.log'}"], timeout=300).returncode


def remove(out: Path):
    subprocess.run([str(APP / "unins000.exe"), "/VERYSILENT", "/SUPPRESSMSGBOXES", f"/LOG={out / 'uninstall.log'}"],
                   timeout=120)


def uninstall(out: Path):
    subprocess.Popen([str(APP / "bin" / "gdbus.exe"), "_win32_run_session_bus"], creationflags=0x08000000)
    time.sleep(1)
    print("running before the uninstall:", app_processes() or "nothing")
    remove(out)
    gone = until(lambda: not (APP / "bin").exists(), 30)
    if not gone:
        print("left behind:", *[str(f.relative_to(APP)) for f in APP.rglob("*")][:40], sep="\n  ")
        print("still running:", app_processes() or "nothing")
    check(gone, "uninstalling removes the program")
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
        wizard(a.setup.resolve(), out)
        install(a.setup.resolve(), out)
        drive(out, sb)
        bouncer(a.setup.resolve(), out, sb)
        print("still running:", app_processes() or "nothing")
        code = update(a.setup.resolve(), out)
        check(code == 0, f"an update right after closing zchat works (exit {code})")
        uninstall(out)
    except Failed as e:
        print(json.dumps({"status": "fail", "why": str(e)}))
        return 1
    print(json.dumps({"status": "ok"}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
