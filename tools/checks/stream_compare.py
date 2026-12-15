#!/usr/bin/env python3
"""Verify and compare controlled flights. Pair a profile manifest with each game log."""
import argparse
import csv
import hashlib
import json
import math
from pathlib import Path
from statistics import fmean

from stream_report import ANSI, read, summarize
from stream_profile import PROFILES, ROUTE, TABLE


def graphics(path, pack, overrides):
    # The launcher reports the keys it actually locked, including --view.
    pins = {}
    states = {}
    selected = not pack
    swapchain = None
    with path.open(errors="replace") as log:
        for line in log:
            line = ANSI.sub("", line)
            if "swapchain " in line and "images asked" in line:
                swapchain = line
            if "script: the launch holds " in line:
                key, _, value, *_ = line.split("script: the launch holds ", 1)[1].split()
                pins[key] = value
            if pack and f"shader pack {pack} on" in line:
                selected = True
            if "GRAPHICS1 " not in line:
                continue
            number, *pairs = line.split("GRAPHICS1 ", 1)[1].split()
            frame = int(number)
            if frame in states:
                raise ValueError(f"{path} duplicate graphics frame {frame}")
            states[frame] = {k: int(v) for k, v in (s.split("=", 1) for s in pairs)}
    if not swapchain or "3840x2160" not in swapchain or "IMMEDIATE" not in swapchain:
        raise ValueError(f"{path} could not confirm 4K IMMEDIATE presentation")
    if not selected:
        raise ValueError(f"{path} missing shader pack {pack}")
    for key, value in overrides.items():
        actual = pins.get(key)
        if key == "core:shader_pack" and not value:
            continue  # effective pack presence is verified per submission
        if actual is None or float(actual) != float(value):
            raise ValueError(f"{path} launch override {key} expected {value}, got {actual}")
    return states


def expected(manifest):
    argv = manifest["args"]
    profile = manifest["profile"]
    if profile not in PROFILES or argv.count("--config") != 1:
        raise ValueError("unknown profile or conflicting overrides")
    cfg = dict(pair.split("=", 1) for pair in argv[argv.index("--config") + 1].split(","))
    shaded = profile != "raster-baseline"
    pack = argv[argv.index("--shader-pack") + 1] if shaded else ""
    rc = int(cfg["core:radiance_cascades"])
    pt = int(profile == "experimental-rtx")
    if rc and (pt or not shaded):
        raise ValueError("invalid request for Radiance Cascades")
    if bool(int(cfg["core:gpu_probes"])) != manifest["diagnostics"]:
        raise ValueError("inconsistent timing mode")
    cfg["core:view_distance"] = argv[argv.index("--view") + 1]
    return pack, cfg, dict(width=3840, height=2160, cap=0, vsync=0, fg=0, dlss=0,
                      view=int(argv[argv.index("--view") + 1]), lod=int(cfg["core:lod_distance"]),
                      pack=int(shaded), plain=int(not shaded), rt=pt, reflect=0, pt=pt, rc=rc,
                      reach=int(cfg["core:radiance_distance"]) if rc else 0)


def score(rows, blocks, label, leg):
    result = summarize(rows, blocks)
    times = sorted(r["frame"] for r in rows)
    result.update(run=label, leg=leg, low1_fps=1000 / fmean(times[-math.ceil(len(rows) / 100):]),
                  pct_over_60hz=100 * result["over_60hz"] / len(rows),
                  rc_bound_pct=100 * fmean(r["bound"] for r in rows))
    return result


def analyse(manifest_path, log, *, probes=None):
    manifest = json.loads(manifest_path.read_text())
    if manifest.get("room") or manifest.get("sweep"):
        raise ValueError("separate scene diagnostics cannot be scored as a flight")
    pack, overrides, wanted = expected(manifest)
    states = graphics(log, pack, overrides)
    rows, scores, distance = [], [], 0
    label = manifest_path.stem
    for group, blocks in read(log, probes=probes):
        for row in group:
            i = row["id"]
            state = states.get(i, {})
            wrong = {k: (state.get(k), v) for k, v in wanted.items() if state.get(k) != v}
            if wrong or state.get("bound") not in range(1 + wanted["rc"]):
                raise ValueError(f"{label} frame {i} mismatched (actual, expected) {wrong}, bound={state.get('bound')}")
            row.update(run=label, bound=state["bound"])
        scores.append(score(group, blocks, label, group[0]["leg"]))
        rows.extend(group)
        distance += blocks
    scores.insert(0, score(rows, distance, label, "all"))
    for s in scores:
        s.update(profile=manifest["profile"], diagnostic=manifest["diagnostics"], **wanted)
    return scores, rows


def write_csv(path, rows):
    with path.open("w", newline="") as f:
        writer = csv.DictWriter(f, list(dict.fromkeys(k for r in rows for k in r)))
        writer.writeheader()
        writer.writerows(rows)


