# Measuring near terrain during shader-free flight

Use a disposable copy of the island save. The script sets spectator mode, time,
weather, season and rules. It flies the same shore twice at about 220 blocks/s
and marks each turn independently, with a settled six-second pan for comparison.
Capture is off. Use the same game assets, testkit, save snapshot, client cache
state, power mode, render settings and worker settings for each pair.

Run the usual launcher with the following arguments in addition to the save,
packages and run directory. Each run needs a separate log. Use real-time script
animation, even if the recorder can supply a fixed timestep. Use native resolution
(3840 × 2160 on the RTX 5090). Confirm the final swapchain dimensions, IMMEDIATE
presentation, unit render scale and zero FPS limit in the log. For a separate
60 FPS pacing check, set core:fps_limit to 60 in a copy of the script.

    --script tools/checks/stream_flight.txt --animate-script --frame-trace
    --size 3840x2160 --view 16 --hide-hud --log frame=info
    --config core:lod_distance=512,core:shader_pack=,core:test_clouds=0,core:test_fog=0,core:rt_shadows=0,core:rt_reflections=0,core:path_traced=0,core:radiance_cascades=0,core:stream_admission=1,core:stream_uploads=0,core:stream_predict=0

Use the same --config argument with only the last three settings changed.
For each GPU alternate the control and candidate order across at least five
pairs. Keep cold world, warmed cache and reopened world results separate.
A paired trace without GPU probes limits timing overhead. Use a separate
diagnostic pass with --log frame=debug,load=debug and core:gpu_probes=1 for
stage detail, thread CPU, faults and the larger once-per-second LOD cone.

| Variant | stream_admission | stream_uploads | stream_predict |
|---|---:|---:|---:|
| Control with timing feedback | 1 | 0 | 0 |
| Admission only | 2 | 0 | 0 |
| Add upload pacing | 2 | 1 | 0 |
| Combined defaults | 2 | 1 | 1 |
| Estimate ticket overhead | 0 | 0 | 0 |

To isolate burst pacing, repeat the combined run with `core:stream_burst=0`.
With prediction active and recent p90 retirements at most 64 ms, the default
limits normal work to 384 cubes per frame while the backlog fits in the
outstanding-job window. Urgent work can use the reserve. Check the sent count,
p99 compute and frame times, late jobs and fallback coverage together.

To check cache compatibility, launch each binary from an independent copy of
the same older cache and save. Record the first terrain wait and the stale
build, column and flag counts separately. Keep these data out of warm flight
aggregates. Record the snow ridge around 11 seconds on a separate pass and
inspect both sides of the transition at native pixel size.

For fixed camera comparisons, substitute `tools/checks/stream_handoff.txt`
for the flight script. Use the combined defaults and a separate `--shot-dir`
for each build and view distance. Capture once with `--view 4` and once with
`--view 16`. Keep resolution, FOV, world, season and resource packs identical.
The lower central part of each frame shows the handoff particularly clearly.
Compare the valley grass, ridge steps and pine crowns in each 4-chunk view
against the same 16-chunk reference. At 3840 × 2160, use x [640,3200) and
y [900,1980) for a repeatable mean absolute RGB difference. The reference
still contains distant tiles. Compare both 16-chunk frames too, since a change
to the near renderer can otherwise masquerade as a closer match.

Mode 1 observes the proposed limit and tracks job lifetime without limiting
dispatch. Mode 0 disables tickets, so issued/retired/finished and age have no
meaning. Input invalidation and dirty-column correctness apply in all modes.
For a historic baseline use the previous binary and compare FLIGHT1 directly.

    python3 tools/checks/stream_report.py control.log combined.log --out comparison

Use a new output directory. The report requires Python 3.10+, the named route,
a successful script finish, contiguous per-leg trace IDs and matching GPU
profiles. Compare legs.csv per run and inspect the worst IDs in frames.csv.
The per-frame column names from FLIGHT1 are milliseconds. CPU phases are
elapsed times including waits. GPU intervals overlap the CPU. Do not add them.
STREAM1 is emitted for the current submission, whereas FLIGHT1 reports CPU
time for the preceding one. SLOT1 attributes the host wait to the submission
reusing the slot. Its previous field is the resolved prior GPU ID, or zero if
unavailable. Fence time includes any host scheduling delay inside the wait.

