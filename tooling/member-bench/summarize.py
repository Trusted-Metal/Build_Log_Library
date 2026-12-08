"""Summarises a member-bench results.jsonl into one table per measurement.

    python summarize.py C:\\temp\\mbench\\run600\\results.jsonl
"""
import json
import statistics
import sys
from collections import defaultdict


def main(path):
    rows = [json.loads(line.lstrip("\ufeff")) for line in open(path, encoding="utf-8") if line.strip()]
    mem = {r["tag"]: r["peak_working_set_mb"] for r in rows if r["what"] == "memory"}

    writes = defaultdict(list)
    for r in rows:
        if r["what"] == "write":
            name = r["tag"].removeprefix("write_").rsplit("_", 1)[0]
            writes[name].append(r)
    print("WRITE (median of repeats)")
    print(f"{'format':<10}{'layers':>7}{'GB':>8}{'ratio':>8}{'MB/s raw':>10}{'headroom':>10}"
          f"{'layer end p50/p99/max ms':>28}{'ending s':>10}{'peak MB':>9}")
    for name, rs in writes.items():
        med = lambda f: statistics.median(f(r) for r in rs)
        end = {k: med(lambda r: r["latency"]["layer_end"][k]) for k in ("p50_ms", "p99_ms", "max_ms")}
        ending_s = med(lambda r: r["ending"].get("seal_s", r["ending"].get("finish_s", 0)) + r["ending"].get("close_s", 0))
        peak = max(mem.get(f"write_{name}_{i + 1}", 0) for i in range(len(rs)))
        print(f"{name:<10}{rs[-1]['layers']:>7}{rs[-1]['file_bytes_final'] / 1e9:>8.2f}{med(lambda r: r['compression_ratio']):>8.2f}"
              f"{med(lambda r: r['raw_mb_s_in_sink']):>10.0f}{med(lambda r: r['realtime_factor_headroom']):>9.1f}x"
              f"{end['p50_ms']:>12.1f}/{end['p99_ms']:.1f}/{end['max_ms']:.1f}{ending_s:>10.2f}{peak:>9.0f}")

    reads = defaultdict(dict)
    sums = defaultdict(dict)
    for r in rows:
        if r["what"] in ("open", "R5_one_layer_everything", "R6_one_channel_one_layer", "R7_scan_one_channel",
                         "XYZ_point_cloud_scan"):
            name = r["tag"].removeprefix("read_")
            key = r["what"] + (f"_{r['at']}" if "at" in r else "")
            if r["what"] == "open":
                reads[name][key] = f"{r['open_ms']:.1f} ms"
            elif "mb_s" in r:
                reads[name][key] = f"{r['mb_s']:.0f} MB/s"
                sums[key][name] = r["checksum"]
            else:
                reads[name][key] = f"{r['best_ms']:.1f} ms"
                sums[key][name] = r["checksum"]
    keys = ["open", "R5_one_layer_everything_first", "R5_one_layer_everything_middle", "R5_one_layer_everything_last",
            "R6_one_channel_one_layer", "R7_scan_one_channel", "XYZ_point_cloud_scan"]
    short = ["open", "R5 first", "R5 middle", "R5 last", "R6", "R7 scan", "XYZ scan"]
    print("\nREAD (warm cache; R5/R6 best of repeats, R7/XYZ one pass)")
    print(f"{'source':<18}" + "".join(f"{s:>12}" for s in short) + f"{'peak MB':>10}")
    for name, d in reads.items():
        print(f"{name:<18}" + "".join(f"{d.get(k, '-'):>12}" for k in keys) + f"{mem.get('read_' + name, 0):>10.0f}")
    print("\nCHECKSUMS agree across sources:", all(len(set(v.values())) == 1 for v in sums.values()))
    for r in rows:
        if r["what"] == "verify":
            print(f"verify {r['tag'].removeprefix('verify_'):<10} equal={r['equal']} values={r['values']}")


if __name__ == "__main__":
    main(sys.argv[1])
