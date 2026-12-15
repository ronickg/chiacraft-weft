# shadercheck2

Validates chiacraft's shader pack (`mods/base/shaderpack`) offline, without launching the game. Each pack file is put together the way the engine does it: the shader's prelude and `common.wgsl`, then `MIST_TOP`, `look.wgsl` and the file, then the hook dispatch. The CALM and DRY versions are checked too. Each result is validated with naga. Then each entry point goes the game's Mac path: naga writes SPIR-V with the Vulkan backend's options, SPIRV-Cross (the `spirv-cross2` crate, as MoltenVK runs it) turns it into MSL 3.0 with argument buffers, and Apple's `metal` compiler must accept it. naga's own MSL output passed while MoltenVK's failed (11-24: `float4[3]` to `spvUnsafeArray`, no world opened on macOS). The .metal files go to `$TMPDIR/shadercheck2-msl`. `--no-msl` skips that pass. The traced variants (`world.wgsl (traced)`, `pathtrace.wgsl (traced)`) skip it always: ray queries never run on a Mac, and SPIRV-Cross can't write their `BindingTableRecordOffset` as MSL (12-05).

```bash
cp Cargo.lock notes/crew/tester-tools/shadercheck2/   # pin the same crate versions as the game
(cd notes/crew/tester-tools/shadercheck2 && CARGO_TARGET_DIR=../../../../target nice -n 19 cargo build)
target/debug/shadercheck2 .            # takes a few minutes with the Metal pass
```

- It prints `ok` or `FAIL` for each shader and exits 1 if any fail.
- The game and checker share `mods/base/src/pack_recipe.rs` and the engine's shader assembly. The recipe supplies `MIST_TOP` from vitals. The standalone snow tint is a placeholder. Use `--pack-dir <installed-chiacraft-folder>` to read the installed shader sources and option list.
- The recipe lists pack files. Declare any new hooks in the checker's file match. Unknown file kinds fail explicitly.
- See [the graphics workflow](../../../../tools/checks/graphics.md) for a launcher, selective checks and GPU profiling.
- Written 11-22 during the Weft sync. It lives in the repo because the chiacraft-archive copy of the old checker was wiped.

- `SHADERCHECK_DUMP=<dir> target/debug/shadercheck2 . --paged --no-msl` (12-05) also keeps the Mali-G52 variant of every
  paged entry (no subgroups, 32 switched slots) as `<dir>/<file>.<entry>.switch.spv` (block page off) and `.block.spv`
  (on), for Arm's Mali Offline Compiler: `malioc -c Mali-G52 --vulkan --fragment --spirv -n <entry> <file>.spv`
  (installed in `~/tools/arm-perf-studio/mali_offline_compiler/`, Ronald's OK 12-05). "Modifies coverage: true" means
  a discard reached the entry: Mali then loses early depth and hidden-surface removal for that draw.

## Apple's GPU backend: `pipelines/pipelines.sh` (12-05)

`xcrun metal` only takes the MSL to AIR. Apple's GPU backend (MTLCompilerService) compiles at pipeline creation, and it
can crash where the front end passed: on 12-05 the pack's entity and model `fs` brought it down on an M3 Max (SIGBUS in
its LLVM backend; the game logged `Render pipeline compile failed ... XPC_ERROR_CONNECTION_INTERRUPTED` and mobs and
items kept the plain look on every Mac). After a shadercheck2 run, on a Mac:

```bash
notes/crew/tester-tools/shadercheck2/pipelines/pipelines.sh     # reads $TMPDIR/shadercheck2-msl
```

It builds `mh` from `mh.swift` (the first time), then makes a real Metal render pipeline from each fragment entry and a
vertex entry of the same file that links with it. `ok` or `FAIL` per fragment; exit 1 on any FAIL. It never draws and
never runs the game. The crash was a shape bug in Apple's backend, not one construct: moving `in_water()` into
`look_init` (`IN_WATER`) cleared it, while equal rewrites of the condition did not. Any look.wgsl change can bring it
back, so run this after a change to the haze, the water or the entity and model shaders.
