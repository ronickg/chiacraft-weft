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
- **`--shader-pack <id>` comes in as a player's pick (12-05).** Base turns the pack on after the
  join as the Shader Packs screen does (`client.shader_pack_picked()`): its shaders compile behind
  while the world goes on with the engine's own, and it goes in once compiled. So a run times what
  players get (join, frames, the swap), and a look script waits for it with `until pack_ready` (or
  `until warmed`) before its first shot. Before, base reloaded at once and a scripted run compiled
  the pack on the main thread: 131 s frozen cold on the laptop (jc_c).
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

## Video and frame capture

A run films what is presented, the HUD with it unless `--hide-hud` (or `--record nohud`), with
no screen recorder and no window focus (`crates/engine/src/chiacraft/capture.rs`, written by
`crates/capture`). Off unless asked; off, it costs nothing.

- In a script: `capture start <name> [fps]` ... `capture stop` (60 fps unless given). A clip
  still running at `quit` is finished before the game closes. A second `capture start` ends the
  first.
- The whole run: `--capture <dir>[,fps]` films from the first frame to the end
  (`<dir>/run-<time>.mp4`).
- Where clips go: `--capture-dir <dir>`, else `--capture`'s folder, else `<run>/captures`.
- As an mp4 when ffmpeg is found: `--ffmpeg <path>` (the file, or its folder or the folder over
  `bin`), `WEFT_FFMPEG`, the PATH, then `E:\ffmpeg` (the 5090) or Homebrew's folders (Mac). The
  GPU's encoder where it runs (NVENC on Windows, VideoToolbox on the Mac), else x264.
  `--capture-codec h264|h265|<ffmpeg encoder>`, `--capture-quality <crf>` (18; lower is
  better), `--capture-width <px>` (scaled down by ffmpeg). ffmpeg's own messages go to
  `<clip>.ffmpeg.log`. `capture start` never stalls the game: ffmpeg starts behind
  while the first frames wait in memory (`--capture-buffer-mb`, 256), never in the renderer's
  buffers. ffmpeg's encoder test (once a game, up to half a second) runs at the game's start
  when the script has `capture` steps or `--capture-dir` is given, so the first clip starts clean.
- Without ffmpeg, or `--capture-format png|qoi`: numbered frames in a folder
  (`frame_000123.png`, the number is the frame's place on the timeline: a gap is a frame lost).
- Real time (the default): a frame each 1/fps of real time. A frame the game was too slow for,
  or one dropped because the writer was behind, is filled with the frame before in an mp4, so
  the clip plays at real speed. Fast flights for LOD pop-in are filmed this way: what streams in
  is what a player would see.
- `--capture-fixed`: the game's clock (and the shaders') steps exactly 1/fps each frame while
  filming, and the game never runs ahead of real time: frame-exact, repeatable footage of looks
  and animations, whatever the real frame rate (a slow game slows down instead of losing
  frames). The server's clock stays real.
- The shader clock runs while filming (a scripted run pins it for stills): water and wind move.
- Each clip ends with a `CAPTURE <path>: N frames ...` log line: frames written, repeated to fill
  gaps, dropped (writer behind), skipped (no free readback buffer), ms per frame written. More
  readback buffers: `--capture-ring <n>`.
- Vulkan only for now (`--renderer vulkan`, the default); wgpu can't stream frames yet.

To measure the cost, run the same flight with and without `capture start`, with a `bench_bg`
over it.
