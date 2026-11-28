"""Ice's LabPBR maps (material-maps, 11-27; removable: delete this folder and ice_n.png, ice_s.png).

The RTX Remix demo's ice shows bubbles and cracks in relief where ours was flat (rtx-parity d47). Until the
art task draws ice's own maps, these are procedural and our own: a seamless height with shallow round
hollows (bubbles under the skin) and two long thin cracks, normals from its slopes, AO from its depth; the
skin smooth (smoothness 235) with ice's reflectance (n 1.31: F0 1.8 %, green 5), the cracks rougher. Blue 140: subsurface 0.39 (light through it, `mat_sss`).

Run from the repo root: python3 mods/base/source/blocks/ice_maps/make.py
"""

import math
import random
from pathlib import Path

from PIL import Image

S = 32
OUT = Path("mods/base/assets/textures/block")
rng = random.Random(2711)
h = [[1.0] * S for _ in range(S)]


def dist_wrap(ax, ay, bx, by):
    dx = min(abs(ax - bx), S - abs(ax - bx))
    dy = min(abs(ay - by), S - abs(ay - by))
    return math.hypot(dx, dy)


# Bubbles: shallow bowls, a few bigger ones and a scatter of small.
bubbles = [(rng.uniform(0, S), rng.uniform(0, S), rng.uniform(1.6, 2.6), 0.3) for _ in range(4)]
bubbles += [(rng.uniform(0, S), rng.uniform(0, S), rng.uniform(0.8, 1.3), 0.2) for _ in range(9)]
for y in range(S):
    for x in range(S):
        for bx, by, r, d in bubbles:
            t = dist_wrap(x + 0.5, y + 0.5, bx, by) / r
            if t < 1.0:
                h[y][x] = min(h[y][x], 1.0 - d * (1.0 - t * t))


def crack(x, y, angle, steps, depth):
    for _ in range(steps):
        xi, yi = int(x) % S, int(y) % S
        h[yi][xi] = min(h[yi][xi], 1.0 - depth)
        angle += rng.uniform(-0.35, 0.35)
        x += math.cos(angle)
        y += math.sin(angle)


crack(0, 9, 0.35, 40, 0.6)
crack(20, 30, -1.9, 22, 0.45)

k = 0.25 * S
normal, spec = [], []
for y in range(S):
    for x in range(S):
        dx = (h[y][(x + 1) % S] - h[y][(x - 1) % S]) * 0.5 * k
        dy = (h[(y + 1) % S][x] - h[(y - 1) % S][x]) * 0.5 * k
        ln = math.sqrt(dx * dx + dy * dy + 1.0)
        v = h[y][x]
        normal.append((round((-dx / ln + 1) * 127.5), round((-dy / ln + 1) * 127.5), round(255 * (1.0 - 0.3 * (1.0 - v))), max(1, round(v * 255))))
        spec.append((round(235 - 120 * (1.0 - v)), 5, 140, 255))

for name, px in (("ice_n", normal), ("ice_s", spec)):
    im = Image.new("RGBA", (S, S))
    im.putdata(px)
    im.save(OUT / f"{name}.png")
    print("wrote", OUT / f"{name}.png")
