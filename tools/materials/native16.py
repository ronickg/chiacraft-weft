"""Build original 16x16 LabPBR block maps for the local mcvanilla pack.

Run python3 tools/materials/native16.py <run-dir>/resourcepacks (requires Pillow).
Enable native16 above mcvanilla. No colour images are read or distributed.
"""
import argparse
from math import sqrt
from pathlib import Path

from PIL import Image


# A one-texel mortar course with staggered head joints, in tile coordinates.
# Profiles are recesses in LabPBR height steps. Preserve flat faces even
# where the artwork paints a dark fleck or a light bevel.
def joints(course, depth):
    def seam(x, y):
        return y % course == course - 1 or (x + 8 * (y // course)) % 16 == 15

    def sample(x, y):
        if seam(x, y):
            return depth
        if any(seam(x + u, y + v) for u, v in ((0, 1), (0, -1), (1, 0), (-1, 0))):
            return 2
        return 0

    return sample


# Grout paths and bark fissures, drawn independently of colour. The two
# woods share the same layout but have different pore and finish values.
COBBLE = (
    "....##.....#....",
    "#....#.....##...",
    "#....#.....###..",
    "##..#....##...##",
    ".##....##......#",
    ".#.....#.......#",
    "..#.....##....#.",
    ".##...##....##..",
    "##...##.....###.",
    "#...#......#..#.",
    "...#..#####.#...",
    "...##....##.....",
    "....##....##....",
    "#....#.....###..",
    "....#......#..##",
    "..###..##.#.....",
)
BARK = (
    ".#...#...#..#...",
    ".#...#...#..#...",
    ".#...#....#.#...",
    ".#....#....#....",
    ".#...#.....#.#..",
    "..#..#.....#.#..",
    "..#.........##..",
    "..#........#....",
    "..#.............",
    "..#...........#.",
    "....#..#......#.",
    ".#..#..#...#....",
    ".#.....#...#....",
    "..#....#...#....",
    "..#....#..#.#...",
    "..#..#....#.#...",
)


def carved(pattern, depth, vertical=False):
    def groove(x, y):
        return int(pattern[y % 16][x % 16] == '#')

    def sample(x, y):
        center = groove(x, y)
        along = groove(x, y + 1) + groove(x, y - 1)
        across = groove(x + 1, y) + groove(x - 1, y)
        # Round the shoulders and keep individual steps below the
        # renderer's steep-edge threshold. Bark runs along V.
        if vertical:
            return depth * (0.54 * center + 0.19 * along + 0.04 * across)
        return depth * (0.52 * center + 0.12 * (along + across))

    return sample


def write_maps(folder, names, sample, depth, finish, pores):
    normal = Image.new('RGBA', (16, 16))
    spec = Image.new('RGBA', (16, 16))
    for y in range(16):
        for x in range(16):
            h = sample(x, y)
            # Wrap the normal differences across the block boundary. One
            # block spans 4 * 255 height steps and 16 texels horizontally.
            dx = (sample(x + 1, y) - sample(x - 1, y)) * 16 / 2040
            dy = (sample(x, y + 1) - sample(x, y - 1)) * 16 / 2040
            scale = 127.5 / sqrt(1 + dx * dx + dy * dy)
            cavity = h / depth
            normal.putpixel((x, y), (round(127.5 + scale * dx), round(127.5 + scale * dy),
                                     round(255 - 3.8 * h), 255 - round(h)))
            spec.putpixel((x, y), (round(finish * (1 - 0.68 * cavity)), 10,
                                   round(pores + (60 - pores) * cavity), 255))
    for name in names:
        normal.save(folder / f'{name}_n.png')
        spec.save(folder / f'{name}_s.png')


def build(resourcepacks):
    pack = resourcepacks / 'native16'
    folder = pack / 'base' / 'textures' / 'block'
    folder.mkdir(parents=True, exist_ok=True)
    brick = ['stonebrick', 'stonebrick_top', 'stonebrick_bottom']
    brick.extend(f'stonebrick_side_{i}' for i in range(1, 5))
    write_maps(folder, brick, joints(8, 23), 23, 66, 26)
    write_maps(folder, ['cobblestone'], carved(COBBLE, 32), 32, 42, 33)
    for wood, polish in [('oak', 63), ('spruce', 54)]:
        write_maps(folder, [f'planks_{wood}'], joints(4, 13), 13, polish, 42)
        write_maps(folder, [f'log_{wood}'], carved(BARK, 16, vertical=True), 16, polish - 30, 51)
    # Porous soil has a weak dry reflection. Its albedo doesn't provide
    # a reliable height field, so leave the normal channel untouched.
    for tile, pores in [('dirt', 61), ('coarse_dirt', 57), ('rooted_dirt', 60),
                        ('dirt_path_top', 53), ('grass_top', 59)]:
        Image.new('RGBA', (16, 16), (20, 10, pores, 255)).save(folder / f'{tile}_s.png')
    (pack / 'pack.cfg').write_text(
        'name = Native 16 relief\nmaterial_overlay = mcvanilla\n'
        'description = Brick, cobble, soil, oak and spruce maps. Place above mcvanilla.\n')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('resourcepacks', type=Path)
    build(parser.parse_args().resourcepacks)
