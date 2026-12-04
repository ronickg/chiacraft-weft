"""Phone controls (12-04): the generated round parts (game-art, `art.py ui`) into the engine's
touch textures. The faces become see-through (the rims stay solid: the HUD fades all by
`core:touch_opacity`), and the states are made in code from the approved drawing, as the
game-art skill says: the pressed button's face in the UI guide's amber, the held knob brighter.

    python3 notes/art/touch/finish_touch.py <dir with art.py's *_px.png> crates/engine/assets/textures/gui
"""
import colorsys
import math
import os
import sys

from PIL import Image

SRC, DST = sys.argv[1], sys.argv[2]
# The UI guide's orange (#e47c02), its light (#f6b24e) and dark (#d0730a) edges, a deeper band.
AMBER = [(0x8a, 0x3e, 0x05), (0xb8, 0x5a, 0x04), (0xd0, 0x73, 0x0a), (0xe4, 0x7c, 0x02), (0xf6, 0xb2, 0x4e)]


def load(name):
    return Image.open(os.path.join(SRC, name + "_px.png")).convert("RGBA")


def scale2x(im):
    """EPX/Scale2x: twice the size, stairs on diagonals and curves filled in (no new colours)."""
    w, h = im.size
    src = im.load()
    out = Image.new("RGBA", (w * 2, h * 2))
    dst = out.load()
    for y in range(h):
        for x in range(w):
            p = src[x, y]
            a = src[x, y - 1] if y > 0 else p
            b = src[x + 1, y] if x < w - 1 else p
            c = src[x - 1, y] if x > 0 else p
            d = src[x, y + 1] if y < h - 1 else p
            e0 = a if c == a and c != d and a != b else p
            e1 = b if a == b and a != c and b != d else p
            e2 = c if d == c and d != b and c != a else p
            e3 = d if b == d and b != a and d != c else p
            dst[2 * x, 2 * y], dst[2 * x + 1, 2 * y] = e0, e1
            dst[2 * x, 2 * y + 1], dst[2 * x + 1, 2 * y + 1] = e2, e3
    return out


def smooth(im, times=2):
    """Ronald, 12-04: "should look smoother not so choppy". The drawing 4x finer with its curves
    filled in, so a 64-texel disc stretched over 200 screen pixels steps by one pixel, not four."""
    for _ in range(times):
        im = scale2x(im)
    return im


def round_edge(im, inset=0.0, ss=4):
    """An anti-aliased circle for the outer edge: alpha by how much of each texel the ideal disc
    covers (`ss` x `ss` samples), so the rim is round, not stepped."""
    w, h = im.size
    cx, cy = w / 2, h / 2
    r = min(w, h) / 2 - inset
    px = im.load()
    for y in range(h):
        for x in range(w):
            if not px[x, y][3]:
                continue
            inside = sum(
                math.hypot(x + (i + 0.5) / ss - cx, y + (j + 0.5) / ss - cy) <= r for i in range(ss) for j in range(ss)
            )
            if inside < ss * ss:
                rr, g, b, a = px[x, y]
                px[x, y] = (rr, g, b, round(a * inside / (ss * ss)))
    return im


def face_mask(im, dark=80, inner=0.86):
    """The dark inside of a round part: dark pixels within `inner` of its radius."""
    w, h = im.size
    cx, cy, r = (w - 1) / 2, (h - 1) / 2, w / 2
    px = im.load()
    return {
        (x, y)
        for y in range(h)
        for x in range(w)
        if px[x, y][3] > 0 and max(px[x, y][:3]) < dark and math.hypot(x - cx, y - cy) < r * inner
    }


def see_through(im, mask, a):
    out = im.copy()
    px = out.load()
    for x, y in mask:
        r, g, b, al = px[x, y]
        px[x, y] = (r, g, b, round(al * a))
    return out


def amber(im, mask):
    """The face in amber bands by its own brightness (lighter at the top stays lighter)."""
    out = im.copy()
    px = out.load()
    lums = sorted({sum(px[p][:3]) for p in mask})
    for x, y in mask:
        r, g, b, a = px[x, y]
        i = lums.index(r + g + b) / max(1, len(lums) - 1)
        px[x, y] = AMBER[min(len(AMBER) - 1, int(i * len(AMBER)))] + (a,)
    return out


def brighter(im, f=1.32, sat=1.15):
    out = im.copy()
    px = out.load()
    for y in range(im.size[1]):
        for x in range(im.size[0]):
            r, g, b, a = px[x, y]
            hh, l, s = colorsys.rgb_to_hls(r / 255, g / 255, b / 255)
            r, g, b = colorsys.hls_to_rgb(hh, min(1, l * f), min(1, s * sat))
            px[x, y] = (round(r * 255), round(g * 255), round(b * 255), a)
    return out


def save(im, name):
    im.save(os.path.join(DST, name + ".png"))
    with open(os.path.join(DST, name + ".gui"), "w") as f:
        f.write("scaling = stretch\n")


button = smooth(load("touch_button"))
m = face_mask(button)
save(round_edge(see_through(button, m, 0.8)), "touch_button")
# Pressed: amber, and solid (the rest of the button is the HUD's fade).
save(round_edge(see_through(amber(button, m), m, 0.9)), "touch_button_pressed")

stick = smooth(load("touch_stick"))
m = face_mask(stick, dark=70, inner=0.9)
save(round_edge(see_through(stick, m, 0.45)), "touch_stick")

knob = smooth(load("touch_knob"), 3)
save(round_edge(knob.copy()), "touch_knob")
save(round_edge(brighter(knob)), "touch_knob_pressed")

for icon in ["touch_pause", "touch_chat", "touch_inventory", "touch_jump", "touch_sneak", "touch_grid", "touch_gridless"]:
    p = os.path.join(SRC, icon + "_px.png")
    if os.path.exists(p):
        # Icons stay crisp pixels, as the font beside them: smoothed, the grid's squares went to dots.
        Image.open(p).convert("RGBA").save(os.path.join(DST, icon + ".png"))
    else:
        print("missing", icon)
