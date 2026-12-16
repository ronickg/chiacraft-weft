"""Compare two terrain_views.txt flights. See terrain_views.md for capture settings."""
import argparse
import math
import re
from pathlib import Path
from statistics import fmean, median

import numpy as np
from PIL import Image

from flight_report import ANSI, block_metrics, pacing, probe_intervals, write_csv
from rc_ground import PROFILE, fields

LEGS = {"pan": 8, "outbound": 12, "turn": 3, "return": 12}
VIEWS = ("vista", "zoom", "reverse", "return")
DETAIL = "core:far_cluster_detail"


def read(path):
    """Join delayed timers by submission. Geometry is a slot readback, averaged per leg."""
    active = None
    done = False
    legs, frames, gpu, graphics, options = {}, {}, {}, {}, {}
    cpu, markers, records = {}, {}, {}
    with path.open(errors="replace") as log:
        for raw in log:
            line = ANSI.sub("", raw)
            if any(k in line for k in ("testkit: FAIL", "FAIL script", "lod NOT settled", "panicked at",
                                        "far terrain mesh draw active", "ERROR ")):
                raise ValueError(line.strip())
            if "the launch holds " in line:
                option, value = line.split("the launch holds ", 1)[1].split(" = ", 1)
                options[option] = value.split()[0]
            elif "testkit: PASS " in line:
                done = True
            elif "REC terrain " in line:
                leg, edge = line.split("REC terrain ", 1)[1].split()[:2]
                if edge == "begin" and active is None and leg not in legs:
                    active = leg
                    legs[leg] = ([], [], [])
                elif edge == "end" and active == leg:
                    active = None
                else:
                    raise ValueError(line.strip())
            elif "SETUP1 " in line:
                data = line.split("SETUP1 ", 1)[1]
                marker = fields(data).get("marker_us")
                if marker is not None:
                    markers[int(data.split()[0])] = float(marker) / 1000
            elif "RECORD1 " in line:
                data = line.split("RECORD1 ", 1)[1].split(maxsplit=2)
                if len(data) == 3:
                    records[int(data[0])] = data[2].strip()
            elif "GRAPHICS1 " in line:
                data = line.split("GRAPHICS1 ", 1)[1]
                graphics[int(data.split()[0])] = fields(data)
            elif "FLIGHT1 " in line:
                data = line.split("FLIGHT1 ", 1)[1].split()
                frame = int(data[0])
                if active:
                    legs[active][0].append(frame)
                    frames[frame] = float(data[1])
                    cpu[frame] = float(data[5])
                if len(data) >= 16:
                    sid = int(data[7])
                    if sid in gpu:
                        raise ValueError(f"duplicate GPU submission {sid}")
                    gpu[sid] = (sum(map(float, data[8:16])), probe_intervals(data[16:]))
            elif active and "FARGEOM1 " in line:
                legs[active][1].append(int(fields(line)["triangles"]))
            elif active and "FARVIS1 " in line:
                record = fields(line)
                legs[active][2].append((int(record["eligible"]), int(record["rejected"])))
    if not done or active or tuple(legs) != tuple(LEGS):
        raise ValueError(f"incomplete terrain flight in {path}")
    for name, (ids, triangles, counts) in legs.items():
        if not ids or ids != list(range(ids[0], ids[-1] + 1)) or not triangles or not counts:
            raise ValueError(f"incomplete counters for {name}")
        if abs(sum(frames[i] for i in ids) / 1000 - LEGS[name]) > 0.5:
            raise ValueError(f"unexpected {name} duration")
        for i in ids:
            if any(graphics.get(i, {}).get(k) != str(v) for k, v in PROFILE.items()):
                raise ValueError(f"unexpected graphics settings on frame {i}")
            if i not in gpu or "probe_table_land" not in gpu[i][1]:
                raise ValueError(f"missing GPU work for {i}")
    legs["all"] = tuple([item for part in groups for item in part] for groups in zip(*legs.values()))
    rows, slow = [], []
    for name, (ids, triangles, counts) in legs.items():
        times = sorted(frames[i] for i in ids)
        total = sum(c for c, _ in counts)
        rows.append(dict(run=path.stem, scene=name, **pacing(times),
                         low_fps=1000 / fmean(times[-math.ceil(len(times)/100):]),
                         gpu_ms=fmean(gpu[i][0] for i in ids),
                         land_ms=fmean(gpu[i][1]["probe_table_land"] for i in ids),
                         cull_ms=fmean(gpu[i][1]["probe_cull"] for i in ids),
                         geometry_samples=len(triangles), triangles=fmean(triangles),
                         median_triangles=median(triangles),
                         rejected_pct=100 * sum(r for _, r in counts) / total if total else "",
                         rc_bound_pct=100 * fmean(int(graphics[i]["bound"]) for i in ids)))
        if name == "all":
            continue
        for rank, i in enumerate(sorted(ids, key=frames.get, reverse=True)):
            if rank and frames[i] <= 1000 / 60:
                break
            steps = records.get(i, "")
            upload = re.search(r"lod/tile uploads ([0-9.]+)", steps)
            slow.append(dict(run=path.stem, scene=name, submission=i, frame_ms=frames[i],
                             cpu_record_ms=cpu[i], marker_ms=markers.get(i, ""),
                             gpu_ms=gpu[i][0], land_ms=gpu[i][1]["probe_table_land"],
                             cull_ms=gpu[i][1]["probe_cull"],
                             tile_upload_ms=float(upload[1]) if upload else "",
                             recording_detail=steps))
    return options, rows, slow


