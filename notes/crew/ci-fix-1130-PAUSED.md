# ci-fix-1130: PAUSED (11-30, Ronald paused everything but pop-in)

Branch `ci-fix-1130`, local worktree `.claude/worktrees/ci-fix-1130`, cut from dev 1a98d173c, rebased
on dev 0aa74ae0b (mac-menu's fix). Public branch `ci-fix-1130` (pushed only with
`notes/crew/push-public.sh ci-fix-1130:ci-fix-1130`, Manager's yes). Nothing merged into dev.

## Fixed on the branch

- **"world loaded" timeouts** (6 to 26 tests per dev run from 11-29 18:06): gone since mac-menu's
  ba56c2e69 (merged to dev as 0aa74ae0b; no compiling screen without a world opening). 0 in dev's
  46377005928 and in this branch's 46378196101. The slow-load log (`app/api.rs`
  `log_slow_load`) shows CI meshing can still take 20-30 s after the join, inside the 60 s wait.
- **LOD unit tests** `memory_pressure_keeps_the_parent_...` and
  `saved_tile_inputs_follow_the_sampling_border`: tests out of date (lod-ab's spare-tiles-first;
  coarse tiles read only their samples since bbda9c2df), updated. Pass locally and on CI.
- **Unit checks hidden behind them** (the check job stops at the first failing step):
  `progression::checks tagging` (base:pom_test untagged; tagged as a test block, not made,
  PROGRESSION_SHEET.md regenerated) and `animals_core every_box_fits_its_model` (carried pelts are
  not creatures). Pass locally.
- **Testkit `cmd` race**: replies matched by the newest chat line, so scenarios side by side took
  each other's answers (`scene`'s set/fill got `/help give`'s text, every run since 11-22). Now
  by command id (`run_command`/`command_reply`), as upstream Weft's testkit.
- **names_translated**: walls skipped like stairs and slabs (named after their source).
- **CI can be dispatched on a branch** (`workflow_dispatch` in ci.yml).
- **testkit.zip with each build** (commit b3802192e): `chiacraft-build.yml` uploads
  `<platform>-testkit` (testkit.zip + its mod-abi.txt, `cross-pack.py --mod testkit`), not in the
  release; a `--script`/`--test` run with testkit off now stops at start with exit 1 and the reason.

## Left

- **Next hidden unit check** (CI 46416978007's check job, now past the engine and progression
  steps): `base_api branchy::tests::every_leaf_grows_within_leaf_reach_of_a_log` fails:
  `base:andiroba_log 5: a leaf at 8 30 8 is past LEAF_REACH of every log`
  (mods/base/api/src/branchy.rs:576). A tree shape or the test: route to whoever owns trees.
- **CI run 46416978007** (fa4751d5a: the cmd fix, walls, unit checks) was still running at the
  pause: https://github.com/ronickg/chiacraft-weft/actions/runs/46416978007 . Read which testkit
  FAILs the cmd fix cleared.
- **The steady testkit FAILs** before the cmd fix (13 dev runs back to 11-22): account (Account and
  Words never opens core:account), text_on_screen (title wait), packages (ruby block recipe),
  spawn_eggs, explosions_and_water (hole wait), chat_overflow (chat settings labels), cell_parts,
  held_water_break, liquid_slot, redstone_on_a_structure, redstone_floater ('entity 0'),
  movement_attributes (push), beds, multiplayer (invalid host ticket), clouds, break_overlay,
  entity_fields; flaky: burning, death_is_a_state, shaders_and_glow, bucket, events_batched,
  block_dust_scatters, body_walking, crater_saved, models, skiff_smooth. Mostly tests behind game
  changes, each its own fix.
- **testkit.zip artifact**: build run 46418415279 (f0f5e8f0a, windows-x64 linux-x64) was running at
  the pause: https://github.com/ronickg/chiacraft-weft/actions/runs/46418415279 . Check that
  `<platform>-testkit` holds testkit.zip and mod-abi.txt; then the 5090 runner unpacks it into
  run/mods. The exit-1 stop is unproven on a real run.
- Merge current dev and send Manager ready-to-merge with a green (or explained) CI link.

Earlier CI on this branch: https://github.com/ronickg/chiacraft-weft/actions/runs/46378196101
(lod tests pass; 11 testkit FAILs; the two hidden unit checks showed).
