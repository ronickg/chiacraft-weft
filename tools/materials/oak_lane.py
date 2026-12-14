"""Build the optional Oak Lane Rain 256 px material pack. Requires numpy and Pillow.

Run python3 tools/materials/oak_lane.py <run-dir>/resourcepacks
and select Oak Lane Rain above your other resource packs. All maps are procedural.
"""
import argparse
from pathlib import Path

import numpy as np
from PIL import Image

SIZE = 256
Y, X = (np.indices((SIZE, SIZE)) + 0.5) / SIZE
rng = np.random.default_rng(2813)


def unit(x):
    return np.clip(x, 0, 1)


def smooth(x):
    t = unit(x)
    return t * t * (3 - 2 * t)


def noise(nx, ny, u=X, v=Y):
    """Periodic value noise. Frequencies count cells per block."""
    grid = rng.uniform(-1, 1, (ny, nx))
    x, y = u * nx, v * ny
    i, j = np.floor(x).astype(int), np.floor(y).astype(int)
    a, b = smooth(x - i), smooth(y - j)

    def row(k):
        return (1 - a) * grid[k % ny, i % nx] + a * grid[k % ny, (i + 1) % nx]

    return row(j) * (1 - b) + row(j + 1) * b


def material(folder, name, color, depth, finish, pores, *, variant=None,
             alpha=None, f0=10, emission=255, transmission=None):
    """Depth in LabPBR steps, one block spans 1020 steps. DirectX tangent Y."""
    if variant is not None:
        folder = folder / name
        folder.mkdir(exist_ok=True)
        name = str(variant)

    def save(suffix, *channels):
        data = np.stack(np.broadcast_arrays(*channels), axis=-1)
        pixels = np.clip(np.rint(data), 0, 255).astype(np.uint8)
        Image.fromarray(pixels).save(folder / (name + suffix + '.png'))

    depth = np.maximum(depth, 0)
    dx, dy = [(np.roll(depth, -1, axis) - np.roll(depth, 1, axis)) * SIZE / 2040
              for axis in (1, 0)]
    scale = 127.5 / np.sqrt(1 + dx * dx + dy * dy)
    save('', *color, *([] if alpha is None else [alpha]))
    save('_n', 127.5 + dx * scale, 127.5 + dy * scale, 255 - 3.8 * depth, 255 - depth)
    save('_s', finish, f0, np.minimum(64, pores) if transmission is None else transmission, emission)


def wood(folder, variant, species):
    # Bevels follow the board edges independently of the growth rings.
    row = np.floor(Y * 4)
    u = (X + 0.5 * (row % 2)) % 1
    v = Y * 4 % 1
    edge = np.minimum(np.minimum(u, 1 - u), np.minimum(v, 1 - v) / 4)
    bevel = 1 - smooth((edge + 0.002 * noise(41, 39) - 0.003) / 0.014)
    # Keep knots clear of the bevel. Most boards are clear stock.
    x = rng.uniform(0.18, 0.82)
    y = (rng.integers(4) + 0.5) / 4
    knot = np.hypot((X - x) * rng.uniform(6, 10), (Y - y) * 20)
    if variant % 3:
        knot = np.full_like(X, 10.0)
    flow = Y + noise(2, 5) * 0.016 + noise(6, 14) * 0.004
    flow += 0.022 * np.exp(-knot * knot) * np.sin(6 * knot)
    phase = 2 * np.pi * (flow * 28 + noise(2, 23, X, flow) * 0.56)
    ring = ((1 + np.sin(phase)) * 0.5) ** 5
    fiber = noise(10, 155, X, flow) + 0.6 * noise(33, 223, X, flow)
    stain = noise(3, 24, X, flow)
    tone = (1 + np.choose(row.astype(int), rng.uniform(-0.055, 0.055, 4))
            + 0.11 * stain + 0.095 * fiber - 0.105 * ring - 0.30 * bevel
            - 0.34 * np.exp(-knot * knot * 4) + 0.045 * noise(215, 214))
    depth = 1.2 + 11 * bevel + 0.7 * ring - 0.65 * fiber - 0.5 * stain
    plank = (177, 125, 72) if species == 'oak' else (120, 82, 50)
    material(folder, 'planks_' + species, tuple(tone * c for c in plank), depth,
             85 - 48 * bevel + 13 * fiber - 11 * ring, 40 + 18 * bevel, variant=variant)

    # Fissures split and rejoin along the trunk.
    warp = X + 0.019 * noise(7, 4) + 0.009 * noise(24, 9)
    ridge = noise(21, 4, warp, Y) + 0.46 * noise(49, 11, warp, Y)
    split = smooth((0.32 - abs(ridge)) / 0.32)
    fiber = noise(111, 19, warp, Y) + 0.48 * noise(140, 87, warp, Y)
    tone = 1 + 0.25 * ridge + 0.22 * fiber + 0.13 * noise(170, 170) - 0.42 * split
    bark = (110, 76, 45) if species == 'oak' else (74, 48, 32)
    material(folder, 'log_' + species, tuple(tone * c for c in bark),
             4 - 2 * ridge + 13 * split - 2 * fiber, 37 + 12 * fiber - 16 * split, 54 + 9 * split, variant=variant)


