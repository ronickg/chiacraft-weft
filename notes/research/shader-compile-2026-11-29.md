# Shader compile time: how fast, and when (research and measurements, 2026-11-29)

Branch `claude/shader-compile-time-2a8ef4`. The goal: less time before the full look appears, and less
compiling while playing, with the picture unchanged. Split with the speed builder
(`claude/mac-shader-compile`): it owns the pack's source (hash3, bc_* noise, shadow_at, "ask once" memos)
and the patched MoltenVK; this branch owns *when and in what order* the engine compiles.

Cited research, one file per area (every claim with its URL, file and line):
- `shader-compile-2026-11-29/vulkan-and-drivers.md`: Vulkan pipeline caches, VK_KHR_pipeline_binary,
  NVIDIA's disk cache, graphics pipeline libraries, shader objects, specialization constants, Steam,
  Unreal, Unity, Source 2, Dolphin, yuzu, Horizon.
- `shader-compile-2026-11-29/metal-and-moltenvk.md`: what MoltenVK 1.4's pipeline cache holds (read in
  its source), Apple's system cache, MTLBinaryArchive and offline GPU binaries, MoltenVK's knobs.
- `shader-compile-2026-11-29/packs-and-engines.md`: Iris, Bliss, Complementary, Photon, Sodium, Dolphin's
  ubershaders, Godot 4.4, Unity, Unreal, what makes compiles slow at the source.

## 1. What we compile, and what a player needs when

| Set | Pipelines | When | Needed for |
|---|---|---|---|
| Engine's world set | 9 | title (warm ahead), waited for by a world opening | the first frame (plain look) |
| Pack's world set (plain) | 22-23 in game logs (29 descs incl. shadow, far, depth-only) | title, behind; a world opens without it | the full look: the swap waits for all of it |
| Pack's models, particles, weather, sky | with the world set (`warm_ahead`'s `others`) | same batch | the swap |
| Calm (CALM) and calm-dry (CALM+DRY) | 17 + 17 colour pipelines | behind, after the pack is in | nothing: frame time in calm scenes only (Pixel 10: 1.8 ms) |
| Traced (5090 with RT) | world set + G-buffer + path tracer | behind (`core:rt_prewarm`), or at the switch | ray tracing only; never on the Mac |

The calm variants differ from plain by 5 `if (true)` → `if (false)` (7-12 MSL lines of 6-8.6k per
fragment); every colour fragment differs, every vertex shader is identical. On both Metal and NVIDIA each
variant is a full separate backend compile.

## 2. Measured: where the time goes

### Mac (M3 Max), per pipeline, offline, cold, alone

