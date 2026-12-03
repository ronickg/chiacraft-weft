#!/usr/bin/env python3
"""chiacraft's app icon in every size, from its 64 x 64 master (portal_64.png: concept 6, the
portal arch, generated 2026-12-03 and tidied on its own pixel grid; the tries are kept in
chiacraft-archive/images/chiacraft-art/2026-12-03/app-icon).

    python3 tools/release/icon/make.py        # needs Pillow; iconutil (macOS) for the .icns

Writes, in place:
  crates/engine/assets/icon.png                            256, rounded tile (window, Linux, Android mipmaps)
  crates/app/weft.ico                                      16-256 (the Windows exe, crates/app/build.rs)
  .github/android/res/drawable-nodpi/ic_launcher_foreground.png   432, the arch alone, inside the 66 dp
                                                           safe circle; its sky is values/ic_launcher_background.xml
  tools/release/macos/Chiacraft.icns                       16-1024 (tools/release/macos-app.sh)
Enlargements are nearest-neighbour so the pixels stay sharp; only sizes under 64 are smoothed.
"""
import os
import subprocess
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
px = np.array(Image.open(HERE / "portal_64.png").convert("RGB"))
SKY = px[0, 0]

# The rounded tile: corners cut on the 64 grid in pixel steps (radius 11).
R = 11
mask = np.ones((64, 64), bool)
for y in range(64):
    for x in range(64):
        cx = R - 0.5 if x < R else (63 - R + 0.5 if x >= 64 - R else x)
        cy = R - 0.5 if y < R else (63 - R + 0.5 if y >= 64 - R else y)
        mask[y, x] = (x - cx) ** 2 + (y - cy) ** 2 <= (R + 0.2) ** 2
tile = Image.fromarray(np.dstack([px, np.where(mask, 255, 0).astype(np.uint8)]), "RGBA")


def size(im, s):
    return im.resize((s, s), Image.NEAREST if s >= 64 else Image.LANCZOS)


size(tile, 256).save(ROOT / "crates/engine/assets/icon.png", optimize=True)

ico = [size(tile, s) for s in (16, 24, 32, 48, 64, 128, 256)]
ico[-1].save(ROOT / "crates/app/weft.ico", format="ICO", sizes=[i.size for i in ico], append_images=ico[:-1])

# Android: the arch without its sky, 5 px a pixel (320) in the middle of 432 (108 dp).
arch = Image.fromarray(np.dstack([px, np.where((px == SKY).all(2), 0, 255).astype(np.uint8)]), "RGBA")
fg = Image.new("RGBA", (432, 432), (0, 0, 0, 0))
fg.paste(arch.resize((320, 320), Image.NEAREST), (56, 56))
fg.save(ROOT / ".github/android/res/drawable-nodpi/ic_launcher_foreground.png", optimize=True)
print("Android background colour: #%02x%02x%02x" % tuple(int(v) for v in SKY))

with tempfile.TemporaryDirectory() as tmp:
    st = Path(tmp) / "Chiacraft.iconset"
    st.mkdir()
    for s in (16, 32, 128, 256, 512):
        size(tile, s).save(st / f"icon_{s}x{s}.png")
        size(tile, s * 2).save(st / f"icon_{s}x{s}@2x.png")
    if subprocess.run(["which", "iconutil"], capture_output=True).returncode == 0:
        subprocess.run(["iconutil", "-c", "icns", st, "-o", ROOT / "tools/release/macos/Chiacraft.icns"], check=True)
    else:
        print("no iconutil: Chiacraft.icns left as it was")
