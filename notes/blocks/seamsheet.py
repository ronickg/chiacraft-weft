#!/usr/bin/env python3
"""Before/after contact sheets for random-variant cube textures: 4x4 blocks of random variants.

  python3 notes/blocks/seamsheet.py <before block dir> <after block dir> <out dir> [names...]

Each sheet is <out>/<name>.png: the same random layout (weights kept) before on the left, after
on the right, every pixel 5x. Without names, every block seamcheck.py checks.
"""
import os
import sys

import numpy as np
from PIL import Image, ImageDraw

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import seamcheck  # noqa: E402

N, SCALE, GAP = 4, 5, 24


def grid(folder, ctm_name, rng_seed):
    ctm = os.path.join(folder, ctm_name + ".ctm")
    names, weights = seamcheck.rules(ctm)
    tiles = [(n, w) for n, w in zip(names, weights) if w > 0]
    imgs = [np.asarray(Image.open(os.path.join(folder, n + ".png")).convert("RGB")) for n, _ in tiles]
    p = np.array([w for _, w in tiles], float)
    rng = np.random.default_rng(rng_seed)
    pick = rng.choice(len(imgs), size=(N, N), p=p / p.sum())
    rows = [np.concatenate([imgs[pick[y, x]] for x in range(N)], 1) for y in range(N)]
    g = np.concatenate(rows, 0)
    return Image.fromarray(g).resize((g.shape[1] * SCALE, g.shape[0] * SCALE), Image.NEAREST)


def sheet(before, after, out, name, seed=7):
    a = grid(os.path.join(before, name), name, seed)
    b = grid(os.path.join(after, name), name, seed)
    w, h = a.size
    im = Image.new("RGB", (w * 2 + GAP * 3, h + GAP * 2 + 18), (40, 40, 44))
    im.paste(a, (GAP, GAP + 18))
    im.paste(b, (w + GAP * 2, GAP + 18))
    d = ImageDraw.Draw(im)
    d.text((GAP, 8), f"{name}: before", fill=(230, 230, 230))
    d.text((w + GAP * 2, 8), "after", fill=(230, 230, 230))
    im.save(os.path.join(out, name + ".png"))


def main():
    before, after, out = sys.argv[1:4]
    os.makedirs(out, exist_ok=True)
    names = sys.argv[4:] or [os.path.basename(n) for n, _ in seamcheck.cube_textures()]
    for n in names:
        sheet(before, after, out, n)
        print(os.path.join(out, n + ".png"))


if __name__ == "__main__":
    main()