Pack at `adb1b53f0` (the speed builder's shrunk pack), patched SPIRV-Cross (functions plain `static inline`),
MSL made as MoltenVK makes it, compiled by `mtlc` (makeLibrary + render pipeline state, as MoltenVK does at
`vkCreateGraphicsPipelines`), each entry renamed per run so no cache can answer. "Fast" = MoltenVK's default
(`MVK_CONFIG_FAST_MATH_ENABLED` = on-demand); "safe" = no fast math. Library = MSL→AIR (front end),
pipeline = AIR→GPU (back end). Inlined = the entry's lines with every call inlined (`loopsize.py`).

| Fragment (with its vertex shader) | SPIR-V words | MSL lines | Inlined lines | Library s | Pipeline s, fast | Pipeline s, safe | Pipeline s, `-Os` (fast) |
|---|---|---|---|---|---|---|---|
| vs_face / fs_translucent | 131,469 | 8,611 | 145,373 | 0.9 | **22.8** | 30.5 | 8.3 |
| vs_face / fs_translucent_fade | 131,487 | 8,628 | 145,386 | 0.8 | **22.2** | 22.5 | 8.3 |
| vs_lod / fs_lod | 120,810 | 6,443 | 94,471 | 0.6 | 3.7 | 4.2 | 4.5 |
| vs_lod / fs_lod_open | 119,920 | 6,303 | 94,197 | 0.6 | 3.6 | 4.6 | |
| vs_lod / fs_lod_surface | 120,962 | 6,400 | 94,304 | 0.6 | 3.2 | 2.6 | |
| vs_lod / fs_lod_end | 120,102 | 6,338 | 94,228 | 0.6 | 3.1 | 3.9 | |
| vs_face / fs_layers | 123,701 | 6,512 | 81,906 | 0.6 | 2.3 | 3.1 | 4.2 |
| vs_face / fs_opaque | 116,909 | 6,582 | 77,063 | 0.6 | 2.2 | 2.9 | 4.4 |
| vs_face / fs_opaque_fade | 116,809 | 6,579 | 77,056 | 0.5 | 2.1 | 2.1 | |
| vs_face / fs_cutout | 113,527 | 6,156 | 76,226 | 0.6 | 2.0 | 11.0 | 4.5 |
| vs_face / fs_cutout_fade | 113,487 | 6,114 | 76,176 | 0.6 | 1.9-2.2 | 7.4 | 4.3 |
| vs_lod_far / fs_lod_far | 120,927 | 6,278 | 94,134 | 0.5 | 1.5 | 5.4 | 2.9 |
| vs_lod_far / fs_lod_far_water | 120,789 | 6,256 | 93,980 | 0.5 | 1.5 | 1.3 | |
| vs_forest / fs_forest | 114,510 | 6,042 | 76,184 | 0.5 | 1.5 | 1.6 | |
| vs_face / fs_shadow_tint | 67,975 | 1,217 | 643 | 0.1 | 0.1 | 0.1 | |
| vs_face / fs_shadow | 51,625 | 694 | 88 | 0.1 | 0.1 | 0.1 | |
| vs_lod / fs_lod_shadow | 23,895 | 722 | 271 | 0.0 | 0.1 | 0.0 | |
| vs_forest_shadow / fs_forest_shadow | 25,084 | 702 | 111 | 0.1 | 0.1 | 0.0 | |
| vertex shaders (vs_face, vs_quad, vs_lod, vs_lod_far, vs_forest) | 47-50k | 644-1,157 | 48-637 | 0.1-0.2 | | | |

- **The back end is the time** (library 0.5-0.9 s, pipeline up to 22.8 s). So specialization constants
  (Metal function constants: one front end, one back end per value set) would save ~5%, and binary
  archives (they skip the back end only) would be the cache that matters, not the MSL one.
- **Two pipelines are the floor**: fs_translucent and fs_translucent_fade, ~23 s each; all else 1.5-4.5 s.
  Whatever the order and thread count, the pack's set can't finish before ~23 s on this Mac today.
- `-Os` (Metal's size level, MoltenVK hard-codes the default): 22.8 → 8.3 s on the two translucents, but
  2.0 → 4.4 s on the others. Needs a MoltenVK patch (the speed builder's) and a picture and frame-time A/B.
- In game (`mscA2`, the shrunk pack with stock MoltenVK, 14 threads): 22 pipelines in 13.8 s (120 s of
  compiling); calm sets 34 in 38.9 s on 7 threads (200 s). Dev's pack with stock MoltenVK (`mscC2`):
  22 in 1582 s (fs_cutout 1582 s alone).
- Second start: already fast in game (22 in 0.2-0.5 s, `ws*`/`cijoin` logs): Apple's per-app cache keeps
  the back end. Nothing to gain there except after an OS update, or for unbundled dev runs, whose cache
  (`$(getconf DARWIN_USER_CACHE_DIR)com.apple.metal`, shared by every command-line Metal user) is full at
  1.15 GB and evicting.
- `MVK_CONFIG_SHOULD_MAXIMIZE_CONCURRENT_COMPILATION` (off in MoltenVK): no effect here. 14 pipelines on
  7 threads: 22.8 s off, 22.7 s on; on 14 threads 20.4 / 20.7 s (`maximumConcurrentCompilationTaskCount`
  is 14 either way).

Raw outputs: `~/Coding/chiacraft-archive/tester-tools/mac-shader/out/sct/` (`plain/run_inl/cold.txt`,
`warm.txt`, `opt2/opt.txt`, `par/*/out.txt`); scripts `py/sct_table.sh`, `mtlcpar/main.swift`.

### RTX 5090 (from the game's own log, `mmw_f4a`, dev's pack before the shrink, 8 threads behind)

| Pipeline | s | | Pipeline | s |
|---|---|---|---|---|
| vs_face/fs_translucent | 201.8 | | vs_face/fs_opaque_fade | 129.2 |
| vs_quad/fs_translucent | 201.8 (waited) | | vs_quad/fs_opaque_fade | 56.9 (waited) |
| vs_face/fs_translucent_fade | 186.4 | | vs_face/fs_cutout_fade | 121.5 |
| vs_quad/fs_translucent_fade | 135.7 (waited) | | vs_quad/fs_cutout_fade | 71.6 (waited) |
| vs_face/fs_layers, vs_quad (waited) | 146.4 | | vs_lod/fs_lod, _open, _end | 75.3, 75.0, 73.6 |
| vs_face/fs_opaque, vs_quad (waited) | 123.6 | | vs_face/fs_cutout, vs_quad (waited) | 120.9 |

Whole set: 333 s (2111 s of compiling). Each vs_face/vs_quad pair with the same fragment ends at the same
instant: **the driver compiles a fragment once and a second pipeline with it waits** (the Mac's game log
shows the same: 4.2/4.2, 10.4/10.4). The waiting pipeline holds one of the 8 threads, so in warm()'s
order only 4 different fragments compile at once, and fs_translucent_fade (186 s) starts only after
the first wave.

### Path tracing and the traced world (offline, on dev ae56aaf8d's pack)

The 5090's cold numbers (RTX parity's d136, dev f10ab505d, `path_traced=1` with traced shadows and
reflections): "compiled path trace in 1226.9 s", the traced world shader "reloaded in 1808.1 s". The path
tracer's two computes already compile on threads of their own, started before the graphics batch
(`precompile`), so the wall time is `cs_trace`'s own compile on one thread: nothing in the warm order helps it.

NVIDIA inlines every function. Sizes below are naga's SPIR-V (the backend's options), then fully inlined by
`spirv-opt --eliminate-dead-branches --merge-return --inline-entry-points-exhaustive` (what the driver
compiles, near enough), from `tester-tools/shader-compile/ptdump` (composes `pathtrace.wgsl` as
`packs::world_side_shader` does, look.wgsl in front as the pack writes it):

| Entry | SPIR-V words | Inlined words | Ray-query loops | Samples / fetches | Loops |
|---|---|---|---|---|---|
| `cs_trace` | 121,179 | **7,337,790** (60x) | 28 | 303 / 4,839 | 1,262 |
| `cs_cache` | 45,611 | 8,502 | 0 | 0 / 0 | 1 |
| `fs_pt_finish` | 54,865 | 28,413 | 0 | 0 / 6 | 0 |
| `fs_pt` | 23,027 | 6,501 | 0 | 0 / 0 | 0 |
| traced `fs_translucent` (world) | 140,076 | 2,288,562 | 16 | | |
| plain `fs_translucent` (world) | 131,469 | 2,218,925 | 0 | | |
| traced `fs_opaque` (world) | 125,395 | 1,200,494 | 9 | | |

So the traced world fragments are only ~3% bigger than the plain ones (the 5090's 202 s for the plain
translucent is the pack's size, which the speed builder's shrink takes on); `cs_trace` is 3.2x the biggest
world fragment, and NVIDIA's time grows faster than the size (202 s against 1227 s).

What `cs_trace`'s 1.54 M naga expressions (inlined) are made of, by the calls it makes itself (each callee
fully inlined, times its call sites):

