# Graphics flights and offline shader assembly

Use Python 3.10 or newer. The two tools work independently.

## A shader edit

From the checkout root, run `python3 tools/checks/shaders.py --no-msl --only world.wgsl`.
Omit `--only world.wgsl` for the variant matrix. Omit `--no-msl` on a Mac with the Metal toolchain
to include Metal translation and compilation. The first invocation builds shadercheck2 and can
take minutes. Later invocations reuse the build. The checker runs in its own process without a world.

The game and checker use the same base pack recipe, option list, bake slot parser, prelude,
CALM/DRY transformations and snippet composer. The offline tool uses checkout effects,
a representative snow tint ID and extreme bake settings. Pass `--pack-dir PATH` to use
the installed pack files and pack.cfg, including the world's generated snow tint ID.
This mode expects the full Chiacraft pack. It still exercises the checker's variant matrix.
It cannot establish the active driver pipelines, visual equivalence or the cost of a frame.

## Two graphics runs

Use an existing **disposable copy** of the indexed island save, the matching packages,
mcvanilla resources and installed Chiacraft pack. The camera script changes player mode,
time, weather, mob spawning and graphics settings. Keep the save, game build, driver, power
mode and thermal conditions consistent across a pair. Preserve the first report.

```sh
python3 tools/checks/graphics_flight.py first --rig laptop --exe path/to/weft.exe \
  --run-dir path/to/run --world lod_hv8full --packages path/to/packages
python3 tools/checks/graphics_flight.py second --rig laptop --exe path/to/weft.exe \
  --run-dir path/to/run --world lod_hv8full --packages path/to/packages --reference first
```

The launcher writes the script, executable and shader hashes, launch arguments, screenshots,
log, per-frame CSV and summary into a new directory. `--reference` adds a delta CSV
(second minus first). Review the recorded launch arguments and hashes for unintended changes.
Use `--pinned` for both runs and install Pillow to also compare the six fixed viewpoints.
This pins the shader clock. Exposure, simulation, temporal jitter and streaming can still vary.
The difference PNGs amplify absolute channel differences fourfold. The CSV gives the raw mean
absolute RGB difference in byte values and fraction of pixels differing by more than 16 in
any channel. Inspect outliers before calling a regression.

For a machine with its own game runner and GPU lock, export just the camera script.
Use the normal game launcher with `--frame-trace --log frame=debug --hide-hud`,
the script, a fresh shot directory and the settings below. Add `--animate-script` for timing.
Keep video capture off. Collect the complete game log.

```sh
python3 tools/checks/graphics_flight.py island.txt --rig desktop --export
python3 tools/checks/flight_report.py stdout.log report
python3 tools/checks/flight_report.py other.log other-report --reference report
```

| Rig | Resolution | View | Far | Limit |
| --- | --- | --- | --- | --- |
| laptop | 1920 × 1080, Medium, 1024 shadows, parallax off | 8 | 128 | 60 |
| desktop | 3840 × 2160 | 16 | 256 | uncapped |

Both routes use Radiance Cascades at 17, clear weather, clouds and fog, hardware ray tracing
off and VSync off. The first two 11-second passes use normal GPU markers. The second pair adds
probes, in reverse order. Detailed profiling and continuous log output have overhead. Use
the same instrumentation when comparing builds. `--depth-mask 6` omits the depth prepass
only for distant terrain overlapping the near mask, useful for measuring overdraw. The default
uses the configured setting.

## Profile the production draw path

With `core:gpu_probes=1` the renderer keeps its normal terrain table, record
reuse and sky passes. The report counts frames with the table marker. Its
`probe_table_depth`, `probe_table_land` and `probe_table_glass` cover settled
tiles in page order. The other LOD markers cover draws outside the table, such
as tiles in transition. Never compare their per-kind times directly against
old runs that moved all tiles to the CPU. `probe_post_final` is the last
screen draw, including any merged effects and grading. It is part of the
effects time. It does not isolate a single effect.

