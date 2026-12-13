#!/usr/bin/env python3
"""Run the game's terrain coverage checks on CPU, or check a testkit settle log."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
SETS = ("needed", "prior", "ready", "far", "waiting", "held", "above", "expected")


def extract(trace, frame, count, dest):
    """Rebase the first pick. Later picks are already relative to the preceding one."""
    state = {name: set() for name in SETS}
    written = 0
    with trace.open(encoding="utf-8") as source, dest.open("x", encoding="utf-8") as out:
        for line in source:
            if not line.strip():
                continue
            pick = json.loads(line)
            if not isinstance(pick, dict) or pick["version"] != 2:
                raise ValueError("expected a v2 WEFT_LOD_RECORD file")
            if not written:
                for name, keys in state.items():
                    keys.difference_update(map(tuple, pick[name]["remove"]))
                    keys.update(map(tuple, pick[name]["add"]))
                if pick["frame"] != frame:
                    continue
                for name, keys in state.items():
                    pick[name] = {"add": sorted(keys), "remove": []}
            out.write(json.dumps(pick, separators=(",", ":")) + "\n")
            written += 1
            if written == count:
                return
    raise ValueError(f"wanted {count} picks starting at frame {frame}, found {written}")


def check_log(path, expected):
    passed = False
    checks = 0
    failures = []
    with path.open(encoding="utf-8", errors="replace") as source:
        for line in source:
            if not any(s in line for s in ("settled", "PASS script", "FAIL script", "no such setting")):
                continue
            line = re.sub(r"\x1b\[[0-9;]*m", "", line).strip()
            if "script: lod settled after" in line:
                checks += 1
            if any(s in line for s in ("lod NOT settled", "FAIL script", "no such setting")):
                failures.append(line)
            if "PASS script" in line:
                passed = True
    if not passed:
        failures.append("missing PASS script")
    if checks < 1 or (expected is not None and checks != expected):
        failures.append(f"expected {expected or 'at least one'} completed settle checks, saw {checks}")
    if failures:
        raise ValueError("\n".join(failures))
    print(f"{path}: script passed, {checks} terrain checks settled")


def check_island(path):
    """Flag the known exposed dark water edge on this specific 16:9 route."""
    # During the first three seconds the camera is fixed and this patch is water.
    # Require a cluster for multiple frames to ignore isolated dark pixels.
    width, height = 120, 65
    raw = subprocess.check_output([
        "ffmpeg", "-nostdin", "-v", "error", "-i", str(path), "-an",
        "-vf", "fps=60,scale=320:180,format=rgb24,crop=120:65:0:95",
        "-frames:v", "180", "-f", "rawvideo", "-pix_fmt", "rgb24", "-",
    ])
    size = width * height * 3
    if len(raw) != size * 180:
        raise ValueError("island clip must contain at least 3 seconds")
    start = None
    for i in range(180):
        rgb = raw[i * size:(i + 1) * size]
        dark = sum(r < 20 and g < 20 and b < 20 for r, g, b in zip(rgb[0::3], rgb[1::3], rgb[2::3]))
        if dark > width * height * 0.03:
            if start is None:
                start = i
            if i - start >= 2:
                raise ValueError(f"inspect possible dark water edge at {start / 60:.2f}s in {path}")
        else:
            start = None
    print("Island clip: no sustained dark patch in the water sample")


def run_checks(trace):
    env = os.environ.copy()
    # Keep Cargo's dependency tracking. Never run a binary selected by file age.
    for key, default in (("CARGO_PROFILE_DEV_DEBUG", "0"), ("CARGO_PROFILE_DEV_OPT_LEVEL", "0"),
                         ("CARGO_INCREMENTAL", "0")):
        env.setdefault(key, default)
    env.pop("WEFT_LOD_TEST_TRACE", None)
    if trace:
        with trace.open("rb") as f:
            if not any(line.strip() for line in f):
                raise ValueError("empty trace")
        env["WEFT_LOD_TEST_TRACE"] = str(trace.resolve())
    cmd = ["cargo", "test", "--locked", "-p", "weft_engine", "--lib", "--", "--color", "never",
           "client::lod::replay::tests::", "coverage_waits_for_complete_children",
           "camera_lane_completes_one_group", "the_cap_edge_holds", "no_split_past_the_first",
           "under_the_cap_the_tree", "near_group_includes_neighbor", "--show-output"]
    # Cargo can exit successfully if a filter matches nothing. Require the
    # oracle and replay by name, including when this is run on another branch.
    result = subprocess.run(cmd, cwd=ROOT, env=env, stdout=subprocess.PIPE, text=True)
    print(result.stdout, end="")
    if result.returncode:
        raise ValueError(f"Cargo exited with status {result.returncode}")
    for test in ("exhaustive_flat_grid_cover", "a_recorded_pick_replays_the_same"):
        if f"::{test} ... ok" not in result.stdout:
            raise ValueError(f"missing test result for {test}")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    mode = p.add_mutually_exclusive_group()
    mode.add_argument("--trace", type=Path, help="replay this v2 JSONL in addition to the CPU checks")
    mode.add_argument("--log", type=Path, help="only check a completed testkit log for terrain settling")
    p.add_argument("--island-video", type=Path, help="with --log, scan the known island water patch using ffmpeg")
    p.add_argument("--frame", type=int, help="first recorded frame ID, not a line number")
    p.add_argument("--count", type=int, help="number of consecutive picks from --frame (default 1)")
    p.add_argument("--save", type=Path, help="keep the rebased window as a new standalone trace")
    p.add_argument("--expect-settles", type=int, help="require exactly this many successful checks in --log")
    args = p.parse_args()
    if args.frame is not None and not args.trace:
        p.error("--frame needs --trace")
    if (args.count is not None or args.save) and args.frame is None:
        p.error("--count and --save need --frame")
    if args.count is not None and args.count < 1:
        p.error("--count must be positive")
    if args.expect_settles is not None and (not args.log or args.expect_settles < 1):
        p.error("--expect-settles needs --log and a positive count")
    if args.island_video and not args.log:
        p.error("--island-video needs --log")
    if args.log:
        check_log(args.log, args.expect_settles)
        if args.island_video:
            check_island(args.island_video)
        return
    with tempfile.TemporaryDirectory() as folder:
        trace = args.trace
        if args.frame is not None:
            trace = Path(folder) / "pick.jsonl"
            extract(args.trace, args.frame, args.count or 1, trace)
            if args.save:
                with trace.open("rb") as source, args.save.open("xb") as output:
                    shutil.copyfileobj(source, output)
        run_checks(trace)


if __name__ == "__main__":
    start = time.monotonic()
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        sys.exit(f"LOD check failed: {error}")
    print(f"Elapsed including startup and build: {time.monotonic() - start:.2f}s")
