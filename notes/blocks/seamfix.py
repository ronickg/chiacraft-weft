#!/usr/bin/env python3
"""Make random-variant cube textures tile: one shared, wrapping border band for every variant.

  python3 notes/blocks/seamfix.py [names...]     # default: every block seamcheck.py fails

For each block:
1. The reference is the shown variant most like the others (the medoid).
2. The band source is the reference shifted by about half a tile (the half-offset trick): its
   edges were neighbouring pixels in the middle of the reference, so it wraps with itself, and
   the old edge seam moves to its middle, which no variant keeps.
3. Every shown variant keeps its own middle and takes the band source's border. The two meet
   along the cut of least colour difference (image quilting), somewhere between INNER and OUTER
   px from the edge, so pixels stay crisp and the join follows crevices where it can.

Every variant then has the same edges, which wrap, so any two sit side by side without a step.
Tiles a rule gives weight 0 never show and are left alone.

Two kinds get more care:
- Layered faces (sandstone and clay sides, slate, ripples; bark the other way): before the cut
  each variant is shifted along the layers' axis so its layers line up with the band's, or the
  layers would step where they meet.
- Ores take their host stone's band (granite ores granite's, stone ores stone's), so an ore block
  also meets the plain stone around it without a step, and keep their own ore pixels: the band
  only replaces stone, except in the outermost pixel ring.

It always starts from the tiles at FROM (git), so running it again gives the same result.
"""
import io
import os
import subprocess
import sys

import numpy as np
from PIL import Image

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import seamcheck  # noqa: E402

INNER, OUTER = 2, 7  # the band is always at least INNER px, the cut lies within OUTER px
FROM = "d4acd7178"  # dev before the fix: the tiles as painted
BLOCKS = "mods/base/assets/textures/block"
# ore -> the block whose band it takes (same size tiles only)
HOSTS = {
    "granite_gold_ore": "granite",
    "granite_iron_ore": "granite",
    "copper_ore": "stone",
    "tin_ore": "stone",
    "gold_ore": "stone",
    "red_sandstone_iron_ore": "red_sandstone_side",
    # banded_clay_coal_ore is left out: its coal runs as seams that should carry on into the
    # next block, so it takes its own band, seams and all
}
# Soft, grainy faces with no crevices to hide a cut in: the cut is feathered over ~2 px there, so
# a slightly different tone doesn't end in a straight line.
SOFT = set("""banded_clay_side banded_clay_top cream_sandstone_side cream_sandstone_top glacier_ice_side glacier_ice_top
limestone_side limestone_top ochre_sandstone_side ochre_sandstone_top red_sandstone_side red_sandstone_top
sand slate_top weathered_limestone_side""".split())
ORE_FAR = 60  # an ore pixel's colour is this far (sum of |rgb|) from every host pixel
# Ores with no host of their size (redstone's variants are 16 px): ore is what is strongly
# coloured on grey stone; the band is the reference with its ore painted out.
SELF_ORE = {"redstone_ore"}
ORE_SAT = 50
# Variants too unlike the rest for any band to join: drawn again as a sibling mirrored left to
# right (the trick vanilla uses for variety). slate_side 2 has its bedding lines 7 px apart where
# the others have them 8 apart, so no shift lines them up and they step where it meets the band.
MIRROR = {"slate_side": {"2": "0"}}


def medoid(imgs):
    """The variant whose colours sit closest to all the others' (mean and spread)."""
    feats = [np.concatenate([a[..., :3].reshape(-1, 3).mean(0), a[..., :3].reshape(-1, 3).std(0)]) for a in imgs]
    d = [sum(np.abs(f - g).sum() for g in feats) for f in feats]
    return int(np.argmin(d))


def shift(ref, axis):
    """Where to cut the reference so its new edges meet softly: the calmest neighbour pair
    of columns (axis 1) or rows (axis 0) near the middle."""
    n = ref.shape[axis]
    steps = np.abs(np.diff(ref[..., :3], axis=axis)).sum(-1).mean(1 - axis)
    lo, hi = n // 2 - 6, n // 2 + 6
    i = lo + int(np.argmin(steps[lo:hi]))  # step between i and i+1
    return i + 1  # roll so that column i+1 becomes column 0