Use `--probe-split 1` (`core:gpu_probe_split=1`) for the historical per-kind
breakdown. That diagnostic forces CPU terrain traversal and splits the sky
into scissored draws. Keep it off for performance comparisons. The normal
timing markers still have overhead, so use the unprobed passes for FPS.

For a visibility A/B, run the same build with `--hiz-refine 0` and
then `--hiz-refine 1` (`core:far_hiz_refine`). Only settled open tiles without plants or forest can refine an
ambiguous footprint edge. Compare rapid turns, cliff reveals and shoreline
passes against the coarse reference. Off-screen boxes stay visible.

## Terrain clusters

Compare `--clusters 0` and `--clusters 1` on the same build with identical
`--hiz-refine` settings. This live switch controls rejection within a tile.
Grouping defaults to on. The same metadata is built at upload in either
case on supported backends. Dense ground with at least 512 ALWAYS quads
gets eight contiguous bounds. Only the open, settled
terrain bucket uses them, and only with GPU indirect counts. The mask,
nearby skirts, surface, plant and forest groups keep their original ranges.

With frame debug logging and detailed probes, `cluster_skip_percent` counts
quads removed from eligible runs after tile and direction culling. It is
weighted by candidate quads across available samples. The GPU returns these
counters on slot reuse, so a few samples at a camera boundary may belong to
the preceding view. Missing counters do not imply zero rejections. Compare
whole-frame timings with extra probes off. Include the cull cost when
interpreting changes in terrain depth and color times.

## Isolating renderer changes

Local graphics flights accept `--water-specialize`, `--far-spatial` and
`--rc-reuse-cells`, each with a value of 0 or 1. For an exported route, pass the
equivalent launch settings `--config core:water_specialize=1`, `--config core:far_spatial=1`
and `--config core:rc_reuse_cells=1` to the game. Spatial ordering defaults to 0. The other two default to 1.
Change one at a time and keep timing runs separate from instrumented passes.

* Water specialization only handles eligible all-water draws with pack support.
  Mixed draws keep their original shader and order. The detailed water counter
  measures draws, so it cannot tell how much screen area was shaded.
* Spatial grouping changes the order within dense opaque terrain runs on upload.
  Relaunch to compare the same tiles. Compare culling, depth and color costs together.
* Radiance reuse caches one previous padded voxel volume on the worker. The worker
  rebuilds changed or newly exposed cubes and reapplies dynamic lights each solve.
  Use `client::radiance=debug` near solid terrain to check for actual reuse.
  A high flight can skip solving entirely.

For image comparisons install Pillow and NumPy. Use matching poses and fixed shader
time for pairs. Pass at least three stationary samples in capture order for a hold.

```sh
python3 tools/checks/flight_report.py stdout.log comparison --shots previous current --hold hold01.png hold02.png hold03.png
```

Paired images include local luma SSIM over 8 × 8 blocks and the worst block location.
`hold.csv` marks reversals at the middle sample using the smaller of two opposing
luma steps. Check the peak 64 × 64 region visually. Animation and exposure changes
can also trigger this measure. Sparse samples can miss single-frame glitches.

## Translucent timings

On detailed passes the GPU markers subdivide the translucent interval. Each value
measures time since the preceding marker. `probe_late_depth` includes depth capture
and atmosphere sampling. `probe_late_copy` and `probe_late_clouds` cover the opaque
scene copy and soft cloud passes when enabled. `probe_late_sky` ends after drawing
the sky. The `probe_late_slab` marker separates the far slab from
near water and glass in `probe_late_surfaces`. The report also includes any gap
before CPU distant glass runs in `interval_far_slab`. Older logs without the marker
can include slab time in the remaining surfaces when CPU distant glass is absent.
Wakes and the final pass boundary remain outside these probes.

`interval_before_glass` covers preparation through sky and any separately timed slab. Avoid
adding it to the individual steps. When the GPU table is active, include
`probe_table_glass` in the surface cost as well.