def compare(view, paths, out):
    # Require a difference to persist across both captures of each build.
    # Intersecting per-channel ranges are ambiguous and score zero.
    def capture(path, sample):
        with Image.open(path.with_name(f"{path.stem}-{view}-{sample}.png")) as raw:
            if raw.size != (3840, 2160):
                raise ValueError(f"unexpected size in {raw.filename}")
            return raw.convert("RGB")

    pairs = [[capture(path, sample) for sample in "ab"] for path in paths]
    scores = block_metrics(pairs[0][0], pairs[1][0])
    ranges = []
    noise = []
    for a, b in pairs:
        x, y = np.asarray(a), np.asarray(b)
        lo, hi = np.minimum(x, y), np.maximum(x, y)
        ranges.append((lo, hi))
        noise.append(float((hi - lo).mean()))
    lower = np.maximum(ranges[0][0], ranges[1][0]).astype(np.int16)
    upper = np.minimum(ranges[0][1], ranges[1][1])
    gap = np.maximum(lower - upper, 0).max(axis=2)
    # Include the bottom partial row of 64-pixel tiles with its actual area.
    ys, xs = np.arange(0, gap.shape[0], 64), np.arange(0, gap.shape[1], 64)
    area = np.outer(np.diff(np.r_[ys, gap.shape[0]]), np.diff(np.r_[xs, gap.shape[1]]))
    tiles = np.add.reduceat(np.add.reduceat(gap, ys, axis=0), xs, axis=1) / area
    y, x = np.unravel_index(tiles.argmax(), tiles.shape)
    Image.fromarray(np.minimum(gap * 4, 255).astype(np.uint8)).save(out / f"{view}-gap.png")
    return dict(view=view, before_variation=noise[0], after_variation=noise[1],
                fraction_gap_over_16=float((gap > 16).mean()), peak_tile=float(tiles[y, x]),
                peak_x=int(xs[x]), peak_y=int(ys[y]), **scores)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    paths = (args.before, args.after)
    (a, before, slow_before), (b, after, slow_after) = map(read, paths)
    if float(a.pop(DETAIL, 0)) != 0 or float(b.pop(DETAIL, 0)) != 1:
        parser.error("expected original bounds then packed bounds")
    if a != b or not {"core:test_clouds", "core:test_fog"} <= a.keys():
        parser.error("launch overrides must match except for terrain detail")
    if float(a.get("core:far_clusters", 1)) == 0:
        parser.error("terrain clusters are disabled")
    args.out.mkdir(parents=True, exist_ok=True)
    write_csv(args.out / "timings.csv", before + after)
    write_csv(args.out / "slow.csv", slow_before + slow_after)
    write_csv(args.out / "images.csv", [compare(view, paths, args.out) for view in VIEWS])


if __name__ == "__main__":
    main()
