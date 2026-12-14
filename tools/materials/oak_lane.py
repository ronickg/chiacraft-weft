"""Build the optional Oak Lane 256 px material pack. Requires numpy and Pillow.

Run python3 tools/materials/oak_lane.py <run-dir>/resourcepacks
and select Oak Lane above your other resource packs. All maps are procedural.
"""
import argparse
from shutil import copyfile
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


def material(folder, name, color, depth, finish, pores):
    """Depth in LabPBR steps, one block spans 1020 steps. DirectX tangent Y."""
    def save(suffix, *channels):
        data = np.stack(np.broadcast_arrays(*channels), axis=-1)
        pixels = np.clip(np.rint(data), 0, 255).astype(np.uint8)
        Image.fromarray(pixels).save(folder / (name + suffix + '.png'))

    depth = np.maximum(depth, 0)
    dx, dy = [(np.roll(depth, -1, axis) - np.roll(depth, 1, axis)) * SIZE / 2040
              for axis in (1, 0)]
    scale = 127.5 / np.sqrt(1 + dx * dx + dy * dy)
    save('', *color)
    save('_n', 127.5 + dx * scale, 127.5 + dy * scale, 255 - 3.8 * depth, 255 - depth)
    save('_s', finish, 10, np.minimum(64, pores), 255)


def oak(folder):
    # Bevels follow the board edges independently of the growth rings.
    row = np.floor(Y * 4)
    u = (X + 0.5 * (row % 2)) % 1
    v = Y * 4 % 1
    edge = np.minimum(np.minimum(u, 1 - u), np.minimum(v, 1 - v) / 4)
    bevel = 1 - smooth((edge + 0.002 * noise(41, 39) - 0.003) / 0.014)
    knot = np.hypot(((X + 0.17) % 1 - 0.5) * 7, ((Y + 0.13) % 1 - 0.5) * 17)
    flow = Y + noise(2, 5) * 0.016 + noise(6, 14) * 0.004
    flow += 0.022 * np.exp(-knot * knot) * np.sin(6 * knot)
    phase = 2 * np.pi * (flow * 28 + noise(2, 23, X, flow) * 0.56)
    ring = ((1 + np.sin(phase)) * 0.5) ** 5
    fiber = noise(10, 155, X, flow) + 0.6 * noise(33, 223, X, flow)
    stain = noise(3, 24, X, flow)
    tone = (1 + np.choose(row.astype(int), [0.06, -0.05, 0.025, -0.02])
            + 0.11 * stain + 0.095 * fiber - 0.105 * ring - 0.30 * bevel
            - 0.34 * np.exp(-knot * knot * 4) + 0.045 * noise(215, 214))
    depth = 1.2 + 11 * bevel + 0.7 * ring - 0.65 * fiber - 0.5 * stain
    material(folder, 'planks_oak', (tone * 177, tone * 125, tone * 72), depth,
             85 - 48 * bevel + 13 * fiber - 11 * ring, 40 + 18 * bevel)

    # Fissures split and rejoin along the trunk.
    warp = X + 0.019 * noise(7, 4) + 0.009 * noise(24, 9)
    ridge = noise(21, 4, warp, Y) + 0.46 * noise(49, 11, warp, Y)
    split = smooth((0.32 - abs(ridge)) / 0.32)
    fiber = noise(111, 19, warp, Y) + 0.48 * noise(140, 87, warp, Y)
    tone = 1 + 0.25 * ridge + 0.22 * fiber + 0.13 * noise(170, 170) - 0.42 * split
    material(folder, 'log_oak', (110 * tone, 76 * tone, 45 * tone),
             4 - 2 * ridge + 13 * split - 2 * fiber, 37 + 12 * fiber - 16 * split, 54 + 9 * split)


def cobbles():
    # A toroidal Voronoi layout. Soften the intersection of three joints
    # using a smooth minimum of the distances to neighbouring bisectors.
    u = X + 0.011 * noise(8, 8) + 0.004 * noise(33, 33)
    v = Y + 0.011 * noise(8, 8) + 0.004 * noise(33, 33)
    sites = [(i + 0.5 + 0.45 * (j % 2), j + 0.5) for i in range(4) for j in range(4)]
    sites = (np.array(sites) + rng.uniform(-0.26, 0.26, (16, 2))) / 4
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


def stone(folder, brick):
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
    material(folder, 'stonebrick' if brick else 'cobblestone',
             (144 * tone + hue, 143 * tone, 139 * tone - hue), depth,
             71 - 36 * bevel - 15 * pits + 12 * grain, 24 + 24 * joint + 9 * pits)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('resourcepacks', type=Path)
    pack = parser.parse_args().resourcepacks / 'oak_lane'
    folder = pack / 'base' / 'textures' / 'block'
    folder.mkdir(parents=True, exist_ok=True)
    oak(folder)
    stone(folder, brick=False)
    stone(folder, brick=True)
    # The base block selects a distinct texture on each face.
    for face in ('top', 'bottom', 'side_1', 'side_2', 'side_3', 'side_4'):
        for suffix in ('.png', '_n.png', '_s.png'):
            copyfile(folder / ('stonebrick' + suffix), folder / ('stonebrick_' + face + suffix))
    (pack / 'pack.cfg').write_text('name = Oak Lane 256\ndescription = Oak, bark, cobble and stone brick with LabPBR materials.\n')
