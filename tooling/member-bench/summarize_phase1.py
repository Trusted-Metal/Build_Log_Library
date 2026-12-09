"""Tables for the README from phase1.ps1's (or phase1.sh's) results.jsonl.

    python summarize_phase1.py C:\\bench\\phase1\\results.jsonl
"""
import json
import sys
from collections import defaultdict

rows = [json.loads(l) for l in open(sys.argv[1], encoding="utf-8-sig") if l.strip()]
by_tag = defaultdict(list)
for r in rows:
    by_tag[r.get("tag", "")].append(r)
mem = {r["tag"]: r["peak_working_set_mb"] for r in rows if r.get("what") == "memory"}


def gb(b):
    return f"{b / 1e9:.2f} GB"


def mb(b):
    return f"{b / 1e6:.1f} MB"


def ms(x):
    return "" if x is None else f"{x:.1f}"


writes = [r for r in rows if r.get("what") == "write" and r["tag"].startswith("write_") and "fsync" not in r["tag"]]
if writes:
    print("### Writes\n")
    print("| run | layers | sensor records | file | ratio | headroom | layer end p50 / p99 ms | peak memory |")
    print("|---|---|---|---|---|---|---|---|")
    for r in writes:
        le = r["latency"]["layer_end"]
        print(
            f"| {r['tag'][6:]} | {r['layers']} | {r.get('sensor_records', 0):,} | {gb(r['file_bytes_final'])} | "
            f"{r['compression_ratio']:.2f}x | {r['realtime_factor_headroom']:.1f}x | {ms(le['p50_ms'])} / {ms(le['p99_ms'])} | "
            f"{mem.get(r['tag'], '')} MB |"
        )
    print()
    for r in writes:
        e = r["ending"]
        if "costs" in e:
            c = e["costs"]
            print(
                f"- **{r['tag'][6:]}**: laser members {gb(c['member_data_bytes'])}, footers {mb(c['member_footer_bytes'])}, "
                f"sensor chunks {mb(c['sensor_chunk_bytes'])} in {c['sensor_chunks']:,}, layer records {mb(c['layer_record_bytes'])}, "
                f"index {mb(e['index_bytes'])}; SHA-256 {c['member_sha256']['total_s']:.1f} s total "
                f"(p99 {c['member_sha256']['p99_ms']:.2f} ms); finish {e['finish_s']:.2f} s"
            )
        else:
            print(f"- **{r['tag'][6:]}**: close {e['close_s']:.1f} s, seal {e['seal_s']:.1f} s, sensor stages {e.get('sensor_stages')}")
    print()

inspect = [r for r in rows if r.get("what", "").startswith("inspect")]
if inspect:
    print("### Sensor storage\n")
    for r in inspect:
        if r["what"] == "inspect_h5":
            print(f"- {r['path']}: HDF5 sensor datasets {mb(r['sensor_bytes'])} ({r['sensors']} sensors)")
        else:
            b, n = r["bytes"], r["members"]
            print(
                f"- {r['path']}: sensor chunks {mb(b['sensors'])} in {n['sensors']:,}, layer records {mb(b['layers'])}; "
                f"pyarrow read {r['pyarrow_rows_read']:,} rows"
            )
    print()

reads = [r for r in rows if r["tag"].startswith("read_")]
if reads:
    tags = list(dict.fromkeys(r["tag"] for r in reads))
    keys = []
    for r in reads:
        if r["what"] in ("open", "memory", "sensor_span"):
            continue
        k = (r["what"], r.get("at") or r.get("window") or r.get("sensor") or "")
        if r["what"] == "R2_window_all_sensors":
            k = (r["what"], f"{r['window']} {r['at']}")
        if k not in keys:
            keys.append(k)
    val = {}
    for r in reads:
        k = (r["what"], r.get("at") or r.get("window") or r.get("sensor") or "")
        if r["what"] == "R2_window_all_sensors":
            k = (r["what"], f"{r['window']} {r['at']}")
        if "mb_s" in r:
            val[(r["tag"], k)] = f"{r['mb_s']:.0f} MB/s"
        elif "best_ms" in r:
            val[(r["tag"], k)] = f"{r['best_ms']:.1f}"
        val[(r["tag"], ("rows", k))] = r.get("rows", "")
    print("### Reads (best ms of 3, or MB/s for a scan)\n")
    print("| query | " + " | ".join(t[5:] for t in tags) + " | rows |")
    print("|---|" + "---|" * (len(tags) + 1))
    opens = {r["tag"]: r["open_ms"] for r in reads if r["what"] == "open"}
    print("| open (ms) | " + " | ".join(f"{opens.get(t, 0):.1f}" for t in tags) + " | |")
    for k in keys:
        rws = next((val[(t, ("rows", k))] for t in tags if (t, ("rows", k)) in val), "")
        print(f"| {k[0]} {k[1]} | " + " | ".join(val.get((t, k), "") for t in tags) + f" | {rws} |")
    print("| peak memory (MB) | " + " | ".join(str(mem.get(t, "")) for t in tags) + " | |")
    print()

for r in rows:
    if r.get("what") in ("verify", "check_source"):
        print(f"- {r['tag']}: equal {r['equal']}, {r['values']:,} values, {r['sensor_records']:,} sensor records "
              f"(peak {mem.get(r['tag'], '')} MB)")
print()

fs = [r for r in rows if r.get("what") == "write" and "fsync" in r["tag"]]
if fs:
    print("### fsync per layer\n")
    print("| run | headroom | layer flush p50 / p99 / max ms |")
    print("|---|---|---|")
    for r in fs:
        f = r["ending"]["costs"]["layer_flush"]
        print(f"| {r['tag']} | {r['realtime_factor_headroom']:.1f}x | {ms(f['p50_ms'])} / {ms(f['p99_ms'])} / {ms(f['max_ms'])} |")
    print()