def band_source(ref):
    """The reference shifted by about half a tile, so its edges wrap. Its old edges now cross its
    middle and run out through the border on all four sides; those crossings are replaced by a
    strip from the reference's own middle, where it has no seam."""
    n = ref.shape[0]
    sx, sy = shift(ref, 1), shift(ref, 0)
    band = np.roll(np.roll(ref, -sx, 1), -sy, 0)
    band = better(band, heal_cross(band, ref, n - sy, sx, axis=0), 0)
    healed = heal_cross(band.transpose(1, 0, 2), ref.transpose(1, 0, 2), n - sx, sy, axis=0).transpose(1, 0, 2)
    return better(band, healed, 1)


def better(a, b, axis):
    """Of two band sources, the one whose worst row-to-row (axis 0) or column-to-column step is
    smaller: healing a reference whose old edges already met only adds a strip that doesn't."""
    worst = lambda x: np.abs(np.diff(x[..., :3], axis=axis)).sum(-1).mean(1 - axis).max()
    return b if worst(b) < worst(a) else a


def heal_cross(band, ref, at, roll, axis, w=4):
    """Replace rows at-w .. at+w-1 of band (its seam between rows at-1 and at) with rows of ref
    rolled like band's columns, from where they meet band's rows above and below best; joined
    along the cheapest cut in the strip's outer w-1 rows on each side."""
    n = band.shape[0]
    rows = (np.arange(at - w, at + w)) % n
    src = np.roll(ref, -roll, 1)
    def miss(a):
        patch = src[a:a + 2 * w]
        return (np.abs(patch[0, :, :3] - band[rows[0], :, :3]).sum() + np.abs(patch[-1, :, :3] - band[rows[-1], :, :3]).sum())
    a = min(range(1, n - 2 * w), key=miss)  # never ref's own edge rows
    patch = src[a:a + 2 * w]
    out = band.copy()
    err = np.abs(patch[..., :3] - band[rows][..., :3]).sum(-1)  # (2w, n)
    # how many rows from the top of the strip stay band, and from its bottom
    top = cut_rows(err[: w], w - 1)
    bot = cut_rows(err[::-1][: w], w - 1)
    for x in range(n):
        for k in range(2 * w):
            if top[x] <= k < 2 * w - bot[x]:
                out[rows[k], x] = patch[k, x]
    return out


def cut_rows(err, most):
    """For each column, how many rows (0..most) from the strip's edge to keep: the cheapest path
    moving at most 1 row per column, the cut lying on the pixels either side of it."""
    depth, length = err.shape
    choices = np.arange(0, most + 1)
    pad = np.vstack([np.zeros((1, length)), err])
    cost = np.array([pad[t] + pad[t + 1] for t in choices])
    acc, back = cost.copy(), np.zeros(cost.shape, int)
    for x in range(1, length):
        for k in range(len(choices)):
            lo, hi = max(0, k - 1), min(len(choices), k + 2)
            j = lo + int(np.argmin(acc[lo:hi, x - 1]))
            acc[k, x] += acc[j, x - 1]
            back[k, x] = j
    k = int(np.argmin(acc[:, -1]))
    path = [k]
    for x in range(length - 1, 0, -1):
        k = back[k, x]
        path.append(k)
    return choices[np.array(path[::-1])]


def side_cut(err):
    """err: (depth, length) error of the band against the variant, depth 0 at the edge.
    Returns for each position along the side how many px from the edge belong to the band
    (INNER..OUTER), along the cheapest path that moves at most 1 px per step."""
    depth, length = err.shape
    choices = np.arange(INNER, OUTER + 1)
    # cost of cutting after t band pixels: the two pixels either side of the cut
    cost = np.array([[err[t - 1, x] + err[t, x] for x in range(length)] for t in choices])
    acc = cost.copy()
    back = np.zeros_like(cost, dtype=int)
    for x in range(1, length):
        for k in range(len(choices)):
            lo, hi = max(0, k - 1), min(len(choices), k + 2)
            j = lo + int(np.argmin(acc[lo:hi, x - 1]))
            acc[k, x] += acc[j, x - 1]
            back[k, x] = j
    k = int(np.argmin(acc[:, -1]))
    path = [k]
    for x in range(length - 1, 0, -1):
        k = back[k, x]
        path.append(k)
    return choices[np.array(path[::-1])]


