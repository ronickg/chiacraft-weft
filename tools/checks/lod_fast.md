# Fast terrain checks

For paired, shader-free streaming measurements see [the flight protocol](streaming.md).

Use Python 3 and the normal Rust build environment. From the checkout root, run

```sh
python3 tools/checks/lod_fast.py
```

Cargo checks the current source before starting the focused tests. The first build needs the engine dependencies. By default this command disables debug info, incremental compilation and optimization of the engine for the test build. Set the corresponding Cargo environment variables to override these choices.

The CPU test calls the game's coverage selection for every subset of 16 ready leaf tiles. A separate flat grid checks for overlap, missing cells, unready tiles and incorrect detail. It tests two setups, with all four intermediate meshes present and with all four absent. The root is ready. The test assumes no previous frame, masks or pending imports. It checks 131,072 cases, a bounded result for this tree. Separate tests cover masking, fading and camera priority. The runner also includes the cap and nearby-group tests on branches that define them.

## Replay a bug

Use a diagnostic run with `WEFT_LOD_RECORD` set to a new JSONL file. Recording adds work to the game thread. Use a separate run for performance measurements. Replay a complete v2 recording, or keep a small window for repeated edits.

```sh
python3 tools/checks/lod_fast.py --trace run.jsonl
python3 tools/checks/lod_fast.py --trace run.jsonl --frame 504059 --count 8 --save island.jsonl
python3 tools/checks/lod_fast.py --trace island.jsonl
```

Use a frame ID present in your file. The first saved pick includes the full state reconstructed from prior deltas. The rest are consecutive picks, which can skip frame IDs. The command refuses to overwrite a saved fixture. A divergence makes the command fail. A divergence may be intentional if you changed the expected behavior. Review it before changing the baseline. History-dependent diagnostics start fresh at the cut.

A matching replay only means that the same inputs produced the recorded choices and masks. It cannot measure new request timing, actual shader output, or whether the old recording looked right.

## Quick in-game check

Use the usual game launcher with a **disposable, already indexed save** spanning the two locations and the arguments below. The script changes player mode, time, weather, a world rule and video settings. Supply your normal package and world arguments too. Choose a fresh capture directory.

```text
--script tools/checks/lod_smoke.txt --capture-dir captures --hide-hud
```

Save stdout for this run, check the game exit code, then run

```sh
python3 tools/checks/lod_fast.py --log stdout.log --expect-settles 2
```

The log check requires a script pass and both successful terrain checks. It rejects timeouts, unknown settings and script failures. It only checks those markers. Inspect tpopen.mp4 for missing water and coarse blocks, especially around the four-second turn. Use the longer flight for streaming or frame pacing changes. This short route omits that flight and the long fixed waits.

For the known 16:9 island route at FOV 70, add `--island-video captures/tpopen.mp4` to the log command. Requires ffmpeg on PATH. This flags a possible exposed dark edge in the left-side water during the first three seconds. It samples at 60 Hz and flags three successive frames with more than 3% very dark pixels (all channels below 20) in a 120×65 box at (0, 95) after scaling to 320×180. This heuristic is specific to that view in clear daylight. Other worlds, camera angles and shader packs can trigger false positives. It cannot certify the rest of the image or detect all missing water.

## Camera motion during flight recordings

Build the native `testkit` camera with the game for the same target and profile.
A release run from a checkout can repack `testkit.zip` from the library in
`mods/testkit` or, if absent, beside the running executable. Check the startup
log for a repack when staging a standalone ZIP. With a custom Cargo target
directory, copying just the executable can leave an older camera in use.
For a packaged run, keep the executable and working directory outside the
source tree and include the matching engine assets and camera ZIP.

To isolate turning, hold position after terrain settles and record a
`glide` of 180 degrees over six seconds at 60 FPS. Compare successive frames
in the middle of the pan against the frame trace and the recorder's repeat
count. A stale camera can step through only 64 orientations even with zero
recording repeats. Use real time for pacing measurements. Fixed-clock
captures are useful for inspecting detail but can conceal slow frames.

## Review the recorded pixels

A tile can cover its entire footprint while a wall inside it is missing. For
a shader-free daylight recording looking down at the ground, use Python 3
with `opencv-python-headless` installed in a separate environment.

```sh
python3 tools/checks/flight_sky.py flight.mp4 > candidates.csv
```

The default RGB sample is the pale sky visible through the seed 1 sinkhole.
Use `--sky RRGGBB` to sample a different sky. The CSV lists zero-based frames,
times for a constant-rate recording, and boxes in source pixels. Inspect the
frames on either side too. This colour filter ignores the upper third, small
or narrow gaps and dark holes. It can flag snow, water or the horizon in a
banked turn. Keep visual review separate from the tile coverage counters.

For the original side view, use seed 1, clear weather, time 7000, 70° FOV,
position (2947, 248, -146), yaw 104° and pitch -29°. The exposed rock below
the roof crosses Z = -32. A top-down shot can hide this seam.
