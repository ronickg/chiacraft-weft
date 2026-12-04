"""Phone controls' icons as clean 16 px pixel art (Ronald, 12-04: "pixel art is fine but pixels
gotta be clean and smooth"). Each icon is a shape drawn on the 16 x 16 grid; the outline (1 px,
wherever the shape meets the outside or a `#` detail), the highlight (just under a top edge) and
the shade (just inside a right or bottom edge) come from the shape, so every icon has the same
outline width and light, diagonals are exact 1:1 stairs and mirrored shapes stay symmetric.
Palette: the generated icons' (UI guide: dark brown outline, warm ivory).

    python3 notes/art/touch/clean_icons.py <out dir>   # writes touch_<name>_px.png for finish_touch.py
"""
import sys

from PIL import Image

OUT = sys.argv[1]
OUTLINE, FILL, LIGHT, SHADE = (0x28, 0x18, 0x0C), (0xE4, 0xDA, 0xCF), (0xF6, 0xEE, 0xE2), (0xC9, 0xB8, 0xA4)

# '.' outside, 'x' inside, '#' an outline pixel inside (a line drawn on the shape).
ICONS = {
    "pause": [
        "................",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "...xxxx..xxxx...",
        "................",
    ],
    "chat": [
        "................",
        "................",
        "..xxxxxxxxxxxx..",
        ".xxxxxxxxxxxxxx.",
        ".xxxxxxxxxxxxxx.",
        ".xxx########xxx.",
        ".xxxxxxxxxxxxxx.",
        ".xxx######xxxxx.",
        ".xxxxxxxxxxxxxx.",
        ".xxxxxxxxxxxxxx.",
        "..xxxxxxxxxxxx..",
        "..xxxx..........",
        "..xxx...........",
        "..xx............",
        "................",
        "................",
    ],
    "inventory": [
        "................",
        "......xxxx......",
        ".....xx..xx.....",
        ".....x....x.....",
        "...xxxxxxxxxx...",
        "..xxxxxxxxxxxx..",
        "..xxxxxxxxxxxx..",
        "..############..",
        "..xxxxx##xxxxx..",
        "..xxxxx##xxxxx..",
        "..xxxxxxxxxxxx..",
        "..xxxxxxxxxxxx..",
        "..xxxxxxxxxxxx..",
        "..xxxxxxxxxxxx..",
        "...xxxxxxxxxx...",
        "................",
    ],
    "jump": [
        "................",
        ".......xx.......",
        "......xxxx......",
        ".....xxxxxx.....",
        "....xxxxxxxx....",
        "...xxxxxxxxxx...",
        "..xxxxxxxxxxxx..",
        ".xxxxxxxxxxxxxx.",
        ".....xxxxxx.....",
        ".....xxxxxx.....",
        ".....xxxxxx.....",
        ".....xxxxxx.....",
        ".....xxxxxx.....",
        ".....xxxxxx.....",
        ".....xxxxxx.....",
        "................",
    ],
    "sneak": [
        "................",
        ".....xxxxxx.....",
        ".....xxxxxx.....",
        ".....xxxxxx.....",
        ".xxxxxxxxxxxxxx.",
        "..xxxxxxxxxxxx..",
        "...xxxxxxxxxx...",
        "....xxxxxxxx....",
        ".....xxxxxx.....",
        "......xxxx......",
        ".......xx.......",
        "................",
        "..xxxxxxxxxxxx..",
        "..xxxxxxxxxxxx..",
        "..xxxxxxxxxxxx..",
        "................",
    ],
    "grid": [
        "xxxxxxxxxxxxxxxx",
        "xxxxx#xxxx#xxxxx",
        "xxxxx#xxxx#xxxxx",
        "xxxxx#xxxx#xxxxx",
        "xxxxx#xxxx#xxxxx",
        "################",
        "xxxxx#xxxx#xxxxx",
        "xxxxx#xxxx#xxxxx",
        "xxxxx#xxxx#xxxxx",
        "xxxxx#xxxx#xxxxx",
        "################",
        "xxxxx#xxxx#xxxxx",
        "xxxxx#xxxx#xxxxx",
        "xxxxx#xxxx#xxxxx",
        "xxxxx#xxxx#xxxxx",
        "xxxxxxxxxxxxxxxx",
    ],
    "gridless": [
        "................",
        ".......xx.......",
        "......xxxx......",
        ".....xxxxxx.....",
        "....xxxxxxxx....",
        "...xxxxxxxxxx...",
        "..xxxxxxxxxxxx..",
        ".xxxxxxxxxxxxxx.",
        ".xxxxxxxxxxxxxx.",
        "..xxxxxxxxxxxx..",
        "...xxxxxxxxxx...",
        "....xxxxxxxx....",
        ".....xxxxxx.....",
        "......xxxx......",
        ".......xx.......",
        "................",
    ],
}


def draw(rows):
    assert len(rows) == 16 and all(len(r) == 16 for r in rows), rows
    at = lambda x, y: rows[y][x] if 0 <= x < 16 and 0 <= y < 16 else "."

    def line(x, y):
        """An outline pixel: a `#`, or a shape pixel touching the outside (4 ways)."""
        if at(x, y) == ".":
            return False
        return at(x, y) == "#" or any(at(x + dx, y + dy) == "." for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)))

    im = Image.new("RGBA", (16, 16), (0, 0, 0, 0))
    for y in range(16):
        for x in range(16):
            if at(x, y) == ".":
                continue
            if line(x, y):
                col = OUTLINE
            elif line(x, y - 1):  # just under a top edge
                col = LIGHT
            elif line(x + 1, y) or line(x, y + 1):  # just inside a right or bottom edge
                col = SHADE
            else:
                col = FILL
            im.putpixel((x, y), col + (255,))
    return im


for name, rows in ICONS.items():
    draw(rows).save(f"{OUT}/touch_{name}_px.png")