| Direct call from `cs_trace` | Sites | Inlined each | Total | Share | What makes it big |
|---|---|---|---|---|---|
| `pt_block_direct` | 2 | 168,068 | 336,136 | 22% | `pt_nee_one_off` twice (59k each), `pt_reach_cap` (40k) |
| `pt_lit` (+1 `pt_lit_with`) | 4 (+1) | 75,684 | 378,123 | 24% | `pt_lit_with`: `pt_light_on`, `cloud_shadow`, `pt_hit_mat` |
| `haze_lit` | 4 | 68,731 | 274,924 | 18% | `sky_color` 7x inside, `fog_through` |
| `light_on` | 9 | 19,730 | 177,570 | 11% | `soft_cloud_shadow`, `light_on_bliss`, `palette` |
| `pt_lamp_air` | 2 | 62,341 | 124,682 | 8% | `pt_nee_one_off` (59k) |
| `pt_sky_miss` | 2 | 43,595 | 87,190 | 6% | `light_on` twice |

`pt_nee_one_off` calls the whole world `light_on` three times (dark, near, far) for a block light alone:
6 copies of it in `cs_trace`, 18 `light_on`s, ~356k expressions (23%). Below them, the same few sky and
cloud functions are copied thousands of times: `hash3` 9,192 copies, `palette_made`/`palette_now` 189 each,
the `bc_*` clouds over 1,000, `sky_color` 41, `lightning_strokes` 478. On the speed builder's shrunk pack
(adb1b53f0) `cs_trace` is still 6.70 M inlined words (-9%): its shrink makes each copy smaller, not fewer.

