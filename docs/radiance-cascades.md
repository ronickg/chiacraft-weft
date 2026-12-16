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
  camera grid, local cube stamps and light-source revisions control refresh. A completed volume
  eight or more blocks from the camera on any axis is discarded before upload.
- Uniform air around the camera needs no solve. The worker skips probes outside the
  one-voxel surface halo and retains their interpolation dependencies on coarser levels.
  At 17 blocks the padded voxel snapshot spans 70³ cells and the RGBA8 atlas is
  1600 × 520 (3.17 MiB). At 33 blocks it is 5184 × 936 (18.51 MiB). Larger volumes
  increase both worker time and upload bandwidth.
- The 14-block cutoff, approximate opacity, coarse interpolation and limited angular resolution
  can miss small lights or leak light near thin walls. The worker can lag movement and edits.
  Missing cells block transport. The solver uses neither a full material model nor repeated bounces.

## CPU and compute backends

With the effect enabled, use `core:rc_gpu=0` for the default CPU solver or
`core:rc_gpu=1` to request compute. Both use ordinary raster shading and the same
RGBA8 atlas. The switch changes how the atlas is built. Hardware ray tracing stays
independent. Older packs, pipeline creation errors and unavailable solver buffers
select the CPU path. The frame log records the backend that actually submitted an update.

Both paths retain a CPU worker for the world snapshot, surface halo, interpolation
links and their visibility. Only active probes and the parents they can actually
reach need intermediate light storage. The padded source volume and final texture
remain dense. An integer voxel walk drops parent taps behind opaque cells and
renormalizes the surviving weights. With no surviving taps the nearby interval
still contributes. This is an approximation. A center-to-center link can miss
occluders that a particular directional ray would hit.

The GPU worker packs light levels, a lossless material palette and the sparse
links. Compute dispatches run outermost to innermost, with one workgroup per
probe. They integrate the same precomputed crossings and solid-angle weights
as the CPU. Each level reduces directions before the next level reads them.
The last pass projects six faces, adds the local corner bounce and renders the
packed atlas without a CPU readback. The cost moves onto individual update frames.

