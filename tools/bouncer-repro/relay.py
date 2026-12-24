#!/usr/bin/env python3
"""Link relay: relay.py CTLDIR -- cmd...   Runs cmd, forwards stdio. Files in CTLDIR:
 stall_down  -> stop forwarding core->client while present
 stall_up    -> stop forwarding client->core while present
 rate        -> bytes/sec cap on core->client (content of file)
"""
import os, subprocess, sys, threading, time
ctl = sys.argv[1]; cmd = sys.argv[sys.argv.index("--")+1:]
open(os.path.join(ctl, "link.pid"), "w").write(str(os.getpid()))
p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
def has(n): return os.path.exists(os.path.join(ctl, n))
def down():
    while True:
        while has("stall_down"): time.sleep(0.1)
        try: r = int(open(os.path.join(ctl, "rate")).read())
        except Exception: r = 0
        d = os.read(p.stdout.fileno(), 4096 if not r else max(1, r // 20))
        if not d: break
        os.write(1, d)
        if r: time.sleep(len(d) / r)
    os._exit(0)
def up():
    while True:
        while has("stall_up"): time.sleep(0.1)
        d = os.read(0, 4096)
        if not d: break
        p.stdin.write(d); p.stdin.flush()
    p.stdin.close()
threading.Thread(target=down, daemon=True).start()
up()
p.wait()