## 3. Ranked options

Gain is wall time to the full look on a first start unless said. Cost includes risk to the picture.

| # | Option | Gain | Cost / risk | Verdict |
|---|---|---|---|---|
| 1 | **Warm order: each fragment's first pipeline before any second one, slowest first** | modelled (the model gives today's 333 s exactly): 5090 pack set 333 → ~220 s, calm sets 586 → ~342 s; Mac pack set (7 threads) 28.9 → 23.7 s, calm sets 48.6 → 23.7 s | engine only, ~40 lines; the same pipelines, so the same picture | **built** |
| 2 | **MoltenVK: warm threads' caches start empty** (not seeded with the kept cache) | MoltenVK compiles every MSL entry of a seed at `vkCreatePipelineCache`, serially, per thread, before any worker starts (read in its source). Seen: a batch with 0.1 s of compiling taking 3.1 s (`cijoin-170837`), one with 0.2 s taking 77.4 s (`mscA2`) | backend only; the seed only saves SPIRV-Cross on MoltenVK (Apple's cache keeps the compiled code), so nothing is compiled twice | **built** |
| 3 | Shrink the slow fragments (one call site per costly function, `noinline`) | the floor itself: the two translucents are 23 s of the Mac's 23.7 | the speed builder's; same values | in progress there |
| 4 | Metal `-Os` (MoltenVK patch) | Mac floor 23 → ~9 s, but other pipelines 2x | codegen differs: needs a same-spot A/B and a frame-time bench | offered to the speed builder |
| 5 | Calm sets after the pack's own, lowest priority, the plain set meanwhile | no join cost, the calm gain kept | | **already so on dev** (Manager's 1b): `warm_calm` starts only in `finish_reload_now`, after the pack's set is swapped in, on half the threads; a new reload cancels it; `set_calm` draws with the plain set until `finish_calm` makes the calm one. With item 1 the calm batch also runs slowest first. Lower OS thread priority would need platform calls in the backend: not built without a measured need |
| 6 | MoltenVK: no kept VkPipelineCache at all | removes the start's eager serial recompile of every kept MSL entry (the old 172 MB hang); minutes when Apple's cache misses (OS update, full dev cache) | loses SPIRV-Cross savings (~0.1-0.3 s per big shader, on warm threads) | proposed, measure first |
| 7 | Own bundle id for dev runs | dev/test second starts stop sharing the full 1 GB command-line cache | dev tooling only; releases already have one | proposed |
| 8 | MTLBinaryArchive / offline GPU binaries (metal-tt) / precompiled metallibs | first start near zero on a known OS+GPU | MoltenVK has none (issue #1765); exact descriptor match needed; rebuild per OS | later |
| 9 | VK_KHR_pipeline_binary, our own keyed cache file | the 5090's second start is already 0.2 s from our `vulkan_pipelines.bin` | | not needed now |
| 10 | Graphics pipeline libraries / shader objects | compile each fragment once and link: the driver already dedupes (item 1 takes the waits away) | none on MoltenVK; no gain on a single big fragment | no |
| 11 | Specialization constants for CALM/DRY | Mac: front end only (~5%); NVIDIA: each value set a full compile | naga substitutes overrides before SPIR-V anyway | no |
| 12 | `MVK_CONFIG_SHOULD_MAXIMIZE_CONCURRENT_COMPILATION` | measured none | | no |
| 13 | Godot/Dolphin-style ubershader fallback | we already open with the plain look (Dolphin's lesson: a complete fallback) | | done (mac-menu) |

Path tracing (`cs_trace`, 1227 s cold on the 5090), ranked:

| # | Option | Gain (estimated from the inlined sizes) | Cost / risk | Verdict |
|---|---|---|---|---|
| P1 | **One call site per costly helper in `cs_trace`**: `pt_nee_one_off`'s three `light_on`s in one loop over the three lights; `pt_lit`/`pt_lit_with` in the bounce's if/else as one call with its cache value chosen first; `pt_block_direct`'s primary and bounce calls, `haze_lit`'s 4 sites and `pt_sky_miss`'s two `light_on`s each made one call with chosen arguments | ~600-650k of 1.54 M expressions (~40%); NVIDIA's time grows faster than size, so likely more than 40% of the 1227 s | pathtrace.wgsl (RTX parity's file): the same math, done in a loop or with chosen arguments; a driver may still unroll a 3-trip loop | **propose to RTX parity**; 5090 A/B (compile time and a same-spot pair) |
| P2 | Split `cs_trace` into 2-3 dispatches (primary hit and its direct light; the bounce; the lamps' air) | each compiles on its own thread: the wall time is the biggest part's, not the sum | new storage between passes, more bandwidth per frame; a frame-time bench | after P1, if P1 is not enough |
| P3 | `core:rt_prewarm` on where the GPU can trace (off today) | a player switching path tracing on finds it in the driver's cache (0.8 s cached against 133.5 s cold, ptc1) | ~1300 s of CPU behind at the first start, no frame time | Ronald's call (CPU and fans at first start) |
| P4 | `pt.debug` views out of release builds (17 sites in `cs_trace`) | small: the debug branches are a few percent | none at debug 0 | only with P1, if measured |

What shipped games do, in one line each (sources in the appendices): Steam/Fossilize warms the driver
cache at download; Unreal 5.3 precaches pipelines at load and compiles behind; Unity 6 traces and warms
pipelines at load; Source 2 fast-links graphics pipeline libraries then swaps in the optimised build;
Dolphin and Godot 4.4 draw with an ubershader while the specialised pipeline compiles; Horizon compiles at
first boot and in the menu; Iris packs ship ~37-70 small programs (Bliss's opaque terrain has no
shadow/cloud/fog code; those run once in fullscreen passes), with no cache beyond the driver's.

## 4. Built (this branch)

See section 5 for the before/after tables once measured.

1. `world_render::warm` orders its batch: each fragment's first pipeline before any pipeline that shares
   it, the slowest kinds first (translucent, its fade twin, the glass layers, opaque, cutout and their
   fades, the far forest, the distant terrain, then the shadow and depth-only ones), then the pipelines
   whose fragment is already in the batch. `warm_batch` takes them in that order.
2. `backends/vulkan`: on MoltenVK a warm's thread caches start empty.

## 5. Before/after

5090, cold (every run salted with `WEFT_SPIRV_SALT`, so the driver cache can't help), back to back
in one `alone` hold, testkit PASS for all three. Dev 1dd5eb332 + salt vs this branch at 1bf01debb
(run folders: chiacraft-archive/images/shader-compile/2026-11-29/scQ1A, scQ1B, scQ1G).

| Run | Pack world set behind (47 pipelines) | Calm sets (38) | Peak commit / ceiling | Starts held |
|---|---|---|---|---|
| dev (A) | 31.0 s (222.1 s of compiling) | 31.6 s | 5.6 GB private (sampler) | n/a |
| branch (B) | 26.8 s (193.3 s), -14% | 25.8 s, -18% | 6.3 GB / 39.4 GB | 0 |
| branch, `WEFT_COMPILE_MEMORY_GB=3` (G) | 48.0 s | 57.7 s | 2.2 / 4.1 / 3.4 / 4.3 GB under 3.9-6.4 GB | 23 / 6 / 12 / 22 |

- The gate's guess (4 KB per inlined expression) puts fs_translucent and fs_translucent_fade at
  ~1.8 GB each and fs_lod at ~1.2 GB; on the 5090's driver the real cost came out at ~0.45 GB a
  compile ((6.3 - ~2.7 base) / 8), so the guess is 2-4x safe there. The 3060 laptop's old pack
  measured ~4 KB, which is why it stays: a small machine is the one it protects.
- The 3 GB run held every big compile and never went over 4.3 GB; it logged lines like "compile
  held for memory: vs_face/fs_translucent_fade, 30 s (4 compiling)" and finished every warm.
- Picture: A and G shot at the same spot and hour are the same picture (only a sheep moved). B's
  camera ended up elsewhere at spawn, so its pair says nothing either way. No shader source
  changes in this merge (order and gate only).
- Path tracing P1 (pathtrace.wgsl, 1.54 M -> 0.93 M inlined expressions) still needs its own
  cold pair (`sc_pair_pt.sh`).