def band_mask(band, var, keep=None):
    """True where the variant takes the band's pixel. keep: the variant's pixels the cut should
    go around (ore), lost only in the outermost pixel ring."""
    n = band.shape[0]
    err = np.abs(band[..., :3] - var[..., :3]).sum(-1)
    if keep is not None:
        err = err + keep * 2000.0
    m = np.zeros(err.shape, bool)
    yy, xx = np.mgrid[0:n, 0:n]
    # top, bottom, left, right: the error as (depth from that edge, along the edge)
    t = side_cut(err[: OUTER + 1, :])
    m |= yy < t[None, :]
    b = side_cut(err[::-1][: OUTER + 1, :])
    m |= (n - 1 - yy) < b[None, :]
    l = side_cut(err.T[: OUTER + 1, :])
    m |= xx < l[:, None]
    r = side_cut(err.T[::-1][: OUTER + 1, :])
    m |= (n - 1 - xx) < r[:, None]
    if keep is not None:
        d = np.minimum(np.minimum(yy, n - 1 - yy), np.minimum(xx, n - 1 - xx))
        m &= ~(keep & (d >= 1))
    return m


def feather(m, wide=False):
    """The band mask softened by two 3x3 box blurs (wrapping), the outermost ring kept whole.
    wide: layered faces also blur along the layers over ~6 px, so a bedding line that the band
    has and the variant doesn't thins out instead of stopping."""
    for _ in range(2):
        m = sum(np.roll(np.roll(m, dy, 0), dx, 1) for dy in (-1, 0, 1) for dx in (-1, 0, 1)) / 9
    if wide:
        for _ in range(2):
            m = sum(np.roll(m, dx, 1) for dx in range(-3, 4)) / 7
    n = m.shape[0]
    m[0], m[-1], m[:, 0], m[:, -1] = 1, 1, 1, 1
    return m


def layered(imgs):
    """(axis, strength): axis 0 if rows of the texture are layers (strata), 1 if columns are
    (bark), None if neither; strength how much more the layers vary than the other way."""
    # colour, not brightness: glacier ice's layers are blue against grey at one brightness
    r = np.mean([a[..., :3].mean(1).var(0).sum() for a in imgs]) + 0.01
    c = np.mean([a[..., :3].mean(0).var(0).sum() for a in imgs]) + 0.01
    k = max(r / c, c / r)
    return (0 if r > c else 1) if k > 10 else None, k


def align(var, band, axis, strong=False):
    """The variant rolled along axis so its layer profile best matches the band's."""
    prof = lambda a: a[..., :3].mean(1 - axis)
    target = prof(band)
    miss = [np.abs(prof(np.roll(var, k, axis)) - target).sum() for k in range(var.shape[axis])]
    best = int(np.argmin(miss))
    # A roll moves the variant's own edge into its middle: only worth it when the layers clearly
    # line up better, or a plain variant would gain a line for nothing.
    # Nor when the variant's own edges don't meet (a dark heal line along its bottom, say),
    # unless the layers are strong: there one more step between layers is just another layer.
    own = np.abs(np.take(var, 0, axis)[..., :3] - np.take(var, -1, axis)[..., :3]).sum(-1).mean()
    inner = np.abs(np.diff(var[..., :3], axis=axis)).sum(-1).mean()
    ok = strong or own < 1.5 * inner
    return np.roll(var, best, axis) if miss[best] < 0.6 * miss[0] and ok else var


def ore_mask(ore, host_imgs):
    """Pixels of an ore tile whose colour is far from every pixel of its host stone, with the
    holes inside each lump filled (a lump's highlight can match the stone) and grown 2 px."""
    pal = np.concatenate([h[..., :3].reshape(-1, 3) for h in host_imgs])
    px = ore[..., :3].reshape(-1, 3)
    d = np.min(np.abs(px[:, None, :] - pal[None, :, :]).sum(-1), 1).reshape(ore.shape[:2])
    return lumps(d > ORE_FAR)


def bright_ore(ore):
    """The ore pixels of an ore with no host stone of its size: the strongly coloured ones, its
    stone being grey."""
    rgb = ore[..., :3]
    return lumps(rgb.max(-1) - rgb.min(-1) > ORE_SAT)


