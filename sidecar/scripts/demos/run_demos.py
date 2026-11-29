#!/usr/bin/env python3
"""Demo run driver: up to --workers parallel downloads (collector `hltv-collect --demo-ids`), one extract+parse at a time,
each .rar/.dem deleted right after its parse. Stop rule: the first stop.json / STOPPED / 403 / 429 / challenge in ANY worker
stops all workers (no retry, no evasion). Other failures are retried once, then logged. Resumable (log of finished demos).
Download cap: --cap-bytes (completed + in-flight estimate)."""
import argparse, csv, hashlib, json, os, re, shutil, subprocess, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
BSDTAR = "C:/Windows/System32/tar.exe"  # overridden by --bsdtar
COLS = ["panda_id", "hltv_match_id", "demo_id", "scheduled_at", "rar_bytes", "download_s", "extract_s", "parse_s", "maps", "rounds",
        "worker", "finished_at", "status"]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--selection", required=True)
    ap.add_argument("--tmp", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--collector", required=True)
    ap.add_argument("--python", required=True)
    ap.add_argument("--workers", type=int, default=3)
    ap.add_argument("--cap-bytes", type=float, default=350e9)
    ap.add_argument("--max", type=int, default=0)
    ap.add_argument("--ios-version", default="17.2.1")
    ap.add_argument("--bsdtar", default=BSDTAR)
    ap.add_argument("--claim-file", help="TSV with a demo_id column: this runner works ONLY these demos (the other runner excludes them)")
    ap.add_argument("--exclude-file", help="TSV with a demo_id column: demos owned by the other runner, never touched here")
    ap.add_argument("--done-log", action="append", default=[], help="extra run log(s) whose ok demos count as done (e.g. the pulled server log)")
    ap.add_argument("--keep-rars", help="directory: move each parsed .rar here (<demo_id>.rar + manifest.tsv) instead of deleting it")
    ap.add_argument("--keep-min-free-gb", type=float, default=60, help="below this free space on the --keep-rars drive rars are deleted again")
    ap.add_argument("--reverse", action="store_true", help="oldest first")
    ap.add_argument("--min-free-gb", type=float, default=0, help="stop by itself when free space on --tmp drops below this")
    ap.add_argument("--nice", action="store_true", help="prefix child processes with nice -n 19 / ionice -c3 (Linux)")
    a = ap.parse_args()
    rows = list(csv.DictReader(open(a.selection, encoding="utf8"), delimiter="\t"))
    def ids_of(path):
        return {r["demo_id"] for r in csv.DictReader(open(path, encoding="utf8"), delimiter="	")}
    if a.claim_file:
        mine = ids_of(a.claim_file)
        rows = [r for r in rows if r["demo_id"] in mine]
    if a.exclude_file:
        other = ids_of(a.exclude_file)
        rows = [r for r in rows if r["demo_id"] not in other]
    if a.reverse:
        rows = rows[::-1]
    if a.max:
        rows = rows[: a.max]
    pre = ["nice", "-n", "19", "ionice", "-c3"] if a.nice else []
    stop_file = os.path.join(a.out, "STOP_RUN.json")
    if os.path.exists(stop_file):
        print("STOP_RUN.json present: a previous run hit a block. Not requesting anything.", open(stop_file).read())
        raise SystemExit(3)
    rdir = os.path.join(a.out, "rounds")
    os.makedirs(rdir, exist_ok=True)
    log_path = os.path.join(a.out, "run_log.tsv")
    done, total = set(), 0.0
    if os.path.exists(log_path):
        for r in csv.DictReader(open(log_path, encoding="utf8"), delimiter="\t"):
            total += float(r["rar_bytes"] or 0)
            if r["status"] == "ok":
                done.add(r["demo_id"])
    for extra in a.done_log:
        if os.path.exists(extra):
            done |= {r["demo_id"] for r in csv.DictReader(open(extra, encoding="utf8"), delimiter="	") if r["status"] == "ok"}
    todo = [r for r in rows if r["demo_id"] not in done]
    new = not os.path.exists(log_path)
    logf = open(log_path, "a", encoding="utf8", newline="")
    lw = csv.writer(logf, delimiter="\t", lineterminator="\n")
    if new:
        lw.writerow(COLS)
    lock, plock = threading.Lock(), threading.Lock()
    state = dict(i=0, total=total, inflight=0, stop=None, capped=False)

    def log(row):
        with lock:
            lw.writerow(row)
            logf.flush()

    def worker(k):
        wdir = os.path.join(a.tmp, f"w{k}")
        os.makedirs(wdir, exist_ok=True)
        while True:
            with lock:
                if state["stop"] or os.path.exists(stop_file):
                    return
                if state["total"] + (state["inflight"] + 1) * 0.7e9 >= a.cap_bytes:
                    state["capped"] = True
                    return
                if state["i"] >= len(todo):
                    return
                if a.min_free_gb and shutil.disk_usage(a.tmp).free / 1e9 < a.min_free_gb:
                    state["stop"] = f"free space below {a.min_free_gb} GB"
                    return
                r = todo[state["i"]]
                state["i"] += 1
                state["inflight"] += 1
            did = r["demo_id"]
            status, rar_bytes, dl_s, ex_s, ps_s, nmaps, nrounds = "", 0, 0.0, 0.0, 0.0, 0, 0
            for attempt in (1, 2):
                status = "ok"
                if os.path.exists(os.path.join(wdir, "stop.json")) or os.path.exists(stop_file):
                    status = "STOP"
                    break
                idf = os.path.join(wdir, f"id-{did}.tsv")
                open(idf, "w").write(did + "\n")
                rar = os.path.join(wdir, "demos", f"{did}.bin")
                t0 = time.time()
                waited = 0
                while True:
                    p = subprocess.run(pre + [a.collector, "hltv-collect", "--demo-ids", idf, "--out", wdir, "--min-interval-secs", "6",
                                        "--ios-version", a.ios_version, "--max-requests", "4"], capture_output=True, text=True)
                    txt = (p.stdout + p.stderr).lower()
                    blocked = "STOPPED" in p.stdout or os.path.exists(os.path.join(wdir, "stop.json"))
                    transport = p.returncode != 0 and not blocked and any(k in txt for k in ("transport error", "dns", "connect", "timed out"))
                    if not transport or waited >= 1800 or state["stop"]:
                        break
                    # network trouble is not a block: pause with backoff (up to 30 min), then retry the same demo
                    shutil.rmtree(os.path.join(wdir, "demos"), ignore_errors=True)
                    delay = min(30 * 2 ** min(waited // 30, 4), 300)
                    time.sleep(delay)
                    waited += delay
                dl_s = time.time() - t0
                if "STOPPED" in p.stdout or os.path.exists(os.path.join(wdir, "stop.json")):
                    with lock:
                        state["stop"] = f"demo {did}: {(p.stdout + p.stderr).strip()[-300:]}"
                        json.dump({"at": time.strftime("%Y-%m-%dT%H:%M:%S"), "reason": state["stop"]}, open(stop_file, "w"))
                    status = "STOP"
                    break
                if p.returncode != 0 or not os.path.exists(rar):
                    status = "download failed: " + (p.stderr or p.stdout).strip()[-120:].replace("\n", " ")
                    shutil.rmtree(os.path.join(wdir, "demos"), ignore_errors=True)
                    continue
                rar_bytes = os.path.getsize(rar)
                ex = os.path.join(wdir, f"x{did}")
                shutil.rmtree(ex, ignore_errors=True)
                os.makedirs(ex)
                with plock:
                    t1 = time.time()
                    q = subprocess.run(pre + [a.bsdtar, "-xf", rar, "-C", ex], capture_output=True, text=True)
                    ex_s = time.time() - t1
                    dems = sorted(f for f in os.listdir(ex) if f.endswith(".dem"))
                    if q.returncode != 0 or not dems:
                        status = "extract failed: " + (q.stderr or "no .dem").strip()[-100:].replace("\n", " ")
                    else:
                        t2 = time.time()
                        nmaps = nrounds = 0
                        for f in dems:
                            m = re.search(r"-m(\d+)-", f)
                            mn = m.group(1) if m else str(dems.index(f) + 1)
                            z = subprocess.run(pre + [a.python, "-I", os.path.join(HERE, "parse_demo.py"), os.path.join(ex, f), rdir,
                                                "--match-id", r["panda_id"], "--demo-id", did, "--map-no", mn],
                                               capture_output=True, text=True)
                            if z.returncode != 0:
                                status = "parse failed: " + z.stderr.strip().splitlines()[-1][:100]
                            else:
                                nmaps += 1
                                nrounds += int(z.stdout.split()[1])
                        ps_s = time.time() - t2
                shutil.rmtree(ex, ignore_errors=True)
                kept = False
                if status == "ok" and a.keep_rars and os.path.exists(rar):
                    os.makedirs(a.keep_rars, exist_ok=True)
                    if shutil.disk_usage(a.keep_rars).free / 1e9 >= a.keep_min_free_gb:
                        h = hashlib.sha256()
                        with open(rar, "rb") as fh:
                            for chunk in iter(lambda: fh.read(1 << 22), b""):
                                h.update(chunk)
                        dst = os.path.join(a.keep_rars, f"{did}.rar")
                        shutil.move(rar, dst)
                        with lock:
                            mp_ = os.path.join(a.keep_rars, "manifest.tsv")
                            new_m = not os.path.exists(mp_)
                            with open(mp_, "a", encoding="utf8", newline="") as mf:
                                if new_m:
                                    mf.write(chr(9).join(["demo_id", "match_id", "bytes", "sha256"]) + chr(10))
                                mf.write(chr(9).join([str(did), str(r["panda_id"]), str(rar_bytes), h.hexdigest()]) + chr(10))
                        kept = True
                    else:
                        print("LOW DISK on keep drive: rars are deleted again from here", flush=True)
                        a.keep_rars = None
                try:
                    if not kept:
                        os.remove(rar)
                except OSError:
                    pass
                if status == "ok":
                    break
            with lock:
                state["inflight"] -= 1
                state["total"] += rar_bytes
            if status == "STOP":
                log([r["panda_id"], r["hltv_match_id"], did, r["scheduled_at"], rar_bytes, round(dl_s, 1), 0, 0, 0, 0, k,
                     time.strftime("%Y-%m-%dT%H:%M:%S"), "STOP " + (state["stop"] or "")[:150].replace("\n", " ")])
                return
            log([r["panda_id"], r["hltv_match_id"], did, r["scheduled_at"], rar_bytes, round(dl_s, 1), round(ex_s, 1), round(ps_s, 1),
                 nmaps, nrounds, k, time.strftime("%Y-%m-%dT%H:%M:%S"), status])
            print(r["panda_id"], did, rar_bytes, nmaps, nrounds, status, f"total={state['total']/1e9:.1f}GB", flush=True)

    ths = [threading.Thread(target=worker, args=(k,)) for k in range(a.workers)]
    for t in ths:
        t.start()
    for t in ths:
        t.join()
    print("FINISHED stop=", state["stop"], "capped=", state["capped"], "remaining=", len(todo) - state["i"],
          "total_bytes=", state["total"], flush=True)


if __name__ == "__main__":
    main()
