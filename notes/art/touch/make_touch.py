#!/usr/bin/env python3
"""The phone's touch controls (android-hud-fit, 12-03): round buttons, a ring for the move stick
and its knob, and a glyph per action, white with a dark outline like the engine's `key_*` icons.
Writes into crates/engine/assets/textures/gui. Run from anywhere."""
import math
import pathlib
from PIL import Image

OUT = pathlib.Path(__file__).resolve().parents[3] / "crates/engine/assets/textures/gui"


def disc(size, fill, rim, rim_w, inner_rim=None):
    """A round plate: `fill` inside, a `rim_w` texel ring of `rim` at the edge (and a thin darker
    line inside it for depth)."""
    im = Image.new("LA", (size, size), (0, 0))
    c = (size - 1) / 2
    r = size / 2
    for y in range(size):
        for x in range(size):
            d = math.hypot(x - c, y - c)
            if d > r - 0.5:
                continue
            if d > r - 0.5 - rim_w:
                im.putpixel((x, y), rim)
            elif inner_rim and d > r - 1.5 - rim_w:
                im.putpixel((x, y), inner_rim)
            else:
                im.putpixel((x, y), fill)
    return im


def write(name, im, gui="scaling = stretch\n"):
    im.save(OUT / f"{name}.png")
    (OUT / f"{name}.gui").write_text(gui)


# A button: dark see-through plate, warm-white rim (shows on snow and on night alike).
write("touch_button", disc(32, (16, 120), (235, 170), 1, (0, 150)))
# The stick's ring: fainter inside, so the world shows through, a clear rim to aim the thumb at.
write("touch_stick", disc(64, (16, 70), (235, 150), 2, (0, 120)))
# The knob: lighter and more solid, what the thumb holds.
write("touch_knob", disc(32, (200, 170), (255, 220), 1, (60, 200)))

GLYPHS = {
    "pause": [
        "................",
        "................",
        "...####..####...",
        "...####..####...",
        "...####..####...",
        "...####..####...",
        "...####..####...",
        "...####..####...",
        "...####..####...",
        "...####..####...",
        "...####..####...",
        "...####..####...",
        "...####..####...",
        "...####..####...",
        "................",
        "................",
    ],
    "chat": [
        "................",
        "................",
        "..############..",
        ".##############.",
        ".##############.",
        ".###........###.",
        ".##############.",
        ".###......#####.",
        ".##############.",
        ".##############.",
        "..############..",
        "...###..........",
        "...##...........",
        "...#............",
        "................",
        "................",
    ],
    "inventory": [
        "................",
        "................",
        "..############..",
        ".##############.",
        ".##############.",
        ".##############.",
        "......####......",
        ".#####.##.#####.",
        ".######..######.",
        ".##############.",
        ".##############.",
        ".##############.",
        ".##############.",
        "..############..",
        "................",
        "................",
    ],
    "jump": [
        "................",
        ".......##.......",
        "......####......",
        ".....######.....",
        "....########....",
        "...##########...",
        "..############..",
        ".......##.......",
        ".......##.......",
        "......####......",
        ".....######.....",
        "....########....",
        "...##########...",
        "..############..",
        "................",
        "................",
    ],
    "sneak": [
        "................",
        "..############..",
        "...##########...",
        "....########....",
        ".....######.....",
        "......####......",
        ".......##.......",
        "..############..",
        "...##########...",
        "....########....",
        ".....######.....",
        "......####......",
        ".......##.......",
        "................",
        ".##############.",
        "................",
    ],
    "grid": [
        "................",
        ".##############.",
        ".#....#..#....#.",
        ".#....#..#....#.",
        ".#....#..#....#.",
        ".##############.",
        ".#....#..#....#.",
        ".#....#..#....#.",
        ".#....#..#....#.",
        ".##############.",
        ".#....#..#....#.",
        ".#....#..#....#.",
        ".#....#..#....#.",
        ".##############.",
        "................",
        "................",
    ],
    "gridless": [
        "................",
        "................",
        "................",
        "......#######...",
        ".....#......##..",
        "....#......#.#..",
        "...#######...#..",
        "...#.....#...#..",
        "...#.....#...#..",
        "...#.....#..#...",
        "...#.....#.#....",
        "...#######......",
        "................",
        "................",
        "................",
        "................",
    ],
}

for name, rows in GLYPHS.items():
    im = Image.new("LA", (16, 16), (0, 0))
    on = {(x, y) for y, row in enumerate(rows) for x, ch in enumerate(row) if ch == "#"}
    for x, y in on:
        im.putpixel((x, y), (255, 255))
    # the dark outline round every lit texel, as the key icons have
    for y in range(16):
        for x in range(16):
            if (x, y) in on:
                continue
            if any((x + dx, y + dy) in on for dx in (-1, 0, 1) for dy in (-1, 0, 1)):
                im.putpixel((x, y), (40, 200))
    im.save(OUT / f"touch_{name}.png")
print("wrote", OUT)
