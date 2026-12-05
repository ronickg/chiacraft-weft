"""Phone controls (12-04): the rims of the round touch parts on their own, drawn solid over the
see-through faces. With the whole button faded by `core:touch_opacity`, its amber rim took the
colour of what lay behind (pink on the sky, amber on a tree: the Manager, from the Galaxy A22's
sheet). The rim is the button's own outer ring (from `INNER` of the radius out), cut with a soft
inner edge; the face stays in the full picture under it. Run after `finish_touch.py`:

    python3 notes/art/touch/rims.py crates/engine/assets/textures/gui
"""
import os
import sys

import numpy as np
from PIL import Image

GUI = sys.argv[1]
# Where each part's rim starts, as a part of its radius (measured on the finished pictures: the
# button's dark face ends at 0.80, the stick's at 0.82).
INNER = {"touch_button": 0.81, "touch_stick": 0.83}
SOFT = 0.02

for name, inner in INNER.items():
    im = Image.open(os.path.join(GUI, name + ".png")).convert("RGBA")
    a = np.array(im).astype(np.float32)
    h, w = a.shape[:2]
    ys, xs = np.mgrid[0:h, 0:w].astype(np.float32)
    r = np.hypot(xs + 0.5 - w / 2, ys + 0.5 - h / 2) / (w / 2)
    a[..., 3] *= np.clip((r - (inner - SOFT)) / SOFT, 0, 1)
    Image.fromarray(np.clip(a + 0.5, 0, 255).astype(np.uint8), "RGBA").save(os.path.join(GUI, name + "_rim.png"))
    with open(os.path.join(GUI, name + "_rim.gui"), "w") as f:
        f.write("scaling = stretch\n")
