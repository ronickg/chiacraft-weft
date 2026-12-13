#!/usr/bin/env python3
"""Join --frame-trace by submission ID and summarize linear camera moves."""
import argparse
import csv
import json
import math
import re
from collections import Counter
from datetime import datetime, timedelta
from pathlib import Path
from statistics import fmean, median

SUSTAIN_ROUNDS = 4
CPU = "frame update ui_cpu acquire record submit".split()
GPU = "upload compute pre_world world translucent effects ui_gpu rest".split()
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def gpu_samples(path, launch, clock_reasons=False):
    """Align one GPU's nvidia-smi samples with a local launch HH:MM:SS.ss marker."""
    if launch is None:
        raise ValueError("GPU telemetry requires a launch HH:MM:SS.ss line in the game log")
    samples = []
    with path.open(newline="") as stream:
        for row in csv.reader(stream, skipinitialspace=True):
            if not row:
                continue
            stamp = datetime.strptime(row[0], "%Y/%m/%d %H:%M:%S.%f")
            if not samples:
                start = datetime.combine(stamp.date(), launch)
                # Launch and the first sample can straddle midnight.
                if start - stamp > timedelta(hours=12):
                    start -= timedelta(days=1)
                elif stamp - start > timedelta(hours=12):
                    start += timedelta(days=1)
                if abs((stamp - start).total_seconds()) > 3:
                    raise ValueError("expected telemetry to begin at game launch")
            elapsed = (stamp - start).total_seconds()
            if samples and elapsed <= samples[-1][0]:
                raise ValueError("expected chronological samples from one GPU")
            point = (elapsed, float(row[1].split()[0]), float(row[2].split()[0]))
            if clock_reasons:
                if len(row) < 6 or not re.fullmatch(r"0[xX][0-9a-fA-F]+", row[5].strip()):
                    raise ValueError("expected the NVIDIA active clock reason mask in telemetry column six")
                # NVML software and hardware thermal slowdown flags, excluding power caps.
                point += (bool(int(row[5], 16) & (0x20 | 0x40)),)
            samples.append(point)
    return samples


def probe_intervals(fields):
    # WorldRender::emit starts a new sequence in each pass. The repeated
    # world_cubes label ends the interval *before* the next LOD group.
    totals = Counter()
    previous = None
    for field in fields:
        name, ms = field.rsplit("=", 1)
        value = float(ms)
        totals["probe_" + name] += value
        if previous and previous[0] == "world_cubes":
            if name == "world_lod_glass":
                # Older builds had a single marker from the end of world
                # through sky and the far slab. Preserve that aggregate.
                if "probe_late_sky" in totals:
                    totals["interval_far_slab"] += previous[1]
                    totals["interval_before_glass"] += sum(
                        totals["probe_late_" + part] for part in ("depth", "copy", "clouds", "sky")
                    )
                totals["interval_before_glass"] += previous[1]
            elif name in ("world_lod_mask", "world_lod_open", "world_lod_end", "world_lod_forest"):
                totals["interval_before_solid_lod"] += previous[1]
            else:
                totals["interval_unclassified"] += previous[1]
        previous = name, value
    if previous and previous[0] == "world_cubes":
        totals["interval_unclassified"] += previous[1]
    if "probe_late_slab" in totals:
        # A dedicated marker after the slab removes the ambiguity of a
        # world_cubes marker with zero CPU-side LOD draws. Keep that small
        # setup interval in the legacy aggregate so no work disappears.
        totals["interval_far_slab"] = totals["probe_late_slab"] + totals.get("interval_far_slab", 0)
        totals["interval_before_glass"] = totals["interval_far_slab"] + sum(
            totals["probe_late_" + part] for part in ("depth", "copy", "clouds", "sky")
        )
        return totals
    # Settled glass can live entirely in the GPU table. Without a CPU
    # glass marker the slab shares late_surfaces with near draws. Count
    # only the known preparation cost, once, for the legacy aggregate.
    if "probe_table_glass" in totals and "probe_world_lod_glass" not in totals:
        totals["interval_before_glass"] = sum(
            totals["probe_late_" + part] for part in ("depth", "copy", "clouds", "sky")
        )
    return totals