For frames at or above 16.67 ms or client updates at or above 6 ms,
`--frame-trace` also logs `UPDATE1` with the matching FLIGHT1 CPU ID.
It lists scopes taking over 0.25 ms, longest first. Scopes can nest
and include command recording. Compare them individually. For example,
`schedule meshing: dispatch` is included in `schedule meshing`. A large
elapsed time can include preemption or waiting for another thread.
Compare the same point in each leg with capture off before attributing
a delay to recording or a particular terrain feature.

* limit counts near cubes between GPU admission and CPU retirement. Up to
  128 extra credits protect the three-column neighbourhood. queued is sampled
  before pruning. late_rank counts ranks during re-sorts, not unique cubes.
  age90_ms is a rolling-window histogram upper bound for dispatch-to-retirement
  including readback and rejected jobs. 513 means over 512 ms, 0 means no data.
* Drop, early-release, made, gone and ticket totals use counter differences at
  the leg boundaries. A job can start and finish on different legs. finished
  means CPU preparation completed. It does not establish visibility. late_per_km
  uses drop_finish and the scripted route length, assuming one block per metre.
* tint_bytes counts writes including history and mandatory clears. tint_read_us
  includes collecting and scheduling blends. tint_pending includes pending
  worker jobs. mesh_bytes estimates source geometry and light payloads in
  optional and whole-column uploads, before hashing or driver overhead.
  Critical edit batches and first near meshes bypass this limit. Per frame,
  one whole column, one mesh and one worker result may exceed soft budgets
  for forward progress. mesh_limited reports the byte cap only.
* Each traced frame samples three horizontal rays facing the camera, every
  16 blocks to 128 or the near view radius. near counts settled ground,
  fallback counts a resident frontier tile and bare counts neither. These
  are residency samples. Check actual images for cracks, foliage and colour
  changes. No samples are produced if the ground mask is unavailable.
  Compare sampled_frames against frames before interpreting percentages.

Reject a speedup accompanied by extra bare samples, worse fallback duration,
lower settled detail, missing edits or new visible transitions. Look for
fewer drops per kilometre and fewer frames over 33.33 ms while p99 approaches
16.67 ms. Check the slowest repeat, a sustained flight at thermal equilibrium
and a separate matching capture before claiming stable 60 FPS.

## Shader and residency comparisons

Start from a disposable copy of the same save without a client cache.
Close the game cleanly, snapshot the resulting save and cache together,
then reopen them with the same build. Compare the first far-tile settle
time and cache counters before flight. A settle timer starts at the script
command. It excludes earlier work during world entry.

Use separate copies of that snapshot for every warmed comparison.
For the shader pass, remove `core:shader_pack=`, add `--shader-pack chiacraft`
and enable `core:test_clouds=1,core:test_fog=1,core:radiance_cascades=1`.
Keep ray tracing off for this pair. Check shader compilation and the active
pack before attributing differences. Record on separate passes. Keep all
capture startup times, including the stationary lead-in, in a separate
table from the seven marked legs.

The report joins slow SETUP1 and RECORD1 events by submission ID. Blank
fields indicate missing events. The labels in `record_spans_ms` describe
nested CPU timings for command recording. Adding them would count some
work twice. `over_60hz` counts frames longer
than 1000/60 ms. The `*_time_pct` columns weight each probe by frame duration.
Their denominator includes all sampled positions, including near ground.
Each fallback probe enters the first applicable category below.

* `fallback_fade` has an active column transition.
* `fallback_outer` is beyond the current full-detail radius.
* `fallback_edge` is in the outer 64 blocks of that radius.
* `fallback_inner` still relies on a tile deeper inside the radius.
  Check this against the camera view and queue ages before inferring a
  loading fault. These horizontal probes ignore height and occlusion.

`column_us` measures the whole-column upload loop within mesh time.
On Windows, `column_cycles` counts render-thread cycles for the same
loop during a trace. Zero can mean unavailable. Compare similar workloads
on the same machine. The cycle count alone cannot identify a scheduler
interruption or measure elapsed seconds.

## Controlled desktop preset comparison

The desktop quality steps come from `mods/base/video_presets.csv`. The base
mod embeds the steps at build time. The profile generator reads the same file.
Keep Phone and Custom separate. Ray tracing stays opt-in across all desktop
tiers. A player selecting a preset can get Auto scaling, a cap, DLAA or a
restart prompt. Measure that experience separately from this native comparison.

Use the Vulkan Windows launcher with a fresh disposable copy of the same
island world and warmed caches for each flight. Keep the build, resource packs,
driver and launch flags identical. Install the shader pack under the same name.
Start a fresh process per tier so the shadow map and sampler options take effect.
The following command prints a JSON argument array for that launcher.

    python3 tools/checks/stream_profile.py high-raster --pack chiacraft --manifest high.json --capture high.txt

