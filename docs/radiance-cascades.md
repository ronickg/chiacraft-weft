# Radiance Cascades in Chiacraft

With the Chiacraft shader pack active, open **Shader settings → Shade → Radiance Cascades (experimental)**.
The live setting is `core:radiance_cascades` (0 off, 1 on). It starts off and stays independent of
quality presets. Path-traced lighting takes precedence. No ray-query hardware is required.

**Lighting distance (blocks)** controls how far the effect extends from the camera. Choose
9, 13, 17 (the default), 21, 25, 29 or 33. The corresponding setting is `core:radiance_distance`.
The effect fades across the outer 30% of that radius, with at least four blocks of transition.
This distance is independent of how far an individual probe gathers light (14 blocks).
Older shader packs with the fixed atlas retain the original nine-block range.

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

| Probe grid at 17 blocks | Spacing in blocks | Directions per probe | Distance in blocks |
| --- | ---: | ---: | --- |
| 40³ | 1 | 24 | [0, 2) |
| 20³ | 2 | 96 | [2, 6) |
| 10³ | 4 | 384 | [6, 14) |

The CPU worker walks voxel crossings for each distance interval. From far to near it averages
each group of four child directions with solid-angle weights, interpolates the eight surrounding
coarser probes and merges the result as `near radiance + near transmittance × far radiance`.
The finest level projects onto six cosine-weighted face directions. The shader filters valid
probes half a block outside the face. Sheltered faces give more weight to reflected skylight
using the sky level and geometric normal. This only scales light that the probes found.
The shader squares both the block light levels and the decoded probe levels, mixes up to
55% probe energy, then takes the square root for the usual lighting curve. An unfiltered
emitter mask keeps the block's own lighting intact even when solid probes are excluded.
Nearby receivers still sample the light it emits.

### Comparing materials

Use the same camera path and time of day for each take. Start with the same surface moisture too.
Paving can keep drying after the rain stops, changing its colour and reflections during the comparison.

- `core:radiance_cascades` changes diffuse lighting. Look at the underside of a roof over coloured paving.
- `base:mat_specular` enables material reflections. In the raster shader, nearby lamps produce broad
  glints on rough finishes and tighter highlights on smooth ones. The water film takes over as a
  surface wets. This local approximation fades out from 9 to 14 blocks.
- `base:mat_pom` selects 0 (Off), 1 (Low), 2 (High, default) or 3 (Ultra). Move sideways near
  mortar joints to see their apparent depth. At High the effect fades out by 24 blocks. Height maps
  shift texture detail inside a face and leave the block silhouette unchanged.

## Cost and limitations

- One worker, at most one outstanding solve, at most eight requests per second. A four-block
  camera grid, local cube stamps and light-source revisions control refresh. Debug logging
  records worker build time separately from upload and fragment shading.
- Uniform air around the camera needs no solve. The worker skips probes outside the
  one-voxel surface halo and retains their interpolation dependencies on coarser levels.
  At 17 blocks the padded voxel snapshot spans 70³ cells and the RGBA8 atlas is
  1600 × 520 (3.17 MiB). At 33 blocks it is 5184 × 936 (18.51 MiB). Larger volumes
  increase both worker time and upload bandwidth.
- The 14-block cutoff, approximate opacity, coarse interpolation and limited angular resolution
  can miss small lights or leak light near thin walls. The worker can lag movement and edits.
  Missing cells block transport. The solver uses neither a full material model nor repeated bounces.

## Choosing the distance

An RTX 5090 corridor sweep at 1080p used a seven-second return trip past six pairs
of colored lamps, with six timed seconds per setting, ascending and descending.
Results below average the two runs. Each pass used the same release build and shader
with hardware ray tracing off. These measurements preceded the separate cloud fix.

| Blocks | FPS | Mean frame ms | P99 ms | Worst frame across both runs, ms |
| ---: | ---: | ---: | ---: | ---: |
| 9 | 411.5 | 2.430 | 4.86 | 5.45 |
| 13 | 409.0 | 2.445 | 4.81 | 6.86 |
| 17 | 411.0 | 2.435 | 4.83 | 5.65 |
| 21 | 404.5 | 2.470 | 4.84 | 5.81 |
| 25 | 396.5 | 2.520 | 4.76 | 6.46 |
| 29 | 404.5 | 2.475 | 4.88 | 8.88 |
| 33 | 404.0 | 2.475 | 4.88 | 10.97 |

Seventeen blocks kept the mean within 1% of the original nine-block range on this route.
Short runs cannot establish a universal performance threshold. Check CPU cost and frame
pacing again on slower systems and in denser scenes before increasing the default.