def read_run(path, telemetry=None, sustain=False, clock_reasons=False):
    launch = None
    cpu, gpu, scenes = {}, {}, []
    active = None
    passed = False
    holes = 0
    settles = 0
    for line in path.read_text(errors="replace").splitlines():
        line = ANSI.sub("", line)
        if telemetry and line.startswith("launch "):
            launch = datetime.strptime(line.split(maxsplit=1)[1].strip(), "%H:%M:%S.%f").time()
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
            # Each repositioned shot must settle. Sustained laps continue
            # from the last endpoint without a teleport or a settling pause.
            expected = min(len(scenes) + 1, 4) if sustain else len(scenes) + 1
            if settles != expected:
                raise ValueError("missing or unexpected terrain settle before flight")
            active = {"ids": [], "holes": 0}
            if telemetry:
                active["start"] = float(line.split()[0])
            scenes.append(active)
        # These delayed GPU counters belong to an older frame slot. Keep
        # their sampling window separate from submission-paired timings.
        if active is not None and "far clusters:" in line:
            hit = re.search(r"far clusters: (\d+) of (\d+) quads skipped", line)
            if hit:
                active.setdefault("clusters", []).append(tuple(map(int, hit.groups())))
        if active is not None and "water pipeline:" in line:
            match = re.search(r"water pipeline: (\d+) of (\d+) near draws", line)
            if match:
                active.setdefault("water", []).append(tuple(map(int, match.groups())))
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
                probes = probe_intervals(row[16:])
                gpu[source] = dict(parts, gpu=sum(parts.values()), **probes)
        if "script: travel linear done" in line:
            if telemetry and active is not None:
                active["end"] = float(line.split()[0])
            active = None
    if not passed or active or not scenes or settles != (4 if sustain else len(scenes)):
        raise ValueError("missing successful script end or incomplete travel")
    if telemetry:
        samples = gpu_samples(telemetry, launch, clock_reasons)
        for scene in scenes:
            points = [p for p in samples if scene["start"] <= p[0] < scene["end"]]
            times = [scene["start"], *(p[0] for p in points), scene["end"]]
            if not points or any(b - a > 2.5 for a, b in zip(times, times[1:])):
                raise ValueError("incomplete GPU telemetry during flight")
            scene["telemetry"] = dict(clock_samples=len(points),
                                      median_clock_mhz=median(p[2] for p in points),
                                      peak_temp_c=max(p[1] for p in points))
            if clock_reasons:
                scene["telemetry"]["thermal_samples"] = sum(p[3] for p in points)
    return cpu, gpu, scenes, holes


def write_csv(path, records):
    columns = list(dict.fromkeys(k for row in records for k in row))
    with path.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=columns)
        writer.writeheader()
        writer.writerows(records)


def pacing(times):
    ordered = sorted(times)
    mean = fmean(ordered)
    return dict(frames=len(ordered), fps=1000/mean, mean_ms=mean,
                p99_ms=ordered[math.ceil(.99 * len(ordered))-1], max_ms=ordered[-1],
                over_16_67=sum(t > 1000/60 for t in ordered),
                over_20=sum(t > 20 for t in ordered),
                over_33_33=sum(t > 1000/30 for t in ordered))


def sustained_window(rows, legs):
    """Pool raw frames for whole round trips, independently of the thermal samples."""
    names = {leg["scene"] for leg in legs}
    window = [r for r in rows if r["scene"] in names]
    matched = [r for r in window if "gpu" in r]
    result = pacing(r["frame"] for r in window)
    result["paired"] = len(matched)
    for key in ("gpu", "effects", "world", "translucent"):
        result[key] = fmean(r[key] for r in matched)
    result["gpu_gap_ms"] = result["gpu"] - 1000 / 60
    if "median_clock_mhz" in legs[0]:
        result["peak_temp_c"] = max(leg["peak_temp_c"] for leg in legs)
        result["median_leg_clock_mhz"] = median(leg["median_clock_mhz"] for leg in legs)
    if "thermal_samples" in legs[0]:
        result["thermal_samples"] = sum(leg["thermal_samples"] for leg in legs)
        result["clock_samples"] = sum(leg["clock_samples"] for leg in legs)
    return result


