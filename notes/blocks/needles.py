"""Pine needle leaf tile drawn by code (variety art, 12-03): Codex could not draw 1-px needle lines at 32 px
(garrigue gp_lv, gp_sp3 kept in the archive). Bundles of long straight needles burst from brown twig
ends, wrapped so the tile repeats; two layers (dark short under, lighter long over), lighter tips.

    python3 notes/blocks/needles.py OUT.png [seed] [bundles] [needles] [len_min] [len_max]
"""
import math
import random
import sys

import numpy as np
from PIL import Image

DARK = [(0x22, 0x3c, 0x1c), (0x2a, 0x4a, 0x22)]
MID = [(0x3a, 0x5e, 0x2c), (0x4e, 0x76, 0x38)]
TIP = [(0x64, 0x8e, 0x46), (0x7e, 0xa2, 0x5a)]
TWIG = [(0x5a, 0x40, 0x30), (0x4a, 0x34, 0x26)]


def draw(seed=7, bundles=9, needles=13, lmin=5, lmax=9, n=32):
    rnd = random.Random(seed)
    a = np.zeros((n, n, 4), np.uint8)

    def put(x, y, c):
        a[int(round(y)) % n, int(round(x)) % n] = (*c, 255)

    # bundles scattered at random (Ronald 12-03: the jittered grid showed as a grid in a 3x3): dart throwing
    # with a wrap-aware minimum gap, so they spread without lining up; each its own size, spread and lean
    def gap(p, q):
        dx = min(abs(p[0] - q[0]), n - abs(p[0] - q[0]))
        dy = min(abs(p[1] - q[1]), n - abs(p[1] - q[1]))
        return math.hypot(dx, dy)

    pts, tries = [], 0
    while len(pts) < bundles and tries < 5000:
        tries += 1
        p = (rnd.uniform(0, n), rnd.uniform(0, n))
        if all(gap(p, q) > n * 0.17 for q in pts):
            pts.append(p)
    looks = [(rnd.uniform(-math.pi, math.pi), rnd.uniform(0.55, 1.0), rnd.uniform(0.7, 1.25), rnd.randint(needles - 4, needles + 2))
             for _ in pts]  # lean, spread (part of a full circle), size, needle count
    for layer, (cols, lo, hi) in enumerate([(DARK, lmin - 2, lmax - 3), (MID, lmin, lmax)]):
        for (cx, cy), (lean, spread, size, cnt) in zip(pts, looks):
            for j in range(cnt):
                ang = lean + (j / cnt - 0.5) * 2 * math.pi * spread + rnd.uniform(-0.18, 0.18)
                ln = max(2, round(rnd.randint(lo, hi) * size))
                c = rnd.choice(cols)
                for s in range(1, ln + 1):
                    put(cx + math.cos(ang) * s, cy + math.sin(ang) * s, rnd.choice(TIP) if (layer and s == ln) else c)
    # holes: a big empty patch repeats every 32 px and shows as a lattice when tiled, so small extra
    # bundles go where the nearest needle (wrapped) is farthest, until none is more than 3 px away
    def holes():
        solid = np.argwhere(a[..., 3] > 0)
        best = (0, None)
        for y in range(n):
            for x in range(n):
                dy = np.abs(solid[:, 0] - y); dx = np.abs(solid[:, 1] - x)
                d = np.sqrt(np.minimum(dy, n - dy) ** 2 + np.minimum(dx, n - dx) ** 2).min()
                if d > best[0]:
                    best = (d, (x, y))
        return best

    for _ in range(20):
        d, at = holes()
        if d <= 3:
            break
        cx, cy = at
        lean = rnd.uniform(-math.pi, math.pi)
        for j in range(8):
            ang = lean + (j / 8 - 0.5) * 2 * math.pi * 0.8 + rnd.uniform(-0.2, 0.2)
            ln = rnd.randint(3, 5)
            c = rnd.choice(MID)
            for s in range(1, ln + 1):
                put(cx + math.cos(ang) * s, cy + math.sin(ang) * s, rnd.choice(TIP) if s == ln else c)
        pts.append((cx, cy))
    for cx, cy in pts:
        put(cx, cy, TWIG[0]); put(cx + 1, cy, TWIG[1])
    return Image.fromarray(a, "RGBA")


if __name__ == "__main__":
    args = [int(v) for v in sys.argv[2:]]
    draw(*args).save(sys.argv[1])
    a = np.asarray(Image.open(sys.argv[1]))[..., 3]
    print(sys.argv[1], f"open {100 * (a == 0).mean():.0f}%")
