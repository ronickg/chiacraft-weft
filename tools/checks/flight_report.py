#!/usr/bin/env python3
"""Join --frame-trace by submission ID and summarize linear camera moves."""
import argparse
import csv
import json
import math
import re
from collections import Counter
from pathlib import Path
from statistics import fmean

CPU = "frame update ui_cpu acquire record submit".split()
GPU = "upload compute pre_world world translucent effects ui_gpu rest".split()
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def read_run(path):
    cpu, gpu, scenes = {}, {}, []
    active = None
    passed = False
    holes = 0
    settles = 0
    for line in path.read_text(errors="replace").splitlines():
        line = ANSI.sub("", line)
        if "script: lod NOT settled" in line or "FAIL script" in line:
            raise ValueError(line.strip())
        if "script: lod settled after" in line:
            settles += 1
        if "PASS script" in line:
            passed = True
        drawn = re.search(r"world drawn: .*?, ([0-9]+)k distant quads", line)
        if drawn and active is not None and int(drawn[1]) == 0:
            raise ValueError("island scene has no distant terrain")
        if "lod hole:" in line:
            if active is None:
                holes += 1
            else:
                active["holes"] += 1
        if "script: travel linear:" in line:
            if active is not None:
                raise ValueError("overlapping camera moves")
            active = {"ids": [], "holes": 0}
            scenes.append(active)
        if "FLIGHT1 " in line:
            row = line.split("FLIGHT1 ", 1)[1].split()
            frame = int(row[0])
            if frame in cpu:
                raise ValueError(f"duplicate CPU frame {frame}")
            cpu[frame] = dict(zip(CPU, map(float, row[1:7]), strict=True))
            if active is not None:
                # Travel starts in update. This row describes the preceding frame.
                active["ids"].append(frame + 1)
            if len(row) > 7:
                source = int(row[7])
                if source in gpu:
                    raise ValueError(f"duplicate GPU submission {source}")
                parts = dict(zip(GPU, map(float, row[8:16]), strict=True))
                probes = Counter()
                for field in row[16:]:
                    name, ms = field.rsplit("=", 1)
                    probes["probe_" + name] += float(ms)
                gpu[source] = dict(parts, gpu=sum(parts.values()), **probes)
        if "script: travel linear done" in line:
            active = None
    if not passed or active or not scenes or settles != len(scenes):
        raise ValueError("missing successful script end or incomplete travel")
    return cpu, gpu, scenes, holes


def write_csv(path, records):
    columns = list(dict.fromkeys(k for row in records for k in row))
    with path.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=columns)
        writer.writeheader()
        writer.writerows(records)


def summarize(path, out):
    cpu, gpu, scenes, holes = read_run(path)
    names = ["sunset", "day", "day-detail", "sunset-detail"]
    if len(scenes) != len(names):
        raise ValueError(f"expected four camera moves, got {len(scenes)}")
    summaries, rows = [], []
    for name, scene in zip(names, scenes):
        ids = scene["ids"]
        if not ids or ids != list(range(ids[0], ids[-1] + 1)) or ids[-1] not in cpu:
            raise ValueError(f"{name} has gaps in frame data")
        times = sorted(cpu[i]["frame"] for i in ids)
        matched = [gpu[i] for i in ids if i in gpu]
        if not matched:
            raise ValueError(f"{name} has no completed GPU timings")
        keys = sorted(set().union(*(r.keys() for r in matched)))
        if len(matched) != len(ids):
            print(f"Warning: {len(ids) - len(matched)} GPU queries missing on {name}")
        detail = sum(any(k.startswith("probe_") for k in r) for r in matched)
        if detail != (len(matched) if name.endswith("-detail") else 0):
            raise ValueError(f"unexpected probe state for {name}")
        if not 10.9 <= sum(times) / 1000 <= 11.5:
            raise ValueError(f"{name} did not cover the full 11-second move")
        mean = fmean(times)
        report = dict(scene=name, frames=len(ids), paired=len(matched), detailed=detail,
                      holes=scene["holes"], fps=1000/mean, mean_ms=mean,
                      p99_ms=times[math.ceil(.99 * len(ids))-1], max_ms=times[-1],
                      over_16_67=sum(t > 1000/60 for t in times),
                      over_33_33=sum(t > 1000/30 for t in times))
        # Zero for absent passes. A missing query never counts as a fast frame.
        for k in keys:
            report[k] = fmean(r.get(k, 0) for r in matched)
        for k in CPU[1:]:
            report[k] = fmean(cpu[i][k] for i in ids)
        summaries.append({k: round(v, 4) if isinstance(v, float) else v for k, v in report.items()})
        rows.extend(dict(scene=name, submission=i, **cpu[i], **gpu.get(i, {})) for i in ids)
        print(f"{name:15} {1000/mean:6.2f} fps  p99 {report['p99_ms']:6.2f} ms  "
              f"GPU {report['gpu']:6.2f} ms  paired {len(matched)}/{len(ids)}  holes {scene['holes']}")
    write_csv(out / "frames.csv", rows)
    write_csv(out / "summary.csv", summaries)
    (out / "summary.json").write_text(json.dumps(dict(outside_move_holes=holes, scenes=summaries), indent=2))
    return summaries


def compare(out, summaries, reference):
    previous = json.loads((reference / "summary.json").read_text())["scenes"]
    changes = []
    for a, b in zip(previous, summaries, strict=True):
        if a["scene"] != b["scene"]:
            raise ValueError("scene order differs")
        delta = {k: round(b[k]-a[k], 4) for k in b.keys() & a.keys() if k != "scene"}
        changes.append(dict(scene=b["scene"], **dict(sorted(delta.items()))))
    write_csv(out / "delta.csv", changes)


def compare_shots(before, after, out):
    from PIL import Image, ImageChops, ImageStat

    stats = []
    for name in ("sunset", "sunset-coast", "day", "day-coast", "day-detail", "sunset-detail"):
        images = [Image.open(folder / (name + ".png")).convert("RGB") for folder in (before, after)]
        a, b = images
        if a.size != b.size:
            raise ValueError(f"resolution changed for {name}")
        diff = ImageChops.difference(a, b)
        peak = ImageChops.lighter(*diff.split()[:2])
        peak = ImageChops.lighter(peak, diff.getchannel("B"))
        count = sum(peak.histogram()[17:])
        diff.point(lambda p: min(255, p*4)).save(out / (name + "-diff.png"))
        stats.append(dict(scene=name, mean_abs_rgb=fmean(ImageStat.Stat(diff).mean),
                          fraction_over_16=count / (a.width * a.height)))
    write_csv(out / "images.csv", stats)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--reference", type=Path, help="earlier report for this rig and route")
    parser.add_argument("--shots", nargs=2, type=Path, metavar=("BEFORE", "AFTER"))
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=False)
    summaries = summarize(args.log, args.out)
    if args.reference:
        compare(args.out, summaries, args.reference)
    if args.shots:
        compare_shots(*args.shots, args.out)


if __name__ == "__main__":
    main()
