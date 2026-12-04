"""Magenta fringe off cut tiles (variety art, 12-03): a cutout's edge pixels that kept the magenta
background's purple (green far below both red and blue, blue near red) take the colour of their
most common opaque non-fringe neighbour, or go clear if they have none. Pink and purple flowers
stay: their blue sits well under their red, or their green is not that low.

    python3 notes/blocks/defringe.py NAME [NAME ...]     # tiles/<NAME>.png in place
"""
import os
import sys

import numpy as np
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))


def fringe(a):
    r, g, b, al = (a[..., i].astype(int) for i in range(4))
    return (al > 0) & (g < 0.6 * np.minimum(r, b)) & (b > 0.8 * r) & (r > 60)


def clean(a):
    a = a.copy()
    f = fringe(a)
    h, w = f.shape
    for y, x in zip(*np.nonzero(f)):
        cols = [tuple(a[(y + dy) % h, (x + dx) % w, :3]) for dy in (-1, 0, 1) for dx in (-1, 0, 1)
                if (dy or dx) and a[(y + dy) % h, (x + dx) % w, 3] > 0 and not f[(y + dy) % h, (x + dx) % w]]
        if cols:
            a[y, x, :3] = max(set(cols), key=cols.count)
        else:
            a[y, x, 3] = 0
    return a, int(f.sum())


if __name__ == "__main__":
    for n in sys.argv[1:]:
        p = os.path.join(HERE, "tiles", n + ".png")
        a, k = clean(np.asarray(Image.open(p).convert("RGBA")))
        Image.fromarray(a, "RGBA").save(p)
        print(f"{n}: {k} fringe pixels")
