# Keeping shader compile times sane: what comparable projects do

Research for the chiacraft "full look" pack: a world fragment shader that takes minutes per pipeline on NVIDIA and longer on Apple. Researched 2026-11-29.
Sources: web pages, plus shallow clones read at these commits: Iris `bff1e69c`, Complementary Reimagined `e10d27de`, Bliss `81e403ed`, Photon `2a3d502c`, Sodium `dev` branch read through the GitHub API, and the local `wgpu-hal-30.0.2`.
Marked **[inference]** where I reasoned the point out rather than found it stated.

## 1. Iris / OptiFine packs (Bliss, Complementary, Photon)

**How options become `#define`s.**
- Pack options are ordinary `#define NAME value // [a b c]` lines, or boolean `#define`s that get commented in or out, in the GLSL source.
- Iris finds them line by line, then *edits the source text* to apply a value. The class doc says configuration works by "directly editing shader source files in order to change configuration options" (`common/src/main/java/net/irisshaders/iris/shaderpack/option/OptionAnnotatedSource.java`, https://github.com/IrisShaders/Iris/blob/main/common/src/main/java/net/irisshaders/iris/shaderpack/option/OptionAnnotatedSource.java).
- Changing any option therefore reloads the whole pack and recompiles it. This matches our text-flipped const bools.

**What Iris does to make compiles faster.** There is no persistent program cache:
- I grepped the Iris tree for `glProgramBinary` / `ProgramBinary` and found no hits. Iris has no compiled-program disk cache of its own and relies on the GL driver's cache (NVIDIA's GLCache and similar).
- It turns on driver-parallel compilation: `glMaxShaderCompilerThreadsKHR(10)` when `GL_KHR_parallel_shader_compile` exists, else the ARB version (`Iris.java` around line 133, https://github.com/IrisShaders/Iris/blob/main/common/src/main/java/net/irisshaders/iris/Iris.java).
- It reads and preprocesses program sources on a 10-thread pool (`ProgramSet.java` around line 64).
- It keeps an LRU cache of 400 *transformed source strings*. This saves its own GLSL patching work, not driver compiles (`pipeline/transform/TransformPatcher.java` around line 85).

**Program counts** (files in `shaders/world0`; each program is a `.vsh`/`.fsh` pair, sometimes with `.csh`/`.gsh`).
- **Complementary Reimagined:** 76 files, about 37 programs. That is roughly 20 `gbuffers_*`, `deferred1`, composite/composite1-7, `shadow`, `shadowcomp`, plus `dh_*`, `voxy_*` and `clrwl_*` programs.
- **Bliss:** 84 files. That includes 13 composites (composite to composite13), deferred to deferred2, setup, shadow, shadowcomp and `dh_shadow`.
- **Photon:** 142 files. It has 22 composites and splits shadow into `shadow_solid`, `shadow_cutout`, `shadow_entities`, `shadow_water` and `shadow_voxels`, and terrain into `gbuffers_terrain_solid` and others.
- Each dimension (world0, world-1, world1) has its own stub files. Each stub is about 5 lines (`#define OVERWORLD` / `#define GBUFFERS_TERRAIN` / `#include "/program/gbuffers_terrain.glsl"`). The real code is shared through `lib/` includes; Complementary has 160 `.glsl` files there.
- So packs ship **many small, single-purpose programs**, each with dead features removed by the preprocessor. They do not ship one giant program.

**The big lesson: keep the world shader thin, and do the atmosphere once in fullscreen passes.**
- Bliss `dimensions/all_solid.fsh` (the opaque terrain/entity gbuffer shader) includes **no** shadow, cloud, fog or volumetric code. Those live in `deferred*.fsh` and `composite*.fsh` fullscreen passes. Only `all_translucent.fsh` (water and glass) pulls in `volumetricClouds`, `sky_gradient` and fog (from grepping the `#include`s in the Bliss clone).
- Complementary `program/gbuffers_terrain.glsl` does forward lighting, including shadow sampling through `lighting/mainLighting.glsl`. But clouds and fog are in `deferred1`, and volumetric light is in `composite1` (`volumetricLight.glsl`). Water (`gbuffers_water`) is the program that has everything: lighting, fog, sky and clouds.
- Each heavy effect is therefore compiled **once**, in a small fullscreen program, and never multiplied into every material or variant pipeline.

**Load time on GL.**
- One data point: the Shader Continuity mod's listing measured 6.7-9.8 s for the longest display pause when first enabling Bliss on Iris, and about 2 s for Complementary Unbound. No hardware was given. That is **seconds for the whole pack**, versus our minutes for one pipeline (https://www.modpackindex.com/mod/228701/shader-continuity).
- [inference] GL is faster for packs for several reasons:
  - Every program is small and simple.
  - NVIDIA's GLSL compiler is mature, and the driver keeps an on-disk cache.
  - The macOS GL path is GL 4.1, which is old and layered over Metal on Apple Silicon (unverified).
  - Packs remove whole features there. Complementary forces `COLORED_LIGHTING 0` and turns off its custom-image (voxel light) path under `#ifdef MC_OS_MAC` (`shaders.properties:72`, `lib/common.glsl:33`). [inference] The likely reason is that GL 4.1 lacks image load/store.
  - Its `lib/util/commonFunctions.glsl` opens with "Do these via macro as Apple otherwise complains".
  - I found no Mac-specific code in Bliss or Photon.

## 2. Sodium chunk shaders

- One source file (`sodium:blocks/block_layer_opaque`) is used for every terrain pass. Each pass is compiled lazily, on first use, and kept in a map per `TerrainRenderPass`.
- Per-pass differences are **defines**:
  - `ALPHA_CUTOUT 0.5` for cutout and `0.01` for translucent.
  - `USE_SPHERICAL_FOG` as a global option, which clears and rebuilds all programs when it changes.
- Blend state differs per pass (`ShaderChunkRenderer.java`, https://github.com/CaffeineMC/sodium/blob/dev/common/src/main/java/net/caffeinemc/mods/sodium/client/render/chunk/ShaderChunkRenderer.java).
- I found no published compile-time notes. The design simply keeps the terrain shader tiny, so there is little variant explosion to manage.

## 3. Dolphin ubershaders (2017) and later

- **The problem:** every new GPU state configuration needed a new shader, which caused a stall of frames or even over a second. Pre-generating every shader was impossible (about 5.6x10^511 configurations), prediction was unreliable, and async compile with *skipped draws* caused missing objects, so it was not merged.
- **The fix:** a few huge "ubershaders" that *interpret* the configuration from uniforms, compiled at game start.
- **Modes:**
  - **Exclusive:** always use the ubershader. No stalls, but a heavy GPU cost; Intel iGPUs reached about 50% speed at 1x resolution.
  - **Hybrid:** draw with the ubershader at once, compile the specialized shader on background threads, and switch when it is ready. Hybrid was expected to be the most popular mode.
- **Driver notes:** macOS's GL 4.1 was too slow for ubershaders and had no shader cache. Without a driver cache the ubershaders recompile on every launch.
- Sources: https://dolphin-emu.org/blog/2017/07/30/ubershaders/ (returned 403 to my fetch; I read the full translation at https://habr.com/en/post/334868 instead) and https://www.pcgamer.com/the-dolphin-emulator-developers-spent-two-years-fixing-a-nearly-impossible-to-solve-stuttering-problem.
- **Later:**
  - Dolphin's native Metal backend (2022) beat its MoltenVK path (https://dolphin-emu.org/blog/6I).
  - An in-development note in the Metal PR said ubershader performance on Metal "could be terrible" (https://github.com/dolphin-emu/dolphin/pull/6385). Flag: that is a WIP comment, not a final measurement.
  - "Compile shaders before starting" exists, but users still report first-minutes stutter with it on (https://forums.dolphin-emu.org/Thread-is-it-normal-to-stutter-even-with-ubershaders-compile-before-startup?pid=526826).

## 4. General engine practice on variant explosion

**Godot 4.4 ubershaders.** PR #90400, "Ubershaders and pipeline pre-compilation", by DarioSamo, merged 2024-10-03, shipped in 4.4 (https://github.com/godotengine/godot/pull/90400).
- Godot specializes pipelines with Vulkan **specialization constants**. The ubershader is the *same shader*, except that "specialization constants are pulled from push constants instead". It can therefore draw at once while the specialized pipeline is built in the background.
- Specialized pipelines are built from SPIR-V without recompiling text, so they are "much faster" to generate.
- The flow:
  1. Request the specialized pipeline from a hash cache.
  2. On a miss, start a background compile.
  3. Meanwhile, draw with the ubershader pipeline, which was compiled at load time.
- Ubershader pipelines are precompiled at **mesh load**, which can run on a background thread, and at **surface-cache build** (scene setup).
- Four monitors count compiles by source: MESH, SURFACE, DRAW (stutter; "shouldn't happen" with ubershaders) and SPECIALIZATION (background, no stutter).
- **Costs:** one extra shader variant, longer load times, more memory.
- **Testing rule:** disable the engine pipeline cache and delete the driver cache (for example `%LocalAppData%/NVIDIA/GLCache`) before measuring.
- The docs call this mitigation, not elimination. Changing MSAA, shadow modes and similar features during play still stutters (https://docs.godotengine.org/en/4.4/tutorials/performance/pipeline_compilations.html).
- Only Forward+ and Mobile get it; the Compatibility renderer on GL does not.

**Unity.**
- `shader_feature` variants are stripped when no material uses them; `multi_compile` variants are always built. Use `_local` keywords to stay under the keyword limits (https://docs.unity3d.com/2021.1/Documentation/Manual/SL-MultipleProgramVariants.html, https://docs.unity3d.com/Manual/shader-variant-stripping.html).
- On dynamic branching, the GPU must "allocate register space for the worst case". Uniform branches with similar workloads have a small impact (https://docs.unity3d.com/2021.3/Documentation/Manual/shader-branching.html).

**Unreal.**
- `ShouldCompilePermutation` lets each shader class veto permutations (https://docs.unrealengine.com/4.27/en-US/API/Runtime/RenderCore/FShader/ShouldCompilePermutation/index.html).
- The project-level "Shader Permutation Reduction" settings cut permutations by up to about 50% (https://tomlooman.com/unreal-engine-optimize-shader-compile-time/).

**Uber shader versus specialized variants.**
- Arm's Solid Pixel: branches "are pretty inexpensive", uniform ones best. Uber shaders "tend to have higher register usage", which lowers occupancy. Specialization still "give[s] you the best results" in GPU time (https://solidpixel.github.io/branches_in_shaders).
- id Tech 7 (Doom Eternal) is fully forward-rendered with "few uber shaders variations" (https://advances.realtimerendering.com/s2020/RenderingDoomEternal.pdf).
- An anecdote of 1-4% gain from removing uniform branches (https://gamedev.net/forums/topic/715362-why-shader-permutation/5460704/).
- I did not find a published Activision measurement.

**wgpu specifics (our stack, wgpu 30).**
- WGSL `override` constants are **not** specialization constants on Metal. `wgpu-hal` calls `naga::back::pipeline_constants::process_overrides` and then generates MSL text (`wgpu-hal-30.0.2/src/metal/device.rs:173`).
- So each override value set is a full Metal compile, the same cost as our text flips.
- [inference] On Vulkan, naga also substitutes the overrides before SPIR-V, so neither backend gets a cheaper specialization.

## 5. What makes shader compiles slow (source level)

- **Forced or heavy inlining of a big call tree.** Blender Cycles forced inlining on Apple GPUs for about 1.1x render speed. It caused "very long compile times that make it seems like Blender has stopped working": kernel load time went from 20 s to **6 min 45 s**, issue #100102.
  - Blender reverted to compiler heuristics (commit e11c899e, https://github.com/blender/blender/commit/e11c899e715b01f65b0a3b9b99cd69cf460209b1).
  - A later tweak got 2-3% back "with no notable compilation slowdown" (commit 2b88ee50).
  - **GPU compilers inline every call**, so a costly function called at N sites becomes N copies. An Apple-forums path tracer with shared inline headers also takes "multiple minutes" (https://developer.apple.com/forums/thread/778669).
- **Loop unrolling of fixed-count loops.** Apple's WWDC22 talk: the compiler unrolls "as many as all the iterations of a loop that has fixed bounds". When that "create[s] a very large program, the compiler also has to spend a lot more time compiling it" (https://developer.apple.com/videos/play/wwdc2022/10102/).
  - A WebGL report describes a loop taking more than 10 s to compile, with no unroll control (https://www.khronos.org/webgl/public-mailing-list/public_webgl/1706/msg00012.php).
  - Forum advice holds that full unrolling needs a compile-time-constant bound, so a uniform bound avoids it (https://discourse.panda3d.org/t/glsl-and-loops/28528, https://github.com/caffeineviking/vkhr/issues/22). This is anecdotal, and drivers may still partially unroll.
  - WGSL has no unroll or loop attribute.
- **Metal "optimize for size".** `MTLCompileOptions.optimizationLevel = .size` (macOS 13+) "limits size-expanding transformations, such as inlining and loop unrolling".
  - Its stated purpose is a smaller binary and "the compile time shorter". It is "most likely to have benefit for large programs with deep call paths and loops".
  - Blender measured setup (including pipeline compile) up to 1.4x faster on Apple Silicon, with renders 0-4% slower (WWDC22, above).
  - **wgpu-hal 30 does not set it.** It only sets the language version and `preserveInvariance` (`metal/device.rs:272-283`), so a small wgpu-hal patch is required.
- **The translation chain on Mac.**
  - MoltenVK's VkPipelineCache stores only the translated MSL source, not compiled binaries or pipeline state. A pipeline variant that only changed blend state cost about 15 ms on MoltenVK, versus about 0.01 ms elsewhere (https://github.com/KhronosGroup/MoltenVK/discussions/1789).
  - Naga's MSL translation was about 4-5x faster than SPIRV-Cross: Dota 2 setup took 1.29 s versus 7 s (https://gfx-rs.github.io/2021/05/09/dota2-msl-compilation.html).
  - Metal's `newLibraryWithSource` (a clang/LLVM-based compiler) dominates for big shaders. [inference] I found no direct measurement of this.
- **Compiler backends:** ACO roughly halved RADV compile time versus LLVM (https://lpc.events/event/5/contributions/334/). This shows how much the backend matters, but it is not something we control.
- **Not found:** published numbers for "large private arrays" or "many textures sampled in loops". Treat those as plausible but unmeasured. [inference] Large private arrays become stack/scratch memory or are fully scalarized after unrolling, and both blow up code size.

## 6. Compile order and when

- **Precompile during loading, not at draw.**
  - Godot compiles at mesh load or scene setup, on background threads, and shows a loading screen (PR #90400).
  - Dolphin offers "compile before starting".
  - Apple ships offline binary archives (`metal-tt`) so on-device compiles disappear. Metal also caches pipelines after the first compile, and archives are upgraded in the background after an OS update (https://developer.apple.com/videos/play/wwdc2023/10124/). wgpu does not expose binary archives, and its Metal `create_pipeline_cache` is a no-op (`metal/device.rs:1908`).
  - On Vulkan, wgpu passes a `VkPipelineCache` through (`vulkan/device.rs:2164`), so a persisted `wgpu::PipelineCache` plus the NVIDIA driver cache can make second launches cheap.
- **Draw a fallback until the real pipeline is ready.**
  - Dolphin hybrid uses the ubershader. Godot uses the push-constant ubershader.
  - Dolphin's experience: skipping draws is visibly wrong. A *plain but complete* fallback is the accepted answer.
- **Parallelism:** Iris asks the driver for 10 compiler threads. MoltenVK supports parallel shader compilation, though one user saw low utilization (discussion #1789 above).
- **Priority:** Godot's split (load-time ubershader first, specializations later, counted separately) is in effect a two-level priority queue. I found no published priority-queue design beyond that.

## Ranked ideas for one giant world shader plus a few variants (calm, dry, traced)

Ranked by gain against risk to the picture. "Same picture" means the same math, only restructured.

1. **Measure per stage before changing anything.** Time three things separately:
   - naga WGSL to MSL or SPIR-V;
   - `xcrun metal` on the dumped MSL at `-O` and at `-Os`;
   - Vulkan pipeline creation with the driver cache cleared.

   This tells us whether the time goes to inlining/unrolling or to translation. *Gain:* direction. *Risk:* none.
2. **One call site per costly function.** Restructure so that shadow PCF, noise and the cloud or haze march are each *called once*, with results reused or a loop over cases, instead of N inlined copies. Cycles shows inlining alone can turn 20 s into 6+ minutes. *Gain:* potentially large, roughly proportional to the duplicate count. *Risk:* none if the math is identical. Possible LSB differences only if operation order changes; check with a pixel-diff look.
3. **Stop full unrolling of big fixed-count loops** (volumetric/cloud march steps, PCF taps). Feed the count from a uniform, or a value the compiler cannot prove constant. *Gain:* large where march bodies are big. *Risk:* none to the picture; a possible small GPU-time cost from lost unrolling. Bench on the 5090.
4. **Move clouds, haze and volumetrics out of the per-material world fragment shader into fullscreen passes,** as Bliss and Complementary do. The opaque world shader then carries only material and lighting work, and each heavy effect compiles once. *Gain:* large, since every world variant shrinks. *Risk:* medium. Composition order, translucency (water needs a forward path or its own pass) and depth-dependent effects must match. Needs side-by-side looks.
5. **Metal `optimizationLevel = .size`** through a small patch to wgpu-hal's `MTLCompileOptions`. Apple says it targets exactly this case: large programs, deep calls, loops. *Gain:* uncertain, plausibly 1.x-several times on Mac compile. *Risk:* no change to the picture (same semantics; fast-math unchanged); runtime perf -0 to 4% per Blender. It is an engine-dependency patch, so it needs an ENGINE_CHANGES line.
6. **Variants as uniform branches, not text-flipped consts** (Dolphin hybrid or Godot-style).
   - Compile one ubershader pipeline where calm, dry and traced are uniforms.
   - Draw with it at once, compile the const-specialized pipeline behind, and swap it in when ready.
   - *Gain:* only one pipeline gates the first frame; the variant count stops multiplying the wait.
   - *Risk:* the picture is identical (same code paths). GPU cost is register pressure at the worst-case branch, and the ubershader compile itself may be *slower* than one variant. Measure. WGSL `override` does not help, because it is substituted at compile time.
7. **Persist caches.** Create and persist a `wgpu::PipelineCache` on Vulkan (`get_data` on exit, feed it back at start) on top of the NVIDIA driver cache. On Mac, rely on Metal's system cache: it hits only for identical MSL and state, so keep generated MSL deterministic. *Gain:* second-launch compile near zero. *Risk:* none.
8. **Order and fallback** (partly done already on `mac-menu`: "compiles behind", the plain look until the swap).
   - Start the pack compile at the title screen.
   - Order the queue: the opaque world pipeline for the current variant first, then shadow/depth, then water, then the other variants.
   - Keep compile threads parallel.
   - *Gain:* perceived wait. *Risk:* none.
9. **Compile only reachable variants,** in the spirit of Unity's `shader_feature` and Unreal's `ShouldCompilePermutation`. For example, skip "dry" until the biome or weather can need it, and skip "traced" unless the setting is on. Compile lazily behind the fallback. *Gain:* proportional to the variants skipped. *Risk:* none to the picture; a brief plain fallback on the first switch.
10. **Per-pass thin shaders** (Sodium, Photon). The shadow, depth and cutout passes get only what they need, with features removed by `#ifdef`-style consts, never the full look. *Gain:* small to medium. *Risk:* none.

**Uncertainties.**
- No source gives minutes-per-pipeline numbers for a WGSL to Metal shader like ours.
- The GL-versus-Metal speed explanation is partly inference.
- I could not fetch the Dolphin blog directly (403) or the Blender issue page; I used a translation and the commit messages instead.
- I did not verify Iris's macOS support status.
