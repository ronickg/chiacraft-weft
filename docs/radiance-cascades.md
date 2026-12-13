# Radiance Cascades in Chiacraft

With the Chiacraft shader pack active, open **Shader settings → Shade → Radiance Cascades (experimental)**.
The live setting is `core:radiance_cascades` (0 off, 1 on). It starts off and stays independent of
quality presets. Path-traced lighting takes precedence. No ray-query hardware is required.

Look at a wall beside a lamp or the underside of an overhang facing brightly colored blocks.
The first update waits for nearby cubes and one background solve. For a comparison, hold the
camera and time of day fixed and give exposure time to settle. Try hiding a lamp behind a
one-block wall, then walking past it. Some fill remains from the original lightmap.

## What changes

The client estimates directional diffuse light for nearby static block faces. It uses block
emission and moving light sources, plus one approximate reflection seeded by the existing
sky and RGB light levels on the air side of a hit. Reflectance comes from the average color
of the first texture face with the default tint. The game still handles direct sun, shadows,
held light, sky fill and exposure. Distant terrain, entity shading and gameplay light are unchanged.

The design follows [Sannikov’s radiance intervals](https://github.com/Raikiri/RadianceCascadesPaper/blob/main/RadianceCascades.tex)
and [Osborne and Sannikov’s transfer and interpolation analysis](https://arxiv.org/abs/2408.14425).
The implementation is specific to the client's voxel grid.

| Probe grid | Spacing in blocks | Directions per probe | Distance in blocks |
| --- | ---: | ---: | --- |
| 24³ | 1 | 24 | [0, 2) |
| 12³ | 2 | 96 | [2, 6) |
| 6³ | 4 | 384 | [6, 14) |

The CPU worker walks voxel crossings for each distance interval. From far to near it averages
each group of four child directions with solid-angle weights, interpolates the eight surrounding
coarser probes and merges the result as `near radiance + near transmittance × far radiance`.
The finest level projects onto six cosine-weighted face directions. The shader filters valid
probes half a block outside the face. It adds reflected skylight and blends up to 55% of the
lamp input toward the probe estimate before applying the usual lighting curve. The effect
fades from five to nine blocks from the camera.

## Cost and limitations

- One worker, at most one outstanding solve, at most eight requests per second. A four-block
  camera grid, local cube stamps and light-source revisions control refresh. Debug logging
  records worker build time separately from upload and fragment shading.
- At most 580,608 ray intervals per solve, with a 54³ voxel snapshot including the border.
  A completed solve uploads a 576 × 288 RGBA8 texture (648 KiB). Affected fragments use four
  filtered texture reads. These are design counts. Frame time and visual quality are unmeasured.
- The 14-block cutoff, approximate opacity, coarse interpolation and limited angular resolution
  can miss small lights or leak light near thin walls. The worker can lag movement and edits.
  Missing cells block transport. The solver uses neither a full material model nor repeated bounces.
- Keep this opt-in until matched captures and CPU/GPU timings show a benefit on target hardware.
