"""Test only, removable (material-maps, 11-27): a procedural block whose LabPBR maps have real
depth, so parallax occlusion (`base:mat_pom`) and its self-shadow can be seen and compared.

Writes mods/base/assets/textures/block/pom_test.png, pom_test_n.png and pom_test_s.png (32 px):
a pale blue-grey slab with round pits (bubbles) and a branching crack, all our own content. The
height (`_n` alpha: 255 the face, 0 a quarter block in) is drawn first; the normals come from its
slopes, the ambient occlusion from its depth, the smoothness lower in the hollows.

Run from the repo root: python3 mods/base/source/blocks/pom_test/make.py
To remove the test: delete this folder, the three pngs, the `pom_test` block in
mods/base/src/showcase.rs and its two lang lines.
"""

import math
import random
from pathlib import Path

from PIL import Image

S = 32
OUT = Path("mods/base/assets/textures/block")
rng = random.Random(1127)

# Height 0..1 (1 the face), wrapping at the tile's edges so a wall of them is seamless.
h = [[1.0] * S for _ in range(S)]


def dist_wrap(ax, ay, bx, by):
    dx = min(abs(ax - bx), S - abs(ax - bx))
    dy = min(abs(ay - by), S - abs(ay - by))
    return math.hypot(dx, dy)


# Round pits: bowls, deeper in the middle.
pits = [(6, 7, 3.2, 0.55), (21, 5, 2.4, 0.45), (25, 20, 3.6, 0.6), (11, 24, 2.0, 0.4), (16, 14, 1.6, 0.35)]
for _ in range(6):
    pits.append((rng.randrange(S), rng.randrange(S), rng.uniform(0.9, 1.4), 0.25))
for y in range(S):
    for x in range(S):
        for px, py, r, d in pits:
            t = dist_wrap(x + 0.5, y + 0.5, px, py) / r
            if t < 1.0:
                h[y][x] = min(h[y][x], 1.0 - d * (1.0 - t * t))

# A crack: a wandering line with a branch, a groove one texel wide and deep.
def crack(x, y, angle, steps, depth):
    for _ in range(steps):
        xi, yi = int(x) % S, int(y) % S
        h[yi][xi] = min(h[yi][xi], 1.0 - depth)
        for nx, ny in ((xi + 1) % S, yi), (xi, (yi + 1) % S):
            h[ny][nx] = min(h[ny][nx], 1.0 - depth * 0.35)
        angle += rng.uniform(-0.6, 0.6)
        x += math.cos(angle)
        y += math.sin(angle)


crack(2, 15, 0.1, 30, 0.85)
crack(14, 17, -1.2, 12, 0.7)

# Normals from the slopes: one texel is 1/32 of a block, full depth a quarter block.
k = 0.25 * S
albedo, normal, spec = [], [], []
for y in range(S):
    for x in range(S):
        dx = (h[y][(x + 1) % S] - h[y][(x - 1) % S]) * 0.5 * k
        dy = (h[(y + 1) % S][x] - h[(y - 1) % S][x]) * 0.5 * k
        n = (-dx, -dy, 1.0)
        ln = math.sqrt(sum(c * c for c in n))
        nx, ny = n[0] / ln, n[1] / ln
        v = h[y][x]
        ao = 1.0 - 0.45 * (1.0 - v)
        normal.append((round((nx + 1) * 127.5), round((ny + 1) * 127.5), round(ao * 255), max(1, round(v * 255))))
        # Pale blue-grey, darker and bluer in the hollows, a little noise.
        g = 0.78 + rng.uniform(-0.04, 0.04)
        shade = 0.55 + 0.45 * v
        albedo.append((round(255 * g * shade * 0.86), round(255 * g * shade * 0.92), round(255 * min(1.0, g * shade * 1.02)), 255))
        # Smooth on the face (polished, 4 % F0), rough in the hollows; no porosity, no glow.
        spec.append((round(255 * (0.25 + 0.55 * v)), 10, 0, 255))

for name, px in (("pom_test", albedo), ("pom_test_n", normal), ("pom_test_s", spec)):
    im = Image.new("RGBA", (S, S))
    im.putdata(px)
    im.save(OUT / f"{name}.png")
    print("wrote", OUT / f"{name}.png")
