#!/usr/bin/env python3
"""Build an offline preset comparison next to comparison.csv and original PNGs."""
import argparse
import csv
import html
import json
import re
from pathlib import Path
from urllib.parse import quote


def viewer(folder, device):
    with (folder / "comparison.csv").open() as f:
        data = list(csv.DictReader(f))
    rows = []
    for r in data:
        if r["leg"] != "all":
            continue
        run = r["run"]
        if not re.fullmatch(r"[A-Za-z0-9_-]+", run):
            raise ValueError(f"unexpected run name {run}")
        manifest = json.loads((folder / (run + ".json")).read_text())
        route = Path(manifest["args"][-1])
        shots = {}
        for scene in ("ridge", "valley", "pine"):
            name = f"{route.stem}-{scene}.png"
            if (folder / name).is_file():
                shots[scene] = quote(name)
        label = r["profile"].removesuffix("-raster").title()
        if any(row["label"] == label for row in rows):
            label = run
        rows.append(dict(label=label, run=run, images=shots, frames_file=(folder / (run + "-frames.csv")).exists(), **{k: float(r[k]) for k in
                         "fps low1_fps p99_ms worst_ms pct_over_60hz view lod gpu_avg_ms frames bare_frames "
                         "rc_bound_pct reach".split()}))
    if not rows:
        raise ValueError("missing whole-flight scores")
    template = Path(__file__).with_name("stream_view.html").read_text()
    report = template.replace("__ROWS__", json.dumps(rows).replace("<", r"\u003c"))
    report = report.replace("__DEVICE__", html.escape(device))
    (folder / "index.html").write_text(report)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="output of stream_compare.py with its manifests")
    parser.add_argument("--device", default="Native 4K")
    options = parser.parse_args()
    viewer(options.folder, options.device)
