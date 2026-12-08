#!/usr/bin/env bash
# Phase 1 on Linux (inside the bookworm container that run_linux.ps1 starts): the main pass at a smaller size, the kill test
# (SIGKILL) and the live readers. The same commands and the same checks as phase1.ps1.
#
#   phase1.sh EXE SRC.h5 RESULTS_DIR WORK_DIR [LAYERS=1000] [KILLS=20] [LIVE_LAYERS=40] [STAGES="main kill readers consolidated"]
set -euo pipefail
exe=$1; src=$2; out=$3; work=$4; layers=${5:-1000}; kills=${6:-20}; live_layers=${7:-40}
stages=${8:-"main kill readers consolidated"}
mkdir -p "$out" "$work"
res="$out/results.jsonl"
source_args=(--real "$src" --recoat-s 30)

# appends each JSON line of a file to the results, tagged
tagged() {
    local tag=$1 file=$2 line
    while IFS= read -r line; do
        [ -n "$line" ] && echo "${line%\}},\"tag\":\"$tag\"}" >> "$res"
    done < "$file"
}

# runs the bench, records its output and its peak resident memory
measured() {
    local tag=$1; shift
    echo "$(date +%T) $tag" >&2
    /usr/bin/time -f '%M' -o "$out/$tag.mem" "$exe" "$@" > "$out/$tag.out" 2> "$out/$tag.err"
    tagged "$tag" "$out/$tag.out"
    echo "{\"what\":\"memory\",\"peak_working_set_mb\":$(( $(tail -1 "$out/$tag.mem") / 1024 )),\"tag\":\"$tag\"}" >> "$res"
}

# ---- main ----
if [[ " $stages " == *" main "* ]]; then
a=$work/a_h5enc.lbl; b=$work/b_pq.lbl
rm -f "$a" "$b"
measured write_a_h5enc write --format h5enc --path "$a" --max-layers "$layers" "${source_args[@]}"
measured write_b_pq write --format pq --path "$b" --max-layers "$layers" "${source_args[@]}"
measured read_a_h5enc read --path "$a"
measured read_b_index read --path "$b" --index
measured read_b_index_crc read --path "$b" --index --verify-crc
measured verify_a_b verify --a "$a" --b "$b" --index --verify-crc
measured check_source_b check-source --path "$b" --index --verify-crc "${source_args[@]}"
rm -f "$a" "$b"
fi

# ---- consolidated: the spec's members with the consolidated sensor member, read page by page, by whole column chunks, and checked ----
if [[ " $stages " == *" consolidated "* ]]; then
d=$work/d_pq_consolidated.lbl
rm -f "$d"
measured write_d_pq_consolidated write --format pq --path "$d" --max-layers "$layers" --consolidate-sensors "${source_args[@]}"
measured read_d_index read --path "$d" --index
measured read_d_index_prefetch read --path "$d" --index --prefetch
measured read_d_index_crc read --path "$d" --index --verify-crc
measured verify_d_consolidated_against_chunks verify --a "$d" --b "$d" --index-a
rm -f "$d"
fi

# ---- kill ----
if [[ " $stages " == *" kill "* ]]; then
RANDOM=18
for i in $(seq 1 "$kills"); do
    f=$work/kill.lbl; p=$work/kill.progress
    rm -f "$f" "$p"
    sync=(); (( i % 3 == 0 )) && sync=(--fsync)
    "$exe" write --format pq --path "$f" --max-layers 100000 --progress "$p" "${source_args[@]}" "${sync[@]}" > /dev/null 2>&1 &
    pid=$!
    while [ ! -e "$f" ] && kill -0 "$pid" 2> /dev/null; do sleep 0.01; done
    ms=$(( (RANDOM * 32768 + RANDOM) % 15000 ))
    sleep "$(awk "BEGIN{print $ms/1000}")"
    kill -9 "$pid"; wait "$pid" 2> /dev/null || true
    flushed=$(cat "$p" 2> /dev/null || echo 0); flushed=${flushed:-0}
    bytes=$(stat -c %s "$f")
    kept=-1; recovered=false; equal=false
    if "$exe" recover --path "$f" > "$out/kill_recover_$i.out" 2> "$out/kill_recover_$i.err"; then
        recovered=true
        tagged "kill_recover_$i" "$out/kill_recover_$i.out"
        kept=$(sed -n 's/.*"layers":\([0-9]*\).*/\1/p' "$out/kill_recover_$i.out")
        if "$exe" check-source --path "$f" --index --verify-crc "${source_args[@]}" > "$out/kill_check_$i.out" 2> "$out/kill_check_$i.err"; then
            equal=true
            tagged "kill_check_$i" "$out/kill_check_$i.out"
        fi
    fi
    ok=false
    if { $recovered && $equal && (( kept >= flushed )); } || { ! $recovered && (( flushed == 0 )); }; then ok=true; fi
    fs=false; (( ${#sync[@]} )) && fs=true
    echo "{\"what\":\"kill\",\"i\":$i,\"fsync\":$fs,\"killed_after_ms\":$ms,\"bytes_at_kill\":$bytes,\"layers_flushed\":$flushed,\"layers_kept\":$kept,\"recovered\":$recovered,\"equal_to_source\":$equal,\"ok\":$ok,\"tag\":\"kill_$i\"}" >> "$res"
    echo "kill $i: after $ms ms, flushed $flushed, kept $kept, equal $equal" >&2
    rm -f "$f"
done
fi

# ---- live readers ----
if [[ " $stages " == *" readers "* ]]; then
for n in 0 1 4 16; do
    f=$work/live_$n.lbl; rm -f "$f"
    pids=()
    for k in $(seq 1 "$n"); do
        "$exe" live --path "$f" --verify-crc > "$out/live_${n}_reader_$k.out" 2> "$out/live_${n}_reader_$k.err" &
        pids+=($!)
    done
    measured "live_${n}_writer" write --format pq --path "$f" --real "$src" --max-layers "$live_layers" --realtime
    for k in $(seq 1 "$n"); do
        wait "${pids[$((k - 1))]}"
        tagged "live_${n}_reader_$k" "$out/live_${n}_reader_$k.out"
    done
    rm -f "$f"
done
fi
echo "results: $res" >&2
