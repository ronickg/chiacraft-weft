#!/usr/bin/env python3
"""Do random-variant cube textures tile with themselves and with each other?

A `method = random` texture puts any of its variants next to any other, left-right and
top-bottom. So every variant's right edge must meet every variant's left edge (itself included),
and every bottom edge every top edge, with no step bigger than the pixels inside the texture.

  python3 notes/blocks/seamcheck.py            # list every block, exit 1 if one fails
  python3 notes/blocks/seamcheck.py --fails    # only the failures

The step across an edge is the mean colour difference between the two touching pixel columns
(rows). The texture's own contrast is the same difference between neighbouring columns (rows)
inside its variants. A pair fails when its step is over LIMIT times that contrast.

Cutouts (plants, leaves, mushrooms: any see-through pixel) are skipped: their edges are air.
So are tiles a rule gives weight 0, which never show.
"""
import glob
import os
import re
import sys

import numpy as np
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
LIMIT = 1.25
SKIP = {"testkit"}  # testkit/varied is a fixture made to look different


def rules(path):
    """(tiles, weights) of the random rule in a .ctm file, or None."""
    text = open(path).read()
    kv = dict(
        (k.strip().lower(), v.strip())
        for k, v in (l.split("=", 1) for l in text.splitlines() if "=" in l and not l.lstrip().startswith("#"))
    )
    if kv.get("method", "").lower() != "random":
        return None
    names = []
    for t in kv.get("tiles", "").split():
        m = re.fullmatch(r"(.*?)(\d+)-(\d+)", t)
        if m:
            names += [f"{m[1]}{i}" for i in range(int(m[2]), int(m[3]) + 1)]
        else:
            names.append(t)
    w = [float(x) for x in kv.get("weights", "").split()]
    avg = sum(w) / len(w) if w else 1.0
    weights = [w[i] if i < len(w) else avg for i in range(len(names))]
    return names, weights


def tile_path(ctm, name):
    folder = os.path.dirname(ctm)
    if name == "<default>":
        return None
    if ":" in name:
        return None  # another texture's path: not used by our cube blocks
    return os.path.join(folder, name + ".png")


def variants(ctm):
    r = rules(ctm)
    if not r:
        return None
    out = []
    for name, w in zip(*r):
        if w <= 0:
            continue
        p = tile_path(ctm, name)
        if p is None or not os.path.exists(p):
            continue
        out.append((p, np.asarray(Image.open(p).convert("RGBA")).astype(float)))
    return out


def contrast(imgs, axis):
    """Mean step between neighbouring columns (axis 1) or rows (axis 0) inside the variants."""
    return float(np.mean([np.abs(np.diff(a[..., :3], axis=axis)).sum(-1).mean() for a in imgs]))


def step(a, b, axis):
    """a's right (bottom) edge against b's left (top) edge."""
    if axis == 1:
        return float(np.abs(a[:, -1, :3] - b[:, 0, :3]).sum(-1).mean())
    return float(np.abs(a[-1, :, :3] - b[0, :, :3]).sum(-1).mean())


def score(imgs):
    """Worst ratio of edge step to inner contrast over every ordered pair, both directions."""
    worst = {}
    for axis, side in ((1, "right|left"), (0, "bottom|top")):
        c = contrast(imgs, axis)
        r = [[step(a, b, axis) / c for b in imgs] for a in imgs]
        worst[side] = (max(max(row) for row in r), np.array(r))
    return worst


def cube_textures():
    for ctm in sorted(glob.glob(os.path.join(ROOT, "mods/*/assets/textures/block/**/*.ctm"), recursive=True)):
        mod = os.path.relpath(ctm, os.path.join(ROOT, "mods")).split(os.sep)[0]
        if mod in SKIP:
            continue
        vs = variants(ctm)
        if not vs:
            continue
        if any((a[..., 3] < 255).any() for _, a in vs):
            continue  # cutout
        name = os.path.relpath(os.path.dirname(ctm), ROOT)
        yield name, vs


def main():
    only_fails = "--fails" in sys.argv
    fails = []
    for name, vs in cube_textures():
        w = score([a for _, a in vs])
        bad = max(v for v, _ in w.values())
        ok = bad <= LIMIT
        if not ok:
            fails.append(name)
        if not ok or not only_fails:
            parts = "  ".join(f"{k} {v:.2f}" for k, (v, _) in w.items())
            print(f"{'ok  ' if ok else 'FAIL'} {name:70s} {len(vs)} variants  {parts}")
    print(f"\n{len(fails)} failing (limit {LIMIT}x inner contrast)")
    sys.exit(1 if fails else 0)


if __name__ == "__main__":
    main()
