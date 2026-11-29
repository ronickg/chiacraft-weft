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

## 3. Ranked options

Gain is wall time to the full look on a first start unless said. Cost includes risk to the picture.

| # | Option | Gain | Cost / risk | Verdict |
|---|---|---|---|---|
| 1 | **Warm order: each fragment's first pipeline before any second one, slowest first** | modelled (the model gives today's 333 s exactly): 5090 pack set 333 → ~220 s, calm sets 586 → ~342 s; Mac pack set (7 threads) 28.9 → 23.7 s, calm sets 48.6 → 23.7 s | engine only, ~40 lines; the same pipelines, so the same picture | **built** |
| 2 | **MoltenVK: warm threads' caches start empty** (not seeded with the kept cache) | MoltenVK compiles every MSL entry of a seed at `vkCreatePipelineCache`, serially, per thread, before any worker starts (read in its source). Seen: a batch with 0.1 s of compiling taking 3.1 s (`cijoin-170837`), one with 0.2 s taking 77.4 s (`mscA2`) | backend only; the seed only saves SPIRV-Cross on MoltenVK (Apple's cache keeps the compiled code), so nothing is compiled twice | **built** |
| 3 | Shrink the slow fragments (one call site per costly function, `noinline`) | the floor itself: the two translucents are 23 s of the Mac's 23.7 | the speed builder's; same values | in progress there |
| 4 | Metal `-Os` (MoltenVK patch) | Mac floor 23 → ~9 s, but other pipelines 2x | codegen differs: needs a same-spot A/B and a frame-time bench | offered to the speed builder |
| 5 | Calm sets only where they pay | the calm sets are more compiling than the pack's own set (Mac 200 vs 120 s CPU; 5090 ~2x) | a frame-time A/B per platform (Pixel 10 gains 1.8 ms; desktop unmeasured) | proposed, not built (Ronald's call) |
| 6 | MoltenVK: no kept VkPipelineCache at all | removes the start's eager serial recompile of every kept MSL entry (the old 172 MB hang); minutes when Apple's cache misses (OS update, full dev cache) | loses SPIRV-Cross savings (~0.1-0.3 s per big shader, on warm threads) | proposed, measure first |
| 7 | Own bundle id for dev runs | dev/test second starts stop sharing the full 1 GB command-line cache | dev tooling only; releases already have one | proposed |
| 8 | MTLBinaryArchive / offline GPU binaries (metal-tt) / precompiled metallibs | first start near zero on a known OS+GPU | MoltenVK has none (issue #1765); exact descriptor match needed; rebuild per OS | later |
| 9 | VK_KHR_pipeline_binary, our own keyed cache file | the 5090's second start is already 0.2 s from our `vulkan_pipelines.bin` | | not needed now |
| 10 | Graphics pipeline libraries / shader objects | compile each fragment once and link: the driver already dedupes (item 1 takes the waits away) | none on MoltenVK; no gain on a single big fragment | no |
| 11 | Specialization constants for CALM/DRY | Mac: front end only (~5%); NVIDIA: each value set a full compile | naga substitutes overrides before SPIR-V anyway | no |
| 12 | `MVK_CONFIG_SHOULD_MAXIMIZE_CONCURRENT_COMPILATION` | measured none | | no |
| 13 | Godot/Dolphin-style ubershader fallback | we already open with the plain look (Dolphin's lesson: a complete fallback) | | done (mac-menu) |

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

(filled in as runs come back)