Append that array to the executable, world, packages, run directory and
`--shot-dir` arguments. Do not append another `--config`. Hash the deployed
build with repeated `--artifact FILE` arguments when available. Put the
manifest, script and three screenshots in the output folder. Repeat for
`low-raster`, `medium-raster`, `max-raster` and `ultra-raster`.

| Tier | Nearby chunks | LOD chunks | Shadow size | Cloud width | Parallax |
| --- | ---: | ---: | ---: | --- | --- |
| Low | 6 | 128 | 1024 | half | off |
| Medium | 8 | 128 | 1024 | half | off |
| High | 12 | 192 | 2048 | half | low |
| Max | 16 | 256 | 4096 | full | high |
| Ultra | 32 | 512 | 4096 | full | ultra |

Native TAA, full render scale, uncapped IMMEDIATE presentation, Reflex,
wind, lamp effects and 33-block Radiance Cascades are pinned for the five
shaded tiers. Hardware tracing, DLSS and frame generation are disabled.
Changing a tier varies both distance and shading. Use `--view 16` or
`--view 32` on the *same* tier to isolate the near radius. Use
`--rc-distance 0`, `17` or `33` to isolate local bounce lighting.
Repeat `--disable` for clouds, fog, shafts, shadows or reflections.
`raster-baseline` omits the pack and disables clouds and air fog.
`extreme-distance` asks for 2048 LOD chunks. `experimental-rtx` is a
separate path-tracing profile with RC off.

    python3 tools/checks/stream_compare.py --run high.json high.log --run ultra.json ultra.log --frames --output .
    python3 tools/checks/stream_view.py . --device "RTX 5090"
    python3 tools/checks/stream_compare.py --images high-ridge.png ultra-ridge.png --output .

Each flight also writes `<run>-costs.csv` for the full route and each leg.
`p99_ms` is the metric's own 99th percentile. `slow_mean_ms` averages the
metric on the slowest 1% of **whole frames** in that group. Use diagnostic
flights in a separate output directory for named GPU intervals. These
follow the GPU submission ID even when results arrive on a later frame.
Repeated labels are summed within a submission. Check sample counts before
comparing conditional intervals. Missing timestamps are excluded. CPU and
GPU work overlap, and named intervals sit inside the totals.

Open `index.html` locally. The optional image command needs Pillow and
NumPy. It reports mean absolute RGB change, the percentage of pixels that
changed by more than 16 in any channel and block luma SSIM. Camera pose and
time are controlled but the sky, wind and exposure can drift. Compare a
tier against its own repeated reference before setting regression limits.

Scores pool frames over the seven marked legs, excluding load, settling
and capture. Average FPS divides frame count by elapsed frame time. For the
1% low use 1000 divided by the average of the slowest ceil(N/100) frame
durations in ms. Do not average per-leg FPS. Alternate order and repeat
runs before treating small changes as improvements.

`GRAPHICS1` joins on the STREAM1 submission ID. It records the world target,
near radius, configured LOD distance, cap, VSync, pack state, runtime tracing,
RC request, eligible reach, bound volume, frame generation and DLSS settings.
The last two are configuration values. The report also verifies the launch
pins and final Vulkan swapchain. A bound volume is a shader input. No
nearby surfaces, a pending rebuild or moving too far from the last volume
can all leave it unbound. No inference about per-pixel correctness follows.

### Separate diagnostics

Use only disposable worlds. The room script writes blocks, records a fast
flight with local bounce disabled, then compares Off, 17, 33 and Off again under the same roof.
Supply a writable `--capture-dir`, `--ffmpeg` and `--shot-dir` in the launcher.

    python3 tools/checks/stream_profile.py ultra-raster --pack chiacraft --room --manifest room.json
    python3 tools/checks/stream_diagnostics.py room.json room.log --output diag
    python3 tools/checks/stream_profile.py ultra-raster --pack chiacraft --sweep sweep.txt --manifest sweep.json
    python3 tools/checks/stream_diagnostics.py sweep.json sweep.log --output diag

The sweep crosses two view radii with three RC settings and ends with fixed
camera cloud and sun-shadow switches. Keep these GPU probe runs separate.
The per-second intervals exclude the first partially overlapping sample
of every leg. Changes to shadow and cloud controls can affect downstream
work too. The repeated controls provide a check on drift. Use fresh full
flights for performance decisions.
