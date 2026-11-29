# testkit

Scripted runs, checks and test commands for chiacraft (never shipped). The script steps are listed
in `src/script.rs` (`COMMANDS`); how to run a script is in the project's `CLAUDE.md` ("Trying it in
the game").

Command levels (`docs/modding.md`, "Command levels"): `/tk` and testkit's client commands ask for
level 2. A script's own player is the host (4) on a world with cheats on; on a world made with
cheats off, or as a joiner that isn't an operator, the `op` step, the `block` and `players`
conditions and the `entities` step are refused (wait on a `mark` / `await_file` pair instead of
`until players`). In runs of several games, `--config testkit:op_joiners=true` (or `set_config
testkit:op_joiners 1` in the host's script before `host`) makes every joiner 4.

## Guards against void runs (11-29)

Each turns a trap the crew hit into something the run catches itself:

- **A death stops the script.** The frame the player is found dead the run logs `VOID: player
  died at <t> s into the script, during line N '...'` and the game quits with exit code 3 (a failed
  check is 1). A script that kills or drops its player on purpose says `allow_death` first.
- **Waiting for shaders, not for a guessed time.** `until pack_ready` (the chosen shader pack in
  use, nothing about it waiting), `until warmed within 900` (nothing compiling behind for 2 s in a
  row: pack, calm variants, a switched setting, the traced prewarm, a reload), `until compiling <
  2`. Each `until` line logs what it saw when met (`0 compiling behind, pack ready`).
- **Launch-held settings are refused.** A `set_config`, `view`, `vsync`, `clouds` or `occlusion`
  line that would change a setting given at launch (`--config`, `--view`, `--no-vsync`,
  `--renderer`) to another value fails the script before it starts, with the key, the launch's
  value and the option. The run's log lists every held setting at the start.
- **`run.json`, written by the game** in the run dir four frames in (`crates/engine/src/chiacraft/
  manifest.rs`): exe sha256, git commit and whether the tree was dirty at build, the command line,
  every setting (and the held ones apart), the shader pack and its files' hash, the GPU, driver and
  mods. The log line `run manifest: ... (exe sha256 ..., git ...)` says the same. A copied tree
  without `.git` builds with `WEFT_GIT_HEAD=<hash> cargo build ...`.
- **`travel <secs> linear`**: one speed from start to end by the script clock, no hand shake; it
  logs `travel linear: N blocks in S s, X blocks/s` and how long it took.
- **`fly`**: creative, flying on, and checked (`fly off` lands). Creative, not spectator: the
  server's world visits skip spectators.

Test scripts for each are in `scripts/guards/`.

## Compare mode: like-for-like look shots

Every look compared against a reference (Bliss, vanilla Minecraft) runs in compare mode, so no
script has to remember the list of controls (Ronald, 11-22: "make the game easier to compare by
like pausing time no clouds etc").

- In a script: `compare on` after the first `loaded`, then `hour 12` before each shot (the clock
  set, a second, frozen, the sky settled 8 s). Or launch with `--config testkit:compare_mode=1`,
  which turns it on at the first `loaded`.
- In the chat: `/compare on`, `/compare off` (the settings go back as they were and time runs).
- It sets: time frozen; weather clear and pinned; no clouds of any kind (soft clouds, their
  shadows, the pack's cirrus `base:look_cirrus_off`, Weft's own clouds by `core:cloud_distance`
  0); fixed exposure (`base:look_auto_exposure` 0); bloom off; no wind and no mist (`/air 0 0 0
  mist`); no mob spawning; the HUD hidden; GUI scale 2, FOV 70. Scripted runs already pin the
  shader clock.
- One control back at a time, for the step that tests it: `compare on exposure=1`, `bloom=2`,
  `clouds=1`, `mist=0.3`, `wind=1`, or any setting by full name (`base:look_leaf_sun=3`).
- Its pair on the Minecraft side is `~/mcshaders/bliss_ctl.sh` on the PC: Bliss with volumetric
  clouds off (vanilla clouds already off), auto exposure off at 0.02237 and bloom 0, shot from
  the same spot and FOV at the same hours (`bliss_mcw.txt`: /tp 165.5 200 168.5, yaw 300, pitch
  12; hours 05-19). A compare is always "our compare mode against `bliss_ctl`".
- Many variants in one launch: after `compare on` and `hour`, `set_config <key> <value>`, `wait
  2`, `shot` for each variant (settings the shader pack reads change live).
