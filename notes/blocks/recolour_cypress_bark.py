# Swamp cypress bark recolour (terrain-wins 12-04, Manager): same pixel layout, grey-brown with
# red-brown only in the fissures (the darkest share by luma), so it reads apart from the redwood.
# python3 recolour.py <try> <src_side> <src_top> <out_dir>
import sys
from PIL import Image
TRIES = {
    # name: (fissure share, fissure ramp dark->light, bark ramp dark->light)
    "a": (0.28, ["#3e241c", "#5a3426", "#6e4331"], ["#5f5750", "#746a61", "#887e73", "#9c9286", "#aea598"]),
    "b": (0.22, ["#46281e", "#61392a"], ["#665c53", "#7a7066", "#8e8479", "#a0978b"]),
    # d-f (12-04, after a-c read pale silver like birch): darker, browner bark, the ring mask tighter.
    "d": (0.28, ["#38201a", "#4e2d22", "#5f3a2b"], ["#4b4139", "#5b5046", "#6b5f53", "#7a6d5f", "#887a6b"]),
    "e": (0.25, ["#3c221a", "#552f22"], ["#524840", "#62574c", "#726558", "#807263"]),
    "f": (0.30, ["#3a211a", "#523025", "#64402f"], ["#463d36", "#564b42", "#665a4e", "#75685a", "#837565"]),
    # g (12-04): f's colours; the top's ring picked by darkness past the disc's middle, not a radius
    # (at 14.2 and 15.1 the mask bit into the wood's light rim).
    "g": (0.30, ["#3a211a", "#523025", "#64402f"], ["#463d36", "#564b42", "#665a4e", "#75685a", "#837565"]),
    "c": (0.30, ["#43271d", "#5e3828", "#74483a"], ["#5b5249", "#6f655b", "#82786c", "#958b7e", "#a69d90"]),
}
def hexc(h): return tuple(int(h[i:i + 2], 16) for i in (1, 3, 5))
def luma(p): return 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2]
def ramp(cols, t):
    t = min(max(t, 0.0), 0.9999) * (len(cols) - 1)
    i = int(t); f = t - i
    a, b = hexc(cols[i]), hexc(cols[min(i + 1, len(cols) - 1)])
    return tuple(round(a[k] + (b[k] - a[k]) * f) for k in range(3))
def recolour(px, share, fis, bark):
    order = sorted(range(len(px)), key=lambda i: luma(px[i]))
    n = len(order); cut = int(n * share); out = {}
    for r, i in enumerate(order):
        out[i] = ramp(fis, r / max(cut, 1)) if r < cut else ramp(bark, (r - cut) / max(n - cut - 1, 1))
    return out
name, side, top, out = sys.argv[1:5]
RING = 14.2 if name in "abc" else 15.1
share, fis, bark = TRIES[name]
im = Image.open(side).convert("RGBA"); d = list(im.get_flattened_data())
idx = [i for i, p in enumerate(d) if p[3] > 0]
m = recolour([d[i] for i in idx], share, fis, bark)
for j, i in enumerate(idx): d[i] = m[j] + (d[i][3],)
im.putdata(d); im.save(f"{out}/log_swamp_cypress_{name}.png")
# The top: only its bark ring (outside the cut wood's disc) is recoloured, the wood kept.
im = Image.open(top).convert("RGBA"); d = list(im.get_flattened_data()); w = im.size[0]
far = lambda i: ((i % w - 15.5) ** 2 + (i // w - 15.5) ** 2) ** 0.5
if name == "g":
    ring = [i for i, p in enumerate(d) if p[3] > 0 and far(i) > 11 and luma(p) < 115]
else:
    ring = [i for i, p in enumerate(d) if p[3] > 0 and far(i) > RING]
m = recolour([d[i] for i in ring], share, fis, bark)
for j, i in enumerate(ring): d[i] = m[j] + (d[i][3],)
im.putdata(d); im.save(f"{out}/log_swamp_cypress_top_{name}.png")