def bottlenecks(frames, probes):
    """Separate a pass's typical cost from its cost on whole-frame outliers."""
    groups = {"all": frames}
    for row in frames:
        groups.setdefault(row["leg"], []).append(row)
    for leg, group in groups.items():
        slow = sorted(group, key=lambda r: -r["frame"])[:math.ceil(len(group) / 100)]
        for metric in ("frame", "cpu_ms", "gpu_ms", "update", "record", "submit"):
            yield timing_row(leg, group, slow, "frame trace", metric, lambda r: r[metric])
        labels = sorted({k for r in group for k in probes.get(r["id"], {})})
        for key in labels:
            yield timing_row(leg, group, slow, "GPU probe", key,
                             lambda r: probes.get(r["id"], {}).get(key))


def timing_row(leg, group, slow, source, name, sample):
    # Conditional probes may be absent. Report coverage, never impute zero.
    times = sorted(v for r in group if (v := sample(r)) is not None)
    tail = [v for r in slow if (v := sample(r)) is not None]
    return dict(run=group[0]["run"], leg=leg, source=source, metric=name,
                frames=len(group), samples=len(times), mean_ms=fmean(times),
                p99_ms=times[math.ceil(0.99 * len(times)) - 1], max_ms=times[-1],
                slow_frames=len(slow), slow_samples=len(tail),
                slow_mean_ms=fmean(tail) if tail else None)


def compare_images(paths, output):
    """Inspect registered stills independently of timing. An image delta is not a quality score."""
    from PIL import Image, ImageChops, ImageStat
    from flight_report import block_metrics

    results = []
    for first, second in paths:
        with Image.open(first) as a, Image.open(second) as b:
            if a.size != b.size or a.size != (3840, 2160):
                raise ValueError(f"expected two 4K shots, got {a.size} and {b.size}")
            diff = ImageChops.difference(a.convert("RGB"), b.convert("RGB"))
            r, g, blue = diff.split()
            peak = ImageChops.lighter(ImageChops.lighter(r, g), blue)
            results.append(dict(reference=first.name, candidate=second.name,
                                mean_rgb_step=fmean(ImageStat.Stat(diff).mean),
                                changed_pct=100 * sum(peak.histogram()[17:]) / (a.width * a.height),
                                **block_metrics(a, b)))
    write_csv(output / "images.csv", results)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run", nargs=2, metavar=("MANIFEST", "LOG"), type=Path, action="append", default=[])
    parser.add_argument("--images", nargs=2, metavar=("BEFORE", "AFTER"), type=Path, action="append")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--frames", action="store_true")
    args = parser.parse_args()
    args.output.mkdir(exist_ok=True, parents=True)
    if args.images:
        compare_images(args.images, args.output)
    if not args.run:
        if not args.images:
            parser.error("supply --run or --images")
        return
    scores, names, modes = [], set(), set()
    for manifest, log in args.run:
        meta = json.loads(manifest.read_text())
        if meta.get("room") or meta.get("sweep"):
            parser.error("use stream_diagnostics.py for a scene diagnostic")
        if manifest.stem in names:
            parser.error("give each run a unique manifest filename")
        names.add(manifest.stem)
        modes.add(meta["diagnostics"])
        if len(modes) > 1:
            parser.error("keep GPU probe diagnostics separate from scores")
        if meta["presets_sha256"] != hashlib.sha256(TABLE.read_bytes()).hexdigest():
            parser.error("preset table changed since launch")
        route = Path(meta["args"][-1])
        if not route.exists():
            route = manifest.parent / route.name
        if not route.exists() and route.name == ROUTE.name:
            route = ROUTE
        if hashlib.sha256(route.read_bytes()).hexdigest() != meta["route_sha256"]:
            parser.error(f"{route} changed since launch")
        if not route.read_text().startswith(ROUTE.read_text().rstrip().removesuffix("quit")):
            parser.error("timed route differs from the reference")
        probes = {}
        results, frames = analyse(manifest, log, probes=probes if meta["diagnostics"] else None)
        write_csv(args.output / (manifest.stem + "-costs.csv"), list(bottlenecks(frames, probes)))
        scores.extend(results)
        if args.frames:
            write_csv(args.output / (manifest.stem + "-frames.csv"), frames)
        r = results[0]
        print(f"{r['run']:16} {r['fps']:6.1f} fps  {r['low1_fps']:5.1f} low  "
              f"{r['p99_ms']:5.2f} ms p99  {r['worst_ms']:5.2f} ms worst  "
              f"{r['pct_over_60hz']:5.2f}% over 16.67 ms  {r['rc_bound_pct']:5.1f}% RC bound")
    write_csv(args.output / "comparison.csv", scores)


if __name__ == "__main__":
    main()