## Sustained flight

Add `--sustain` to the launcher or script export for four extra round trips at sunset.
When processing the exported route separately, pass `--sustain` to flight_report.py too.
The initial four moves are unchanged. The eight additional moves use regular markers,
with no teleports, screenshots or idle waits between them. Compare approach legs with
other approach legs to see how frame pacing changes as the machine warms up. The
final screenshot is taken after the 88 seconds of motion. The `sustained` section of
`summary.json` pools those frames for FPS and p99. The `over_20` count helps separate
small fluctuations around the 60 FPS cap from slower frames.

## Clock and temperature context

On a local NVIDIA rig, add `--sustain --gpu-index 0` to graphics_flight.py for automatic
one-second telemetry. Select the index that matches the graphics adapter. This option
only selects the monitor. The game keeps its normal GPU selection. Both the full 88 s and
the final two round trips (44 s) report frame pacing, average GPU time, peak temperature
and the median of the per-leg median graphics clocks. Positive `gpu_gap_ms` is the mean
GPU cost above the 60 FPS budget. Compare the same route windows after shader compilation
and with comparable starting temperatures. A temperature reading alone cannot establish
that the hardware throttled.

For a separate runner, start a single GPU's nvidia-smi log with the game. The Windows
runner writes `launch HH:MM:SS.ss` in local time immediately before starting the game.
Supply that log and its matching CSV together. The first three CSV columns must be the
local timestamp, temperature and graphics clock. Extra columns are ignored by default.

On NVIDIA drivers supporting the active event mask, add `--clock-reasons` to
the launcher. For external recordings, append `,clocks.mem,power.draw,clocks_throttle_reasons.active`
to the query below and pass `--clock-reasons` to the report. It counts samples
with software or hardware thermal slowdown (NVML bits 0x20 or 0x40) separately
from ordinary power caps. The counts describe the sampled instants only.

```sh
nvidia-smi --query-gpu=timestamp,temperature.gpu,clocks.gr --format=csv,noheader -l 1 -f gpu.csv
python3 tools/checks/flight_report.py stdout.log report --telemetry gpu.csv
```

The summary gives the median clock, peak sampled temperature and sample count for each
move. Alignment uses the launch time plus elapsed game log time, so process startup
introduces some uncertainty near each boundary. Use the same machine and comparable
clock ranges for A/B comparisons. The reader rejects a start offset over three seconds
or gaps over 2.5 seconds during a move.

## Reading a report

Each FLIGHT1 row records the ID of the CPU frame that just elapsed, elapsed milliseconds
and five CPU stages. If a GPU query has completed, its own submission ID, eight disjoint
GPU stages and optional named intervals follow. The two IDs on a line normally differ.
The reader joins by ID across the log, counts missing matches and rejects duplicate IDs,
gaps in the flight, missing probes, incomplete travel and terrain settle timeouts.
The island route also rejects a sampled world draw with zero thousand distant quads.
Loading and teleport coverage warnings are counted separately.

Probe intervals are included in their parent times. Some enclose more than one draw.
Repeated labels sum within a frame. The same `world_cubes` marker can precede both solid
LOD draws and translucent LOD draws. The report splits its total by the next marker into
`interval_before_solid_lod`, `interval_before_glass` and, for unknown sequences,
`interval_unclassified`. The historical pre-glass sum also includes the late depth, copy, sky and cloud
markers when present. The second interval
can include the sky, cloud passes and scene copy. The glass draw itself is timed separately.
An absent pass contributes zero to its all-frame mean.
A missing GPU sample contributes to no GPU mean. GPU time overlaps CPU work. Never add
them to estimate frame time. Max and p99 use every CPU frame in the move, including hitches.
The 16.67 and 33.33 ms columns use exact periods of 1/60 and 1/30 second. Small variations
around the cap count too. Use repeated, interleaved measurements and inspect p99 before
changing a default.