The shared interval merge follows [Osborne and Sannikov](https://arxiv.org/html/2408.14425v1).
See also [angular pre-averaging](https://mini.gmshaders.com/p/radiance-cascades2)
and [directional interpolation across occluders](https://radiance.wiki/techniques/bilinear-fix).
The latter traces separate intervals to neighbor endpoints, which costs more
than the shared visibility guard here.

## Ground comparison

Use two disposable copies of the same Vista250 save with identical warmed caches.
[The route](../tools/checks/rc_ground.txt) places blocks and changes game rules,
time and weather. It builds a canopy, village street and enclosed cave on a
raised platform, then requests rain for the night street. The movement is at player height.
This measures nearby lighting in controlled fixtures. A long-distance flight
through newly generated terrain stresses different parts of the renderer.

Use the same release executable, Ultra raster pack and texture packs for each launch.
Pass `--animate-script --frame-trace --log frame=info --size 3840x2160 --view 32`,
a separate shot directory and the route via `--script`. Keep LOD distance 512,
render scale 1, `core:gpu_probes=1`, `core:radiance_cascades=1` and
`core:radiance_distance=33`. Disable VSync, FPS limits, RT shadows, RT reflections,
path tracing, DLSS and frame generation. Change only `core:rc_gpu` between runs.
The exact shared `--config` value for these runs is below. Append
`,core:rc_gpu=0` or `,core:rc_gpu=1` to this value for the two launches.

```text
core:render_scale=1,core:lod_distance=512,core:vsync=0,core:fps_limit=0,core:anisotropy=16,core:lod_fine_speed=0,core:shadows=2,core:shadow_size=4096,base:look_shadow_reach=192,base:fx_contact=2,core:shadow_warp=1,base:fx_reflect=2,base:fx_volume=2,core:froxels=2,base:fx_shafts=2,base:fx_far_ao=2,core:bloom=2,core:post_low=0,core:cloud_res=1,core:fog_res=1,base:bloomy_fog_res=1,base:mat_normals=1,base:mat_specular=1,base:mat_pom=3,base:mat_sss=1,core:frame_gen=0,core:dlss=0,core:dlss_rr=0,core:aa=1,core:reflex=1,core:gpu_probes=1,core:rt_shadows=0,core:rt_reflections=0,core:path_traced=0,core:radiance_cascades=1,core:radiance_distance=33,core:stream_admission=2,core:stream_predict=1,core:stream_uploads=1,core:test_clouds=1,core:test_fog=1,core:fast_leaves=0,core:mc_leaves=1,base:fx_dof=0,core:hdr_world=1,core:shadow_far=0,core:shadow_far_trees=1,core:soft_clouds=1,core:cloud_shadows=1,base:look_mist_domes=1,base:look_rain_mirror=1,base:look_leaf_holes=1,base:lamp_mist=1,base:lamp_shadows=1,base:fx_wind_life=3
```

Save the console logs and compare them with

```sh
python3 tools/checks/rc_ground.py cpu.log gpu.log > ground.csv
```

The reader joins delayed GPU timestamps by submission ID and scores only the
four movement windows. Screenshots, teleports, fixture building and warm-up
are outside them. The 1% low is 1000 divided by mean duration in milliseconds
of the slowest 1% of frames, rounded up in sample count. The combined row pools
individual frames. The bound fraction measures atlas availability, not freshness.
`RCSOLVE1` reports worker preparation or solve time, render-thread upload or
recording time, and bytes staged per update. `rc_solve` includes GPU clear,
compute and atlas publication. It is part of the GPU frame. Worker time overlaps
rendering and must not be added to frame time.

### RTX 5090 ground results, 2026-12-15

One run per solver, GPU first, driver 621.47. Both runs used the same release binary,
the Chiacraft development pack, 4K Ultra raster and the settings above. Each leg
covered about 46 blocks in 12 seconds. The platform floor is at Y 258. Teleports
set foot height, whereas flight waypoints set eye height to 259.62. The last leg
uses the rain command. The shots show haze and sparse particles, so this does not
establish performance in heavy local rainfall.

| Scene | CPU FPS | GPU FPS | CPU 1% low | GPU 1% low | CPU / GPU frames over 16.67 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Forest | 117.5 | 116.8 | 85.4 | 81.3 | 0 / 0 |
| Village | 126.8 | 126.6 | 90.7 | 91.1 | 0 / 0 |
| Cave | 144.9 | 145.1 | 107.1 | 107.2 | 0 / 0 |
| Night street | 71.7 | 73.4 | 57.1 | 57.8 | 22 / 29 |
| Pooled | 115.2 | 115.5 | 59.7 | 59.7 | 22 / 29 |

All 5,541 CPU frames and 5,551 GPU frames had an atlas bound. There were 60 CPU
and 63 GPU updates with no stale drops in these windows. Median worker time fell
from 26.21 to 18.33 ms per update. Median host time fell from 0.913 to 0.470 ms,
and median staged data from 18.51 to 9.23 MiB. The GPU pass took a median
0.389 ms on update frames. The CPU remains the default pending broader measurements.

Only one of the 29 over-budget GPU frames also dispatched a lighting update.
The `late_clouds` interval averaged 7.42 ms on over-budget CPU-backend frames and
7.38 ms on over-budget GPU-backend frames. It averaged 1.28 ms on the daytime
village leg with either backend. Time of day, weather and animation vary, so
these single runs suggest where to profile next without isolating causality.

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

## Extending the ground route for storm clouds

To include heavy rain, append [cloud_storm.txt](../tools/checks/cloud_storm.txt)
to [rc_ground.txt](../tools/checks/rc_ground.txt), removing the original ground route’s final
`quit` from the combined sequence. Use a fresh disposable save copy for each run.
Both launches use GPU Radiance Cascades and the full-resolution cloud trace.
Only the shader pack changes. Generate the combined route and read the logs with

```sh
sed '$d' tools/checks/rc_ground.txt > /tmp/cloud-route.txt
cat tools/checks/cloud_storm.txt >> /tmp/cloud-route.txt
python3 tools/checks/rc_ground.py --storm before.log after.log > ground.csv
```

The original night street is inside the lower deck. The additional route is a
terrace below the deck at eye height 105.62. The first platform can be seen high
on the left when looking up. After requesting thunder, wait 38 seconds for the
transition before taking the first storm shot. The two paths use the same track
with different camera pitch. Each must have client weather samples with rain and
thunder at least 0.90 and snow at most 0.05. The reader uses the client values
in the weather sound log, independent of the sound volumes. These are periodic
samples. Keep that log enabled. The `original` row pools the first four windows,
and `all` includes both storm windows.

The cloud pass groups the three directional light samples and the zenith sample
when the whole group lies inside the light cache's full-weight region. A straight
segment stays inside a box if both endpoints are inside. The vertical sample
uses the current horizontal position. The shader reserves horizontal space for
the longest sunlight tap on either axis and checks the minimum and maximum
heights of all four taps. At the cache boundary it preserves the per-sample interpolation and analytic
fallback. This applies [NVIDIA's guidance on batching independent texture reads](https://developer.nvidia.com/blog/the-peak-performance-analysis-method-for-optimizing-any-gpu-workload/).
For a camera below the clouds the shader also rejects rays cut short by opaque
geometry before the lowest possible cloud height. This is a geometric bound on
empty space. It requires no extra distance field or changes to ray step count.
See [Guerrilla's Nubis³](https://www.guerrilla-games.com/read/nubis-cubed) for
broader methods of accelerating cloud ray marching.

### Storm route results, 2026-12-15

RTX 5090, driver 621.47, native 3840 × 2160 Ultra raster, uncapped, Reflex on,
GPU Radiance Cascades at 33 blocks, RT off. Baseline and candidate used the same
release executable and an identical camera path. Each row represents one 12-second
walk per shader. The two aggregate rows pool the underlying frames. The last
two columns are the mean GPU time of the `late_clouds` interval in milliseconds.

| Scene | Before 1% low | After 1% low | Before clouds | After clouds |
| --- | ---: | ---: | ---: | ---: |
| Forest | 80.7 | 87.2 | 1.05 | 1.05 |
| Village | 88.5 | 88.2 | 1.35 | 1.38 |
| Cave | 108.0 | 108.1 | 0.58 | 0.59 |
| Night street | 56.8 | 59.7 | 6.12 | 5.72 |
| Heavy rain, forward | 54.7 | 55.8 | 2.80 | 2.83 |
| Heavy rain, sky | 52.4 | 54.4 | 4.85 | 4.88 |
| Original four | 59.3 | 62.5 | 1.78 | 1.75 |
| All six | 55.7 | 57.2 | 2.23 | 2.21 |

The 1% low is 1000 divided by the mean frame time in milliseconds of the
slowest 1% of frames, rounding the count up. The baseline and repeat reached
the night walk within 0.25 seconds of each other. The first candidate run
spent about 50 seconds longer starting up and measured 3.53 ms in night
clouds. That result did not repeat. Moving clouds make timing sensitive
to the start of the walk even after shader compilation is complete.

The night street inside the lower layer improved from 29 frames over 16.67 ms
to two. The light cache is inactive at the height of the terrace. Neither
storm view showed a meaningful reduction in cloud cost. The sky walk missed
the budget on 67 of 776 frames, with 42 GPU submissions above 16.67 ms.
On its slowest 1% of frames the cloud interval averaged 5.05 ms, distant
terrain 3.17 ms and the interval before TAA 2.56 ms. This short comparison
cannot isolate small changes in frame pacing or measure sustained thermals.

With Reflex disabled the same candidate measured 57.7 FPS for the six-scene
1% low. The last two frame-start-to-GPU-completion latency readings rose
from 19.4 and 19.0 ms to 43.5 and 43.1 ms. Keep Reflex on for comparisons.

### Ground-level storm lighting

The camera still samples the same procedural density at every view step.
Only the three sun samples and the upward sky sample can use the cached
density. This targets the cost of secondary shadow rays described in
[Epic's volumetric cloud guide](https://dev.epicgames.com/documentation/en-us/unreal-engine/volumetric-cloud-component-in-unreal-engine).
The cache keeps height-dependent lighting and the original light directions.

The 512 × 512 RGBA16F texture holds a 128 × 128 horizontal grid with 48
vertical intervals. The spacing inside the cloud deck stays at three blocks.
Below Y=190 the horizontal step is six blocks, giving 768 blocks of coverage
without allocating a second texture. Both grids snap to world coordinates.
Rotating the camera leaves them in place. Interpolation can soften fine
lighting variation, so inspect the bright edges of dark clouds at 4K.
The density seen by camera rays, vertical spacing, view steps, cloud
shadows and rendering resolution are unchanged.

The ground fill runs only when the camera is above the lower cutoff at
Y=-64 and rain exceeds 0.35. Its weight ramps up through 0.70 rain and
from Y=-64 to -32. It fades out between Y=170 and 190, where the original
cache begins fading in. Both return to procedural sampling at the swap.
When the camera is below the deck the vertical fade at the base of the
texture spans one slice, keeping the first sun sample in the fast path
when it lies completely inside. The grouped lookup reserves space for
all four samples. At boundaries the shader still blends individual taps
with procedural density.

For storm traces, `clouds_ms` measures the view pass, `cover_ms` includes
both the cover map and the optional volume fill, and `combined_ms` sums
these two intervals. `combined_p99_ms` takes the percentile after pairing
timestamps by GPU submission. Other passes such as sky map and fog still
contribute to total GPU and frame time.

#### RTX 5090 comparison with the previous cloud pass

Same Ultra settings and six walks as above. All runs waited for shaders
and terrain before recording. Cold and warm refer to startup shader caches,
which affect when each walk starts. Compare the first run with the first
run and the repeats with the warm baseline. The columns for the two
storm views include the cover fill and the view pass, in milliseconds.

| Startup and grid | Forward | Looking up | Sky p99 | Sky FPS | Six-scene 1% low |
| --- | ---: | ---: | ---: | ---: | ---: |
| Cold baseline | 2.82 | 4.87 | 5.56 | 64.1 | 56.3 |
| Cold fixed grid | 2.78 | 4.32 | 4.86 | 66.7 | 58.6 |
| Warm baseline | 2.85 | 4.90 | 5.64 | 64.4 | 57.2 |
| Warm fixed grid | 2.76 | 4.25 | 4.85 | 66.6 | 55.8 |
| Warm fixed grid repeat | 2.82 | 4.40 | 4.99 | 66.7 | 58.7 |

The fixed grid saved 0.50–0.65 ms looking up across the three comparisons.
The forward gain was small. Two earlier versions that moved the grid with
the camera measured 5.14 and 5.25 ms looking up, so both were discarded.
The warm runs had 113 and 52 frames above 16.67 ms across the route,
compared with 90 before. In the slower run the worst forward frame included
20.20 ms at the frame-start marker. The longest sky frame included 6.93 ms
of CPU recording. Marker time can overlap GPU work. The cloud cost fell
consistently but the full-route 1% low remained below 60 FPS.

#### Comparing distant terrain renderers on the same route

Use the six-scene route above on disposable copies of the same world.
Keep the shader pack, view distance, weather script and GPU probes fixed.
For each renderer, measure a repeat after the driver has cached the pipelines.
A longer warm-up shifts the weather phase even after the camera has settled.

* The default indexed path reuses the page layout, keeps bindings across
  adjacent buckets and skips CPU draw-count estimates on native hardware.
  `core:trans_sort_frame` also controls large per-cube translucent sorts.
* `core:far_forest_bounds=1` checks the bounds of entire groups of rotating
  billboards against the current view planes. Set it to 0 to isolate that
  change. The test preserves the original path for unrepresentable bounds.
  `core:far_spatial=1` separately changes upload order within each face
  direction. Reload the world when comparing upload order.
* Set `WEFT_FAR_MESH=1` before launch to try Vulkan mesh shaders for open,
  opaque distant terrain. The compute pass writes groups of up to 16 quads
  alongside normal commands. The mesh shader shares the pack's vertex
  decode and fragment shader. Depth, transitions, trees, glass and shadows
  retain their existing pipelines. Unset the variable to return to indexed
  draws. The experiment requires native indirect counts, shader draw
  parameters, bindless textures, VK_EXT_mesh_shader and a compatible pack.

Read the logs with `rc_ground.py --storm`. Check for `mesh_draw_seen=1`
and nonzero `mesh_quads_written` before interpreting a mesh run.
The former records that a mesh draw was recorded at least once in the run.
The latter counts work generated by the culler, even if a pipeline falls back.
`table_land_ms` covers the far table's opaque and cutout color pass.
`far_triangles` includes the entire table, including glass, before rasterization.
Forest counts are quads, not individual trees. Geometry counters come from
completed frame slots and are averaged by leg. Use GPU timestamps paired
by submission ID for frame timings. `trans_worst_us` measures CPU preparation
and upload recording for a batch, excluding GPU execution.

RTX 5090, native 3840 × 2160, Ultra, uncapped with Reflex on, GPU RC,
no hardware ray tracing, upscaling or frame generation. Each row is one
six-scene pass, 12 seconds per camera move. The mesh run had a longer
shader warm-up. The last column measures the distant land pass while
looking at the storm sky.

| Configuration | Average FPS | 1% low FPS | Frames > 16.67 ms | Sky view land ms |
| --- | ---: | ---: | ---: | ---: |
| Previous indexed, warm repeat | 99.67 | 58.75 | 52 | 2.86 |
| Previous with spatial upload order | 99.50 | 58.46 | 65 | 2.91 |
| Updated indexed | 99.34 | 57.51 | 75 | 2.93 |
| Updated indexed, forest check off | 99.03 | 57.48 | 69 | 2.91 |
| Experimental mesh, forest check on | 95.64 | 53.69 | 423 | 4.59 |

The indexed changes showed no measurable speedup here. Previous warm lows
ranged from 55.8 to 58.7 FPS. The additional forest test rejected about 83
of 247,807 candidate quads per readback. The mesh experiment still emits
four distinct vertices per quad and preserves the indexed prepass. Leave
it opt-in. Compare shared vertex work and earlier rejection before trying
larger groups. The storm remains the limiting scene. The worst indexed
frame was 20.34 ms, including a 17.67 ms Reflex sleep interval which can
overlap previous GPU work.
