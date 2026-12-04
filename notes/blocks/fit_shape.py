"""Fit a cut-out tile into another tile's silhouette, column by column (variety art, 12-03: Ronald asked
for the turkey tail's top "smaller, a half disc like the bracket"): each column's opaque run is resampled
(nearest row) into the shape tile's opaque run in that column, so the stripes follow the new outline.

    python3 notes/blocks/fit_shape.py SRC.png SHAPE.png OUT.png
"""
import sys

import numpy as np
from PIL import Image


def fit(src, shape):
    a = np.asarray(Image.open(src).convert("RGBA"))
    m = np.asarray(Image.open(shape).convert("RGBA"))[..., 3] > 0
    out = np.zeros_like(a)
    for x in range(a.shape[1]):
        sr = np.nonzero(a[:, x, 3] > 0)[0]
        dr = np.nonzero(m[:, x])[0]
        if len(sr) == 0 or len(dr) == 0:
            continue
        for i, y in enumerate(dr):
            out[y, x] = a[sr[min(len(sr) - 1, int((i + 0.5) * len(sr) / len(dr)))], x]
            out[y, x, 3] = 255
    return Image.fromarray(out, "RGBA")


if __name__ == "__main__":
    fit(sys.argv[1], sys.argv[2]).save(sys.argv[3])
    print(sys.argv[3])