def cobbles():
    # A toroidal Voronoi layout. Soften the intersection of three joints
    # using a smooth minimum of the distances to neighbouring bisectors.
    u = X + 0.011 * noise(8, 8) + 0.004 * noise(33, 33)
    v = Y + 0.011 * noise(8, 8) + 0.004 * noise(33, 33)
    sites = [(i + 0.5 + 0.45 * (j % 2), j + 0.5) for i in range(4) for j in range(4)]
    # Fix the boundary sites so neighbouring blocks agree at the seams.
    offsets = np.random.default_rng(1904).uniform(-0.23, 0.23, (16, 2))
    offsets[[5, 6, 9, 10]] = rng.uniform(-0.30, 0.30, (4, 2))
    sites = (np.array(sites) + offsets) / 4
    dx = (sites[:, 0, None, None] - u + 0.5) % 1 - 0.5
    dy = (sites[:, 1, None, None] - v + 0.5) % 1 - 0.5
    d2 = dx * dx + dy * dy
    nearest = np.argmin(d2, axis=0)
    j, i = np.indices(X.shape)
    cx, cy = dx[nearest, j, i], dy[nearest, j, i]
    separation = np.hypot(dx - cx, dy - cy)
    edge = (d2 - d2[nearest, j, i]) / np.maximum(2 * separation, 1e-6)
    edge[nearest, j, i] = 1
    return -0.012 * np.log(np.exp(-edge / 0.012).sum(axis=0)), nearest


def stone(folder, name, variant):
    brick = name != "cobblestone"
    if brick:
        row = np.floor(Y * 2)
        u, v = (X * 2 + row / 2) % 1, Y * 2 % 1
        a, b = np.minimum(u, 1 - u) / 2, np.minimum(v, 1 - v) / 2
        edge = np.minimum(a, b) + 0.002 * noise(43, 45)
        index = (row * 2 + np.floor(X * 2 + row / 2) % 2).astype(int)
    else:
        edge, index = cobbles()

    grain = noise(95, 95) + 0.86 * noise(247, 247)
    field = noise(6, 6) + 0.59 * noise(22, 22) + 0.36 * noise(47, 47)
    pits = smooth((-grain - 0.76) * 3)
    joint = 1 - smooth((edge - 0.004) / 0.011)
    bevel = 1 - smooth((edge - 0.005) / (0.025 if brick else 0.049))
    bias = rng.uniform(-1, 1, 16)[index] * (1 - joint)
    depth = 4 + (17 if brick else 24) * bevel + 7 * joint - 2 * bias
    depth += 1.8 * field + 0.85 * grain + 1.7 * pits
    tone = 1 + 0.1 * bias + 0.08 * grain - 0.1 * field - 0.28 * joint - 0.16 * pits
    hue = 5 * bias + 4 * field
    material(folder, name,
             (144 * tone + hue, 143 * tone, 139 * tone - hue), depth,
             71 - 36 * bevel - 15 * pits + 12 * grain, 24 + 24 * joint + 9 * pits, variant=variant)


def foliage(folder, variant, spruce=False):
    """Build sprays of leaves in layers. Wrap each spray at the tile edge."""
    tone = np.zeros_like(X)
    relief = np.zeros_like(X)
    # Paint only a small local patch for each leaf, even across wrap seams.
    radius = 23 if spruce else 35
    patch_y, patch_x = np.mgrid[-radius:radius, -radius:radius]
    for _ in range(108 if spruce else 54):
        x, y = rng.uniform(0, SIZE, 2)
        angle = rng.uniform(0, 2 * np.pi)
        count = 12 if spruce else 6
        # A continuous twig connects the leaf bases.
        axis = np.linspace(0, 50, 100)
        a = ((y + axis * np.sin(angle)).astype(int)) % SIZE
        b = ((x + axis * np.cos(angle)).astype(int)) % SIZE
        tone[a, b] = 97
        relief[a, b] = 2
        for i in range(count):
            side = 2 * (i % 2) - 1
            t = (i + 0.5) / count
            turn = angle + side * (1.12 - 0.65 * t) + rng.normal(0, 0.1)
            cx = x + t * 50 * np.cos(angle)
            cy = y + t * 50 * np.sin(angle)
            length = rng.uniform(14, 21) if spruce else rng.uniform(20, 33)
            width = rng.uniform(1.6, 2.7) if spruce else rng.uniform(6, 10)
            u = (patch_x * np.cos(turn) + patch_y * np.sin(turn)) / length
            v = (patch_y * np.cos(turn) - patch_x * np.sin(turn)) / width
            v += 0.18 * np.sin(u * np.pi)
            edge = np.sin(np.pi * unit(u)) ** 0.77
            if not spruce:
                edge *= 1 + 0.085 * np.cos(9 * np.pi * u - np.abs(v))
            inside = abs(v) < edge
            a, b = (patch_y[inside] + int(cy)) % SIZE, (patch_x[inside] + int(cx)) % SIZE
            midrib = np.exp(-70 * v[inside] ** 2)
            fold = edge[inside] - abs(v[inside])
            vein = np.cos(10 * np.pi * (u[inside] - 0.22 * abs(v[inside]))) ** 10
            light = rng.uniform(0.62, 1.05) * (0.78 + 0.17 * u[inside] + 0.08 * v[inside])
            tone[a, b] = 204 * light + 22 * midrib + 9 * vein
            relief[a, b] = 3.7 - 2.5 * fold - 0.55 * midrib
    alpha = np.where(tone > 0, 255, 0)
    # The biome supplies green. Retain warm tips and a cool shade side.
    tone *= 1 + 0.11 * noise(4, 4) + 0.055 * noise(128, 128)
    material(folder, 'leaves_spruce' if spruce else 'leaves_oak',
             (tone * 1.02, tone, tone * 0.89), relief, 45 + 0.20 * tone, 0,
             alpha=alpha, transmission=110, variant=variant)


