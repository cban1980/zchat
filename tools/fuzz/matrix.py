"""Run query_view_fuzz sessions back to back on one display until a time budget ends.
usage: matrix.py DISPLAY MINUTES family:rounds[:browser] ...   (sizes cycle; seeds increase)"""
import random, subprocess, sys, time, json
from pathlib import Path
disp, minutes, specs = int(sys.argv[1]), float(sys.argv[2]), sys.argv[3:]
SIZES = ["1894x1028", "1894x1028", "1200x800", "1920x1080", "900x600", "1400x500", "600x400"]
base = Path("/home/andreas/.claude/jobs/f2b419af/tmp/agent-fuzz/matrix")
base.mkdir(exist_ok=True, parents=True)
end = time.time() + minutes * 60
i = 0
tot = {}
while time.time() < end:
    spec = specs[i % len(specs)].split(":")
    fam, rounds = spec[0], int(spec[1])
    size = SIZES[i % len(SIZES)]
    seed = disp * 1000 + i
    out = base / f"d{disp}-{i:03d}-{fam}-{size}"
    cmd = [sys.executable, str(Path(__file__).parent / "query_view_fuzz.py"), "--family", fam, "--rounds", str(rounds),
           "--seed", str(seed), "--display", str(disp), "--size", size, "--out", str(out),
           "--max-minutes", str(max(1, (end - time.time()) / 60))]
    if len(spec) > 2: cmd.append("--browser")
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=7200)
    (out.parent / f"d{disp}-{i:03d}.log").write_text(p.stdout + p.stderr)
    try:
        st = json.loads((out / "stats.json").read_text())
    except Exception:
        st = {"rounds": 0, "bad": 0, "noview": 0, "err": 1}
    t = tot.setdefault(fam, {"sessions": 0, "rounds": 0, "bad": 0, "noview": 0, "err": 0})
    t["sessions"] += 1
    for k in ("rounds", "bad", "noview", "err"): t[k] += st.get(k, 0)
    print(time.strftime("%H:%M:%S"), i, fam, size, st, flush=True)
    Path(base / f"totals-d{disp}.json").write_text(json.dumps(tot))
    i += 1