def summarize(path, out, telemetry=None, sustain=False, clock_reasons=False):
    cpu, gpu, scenes, holes = read_run(path, telemetry, sustain, clock_reasons)
    names = ["sunset", "day", "day-detail", "sunset-detail"]
    if sustain:
        for lap in range(1, SUSTAIN_ROUNDS + 1):
            names.extend([f"return-{lap}", f"approach-{lap}"])
    if len(scenes) != len(names):
        raise ValueError(f"expected {len(names)} camera moves, got {len(scenes)}")
    summaries, rows = [], []
    for name, scene in zip(names, scenes):
        ids = scene["ids"]
        if not ids or ids != list(range(ids[0], ids[-1] + 1)) or ids[-1] not in cpu:
            raise ValueError(f"{name} has gaps in frame data")
        times = [cpu[i]["frame"] for i in ids]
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
        report = dict(scene=name, paired=len(matched), detailed=detail, holes=scene["holes"],
                      **pacing(times))
        report.update(scene.get("telemetry", {}))
        if water := scene.get("water"):
            specialized, total = map(sum, zip(*water))
            report.update(water_draws=specialized, near_translucent_draws=total)
            if total:
                report["water_draw_percent"] = 100 * specialized / total
        if samples := scene.get("clusters"):
            skipped = sum(s[0] for s in samples)
            eligible = sum(s[1] for s in samples)
            report.update(cluster_samples=len(samples), cluster_skipped=skipped,
                          cluster_eligible=eligible, cluster_skip_percent=100 * skipped / max(eligible, 1))
        report["table_frames"] = sum("probe_table_land" in r for r in matched)
        # Zero for absent passes. A missing query never counts as a fast frame.
        for k in keys:
            report[k] = fmean(r.get(k, 0) for r in matched)
        for k in CPU[1:]:
            report[k] = fmean(cpu[i][k] for i in ids)
        summaries.append({k: round(v, 4) if isinstance(v, float) else v for k, v in report.items()})
        rows.extend(dict(scene=name, submission=i, **cpu[i], **gpu.get(i, {})) for i in ids)
        print(f"{name:15} {report['fps']:6.2f} fps  p99 {report['p99_ms']:6.2f} ms  "
              f"GPU {report['gpu']:6.2f} ms  paired {len(matched)}/{len(ids)}  holes {scene['holes']}")
        if "cluster_samples" in report:
            print(f"  terrain clusters skipped {report['cluster_skip_percent']:.2f}% of eligible quads "
                  f"({report['cluster_samples']} delayed samples)")
        if "probe_table_land" in report:
            # The normal terrain path draws settled tiles in page order.
            # Other per-kind markers describe the CPU remainder only.
            print(f"  settled terrain table in {report['table_frames']}/{len(matched)} frames: "
                  f"depth {report.get('probe_table_depth', 0):.3f} ms, "
                  f"opaque {report['probe_table_land']:.3f} ms, "
                  f"translucent {report.get('probe_table_glass', 0):.3f} ms")
        if "water_draw_percent" in report:
            print(f"  water-only shader {report['water_draw_percent']:.1f}% of near translucent draws")
        if "probe_late_slab" in report:
            print(f"  far slab {report['probe_late_slab']:.3f} ms, remaining surfaces {report.get('probe_late_surfaces', 0):.3f} ms")
        if "probe_post_final" in report:
            print(f"  final draw {report['probe_post_final']:.3f} ms of {report['effects']:.3f} ms effects")
        if "probe_late_surfaces" in report:
            # Keep cloud preparation and sky shading out of water/glass costs.
            sky = report["probe_late_sky"] + report.get("probe_late_clouds", 0)
            surfaces = (report["probe_late_surfaces"] + report.get("interval_far_slab", 0)
                        + report.get("probe_world_lod_glass", 0) + report.get("probe_table_glass", 0))
            print(f"  translucent {report['translucent']:.3f} ms including "
                  f"sky and clouds {sky:.3f} ms, water and glass {surfaces:.3f} ms")
    write_csv(out / "frames.csv", rows)
    write_csv(out / "summary.csv", summaries)
    result = dict(outside_move_holes=holes, scenes=summaries)
    if sustain:
        # Pool raw frames. Averaging leg FPS or p99 would weight short and
        # long legs equally and hide isolated hitches.
        # Fix the late window by route, never by temperature or measured FPS.
        for label, legs in (("sustained", summaries[4:]), ("last_two_round_trips", summaries[-4:])):
            stats = sustained_window(rows, legs)
            result[label] = stats
            thermal = ""
            if telemetry:
                thermal = f"  peak {stats['peak_temp_c']:.1f} C  median leg clock {stats['median_leg_clock_mhz']:.0f} MHz"
            if "thermal_samples" in stats:
                thermal += f"  thermal slowdown {stats['thermal_samples']}/{stats['clock_samples']} samples"
            print(f"{label:20} {stats['fps']:6.2f} fps  p99 {stats['p99_ms']:6.2f} ms  "
                  f"{stats['over_20']}/{stats['frames']} frames over 20 ms  "
                  f"GPU vs 60 fps budget {stats['gpu_gap_ms']:+.2f} ms{thermal}")
    (out / "summary.json").write_text(json.dumps(result, indent=2))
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