def lantern(folder, small=False, lid=False):
    # The placed lantern uses the top-left six columns of a 16-unit atlas.
    # Its two cap faces share a portion of the opaque base panel.
    u, v = (X * 16 / 6, (Y * 16 - 2) / 7) if small else (X, Y)
    x, y = abs(u - 0.5), abs(v - 0.5)
    patina = 0.12 * noise(10, 10) + 0.09 * noise(67, 67) + 0.03 * noise(204, 204)
    if lid:
        edge = 0.41 - np.maximum(x, y)
        glass = np.zeros_like(X)
    else:
        # Frosted amber panes behind a rolled bronze rim and fine mullions.
        if small:
            border = np.minimum(0.4 - x, 0.37 - y)
            # Thin straps cross the glass near each corner.
            edge = np.minimum(border, abs(x + y - 0.57) - 0.021)
        else:
            border = np.minimum(0.40 - x, 0.40 - y)
            edge = np.minimum(border, np.minimum(x, y) - 0.029)
            edge = np.minimum(edge, 0.735 - x - y)
        glass = smooth((edge - 0.002) / 0.016)
    rim = np.exp(-((edge + 0.014) / 0.011) ** 2)
    studs = smooth((0.035 - np.hypot(x - 0.442, y - 0.441)) * 80)
    metal = (0.85 + patina + 0.87 * rim + 1.45 * studs) * (1 - glass)
    frost = 0.09 * noise(54, 54) + 0.055 * noise(192, 192)
    radius = np.hypot(x, y) if small else np.hypot(x - 0.20, y - 0.20)
    glow = unit(1 - radius * (2.1 if small else 3.8) + frost)
    glow *= 0.62 + 0.38 * smooth(edge / 0.07)
    color = (64 * metal + glass * (199 + 56 * glow),
             47 * metal + glass * (87 + 141 * glow),
             37 * metal + glass * (21 + 139 * glow))
    depth = 3 - 2 * rim - 2 * studs + glass * (3 + frost)
    name = 'lantern' if small else ('bronze_lantern_top' if lid else 'bronze_lantern')
    material(folder, name, color, depth, 121 + 45 * glass + 22 * rim, 0,
             f0=np.where(glass > 0.5, 10, 234), emission=glass * (45 + 92 * glow))


def variants(folder, name, count):
    (folder / name / (name + '.ctm')).write_text(
        f'method = random\ntiles = 0-{count - 1}\nsymmetry = all\n')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('resourcepacks', type=Path)
    pack = parser.parse_args().resourcepacks / 'oak_lane_rain'
    folder = pack / 'base' / 'textures' / 'block'
    folder.mkdir(parents=True, exist_ok=True)
    for i in range(6):
        wood(folder, i, 'oak')
        stone(folder, 'cobblestone', i)
    for name in ('planks_oak', 'log_oak', 'cobblestone'):
        variants(folder, name, 6)
    for face in ('top', 'bottom', 'side_1', 'side_2', 'side_3', 'side_4'):
        name = 'stonebrick_' + face
        for i in range(3):
            stone(folder, name, i)
        variants(folder, name, 3)
    for i in range(3):
        foliage(folder, i)
        foliage(folder, i, spruce=True)
    for name in ('leaves_oak', 'leaves_spruce'):
        variants(folder, name, 3)
    for i in range(4):
        wood(folder, i, 'spruce')
    for name in ('planks_spruce', 'log_spruce'):
        variants(folder, name, 4)
    lantern(folder)
    lantern(folder, small=True)
    lantern(folder, lid=True)
    (pack / 'pack.cfg').write_text('name = Oak Lane Rain 256\ndescription = Varied timber, paving, foliage and bronze lanterns.\n')
