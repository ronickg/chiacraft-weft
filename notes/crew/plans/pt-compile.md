# Path tracing's start: from about 4 minutes down

Branch `pt-compile` (from dev 290fd880c), 11-27. The coordinator's ask: switching `core:path_traced`
on mid-run took about 4 min before it drew, with nothing in the log. The rule is to fix Weft's speed
problems ourselves, after research.

## What the 4 minutes are made of (mm7 on the 5090, Vulkan, first run after a build)

From `images/material-maps/2026-11-27/mm7_check/stdout.log`:

| t (s) | what |
|---|---|
| 65 | the plain world shader's 22 pipelines warmed in 49.8 s (16 threads, 699 s of compiling); its calm variants start warming behind (34 pipelines, 8 threads) |
| 136 | "ray-traced scene on": the world shader is composed again with the RT prelude |
| 136 to 235 | the traced world shader's 22 pipelines warmed in 99.1 s (16 threads, 1286.7 s of compiling). The slowest are vs_face and vs_quad with fs_translucent (99 s each), fs_translucent_fade 97.5 s and fs_opaque 80.5 s; every entry takes 45 to 99 s |
| 235 to 374 | **139 s with no log line.** `finish_reload_now` makes, one at a time on the main thread, about 17 pipelines that are in no warm batch: the path tracer's `cs_trace`, `fs_pt`, `cs_cache` and `fs_pt_finish`, the 4 G-buffer pipelines (`fs_gb_opaque` and `fs_gb_cutout`, each with vs_face and vs_quad) and the 8 depth-prepass pipelines (4 of them `fs_opaque`/`fs_cutout` with an Equal depth test, which is different pipeline state from the warmed ones). Each is a full compile of a traced fragment or compute shader |
| 374 | "world shader reloaded in 237.9 s"; the two stale calm batches are joined at the same moment (their log lines carry 374 because they are logged when joined, not when they finished) |
| 379 | the BLAS and TLAS: 5660 BLAS in 5.0 s |
| 374 to 471 | the traced shader's calm variants warm behind (34 pipelines, 96.7 s) |

So:
- About 99 s is the driver compiling the traced world shader. Each traced fragment entry costs 1.6 to 2 times its plain compile, because the ray queries' traversal is inlined into every entry and every call site.
- About 139 s is ours: pipelines compiled one by one on the main thread after the parallel batch. This stalls the game for players too, even in "behind" mode, because `finish_reload_now` runs on the frame.
- The calm batches (8 threads) were still compiling while the traced batch ran (16 threads). They competed for the CPU, which probably stretched the 99 s.
- Scene building (BLAS) is not the problem (5 s).

## What others do (research)

- **Pipeline caches** (`VkPipelineCache`; D3D12 PSO libraries and the driver's own disk cache). Weft already keeps one (`vulkan_pipelines.bin`, with a growth reset), and the second load of the same shader takes 0.2 s. It helps a player from the second time on. It does not help a tester whose every build changes the shader, nor a player's first switch after an update.
- **Compile everything at once on worker threads**, then make the pipelines from the cache. This is the standard way, with a "compiling shaders" step at start (Unreal's PSO precaching, the d3d12/Vulkan PSO caches in id Tech and Source 2). Weft's `warm_pipelines(_behind)` does this for the world pass, but the traced extras were left out.
- **Compiling likely variants ahead in the background at startup** (precaching): Unreal's PSO precache, and DXVK's state cache. It helps the first switch, but costs CPU at every start until cached (about 1300 s of CPU for the traced set on the 5090). Worth it only behind a setting, or when RT is likely (an RTX card with an RT setting on).
- **Graphics pipeline libraries** (`VK_EXT_graphics_pipeline_library`): compile a fragment stage once and link it fast with each vertex stage and state. In Weft, vs_face and vs_quad each compile the same fragment entry, and the prepass compiles `fs_opaque` again for an Equal depth test. GPL would roughly halve the total CPU, but not the slowest single compile, which sets the wall time once everything runs in parallel. It is support-dependent (NVIDIA yes, MoltenVK no).
- **Smaller shaders**: specialization constants or `override`s, so each variant only carries the paths it uses; or moving the ray queries out of the many-entry world shader into one pass (a screen-space traced-shadow mask from a compute pass, as in DXR's inline-ray-tracing samples and Remix's deferred design), so the world's fragments carry no traversal loop. This is what cuts the 80 to 99 s per entry, but it is a big change to the pack and the engine.

Sources: [Vulkan GPL proposal](https://docs.vulkan.org/features/latest/features/proposals/VK_EXT_graphics_pipeline_library.html), [GPL sample](https://docs.vulkan.org/samples/latest/samples/extensions/graphics_pipeline_library/README.html), [fast linking notes (zmike)](https://zmike.github.io/fastlink), [Vulkan ray tracing guide (ray queries inline traversal in the calling shader)](https://docs.vulkan.org/guide/latest/extensions/ray_tracing.html).

## Plan, in order

1. **(this branch) Warm everything the switch makes, in one batch.** The G-buffer, prepass and path tracer pipelines join the world shader's warm batch (`warm_pipelines_with`, a new `Backend` method, which takes the extra color images of MRT pipelines). The path tracer's computes compile on their own threads (`precompile`), and `finish_reload` waits for them too. Then the main thread only makes pipelines from the cache. Expected: about 139 s less, with the switch taking about as long as the slowest single compile (about 99 s, maybe less without the main-thread compiles), and no stall in the game.
2. **Stop stale calm batches** when a new world shader is composed. Today they finish their pipelines (minutes) while the new batch competes with them. The stop flag is only checked between pipelines and is global; it needs one per batch.
3. **Prewarm the traced set at startup**, behind a setting (`core:rt_prewarm`, off by default, on when an RT setting is on at start), at low thread count, so a later switch finds the cache.
4. **Shrink the traced fragment entries**: count the inlined `rt_sun_soft`/`rt_hit` call sites per entry (fs_translucent's glass and water paths), funnel them through one call per entry, and measure each entry with `shadercheck2 --only world.wgsl --entry fs_translucent` on the Mac (Metal's compile time as a stand-in) and in the 5090's warm log.
5. Later, if 4 is not enough: a traced-shadow compute pass, so the world shader carries no ray queries.

## Measuring

The log line "path tracer drawing, N s after the traced scene was switched on" (also on `material-maps`), plus the warm lines. Before: the material-maps build 52569a33a (mm8 run, its `core:path_traced 1` with a 300 s wait). After: this branch, the same script part (`ptc1.txt`).
