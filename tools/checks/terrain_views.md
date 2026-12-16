# Distant terrain comparison

Use two disposable copies of Vista250 from the same save and cache. The script
changes the spectator position, weather, season and world rules. Keep the GPU,
driver cache state, engine build and shader pack the same for both launches.

Use the [ground benchmark](../../docs/radiance-cascades.md) 4K Ultra configuration
with GPU Radiance Cascades, view 32, LOD 512 and GPU probes. Leave
`WEFT_FAR_MESH` unset and keep `core:far_clusters=1`. Use
`--script tools/checks/terrain_views.txt --frame-trace --log frame=info --hide-hud`
and omit `--animate-script` to pin the shader clock. Change
`core:far_cluster_detail` from 0 to 1 between launches. It affects tiles at upload.
Use separate shot directories and save each console log as `terrain.log` alongside
the eight `terrain-*.png` files. A custom prefix is fine if the filename stem of
the log matches the PNG prefix.

Keep `core:test_clouds=1,core:test_fog=1` for the full flight. For unobstructed
geometry, repeat **both** launches with both switches set to 0. Compare the two
profiles separately. Each flight holds the same four viewpoints twice, pans 180
degrees, crosses the terrain, turns and returns to the original area. The views
use a 70° field of view and a 30° zoom. Compare each view to its counterpart
across launches. The return shot has a different camera history.

With NumPy and Pillow installed, generate the reports with

```sh
python3 tools/checks/terrain_views.py before/terrain.log after/terrain.log comparison
```

* `timings.csv` includes only the camera moves. The 1% low is the reciprocal
  of the mean of the slowest 1% of frame durations. GPU times use delayed
  submission IDs. Geometry readbacks from completed slots are averaged by
  movement and can lag its edges. Triangle counts include glass and trees.
  Rejection percentage uses only eligible rigid cluster quads, which can
  cover different areas between the two modes.
* `slow.csv` lists frames exceeding the 60 FPS budget and the slowest frame
  of each movement. CPU recording includes tile uploads. A blank upload or
  marker time means the trace did not report it. Recording details are nested
  scopes. CPU work, driver waits and GPU work can overlap across frames, so
  adding these times would overstate the cost.
* `images.csv` includes block SSIM, variation within each held pair, and
  the position of the 64-pixel tile with the largest mean persistent gap.
  For each color channel the gap is the distance between the two observed
  brightness ranges. Overlapping ranges contribute zero. The grayscale
  maps display the largest channel gap multiplied by four. Bright areas
  need visual inspection. Pinning shader time does not freeze the world
  simulation, weather evolution, exposure, streaming or temporal history.
  Static images cannot rule out transient holes during flight.

## Geometry format

The optional layout stores 32 boxes in the same 192 bytes as 16 original
boxes. Each word contains two pairs of unsigned bytes for one axis. Horizontal
coordinates use a tile-relative grid with padding for spill. Vertical
coordinates use the tile's minimum cluster height and an integer scale in a
previously reserved word. Minima round down and maxima round up. Invalid
bounds opt out of cluster culling for the tile. The camera sees rigid quads
on their actual face planes. Partial meshes retain conservative boxes.

An isolated hidden interval can split at most one existing draw into two.
Open terrain has room for eight extra draws. Outside the near region, six
directional groups give at most three runs, leaving three spare in the end
bucket. The shader retains every cluster when the gap count exceeds that
budget. The near handoff, rotating trees, water, shadows and disk records
keep their previous representation.
