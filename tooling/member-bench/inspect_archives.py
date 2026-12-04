"""Sizes and an independent read of the archives phase1.ps1 writes, by tools other than the bench: the HDF5 sensor storage
(h5py), and every member archive's laser, sensor and index members read back by pyarrow (a second Parquet implementation).

    python inspect_archives.py A.lbl [B.lbl ...]      one JSON object per line
"""
import io
import json
import sys
import zipfile


def h5_sensors(path):
    import h5py

    total, sensors = 0, 0
    with h5py.File(path, "r") as f:
        if "Build/Sensors" not in f:
            return {"path": path, "what": "inspect_h5", "sensor_bytes": 0, "sensors": 0}

        def visit(_, obj):
            nonlocal total
            if isinstance(obj, h5py.Dataset):
                total += obj.id.get_storage_size()

        f["Build/Sensors"].visititems(visit)
        sensors = len(f["Build/Sensors"])
    return {"path": path, "what": "inspect_h5", "sensor_bytes": total, "sensors": sensors}


def members(path):
    import pyarrow.parquet as pq

    z = zipfile.ZipFile(path)
    infos = z.infolist()
    by = {"lasers": 0, "sensors": 0, "layers": 0, "other": 0}
    count = {k: 0 for k in by}
    for i in infos:
        k = i.filename.split("/")[1] if i.filename.startswith("build/") and "/" in i.filename[6:] else "other"
        k = k if k in by else "other"
        by[k] += i.file_size
        count[k] += 1
    # a second implementation reads a sample of laser members, every 50th sensor chunk and the index
    lasers = [i.filename for i in infos if i.filename.startswith("build/lasers/")]
    chunks = [i.filename for i in infos if i.filename.startswith("build/sensors/")]
    rows = 0
    for name in lasers[:: max(1, len(lasers) // 20)] + chunks[::50] + ["build/index.parquet"]:
        rows += pq.read_table(io.BytesIO(z.read(name))).num_rows
    return {
        "path": path,
        "what": "inspect_members",
        "bytes": by,
        "members": count,
        "pyarrow_rows_read": rows,
    }


for p in sys.argv[1:]:
    with open(p, "rb") as f:
        head = f.read(4104)
    out = h5_sensors(p) if head[4096:4104] == b"\x89HDF\r\n\x1a\n" else members(p)
    print(json.dumps(out))