def block_metrics(a, b):
    """Luma SSIM in non-overlapping 8x8 blocks. Coordinates are in source pixels."""
    import numpy as np

    def blocks(image):
        w, h = image.size
        gray = np.asarray(image.convert("L"), dtype=np.float32)
        padded = np.pad(gray, ((0, -h % 8), (0, -w % 8)), mode="edge")
        return padded.reshape(padded.shape[0] // 8, 8, -1, 8)

    x, y = blocks(a), blocks(b)
    def avg(z):
        return z.mean(axis=(1, 3))
    u, v = avg(x), avg(y)
    c1, c2 = (0.01 * 255)**2, (0.03 * 255)**2
    var_x, var_y = np.maximum(avg(x*x) - u*u, 0), np.maximum(avg(y*y) - v*v, 0)
    cov = avg(x*y) - u*v
    score = (2*u*v + c1) * (2*cov + c2) / ((u*u + v*v + c1) * (var_x + var_y + c2))
    row, col = np.unravel_index(score.argmin(), score.shape)
    return dict(ssim_8x8=float(score.mean()), worst_ssim=float(score[row, col]),
                worst_x=int(col*8), worst_y=int(row*8))


def temporal_report(paths, out):
    """Locate abrupt changes and one-sample reversals in a fixed-camera sequence."""
    import numpy as np
    from PIL import Image

    if len(paths) < 3:
        raise ValueError("need three or more ordered images from one camera hold")
    rows = []
    previous = delta = None
    for path in paths:
        with Image.open(path) as image:
            current = np.asarray(image.convert("L"), dtype=np.int16)
        if previous is not None:
            if current.shape != previous.shape:
                raise ValueError(f"hold resolution changed at {path}")
            step = current - previous
            row = dict(frame=path.name, mean_step=float(np.abs(step).mean()),
                       fraction_step_over_16=float((np.abs(step) > 16).mean()))
            if delta is not None:
                # Change in both directions across the same pixel. Exclude
                # monotone exposure ramps. Attribute it to the middle sample.
                bounce = np.where((step < 0) != (delta < 0), np.minimum(abs(step), abs(delta)), 0)
                h, w = bounce.shape
                yi, xi = np.arange(0, h, 64), np.arange(0, w, 64)
                area = np.minimum(h-yi, 64)[:, None] * np.minimum(w-xi, 64)
                tiles = np.add.reduceat(np.add.reduceat(bounce, yi, axis=0), xi, axis=1) / area
                i, j = np.unravel_index(tiles.argmax(), tiles.shape)
                rows[-1].update(mean_reversal=float(bounce.mean()), fraction_reversal_over_16=float((bounce > 16).mean()),
                                peak_tile=float(tiles[i, j]), peak_x=int(xi[j]), peak_y=int(yi[i]))
            rows.append(row)
            delta = step
        previous = current
    write_csv(out, rows)



def compare_shots(before, after, out):
    try:
        import numpy
    except ImportError:
        print("NumPy missing, skipping block SSIM")
        numpy = None
    from PIL import Image, ImageChops, ImageStat

    stats = []
    for name in ("sunset", "sunset-coast", "day", "day-coast", "day-detail", "sunset-detail"):
        images = [Image.open(folder / (name + ".png")).convert("RGB") for folder in (before, after)]
        a, b = images
        if a.size != b.size:
            raise ValueError(f"resolution changed for {name}")
        scores = block_metrics(a, b) if numpy is not None else {}
        diff = ImageChops.difference(a, b)
        peak = ImageChops.lighter(*diff.split()[:2])
        peak = ImageChops.lighter(peak, diff.getchannel("B"))
        count = sum(peak.histogram()[17:])
        diff.point(lambda p: min(255, p*4)).save(out / (name + "-diff.png"))
        stats.append(dict(scene=name, mean_abs_rgb=fmean(ImageStat.Stat(diff).mean),
                          fraction_over_16=count / (a.width * a.height), **scores))
    write_csv(out / "images.csv", stats)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--reference", type=Path, help="earlier report for this rig and route")
    parser.add_argument("--sustain", action="store_true", help="include the additional sunset round trips")
    parser.add_argument("--telemetry", type=Path, help="single-GPU nvidia-smi CSV started at launch")
    parser.add_argument("--clock-reasons", action="store_true", help="decode NVIDIA thermal limits from CSV column six")
    parser.add_argument("--shots", nargs=2, type=Path, metavar=("BEFORE", "AFTER"))
    parser.add_argument("--hold", nargs="+", type=Path, help="ordered PNG samples from one stationary camera")
    args = parser.parse_args()
    if args.clock_reasons and not args.telemetry:
        parser.error("--clock-reasons requires --telemetry")
    args.out.mkdir(parents=True, exist_ok=False)
    summaries = summarize(args.log, args.out, args.telemetry, args.sustain, args.clock_reasons)
    if args.reference:
        compare(args.out, summaries, args.reference)
    if args.hold:
        temporal_report(args.hold, args.out / "hold.csv")
    if args.shots:
        compare_shots(*args.shots, args.out)


if __name__ == "__main__":
    main()
