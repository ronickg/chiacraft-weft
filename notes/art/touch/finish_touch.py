"""Phone controls (12-04): the generated round parts (game-art, `art.py ui`) into the engine's
touch textures. The faces become see-through (the rims stay solid: the HUD fades all by
`core:touch_opacity`), and the states are made in code from the approved drawing, as the
game-art skill says: the pressed button's face in the UI guide's amber, the held knob brighter.

Smoothing (Ronald, 12-04: "should look smoother not so choppy", then "maybe fix pixels here a
little, as it seems a little choppy"): the plates are traced as smooth shapes, vector-like. Each
colour of the drawing is a region; the regions, blown up 16-32x, are blurred a fraction of a
texel and each fine pixel takes the colour whose region is strongest there, so stairs become
curves and straight edges stay straight. That is then averaged down to about the size it is drawn
on a phone (256), which anti-aliases every edge; the engine filters a picture
drawn smaller than its pixels (`ui.wgsl`, `sharp_uv`). The plates' outer edge is cut as an exact
circle.

    ~/.venvs/blocky/bin/python notes/art/touch/finish_touch.py <dir with art.py's *_px.png> crates/engine/assets/textures/gui
"""
import colorsys
import math
import os
import sys

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter

SRC, DST = sys.argv[1], sys.argv[2]
# The UI guide's orange (#e47c02), its light (#f6b24e) and dark (#d0730a) edges, a deeper band.
AMBER = [(0x8a, 0x3e, 0x05), (0xb8, 0x5a, 0x04), (0xd0, 0x73, 0x0a), (0xe4, 0x7c, 0x02), (0xf6, 0xb2, 0x4e)]


def load(name):
    return Image.open(os.path.join(SRC, name + "_px.png")).convert("RGBA")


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


def trace(im, size, fine=4, sigma=0.5):
    """The drawing as smooth shapes at `size` px: each colour a region, blown up to `size * fine`,
    blurred `sigma` of a source texel, the strongest region winning each fine pixel, then averaged
    `fine` x `fine` (premultiplied, so no dark fringe on see-through edges)."""
    a = np.array(im.convert("RGBA"))
    a[a[..., 3] == 0] = 0  # one "nothing" region
    flat = a.reshape(-1, 4)
    colours, labels = np.unique(flat, axis=0, return_inverse=True)
    labels = labels.reshape(a.shape[:2])
    k = size * fine // a.shape[0]
    up = np.repeat(np.repeat(labels, k, 0), k, 1)
    best = np.full(up.shape, -1.0, np.float32)
    win = np.zeros(up.shape, np.int32)
    for i in range(len(colours)):
        m = gaussian_filter((up == i).astype(np.float32), sigma * k, mode="nearest")
        take = m > best
        best[take] = m[take]
        win[take] = i
    rgba = colours[win].astype(np.float32) / 255
    rgba[..., :3] *= rgba[..., 3:4]
    n = size
    rgba = rgba.reshape(n, fine, n, fine, 4).mean(axis=(1, 3))
    alpha = rgba[..., 3:4]
    rgba[..., :3] = np.where(alpha > 0, rgba[..., :3] / np.maximum(alpha, 1e-6), 0)
    return Image.fromarray(np.clip(rgba * 255 + 0.5, 0, 255).astype(np.uint8), "RGBA")


def round_edge(im, ss=4):
    """An exact circle for the outer edge: alpha by how much of each pixel the disc covers."""
    w, h = im.size
    cx, cy, r = w / 2, h / 2, min(w, h) / 2
    a = np.array(im).astype(np.float32)
    ys, xs = np.mgrid[0:h, 0:w].astype(np.float32)
    cover = np.zeros((h, w), np.float32)
    for i in range(ss):
        for j in range(ss):
            cover += np.hypot(xs + (i + 0.5) / ss - cx, ys + (j + 0.5) / ss - cy) <= r
    a[..., 3] *= cover / (ss * ss)
    return Image.fromarray(np.clip(a + 0.5, 0, 255).astype(np.uint8), "RGBA")


def save(im, name):
    im.save(os.path.join(DST, name + ".png"))
    with open(os.path.join(DST, name + ".gui"), "w") as f:
        f.write("scaling = stretch\n")


PLATE = 256
button = load("touch_button")
m = face_mask(button)
save(round_edge(trace(see_through(button, m, 0.8), PLATE)), "touch_button")
# Pressed: amber, and solid (the rest of the button is the HUD's fade).
save(round_edge(trace(see_through(amber(button, m), m, 0.9), PLATE)), "touch_button_pressed")

stick = load("touch_stick")
m = face_mask(stick, dark=70, inner=0.9)
save(round_edge(trace(see_through(stick, m, 0.45), PLATE)), "touch_stick")

knob = load("touch_knob")
save(round_edge(trace(knob, PLATE)), "touch_knob")
save(round_edge(trace(brighter(knob), PLATE)), "touch_knob_pressed")

# Icons stay pixel art (Ronald, 12-04: "pixel art is fine but pixels gotta be clean and smooth"):
# the clean 16 px drawing as it is, which the HUD draws at a whole number of screen pixels a texel
# (`touch::icon_side`), crisp. Cleaned by hand in the source, not smoothed here.
for icon in ["touch_pause", "touch_chat", "touch_inventory", "touch_jump", "touch_sneak", "touch_grid", "touch_gridless"]:
    p = os.path.join(SRC, icon + "_px.png")
    if os.path.exists(p):
        im = Image.open(p).convert("RGBA")
        assert im.size == (16, 16), (icon, im.size)
        a = np.array(im)
        a[..., 3] = np.where(a[..., 3] >= 128, 255, 0)  # no half pixels
        a[a[..., 3] == 0] = 0
        Image.fromarray(a, "RGBA").save(os.path.join(DST, icon + ".png"))
    else:
        print("missing", icon)
