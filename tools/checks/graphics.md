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

## Reading a report

Each FLIGHT1 row records the ID of the CPU frame that just elapsed, elapsed milliseconds
and five CPU stages. If a GPU query has completed, its own submission ID, eight disjoint
GPU stages and optional named intervals follow. The two IDs on a line normally differ.
The reader joins by ID across the log, counts missing matches and rejects duplicate IDs,
gaps in the flight, missing probes, incomplete travel and terrain settle timeouts.
The island route also rejects a sampled world draw with zero thousand distant quads.
Loading and teleport coverage warnings are counted separately.

Probe intervals are included in their parent times. Some enclose more than one draw.
Repeated labels sum within a frame. An absent pass contributes zero to its all-frame mean.
A missing GPU sample contributes to no GPU mean. GPU time overlaps CPU work. Never add
them to estimate frame time. Max and p99 use every CPU frame in the move, including hitches.
The 16.67 and 33.33 ms columns use exact periods of 1/60 and 1/30 second. Small variations
around the cap count too. Use repeated, interleaved measurements and inspect p99 before
changing a default.
