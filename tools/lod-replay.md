# Replay far terrain coverage

1. Start the game with `WEFT_LOD_RECORD` set to a fresh writable file path, for example `/tmp/corner.jsonl`. Keep `core:lod_keep_partial=1`, `core:lod_keep_recent=0` and `core:lod_merge_hold=0`. The recorder stops on unsupported settings, write failure or 256 MiB. Existing files are never overwritten.
2. Capture the flight or teleport that shows the issue. Include a stationary stretch after a refusal. Recording adds work on the frame thread, so measure speed in a separate run with the variable unset.
3. From the repository root, run `cargo run --locked -p weft_engine --example lod_replay -- /tmp/corner.jsonl`. Use a complete trace from the beginning. Each newline is one selection update. The trace includes camera coordinates and tile keys. Keep it local unless sharing is intentional.

The replay restores the recorded plan, previous frontier, ready tiles, grove waits and import holds. It calls the same Rust coverage routine as the game without opening a window or a world. Each pick starts from the recorded inputs, so one changed decision cannot cascade into later comparisons. Replay returns an error for malformed input, a different selected cover or a missing protected tile at hold pruning.

Match timestamps (milliseconds from recorder start) and pick frame IDs to the flight. Possible gaps are previously drawn tiles inside the current far band and view whose complete area lost coverage. Occlusion, near cubes and fades can hide them. Review those frames in the video. Stationary re-asks, fine-coarse-fine returns, upload failures and wanted replacements still pending at the end are leads to investigate. A cache miss, a legitimate edit or a short recording may explain them.

This captures the inputs to coverage and the outcomes of scheduling and memory recovery. It does not rerun worker timing, the budget planner or shaders. The trace is for local debugging with the same engine version.
