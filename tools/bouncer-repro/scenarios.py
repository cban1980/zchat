"""Scenarios: python3 tools/bouncer-repro/scenarios.py s2 1100 | s3 | s4 30 True | s5 3000 switch | s6 | s7 12
Each prints the query buffer after one or more re-attaches and whether every line is there exactly once."""
import os, sys, time, re
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from lab import *  # noqa

def prep(L, tag):
    """Query with some lines of both sides, then away in #quiet."""
    L.ctl("/buffer alice", 0.5)
    for i in range(4):
        L.ctl(f"/msg alice {tag}-mine {i}", 0.1); L.pm(f"{tag}-her {i}")
    time.sleep(0.5)
    L.ctl("/buffer #quiet", 0.5)

def show(L, m, expect):
    L.ctl("/buffer #quiet", 0.3); L.ctl("/buffer alice", 1.6)
    n, t = L.last_text(since=m)
    missing = [e for e in expect if e not in t]
    L.log(f"query n={n} missing={missing}")
    L.log("   ", t[:400])
    return n, missing

def s2(busy):  # reattach, modest busy
    L = Lab(f"s2-{busy}")
    try:
        L.start_client(); prep(L, "t")
        L.pm("A-away"); L.chatter(busy); L.pm("B-away"); time.sleep(1)
        m = L.mark_err(); L.kill_link(); L.wait_attach(2); time.sleep(2); L.wait_ready()
        show(L, m, ["t-mine 0", "t-her 3", "A-away", "B-away"])
        L.log("remove_buffer/new events:", re.findall(r"DBGVIEW \S+ (remove_buffer \S+|ensure_buffer NEW \S+)", L.stderr()[m:]))
    finally: L.close()

def s3():  # core restart mid-session; PMs before/after
    L = Lab("s3")
    try:
        L.start_client(); prep(L, "t"); L.pm("A-before"); time.sleep(0.5)
        m = L.mark_err()
        L.core.stop(); time.sleep(1)
        L.core = CoreProcess(L.core_sb).start(); L.log("core back")
        L.net.wait_registered(timeout=30)  # reconnect
        time.sleep(2); L.wait_attach(2, 90); time.sleep(3); L.wait_ready()
        L.pm("B-after"); time.sleep(0.5)
        show(L, m, ["t-mine 0", "t-her 3", "A-before", "B-after"])
    finally: L.close()

def s4(stall, kill):  # slow/stalled link
    L = Lab(f"s4-{stall}-{kill}")
    try:
        L.start_client(); prep(L, "t")
        L.flag("stall_down"); L.log("link stalled")
        L.pm("A-away"); L.chatter(30); time.sleep(stall / 2); L.pm("B-away"); time.sleep(stall / 2)
        m = L.mark_err()
        if kill:
            L.kill_link(); L.flag("stall_down", False); L.wait_attach(2); time.sleep(2); L.wait_ready()
        else:
            L.flag("stall_down", False); time.sleep(2); L.wait_ready()
        show(L, m, ["t-mine 0", "t-her 3", "A-away", "B-away"])
    finally: L.close()

def s5(total, mode):
    # huge replay; switch buffers during replay via :backlog handler
    script = '''
$n = 0
Zchat.on(:backlog) do |ev|
  $n += 1
  if $n == 50 || $n == 2000
    Zchat.exec("/buffer alice")
  end
  if $n == 60 || $n == 2500
    Zchat.exec("/buffer #quiet")
  end
end
''' if mode == "switch" else ""
    L = Lab(f"s5-{total}-{mode}", backlog_lines=5000, extra_script=script)
    try:
        L.start_client(); prep(L, "t")
        L.pm("A-away"); L.chatter(total); L.pm("B-away"); time.sleep(2)
        m = L.mark_err(); L.kill_link(); L.wait_attach(2, 120); time.sleep(5); L.wait_ready()
        L.log("buffer events:", re.findall(r"DBGVIEW \S+ (remove_buffer \S+|ensure_buffer NEW \S+|switch \S+)", L.stderr()[m:])[:30])
        show(L, m, ["t-mine 0", "t-her 3", "A-away", "B-away"])
    finally: L.close()

def s6():  # PMs arriving DURING the reattach (core attach slowed by rate limit) 
    L = Lab("s6")
    try:
        L.start_client(); prep(L, "t"); L.chatter(3000); time.sleep(2)
        L.flag("rate", True); (L.ctl_dir/"rate").write_text("200000")
        m = L.mark_err(); L.kill_link()
        for i in range(10):
            L.pm(f"during-{i}"); time.sleep(0.3)
        L.wait_attach(2, 120); time.sleep(8); (L.ctl_dir/"rate").unlink(); L.wait_ready()
        show(L, m, ["t-her 3"] + [f"during-{i}" for i in range(10)])
    finally: L.close()


def s7(rounds=12):
    """Random reattaches while PMs/own lines/chatter flow; each token must appear exactly once."""
    L = Lab("s7", seed=7)
    try:
        L.start_client(); L.ctl("/buffer alice", 0.5)
        sent = []; k = 0; bad = 0
        for r in range(rounds):
            for i in range(random.randint(1, 4)):
                k += 1; L.ctl(f"/msg alice tok{k}", random.choice([0, 0.05])); sent.append(f"tok{k}")
                k += 1; L.pm(f"tok{k}"); sent.append(f"tok{k}")
            L.ctl("/buffer #quiet", random.choice([0.0, 0.3]))
            n_att = L.attaches()
            for i in range(random.randint(0, 3)):
                k += 1; L.pm(f"tok{k}"); sent.append(f"tok{k}")
            if random.random() < 0.7: L.chatter(random.randint(0, 400))
            if random.random() < 0.5: time.sleep(random.choice([0.0, 0.05, 0.3]))
            L.kill_link()
            for i in range(random.randint(0, 5)):   # during the gap / reattach
                k += 1; L.pm(f"tok{k}"); sent.append(f"tok{k}"); time.sleep(random.choice([0, 0.05, 0.2, 1.0]))
            L.wait_attach(n_att + 1, 60); time.sleep(3); L.wait_ready()
            L.ctl("/buffer alice", 1.5)
            m = L.stderr().rfind("DBGVIEW"); n, t = L.last_text()
            got = re.findall(r"\b(tok\d+)\b", t)
            ok = got == sent
            L.log(f"round {r}: expect {len(sent)} got {len(got)} {'OK' if ok else 'BAD'}")
            if not ok:
                bad += 1; L.log("  missing", [x for x in sent if x not in got][:10], "dups", sorted({x for x in got if got.count(x) > 1})[:10], "order_ok", sorted(got, key=lambda x:int(x[3:]))==got)
        L.log(f"done bad={bad}")
    finally: L.close()

if __name__ == "__main__":
    a = sys.argv[1]; args = [int(x) if x.isdigit() else {"True":True,"False":False}.get(x, x) for x in sys.argv[2:]]
    globals()[a](*args)