def lumps(m):
    """A mask's lumps with their holes filled (a lump's highlight can match the stone), grown 2 px."""
    for _ in range(2):
        m = grow(m)
    # fill: what the outside can't reach without crossing the lump belongs to it
    out = np.zeros_like(m)
    out[0], out[-1], out[:, 0], out[:, -1] = ~m[0], ~m[-1], ~m[:, 0], ~m[:, -1]
    while True:
        nxt = grow(out) & ~m
        if (nxt == out).all():
            break
        out = nxt
    return ~out


def paint_out(img, m):
    """img with the pixels under m replaced by the nearest unmasked pixel along the same row
    (wrapping), so the stone's own grain fills them."""
    out = img.copy()
    n = img.shape[1]
    for y, x in zip(*np.nonzero(m)):
        for k in range(1, n):
            for xx in ((x + k) % n, (x - k) % n):
                if not m[y, xx]:
                    out[y, x] = img[y, xx]
                    break
            else:
                continue
            break
    return out


def grow(m):
    g = m.copy()
    g[1:] |= m[:-1]
    g[:-1] |= m[1:]
    g[:, 1:] |= m[:, :-1]
    g[:, :-1] |= m[:, 1:]
    return g


def load(name, tile):
    raw = subprocess.run(["git", "-C", seamcheck.ROOT, "show", f"{FROM}:{BLOCKS}/{name}/{tile}.png"],
                         capture_output=True, check=True).stdout
    return np.asarray(Image.open(io.BytesIO(raw)).convert("RGBA")).astype(float)


def shown_tiles(name):
    names, weights = seamcheck.rules(os.path.join(seamcheck.ROOT, BLOCKS, name, name + ".ctm"))
    return [n for n, w in zip(names, weights) if w > 0]


BANDS = {}


def fix(name):
    shown = shown_tiles(name)
    imgs = {n: load(name, n) for n in shown}
    for n, sib in MIRROR.get(name, {}).items():
        imgs[n] = imgs[sib][:, ::-1].copy()
    host = HOSTS.get(name)
    size = next(iter(imgs.values())).shape
    if host and host in BANDS and BANDS[host].shape == size:
        band, ref = BANDS[host], f"{host}'s band"
        host_imgs = [load(host, n) for n in shown_tiles(host)]
    else:
        ref = shown[medoid([imgs[n] for n in shown])]
        src = imgs[ref]
        if name in SELF_ORE:
            src = paint_out(src, bright_ore(src))
            ref += " with its ore painted out"
        band = band_source(src)
        host_imgs = None
    BANDS[name] = band
    axis, strength = layered(list(imgs.values()))
    for n in shown:
        v = imgs[n]
        if axis is not None:
            v = align(v, band, axis, strong=strength > 50)
        keep = ore_mask(v, host_imgs) if host_imgs else bright_ore(v) if name in SELF_ORE else None
        m = band_mask(band, v, keep).astype(float)
        if name in SOFT:
            m = feather(m, wide=axis == 0)
        out = band * m[..., None] + v * (1 - m[..., None])
        Image.fromarray(out.round().astype(np.uint8), "RGBA").save(os.path.join(seamcheck.ROOT, BLOCKS, name, n + ".png"))
    return ref + ("" if axis is None else f", layers along {'rows' if axis == 0 else 'columns'} aligned")


def main():
    names = sys.argv[1:] or [os.path.basename(n) for n in FAILING]
    names.sort(key=lambda b: b in HOSTS)  # hosts first
    for b in names:
        print(f"{b}: band from {fix(b)}")


# What seamcheck.py failed on dev before the fix (2026-12-04)
FAILING = """banded_clay_coal_ore banded_clay_side banded_clay_top brain_coral_block cobblestone copper_ore
coral_rubble cream_sandstone_side cream_sandstone_top dirt foxfire glacier_ice_side glacier_ice_top
granite granite_gold_ore granite_iron_ore grass_top leaf_litter_deep limestone_side limestone_top
log_redwood log_sequoia mossy_cobblestone ochre_sandstone_side ochre_sandstone_top porites_coral_block
red_sandstone_iron_ore red_sandstone_side red_sandstone_top redstone_ore sand slate_side slate_top
staghorn_coral_block stone tin_ore weathered_limestone_side""".split()
# log_redwood was fixed here too, but dev's variety-ready-12 made it a single tile (no variants) since.
FAILING.remove("log_redwood")


if __name__ == "__main__":
    main()