kills = [r for r in rows if r.get("what") == "kill"]
if kills:
    ok = sum(1 for r in kills if r["ok"])
    lost = [r["layers_kept"] - r["layers_flushed"] for r in kills if r["recovered"]]
    print(f"### Kills: {ok} of {len(kills)} ok\n")
    print(f"- recovered {sum(1 for r in kills if r['recovered'])}, equal to the source {sum(1 for r in kills if r['equal_to_source'])}")
    print(f"- layers kept minus layers flushed: min {min(lost) if lost else '-'}, max {max(lost) if lost else '-'}")
    print(f"- with fsync {sum(1 for r in kills if r['fsync'])}; killed after {min(r['killed_after_ms'] for r in kills)} to "
          f"{max(r['killed_after_ms'] for r in kills)} ms; up to {max(r['layers_flushed'] for r in kills)} layers")
    rec = [r for r in rows if r.get("what") == "recover"]
    if rec:
        print(f"- recover took {min(r['total_s'] for r in rec) * 1000:.0f} to {max(r['total_s'] for r in rec) * 1000:.0f} ms "
              f"(up to {max(r['bytes_before'] for r in rec) / 1e9:.2f} GB, cut up to {max(r['bytes_cut'] for r in rec) / 1e6:.1f} MB)")
    print()

live = defaultdict(lambda: {"writer": None, "readers": []})
for r in rows:
    if r["tag"].startswith("live_"):
        n = int(r["tag"].split("_")[1])
        if r.get("what") == "write":
            live[n]["writer"] = r
        elif r.get("what") == "live":
            live[n]["readers"].append(r)
if live:
    print("### Live readers (realtime writer)\n")
    print("| readers | writer max lag ms | writer headroom | record seen p50 / p99 ms | decoded p50 / p99 / max ms |")
    print("|---|---|---|---|---|")
    for n in sorted(live):
        w, rs = live[n]["writer"], live[n]["readers"]
        if not w:
            continue
        seen = [x["layer_end_to_record_seen"] for x in rs]
        dec = [x["layer_end_to_data_decoded_by_reader"] for x in rs]
        s = f"{max(x['p50_ms'] for x in seen):.1f} / {max(x['p99_ms'] for x in seen):.1f}" if rs else ""
        d = (f"{max(x['p50_ms'] for x in dec):.1f} / {max(x['p99_ms'] for x in dec):.1f} / {max(x['max_ms'] for x in dec):.1f}"
             if rs else "")
        print(f"| {n} | {w['realtime_max_lag_ms']:.1f} | {w['realtime_factor_headroom']:.1f}x | {s} | {d} |")
    print("\n(the reader columns are the worst reader's)")

perf = {r["tag"]: r.get("cpu_performance_pct") for r in rows if r.get("what") == "memory"}
il = [r for r in rows if r["tag"].startswith("il_")]
if il:
    import re
    import statistics

    def variant(tag):
        m = re.match(r"il_(write|read)_(.*)_(\d+)$", tag)
        return m.group(1), m.group(2), int(m.group(3))

    print("### Interleaved (600 layers; median of 3 rounds, each variant written and read in turn; CPU performance per round)\n")
    w = defaultdict(list)
    for r in il:
        if r.get("what") == "write":
            _, v, k = variant(r["tag"])
            w[v].append((r, perf.get(r["tag"])))
    print("| variant | file | headroom (rounds) | layer end p99 ms | CPU % (rounds) |")
    print("|---|---|---|---|---|")
    for v, xs in w.items():
        print(f"| {v} | {gb(xs[0][0]['file_bytes_final'])} | {statistics.median(x['realtime_factor_headroom'] for x, _ in xs):.1f}x "
              f"({', '.join(f'{x['realtime_factor_headroom']:.1f}' for x, _ in xs)}) | "
              f"{statistics.median(x['latency']['layer_end']['p99_ms'] for x, _ in xs):.1f} | {', '.join(str(p) for _, p in xs)} |")
    print()
    q = defaultdict(lambda: defaultdict(list))
    for r in il:
        if r.get("what") in ("memory", "open", "write", "sensor_span"):
            continue
        _, v, k = variant(r["tag"])
        key = r["what"] + (" " + str(r.get("window", "")) + " " + str(r.get("at", "")) if r["what"].startswith("R2") else
                           " " + str(r.get("at", "")) if r["what"].startswith(("R5", "R8")) else
                           " " + str(r.get("sensor", "")) if r["what"].startswith("R4") else "")
        q[key.strip()][v].append(r.get("mb_s", r.get("best_ms")))
    vs = list(dict.fromkeys(variant(r["tag"])[1] for r in il if r["tag"].startswith("il_read_")))
    print("| query (ms, or MB/s) | " + " | ".join(vs) + " |")
    print("|---|" + "---|" * len(vs))
    for key, by in q.items():
        print(f"| {key} | " + " | ".join(f"{statistics.median(by[v]):.1f}" if by.get(v) else "" for v in vs) + " |")
    print("| reader peak MB | " + " | ".join(
        f"{statistics.median(mem[t] for t in mem if t.startswith('il_read_' + v + '_') and variant(t)[1] == v):.0f}" for v in vs) + " |")
    print("| CPU % (rounds) | " + " | ".join(
        ", ".join(str(perf[t]) for t in perf if t.startswith('il_read_' + v + '_') and variant(t)[1] == v) for v in vs) + " |")
    print()
