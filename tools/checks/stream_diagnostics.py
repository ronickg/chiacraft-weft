#!/usr/bin/env python3
"""Summarize isolated visual diagnostics. Keep capture and probe timings out of scores."""
import argparse
import json
import re
from pathlib import Path

from stream_compare import graphics, score, write_csv
from stream_report import ANSI, read

LAMP = {"off": 0, "near": 17, "far": 33, "repeat": 0}
SWEEP = {f"view{view}-rc{reach}": (view, reach) for view, order in
         [(16, (0, 17, 33)), (32, (33, 17, 0))] for reach in order}
SWEEP.update(dict.fromkeys(("all", "no-clouds", "no-shadows", "repeat"), (32, 0)))


def probes(log):
    # Each debug line is an aggregate for about one second, so skip the
    # first interval in a leg. Never join these to individual frame IDs.
    active = None
    result = []
    with log.open(errors="replace") as f:
        for raw in f:
            line = ANSI.sub("", raw)
            event = re.search(r"REC sweep ([a-z0-9-]+) (begin|end)", line)
            if event:
                active = event[1] if event[2] == "begin" else None
                skip = True
            if active and "gpu probes ms (" in line:
                if skip:
                    skip = False
                    continue
                fields = line.split("): ", 1)[1].strip().split(", ")
                row = dict(leg=active)
                for field in fields:
                    name, value = field.rsplit(" ", 1)
                    row[name] = float(value)
                result.append(row)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("log", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    meta = json.loads(args.manifest.read_text())
    argv = meta["args"]
    if not (meta.get("room") or meta.get("sweep")):
        parser.error("expected a --room or --sweep launch")
    cfg = dict(pair.split("=", 1) for pair in argv[argv.index("--config") + 1].split(","))
    states = graphics(args.log, argv[argv.index("--shader-pack") + 1], cfg)
    series = ["sweep"] if meta.get("sweep") else ["coverage", "lamp"]
    args.output.mkdir(parents=True, exist_ok=True)
    for name in series:
        if name == "sweep":
            expected = SWEEP
        else:
            view = int(argv[argv.index("--view") + 1])
            expected = ({"outbound": (view, 0)} if name == "coverage" else
                        {k: (view, v) for k, v in LAMP.items()})
        summaries = []
        for group, blocks in read(args.log, series=name, required=list(expected)):
            leg = group[0]["leg"]
            view, reach = expected[leg]
            wanted = dict(width=3840, height=2160, view=view, lod=int(cfg["core:lod_distance"]),
                          cap=0, vsync=0, rt=0, reflect=0, pt=0, fg=0, dlss=0, pack=1, plain=0)
            wanted.update(rc=int(bool(reach)), reach=reach)
            for row in group:
                g = states[row["id"]]
                if any(g[k] != v for k, v in wanted.items()) or (g["bound"] and not g["reach"]):
                    raise ValueError(f"{leg} frame {row['id']} unexpected state {g}, wanted {wanted}")
                row.update(bound=g["bound"], reach=g["reach"])
            summary = score(group, blocks, args.manifest.stem, leg)
            summaries.append(dict(summary, view=view, reach=reach))
            print(f"{leg:18} {summary['fps']:6.1f} fps  {summary['gpu_avg_ms']:5.2f} GPU ms  "
                  f"{summary['rc_bound_pct']:5.1f}% RC bound  {summary['bare_frames']} flagged")
            if name == "coverage":
                write_csv(args.output / "coverage-frames.csv", group)
        write_csv(args.output / (name + ".csv"), summaries)
    if meta.get("sweep"):
        data = probes(args.log)
        if not data:
            raise ValueError("missing GPU timing intervals")
        write_csv(args.output / "probes.csv", data)


if __name__ == "__main__":
    main()
