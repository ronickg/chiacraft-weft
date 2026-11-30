# Vulkan pipeline compile time: caches, libraries, shipped practice (research, 2026-11-29)

Context: ~22 big graphics pipelines from one WGSL world shader (naga -> SPIR-V), 78-205 s each on an
RTX 5090 (355 s total cold), 15+ min on M3 Max via MoltenVK. Variants: plain, calm, calm+dry (const
bools flipped by text), traced (ray query). Goal: less compile time, choose when, no visual change.

Legend: **[src]** = stated by the cited source; **[inf]** = my inference; **[unc]** = uncertain / sources conflict.

---

## 1. Vulkan pipeline caches

**What is in the blob.** Header (length, version, vendorID, deviceID, 16-byte pipelineCacheUUID) then
GPU microcode plus driver-defined data; some drivers parse a structured stream, others memcpy raw
internal structs, so a driver update can break stored data [src: Roblox, https://about.roblox.com/newsroom/2021/02/creating-a-robust-pipeline-cache-with-vulkan;
zeux, https://zeux.io/2019/07/17/serializing-pipeline-cache/]. No public per-vendor description of
contents was found for NVIDIA/AMD/Intel proprietary drivers [unc]. Mesa drivers (RADV etc.) use a
common runtime cache (`vk_pipeline_cache.c`) storing compiled shader binaries keyed by hash
[src: https://fuchsia.googlesource.com/third_party/mesa/+/main/src/vulkan/runtime/vk_pipeline_cache.c].
MoltenVK's VkPipelineCache stores only the SPIR-V->MSL translated source, NOT compiled Metal binaries or
pipeline state; Metal binary archives are not used yet (MoltenVK issue #1765)
[src: https://github.com/KhronosGroup/MoltenVK/discussions/1789; https://raw.githubusercontent.com/KhronosGroup/MoltenVK/main/Docs/MoltenVK_Runtime_UserGuide.md].
So on Mac the app cache only skips SPIRV-Cross; the Metal compile itself relies on Apple's system
Metal shader cache [src: https://developer.apple.com/wwdc20/10615].

**Header validation / driver bugs.** Older drivers do not check the UUID (stale blob can crash
`vkCreatePipelineCache`); some newer drivers keep the same UUID across binary-incompatible builds (one
major vendor shares a UUID between 32- and 64-bit drivers); some fail on non-NULL data with size 0;
some error instead of ignoring incompatible data [src: zeux; Roblox]. Recommended: own prefix header
(magic, size, 64-bit hash, vendorID, deviceID, driverVersion, sizeof(void*), UUID), validate before
handing to the driver, write tmp + rename, fall back to an empty cache if the driver rejects it [src: zeux].

**VK_KHR_pipeline_binary** (Vulkan 1.3.294, Aug 2024) lets the app bypass VkPipelineCache: get a
per-pipeline key (`vkGetPipelineKeyKHR`, up to 32 bytes, computable from create-info *before* creating),
capture binaries with `VK_PIPELINE_CREATE_2_CAPTURE_DATA_BIT_KHR`, store them yourself (LRU, dedup by
binary key), recreate pipelines without SPIR-V; a global key tells you when all stored binaries are
stale. With `pipelineBinaryInternalCache` you can ask the driver's own cache for a binary and get
`VK_PIPELINE_BINARY_MISSING_KHR` on a miss [src: https://docs.vulkan.org/features/latest/features/proposals/VK_KHR_pipeline_binary.html;
https://www.phoronix.com/news/Vulkan-1.3.294].
Support: RADV first [src: Phoronix above]; ANV and NVK in Mesa 26.0
[src: https://en.gamegpu.com/news/zhelezo/intel-i-nvidia-vklyuchili-podderzhku-ruchnogo-keshirovaniya-graficheskikh-pajplajnov-v-vulkan-drajverakh-mesa-26-0];
AMD Adrenalin lists it (25.5.1) [src: https://www.geeks3d.com/20250508/amd-radeon-adrenalin-25-5-1-graphics-driver].
gpuinfo device coverage: Windows 53.8 %, Linux 71.5 %, macOS 0 %
[src: https://vulkan.gpuinfo.org/displayextensiondetail.php?extension=VK_KHR_pipeline_binary].
NVIDIA proprietary: no release note found; the 53.8 % Windows coverage suggests NVIDIA ships it but I
could not confirm per vendor [unc] — check `vulkaninfo` on the 5090.

**Per-thread caches + merge.** Spec: merge is implementation-defined, should prune duplicates; dst cache
needs external sync unless created with the internally-synchronized-merge flag
[src: https://docs.vulkan.org/refpages/latest/refpages/source/vkMergePipelineCaches.html]. Common pattern:
one cache per compile thread, merge at the end [src: Vulkan Cookbook,
https://packtpub.com/en-gb/product/vulkan-cookbook-9781786468154/chapter/graphics-and-compute-pipelines-8/section/merging-multiple-pipeline-cache-objects-ch08lvl1sec54].
Godot kept caches separate because `vkGetPipelineCacheData` on one thread races with creation on
another [src: https://github.com/godotengine/godot/pull/80296]. AMD: "Compiling pipelines using the
same shaders simultaneously may result in serialization by lock contention" and "share a single PSO
cache to maximize the hit rate" [src: https://gpuopen.com/performance/]. Steam merges NVIDIA per-thread
cache files after Fossilize replay [src: https://gamingonlinux.com/2020/05/valve-improve-linux-vulkan-shader-pre-caching].

**FAIL_ON_PIPELINE_COMPILE_REQUIRED** (VK_EXT_pipeline_creation_cache_control, core in 1.3): if the
pipeline can't be made without compiling, the call returns `VK_PIPELINE_COMPILE_REQUIRED` (a *success*
code since rev 3) and VK_NULL_HANDLE [src: https://docs.vulkan.org/refpages/latest/refpages/source/VK_EXT_pipeline_creation_cache_control.html;
https://android.googlesource.com/platform/hardware/google/gfxstream/+/7853faae%5E%21/]. This is the
standard "is it cached?" probe: try with the flag at startup, on COMPILE_REQUIRED queue a real compile
in the background. Coverage: Windows 92 %, Linux 97.7 %, macOS 100 % (MoltenVK lists it)
[src: https://vulkan.gpuinfo.org/listextensions.php; MoltenVK user guide]. Whether a driver counts its
*implicit* disk cache as a hit is driver-dependent [unc]; VK_EXT_pipeline_creation_feedback reports hit
flags, and ANV stopped counting the internal default cache as an app-cache hit
[src: https://gitlab.freedesktop.org/mesa/mesa/-/merge_requests/627].

## 2. NVIDIA driver shader disk cache

- **Linux**: `$XDG_CACHE_HOME/nvidia/GLCache/` or `~/.cache/nvidia/GLCache/`; env vars
  `__GL_SHADER_DISK_CACHE`, `__GL_SHADER_DISK_CACHE_PATH`, `__GL_SHADER_DISK_CACHE_SIZE`; running later
  without the SIZE override reverts to default and "the cache may be wiped" if over it
  [src: https://download.nvidia.com/XFree86/Linux-x86_64/565.77/README/openglenvvariables.html].
  The README documents them under OpenGL; DXVK's release notes and user reports confirm they govern the
  Vulkan cache too, plus `__GL_SHADER_DISK_CACHE_SKIP_CLEANUP=1` [src: https://github.com/doitsujin/dxvk/releases/tag/v2.0;
  https://forums.developer.nvidia.com/t/pre-compiled-shader-cache-cleaned-by-nvidia-driver-causing-stutter-when-launching-vulkan-apps/336196].
  Default limit ~1 GB (raised from 128 MB in r460; old `.nv/` paths keep 128 MB)
  [src: same NVIDIA thread; https://forums.developer.nvidia.com/t/opengl-shader-disk-cache-max-size-garbage-collection/60056].
- **Windows**: `%LOCALAPPDATA%\NVIDIA\DXCache` and `GLCache` (Vulkan/GL); newer drivers also
  `%LOCALAPPDATA%Low\NVIDIA\PerDriverVersion\DXCache`
  [src: https://github.com/Kkthnx/NvidiaShaderCleanup; https://forums.developer.nvidia.com/t/dxcache-issues-file-path/283472] (third-party, consistent).
  Control Panel / NVIDIA app "Shader Cache Size" (since r495/496): Disabled, 128 MB ... 1/5/10/100 GB,
  Driver Default, Unlimited [src: https://steamcommunity.com/discussions/forum/11/5406000785150410900/;
  https://forums.developer.nvidia.com/t/driver-bug-new-setting-shader-cache-size-is-not-respected-in-496-13/192302].
  Default size: one secondary source says "Driver Default (currently 16GB)"
  [src: https://techfuelhq.com/gaming/shader-cache-size-nvidia-2026/]; others guess 4 GB/10 GB [unc].
- **Eviction**: driver deletes older entries when near the limit [src: Steam/NVIDIA threads above];
  users see whole caches wiped at startup once over the limit, forcing 15+ min recompiles (Overwatch 2,
  driver 610.43.03) [src: NVIDIA thread 336196]. A single 100+ s pipeline is small on disk (MBs) so
  it won't exceed the limit by itself, but it can be LRU-evicted by other games [inf].
- **Invalidation**: driver update (per-driver-version folders on Windows; Godot: "This cache is usually
  deleted when the driver is updated") [src: https://docs.godotengine.org/en/4.5/tutorials/performance/pipeline_compilations.html].
  Exe-path keying: no authoritative source found [unc]. Implication: never rely on the driver cache
  alone; keep your own VkPipelineCache/pipeline-binary file keyed by driverVersion+UUID [inf].

## 3. Graphics pipeline library (GPL), fast link, shader objects

**GPL** splits a PSO into 4 libraries: vertex-input interface (no code), pre-rasterization shaders
(VS + viewport/raster state), fragment shader (FS + depth/stencil), fragment-output interface
(blend/MSAA/formats). With dynamic state + dynamic rendering the shader libraries need only SPIR-V +
layout, so shader-bearing parts compile early and are reused across pairings; final link is fast
(no cross-stage opt) or LTO (`LINK_TIME_OPTIMIZATION`, needs libraries built with
`RETAIN_LINK_TIME_OPTIMIZATION_INFO`). Source 2: fast-link at draw, compile the LTO pipeline on a
background thread and swap it in; uses `INDEPENDENT_SETS` layouts
[src: https://www.khronos.org/blog/reducing-draw-time-hitching-with-vk-ext-graphics-pipeline-library].
So **yes**: one compiled fragment library can be linked with several vertex libraries and several
blend/output states, and one pre-raster library with several depth states only if depth state is
dynamic or in the FS library (depth/stencil lives in the FS part) [src: same; inf for the depth detail].
Fast-link cost: NVIDIA ~0.002-0.004 ms, RADV ~0.002 ms, ANV ~0.003 ms per link
[src: https://www.supergoodcode.com/fastlink].
**DXVK 2.0** compiles shaders as GPL libraries when the game loads D3D shaders, replacing its state
cache (removed in 2.7); originally NVIDIA 520.56.06+ only
[src: https://github.com/doitsujin/dxvk/releases/tag/v2.0; https://github.com/doitsujin/dxvk/releases/tag/v2.7].
Support: Windows 72 %, Linux 90 %, macOS 22.7 % device coverage [src: gpuinfo listextensions];
AMD Adrenalin and AMDVLK 2024.Q1.2 [src: https://www.amd.com/en/support/kb/release-notes/rn-rad-win-vulkan;
https://Phoronix.com/news/AMDVLK-2024.Q1.2]; NVK [src: https://phoronix.com/news/NVK-ESO-GPL-Support].
**MoltenVK does not list GPL, shader_object or pipeline_binary** [src: MoltenVK user guide]; the 22.7 %
macOS coverage is probably KosmicKrisp (Mesa on Metal 4, macOS 26+, Vulkan 1.4 conformant,
https://docs.mesa3d.org/drivers/kosmickrisp.html) [unc].
**Key caveat for us [inf]:** GPL saves time when the *same* shader stage is paired with many states.
Our cost is ~22 *different* huge FS/VS compiles; GPL only helps if several of the 22 pipelines share
identical stage code that differs only in blend/depth/format/vertex-input. With LTO wanted for
no-visual/perf change, the optimized compile still happens (in background). The fast-linked
non-LTO version may run slower on the GPU (no cross-stage DCE of unused varyings) but renders the same.

**VK_EXT_shader_object** (Mar 2023): single-stage `VkShaderEXT`, all state dynamic, no pipelines
[src: https://docs.vulkan.org/features/latest/features/proposals/VK_EXT_shader_object.html]. NVIDIA
shipped it (beta first) [src: https://wccftech.com/khronos-group-unveils-new-open-ended-vulkan-extension-to-eliminate-the-need-for-pipelines/];
NVK yes; AMD proprietary status not found [unc]; coverage Windows 57.6 %, Linux 82 % [src: gpuinfo].
Compile implication [inf]: each stage compiled once, independent of state, but no cross-stage
optimization and the driver may still specialize internally at draw time; it does not shrink a
200 s single-stage compile.

## 4. Specialization constants vs composed variants

- Spec constants are applied at pipeline creation; the driver then runs its full backend on the
  specialized module, so each distinct value set is a separate compile and a separate cache entry
  [src: https://web.engr.oregonstate.edu/~mjb/vulkan/Handouts/SpecializationConstants.1pp.pdf;
  SwiftShader cache keyed by spec values https://swiftshader.googlesource.com/SwiftShader/+/ce9f17f5c0c9a08ec8f7b832ded2c2f5625750e1].
- DCE equivalence: "Use compile-time specialization constants for all control flow, this allows
  compilation to completely remove unused code blocks and statically unroll loops"
  [src: https://docs.vulkan.org/samples/latest/samples/performance/specialization_constants/README.html].
  NVIDIA: spec constants "may cause a possible decrease in the number of instructions and registers"
  and can replace offline permutations to ship less bytecode [src: https://developer.nvidia.com/blog/vulkan-dos-donts].
  So a spec-const bool gives the same final code as a text-replaced const [inf, high confidence].
- Savings: only SPIR-V size and front-end parse/translate (naga, SPIRV-Cross on Mac) — negligible
  next to a 100 s backend compile [inf]. Limitation: spec constants can't change shader interfaces
  [src: https://developer.arm.com/community/arm-community-blogs/b/mobile-graphics-and-gaming-blog/posts/vulkan-best-practice-frequently-asked-questions-part-2].
  naga's WGSL `override` maps to spec constants (worth checking naga version) [unc].
- Godot 4.4+: "ubershader" = same shader where spec-constant-controlled features are read from
  uniforms, compiled at load; specialized pipelines compiled in background and swapped in
  [src: Godot docs above]. That swap changes perf, not visuals.

## 5. Shipped practice (when they compile)

| Who | What | When |
|---|---|---|
| Steam pre-caching (Fossilize) | Captures pipeline state (`.foz`, deflated JSON + SPIR-V), Steam distributes it, `fossilize-replay` recreates pipelines to warm the driver cache; Vulkan/GL only | at download/install, background, 1/4 of cores [src: https://github.com/ValveSoftware/Fossilize; https://gamingonlinux.com/2020/05/valve-improve-linux-vulkan-shader-pre-caching; https://www.computerbase.de/2017-12/steam-shader-pre-caching/] |
| DXVK | GPL libraries at D3D shader load; state cache only for non-GPL pipelines; removed in 2.7 | load screens/menus [src: DXVK 2.0/2.7 notes] |
| Unreal 5.3+ PSO precaching | Collects all possible PSOs at asset load, compiles async; bundled PSO cache (recorded playthrough) optional complement, was best practice up to 5.2 | load / background; bundled at first launch [src: https://dev.epicgames.com/documentation/en-us/unreal-engine/pso-precaching-for-unreal-engine; https://www.unrealengine.com/en-US/tech-blog/game-engines-and-shader-stuttering-unreal-engines-solution-to-the-problem; https://dev.epicgames.com/documentation/en-us/unreal-engine/creating-bundled-pso-caches-for-android-in-unreal-engine] |
| Unity 6 GraphicsStateCollection | Trace PSOs in dev builds to `.graphicsstate`, `WarmUp`/`WarmUpProgressively` (sync or async job) | loading [src: https://docs.unity3d.com/Manual/shader-pso-trace.html; https://discussions.unity.com/t/prevent-shader-compilation-stutters-with-pso-tracing-in-unity-6/951031] |
| Source 2 | GPL fast-link at draw, LTO in background, swap | material load + background [src: Khronos GPL blog] |
| Dolphin | Hybrid ubershaders: general ubershader used while the specialized shader compiles in background | runtime background [src: https://www.pcgamer.com/the-dolphin-emulator-developers-spent-two-years-fixing-a-nearly-impossible-to-solve-stuttering-problem] |
| yuzu | Async shaders (skip draw until ready), parallel builds on N-1 threads, pipeline keys cached to disk and rebuilt at boot | boot + runtime [src: https://yuzu-mirror.github.io/entry/yuzu-hades] |
| Horizon FW (Nixxes) | "Compiling shaders" step at first boot, much of it in main menu | title/menu [src: https://www.sportskeeda.com/gaming-tech/horizon-forbidden-west-pc-optimization-guide-best-settings-optimal-performance; user reports, unc] |
| Doom Eternal / id Tech 7 | Vulkan-only, bindless; I found **no source** for the commonly repeated "few hundred pipelines, all compiled at load" | [unc] [src: https://80.lv/articles/using-id-tech-7-doom-eternal-analysis] |
| Call of Duty | "Shader optimization/installing" at first boot/menu is widely observed; no primary source fetched | [unc] |

NVIDIA and AMD both say: compile on worker threads, never JIT, start with generic shaders and add
specializations later; NVIDIA adds idle thread priority unless urgent
[src: https://developer.nvidia.com/blog/advanced-api-performance-pipeline-state-objects; https://gpuopen.com/performance/].

## 6. Why one shader takes 100-200 s on NVIDIA (what is known)

- No NVIDIA document on *compile-time* causes was found. Published shader guidance is about runtime:
  "Keep the register use to a minimum ... may force the driver to spill registers to memory"
  [src: https://developer.nvidia.com/blog/advanced-api-performance-shaders].
- Evidence from others: loop unrolling is the usual compile-time blowup (Blender EEVEE: disabling
  unrolling "can heavily improve compile times" but may hurt render speed; NVIDIA drivers ~3x slower
  on their shaders) [src: https://projects.blender.org/blender/blender/issues/120100 via search
  snippet]; large loops slow in vkd3d [src: https://bugs.freedesktop.org/show_bug.cgi?id=106246];
  NVIDIA compiler "duplicating a lot of code when taking branches" and huge memory use
  [src: https://forums.developer.nvidia.com/t/nvidia-shader-compiler-consumes-too-much-memory/43001;
  https://forums.developer.nvidia.com/t/nvidia-vulkan-driver-use-6-2gb-ram-and-crash-on-compiling-simple-shader-driver-bug/277851];
  long compile with large SSBO arrays [src: https://forums.developer.nvidia.com/t/long-compute-shader-compile-link-time-with-large-ssbo-size/75081].
- SPIR-V `DontUnroll` loop control exists and "should be respected", but drivers may ignore it
  [src: https://registry.khronos.org/SPIR-V/papers/WhitePaper.html]; whether naga emits it and NVIDIA
  honors it: not found [unc].
- Likely factors [inf]: everything inlined into one entry point (naga/SPIR-V callers usually inline
  anyway), constant-trip loops the driver fully unrolls (march/shadow/cloud loops), function-local
  arrays indexed dynamically (go to local memory and block optimization), ray-query loops in a fragment
  shader, and naga's bounds-check/zero-init code. Measure: bisect by feature with spec-const/const
  switches and time `vkCreateGraphicsPipelines` per variant.

## Ranked: what applies to this game

1. **Persist our own VkPipelineCache (or VK_KHR_pipeline_binary where present) keyed by
   vendor/device/driverVersion/UUID + shader hash, with a validated header.** Warm-start cost drops
   from 355 s to load-from-cache (typically < 1 s for 22 pipelines) on every launch after the first
   per driver; immune to NVIDIA LRU eviction. Highest gain, no visual change. On Mac (MoltenVK) it only
   saves SPIRV-Cross; Metal's own cache does the rest [src §1].
2. **Choose when: compile in background worker threads at title/menu, probe with
   FAIL_ON_PIPELINE_COMPILE_REQUIRED, one cache per thread then merge, idle priority.** Cold cost the
   same CPU-wise but parallel (22 pipelines over N cores ≈ longest single pipeline, ~205 s on 5090 if
   cores ≥ 22 and the driver does not serialize — AMD warns of lock contention when the same shader
   compiles concurrently [unc for NVIDIA]). Hides compile behind menus like HFW/UE5/Unity.
3. **Order by need + a cheap fallback while the rest compiles** (Dolphin/Godot/Source 2 pattern):
   show the plain variant first, swap in calm/dry/traced as they finish. No visual change once all are
   done; a transient different look while compiling would violate "no visual change", so only use it
   if the fallback is pixel-identical (e.g. the same shader, slower) [inf].
4. **Cut the per-pipeline compile itself** by finding the expensive feature (bisect per §6): bounding
   or de-unrolling loops, removing dynamically indexed local arrays, splitting the uber-entry into
   shared vs per-variant code. Potentially 2-10x per pipeline, but must be verified for identical
   output and GPU time [inf, unc magnitude].
5. **Deduplicate pipelines**: if several of the 22 share identical stage code and differ only in
   blend/depth/format/topology, make that state dynamic (extended_dynamic_state 1-3) so they collapse
   into fewer compiles; or use GPL to compile each distinct stage once and fast-link. Gain = fraction
   of duplicated stage compiles; zero if all 22 are distinct code [inf].
6. **Spec constants instead of text replacement**: same final code, same compile count, tiny savings
   (smaller SPIR-V, one module); helps maintainability and lets GPL/ubershader-style fallback reuse one
   module. Low gain [src §4].
7. **Mac**: MoltenVK has no GPL/pipeline_binary and caches only MSL; options are background compile +
   our cache file + relying on Metal's system cache; KosmicKrisp (macOS 26+, Metal 4) exposes more
   (GPL/shader-object coverage on macOS likely from it [unc]) and may be worth a test run.
8. **Steam pre-caching/Fossilize**: only if shipped on Steam; warms the driver cache at download time,
   Vulkan-only. Medium gain for players, none for dev.
