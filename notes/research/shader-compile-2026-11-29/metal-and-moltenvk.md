# Metal / MoltenVK shader compile: caching and when to compile (research, 2026-11-29)

Source read: MoltenVK `main` at `5189f8de` (2026-10-13, reports 1.4.3), abbreviated **M** =
`https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK`.
SPIRV-Cross is pinned to `aa217aeb` (`MoltenVK/ExternalRevisions/SPIRV-Cross_repo_revision`). Metal headers come from the local macOS 26.5 SDK.
Line numbers refer to those commits. 1.4.2 may differ by a few lines, but the logic is the same.
Tags: **[src]** = read in source, **[doc]** = vendor docs/talks, **[3p]** = third-party report, **[local]** = seen on this Mac, **[guess]** = inference.

## 1. What MoltenVK's VkPipelineCache holds

- **Only MSL source text, plus conversion metadata. No AIR, no GPU binary, and no `MTLRenderPipelineState`.** [src]
  - `writeData` serializes, per entry: shader-module key, `SPIRVToMSLConversionConfiguration`, conversion result info, and the (optionally compressed) MSL string ([M/GPUObjects/MVKPipeline.mm#L2622-L2662](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKPipeline.mm#L2622-L2662)).
  - The maintainer says the same: "It does not cache either the compiled MSL or the Metal pipeline state in binary form" ([discussion #1789](https://github.com/KhronosGroup/MoltenVK/discussions/1789)).
  - Binary-archive support is still the open issue [#1765](https://github.com/KhronosGroup/MoltenVK/issues/1765) (opened 2022). Nothing in the tree uses `MTLBinaryArchive` (grep finds no hits) [src].
- **A warm VkPipelineCache saves only SPIRV-Cross. The Metal compile runs again.** [src]
  - `readData` runs at `vkCreatePipelineCache`. For every entry it calls `addShaderLibrary` → `new MVKShaderLibrary(..., compressedMSL)` → `decompressMSL` + `compileLibrary` → `newLibraryWithSource` ([MVKPipeline.mm#L2666-L2740](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKPipeline.mm#L2666-L2740), [MVKShaderModule.mm#L213-L245](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L213-L245), [#L366-L376](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L366-L376)).
  - **Gotcha: loading cache data compiles every MSL entry in it eagerly, one after another, on the thread calling `vkCreatePipelineCache`.** That includes entries the app will never use.
  - It is fast only if Apple's system cache (section 2) still holds those libraries. Otherwise a big cache blob costs a full cold compile of every entry, serially.
  - This likely explains the weft note at `backends/vulkan/src/lib.rs:669-671`: "a Mac's 172 MB hung in vkCreatePipelineCache".
  - It also means `warm_batch` (`lib.rs:2364-2369`) creates one cache per thread from the same `seed`. On MoltenVK each such cache compiles the whole seed again (N threads = N× the seed's libraries), on the calling thread, before any worker starts. [src + guess about what it costs in weft]
- **Render pipeline state is never cached by MoltenVK.** `MVKRenderPipelineCompiler` always calls `newRenderPipelineStateWithDescriptor:completionHandler:` and sets no `binaryArchives` ([MVKPipeline.mm#L3028-L3043](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKPipeline.mm#L3028-L3043)). Back-end reuse therefore depends entirely on Apple's system cache. [src]
- **Cache key.**
  - Outer key: `MVKShaderModuleKey{codeSize, codeHash}`, the hash of the SPIR-V words ([MVKShaderModule.h#L217-L237](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.h#L217-L237), [MVKShaderModule.mm#L501-L546](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L501-L546)).
  - Inner key: a linear list matched by `SPIRVToMSLConversionConfiguration::matches`. That compares MSL options, the *used* shader inputs/outputs, the used resource bindings of that stage, dynamic-buffer descriptors and discrete descriptor sets ([SPIRVToMSLConverter.cpp#L191-L228](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVKShaderConverter/MoltenVKShaderConverter/SPIRVToMSLConverter.cpp#L191-L228)). [src]
  - Blob header check: vendorID, deviceID and `pipelineCacheUUID`. The UUID packs the MoltenVK **git revision** (else the version), OS major.minor, GPU family and the argument-buffer flag ([MVKDevice.mm#L3296-L3330](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKDevice.mm#L3296-L3330)). A patched MoltenVK built from a different commit, or a macOS point update, silently rejects the old blob. [src]
  - Compile options (fast math etc.) are not part of the key; they are reapplied when the cached MSL is compiled again. [src]
- **Is one MTLLibrary shared across VkShaderModules with the same SPIR-V?**
  - With a VkPipelineCache: yes, if the conversion config matches, because the key is the content hash, not the object ([MVKPipeline.mm#L2513-L2533](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKPipeline.mm#L2513-L2533)).
  - With `VK_NULL_HANDLE` as cache: no. Each `MVKShaderModule` has its own `_shaderLibraryCache` ([MVKShaderModule.mm#L396-L413](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L396-L413)).
  - Same fragment SPIR-V under a different pipeline layout or descriptor binding → a different config → separate MSL and separate compile. [src]
- **Locking (important for parallel warming).** [src]
  - `MVKPipelineCache::getShaderLibrary` holds `_shaderCacheLock` across lookup, SPIRV-Cross conversion **and the blocking Metal library compile** ([MVKPipeline.mm#L2500-L2510](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKPipeline.mm#L2500-L2510) → [MVKShaderModule.mm#L320-L342](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L320-L342)). So threads that share one VkPipelineCache compile MSL **one at a time**.
  - The lock is skipped only when the cache was created with `VK_PIPELINE_CACHE_CREATE_EXTERNALLY_SYNCHRONIZED_BIT` and `pipelineCreationCacheControl` is enabled ([#L3009-L3016](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKPipeline.mm#L3009-L3016)).
  - Without a cache, the lock is the per-module `_accessLock`, so different modules run in parallel.
  - Weft's per-thread caches avoid this lock, but pay for the eager seed compile above.
  - **Second serializer:** `MVKShaderLibrary::getMTLFunction` runs inside `@synchronized(mtlDevice)`, including the *blocking* function-constant specialization compile `newFunctionWithName:constantValues:` ([MVKShaderModule.mm#L113-L173](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L113-L173), [#L715-L730](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L715-L730)). While it holds that lock, other threads cannot even *dispatch* their compiles, because `newMTLLibrary` and pipeline-state creation also take `@synchronized(mtlDev)` ([#L563-L587](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L557-L590)). So if any shader uses specialization constants that become Metal function constants, those specializations serialize device-wide.
  - Some spec constants instead become macros, which recompile the whole MSL per variant ([#L80-L108](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L80-L108)). [src; whether weft uses spec constants: none found in `crates/` by grep]
- **Timeout:** `MVK_CONFIG_METAL_COMPILE_TIMEOUT` defaults to `INT64_MAX`, i.e. infinite ([MVKEnvironment.h#L139-L142](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/Utility/MVKEnvironment.h#L139-L142)). Compiles run on a GCD global queue while the caller waits on a condition variable ([MVKSync.mm#L442-L465](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKSync.mm#L442-L465)). [src]
- **Measuring:** `MVK_CONFIG_PERFORMANCE_TRACKING=1` with `MVK_CONFIG_ACTIVITY_PERFORMANCE_LOGGING_STYLE=2` logs `spirvToMSL`, `mslCompile`, `functionSpecialization` and `pipelineCompile` separately ([mvk_private_api.h#L277-L285](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/API/mvk_private_api.h#L277-L285)). That shows whether the 15 min is in the front end (MSL→AIR, `mslCompile`) or the back end (AIR→GPU, `pipelineCompile`), which decides what can help (see section 3).

## 2. Apple's system Metal shader cache

- **What Apple says.** [doc]
  - Metal keeps "a separate cache of pipeline states on behalf of each app that contains all compiled code; this cache is populated as compilation occurs" (`MTLBinaryArchive.h` header comment, macOS 26.5 SDK; [MTLBinaryArchive docs](https://developer.apple.com/documentation/metal/mtlbinaryarchive)).
  - WWDC20 10615 describes it as caching the back-end "Metal Function variants" for "future pipeline creation" ([WWDC20 10615](https://developer.apple.com/videos/play/wwdc2020/10615/)).
  - Apple documents no key, size or invalidation policy. Apple's own guidance for shipping titles is to use binary archives "even on the first run" and not to rely on pre-warming this cache.
- **Layout on this Mac** [local]: `$(getconf DARWIN_USER_CACHE_DIR)<bundle-id>/com.apple.metal/…`.
  - Processes **without a bundle id** share `$(getconf DARWIN_USER_CACHE_DIR)com.apple.metal/` (subfolders `16777235_419`, `32024`; their meaning is unknown).
  - It holds `libraries*.data/.list` (by name, front-end MSL→AIR results; [guess]) and `functions*.data/.list` (back-end GPU code).
  - Here `libraries.data` = **1.15 GB** and `functions.data` = **930 MB**, both written today. So the shared unbundled cache is **at its cap**: `./target/release/weft`, cargo tools, Python and other unbundled Metal users all evict one another.
  - `dev.chiacraft.launcher` has its own nearly empty dir. There is also `com.apple.metalfe/` (18 MB, with a `modules.timestamp`), likely the front end's header-module cache, not results [guess].
- **Cap and eviction** [3p]: in a 2026-11-18 comment on [#1765](https://github.com/KhronosGroup/MoltenVK/issues/1765), a developer building about 311k pipelines on an M4 Pro reported:
  - Each of `libraries.data`/`functions.data` is capped at **1 GiB** with oldest-first eviction.
  - `MTL_SHADER_CACHE_SIZE` is clamped to 0x40000000 (and `MTL_SHADER_CACHE_SIZE=0` disables the cache, which is useful for cold tests).
  - Treat this as a third-party reverse-engineered claim. It matches the ~1.1 GB files above.
- **Does it cover `newLibraryWithSource`?** Very likely yes for exact source+options repeats (the `libraries.data` files, and warm second starts being fast) [guess/local]. It covers pipeline-state back-end compiles [doc]. Dynamic-library compiles are *not* added to it [doc: WWDC20 10615].
- **Invalidation:** Apple says OS or driver updates can make archives outdated ([MTLBinaryArchive.h](https://developer.apple.com/documentation/metal/mtlbinaryarchive)). For the system cache, assume it is invalid after any OS update; this is not documented [guess].
- **Can an app rely on it?** For a 22-pipeline set **no**, unless the game has its own bundle id (its own 1 GiB budget). Even then it is lost on OS updates and by cleaner tools, and it is opaque.

## 3. MTLBinaryArchive, offline GPU binaries, and shipping binaries

- **API** (macOS 11+) [doc]: [WWDC20 10615](https://developer.apple.com/videos/play/wwdc2020/10615/) and the SDK `MTLBinaryArchive.h`.
  - Create with `newBinaryArchiveWithDescriptor:` (`url=nil` for empty, a file URL to load; the file is mmapped).
  - Add with `addRenderPipelineFunctionsWithDescriptor:error:`, which runs a back-end compile.
  - Write with `serializeToURL:error:`, **file URLs only**. Data URLs fail with "Invalid URL", and Apple suggests a temp file ([#1765](https://github.com/KhronosGroup/MoltenVK/issues/1765)).
  - Use by setting `desc.binaryArchives = @[a]` and creating the pipeline, with `MTLPipelineOptionFailOnBinaryArchiveMiss` (`1<<2`) to detect misses.
  - A different GPU or **OS build** → lookup misses → normal compile ("same GPU, and … same operating system build").
  - Archives in an **app bundle** are "upgraded automatically in the background after an OS update or game install" ([WWDC23 10124](https://developer.apple.com/videos/play/wwdc2023/10124/); [WWDC22 10102](https://developer.apple.com/videos/play/wwdc2022/10102/)).
  - Apple: "Updating a MTLBinaryArchive at runtime in a shipping app configuration is not recommended" (header). Blender Cycles does it anyway, keyed on kernel md5 + `operatingSystemVersionString` + device name, with fail-on-miss and a rebuild on miss ([kernel.mm#L675-L719](https://github.com/blender/blender/blob/218c84a825788f461d4dd6c7183653f1dad868e3/intern/cycles/device/metal/kernel.mm#L675-L719), [#L800-L835](https://github.com/blender/blender/blob/218c84a825788f461d4dd6c7183653f1dad868e3/intern/cycles/device/metal/kernel.mm#L800-L835)).
  - Fortnite example: 1:26 → 3 s pipeline build ([WWDC20 10615](https://developer.apple.com/videos/play/wwdc2020/10615/)).
- **Critical limit: an archive skips only the back end (AIR→GPU).** You still need the `MTLLibrary`/`MTLFunction` objects to fill the descriptor, so `newLibraryWithSource` (the front end) still runs, unless that is cached or skipped another way. [doc + 3p]
  - The #1765 comment measured the following (system cache off): normal pipeline 4.3–5.2 s; library from MSL 0.3–0.6 s; pipeline with archive 1.6 ms.
  - It also found that a serialized archive **opens as an `MTLLibrary`** via `newLibraryWithData/URL` (0.4–12 ms) listing the functions it holds. That removes the front end too, but is undocumented.
  - Gotchas it lists:
    - A library alone cannot be added to an archive; it only gets in through a pipeline.
    - The archive must be on the descriptor at creation, or the pipeline compiles twice.
    - Duplicate entry names are renamed (`__fmain_1`), which matters because SPIRV-Cross names everything `main0`.
    - `serializeToURL` rewrites the whole file.
    - A missing file is an error, not an empty archive.
  - **So if the 15 min is mostly LICM in the front end (MSL→AIR), binary archives alone gain little; shipping AIR/metallib is what helps** [guess, to check with the perf counters in section 1].
- **MoltenVK does not use archives**, but it accepts a **precompiled metallib as a shader module**: prefix the bytes with the `MVKMSLSPIRVHeader` magic `kMVKMagicNumberMSLCompiledCode = 0x19981215`, and MoltenVK calls `newLibraryWithData:` ([mvk_private_api.h#L417-L452](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/API/mvk_private_api.h#L417-L452), [MVKShaderModule.mm#L249-L268](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L249-L268), [#L527-L541](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L527-L541)).
  - "Not officially supported".
  - Resource binding then must match what MoltenVK would have generated; MoltenVK marks all resources used ([#L408-L411](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L396-L413)). Generate the MSL with the same SPIRV-Cross options and layout (dump it with `MVK_CONFIG_SHADER_DUMP_DIR`), then compile offline.
- **Offline toolchain** [doc]:
  - `xcrun metal -c x.metal` → `.air`, then `xcrun metallib` → `.metallib` (the front end, done offline).
  - Metal 3 / Xcode 14+: `metal-tt lib.metallib pipelines.mtlp-json -o archive.metallib`, or `metal x.metal -N pipelines.mtlp-json -o archive.metallib`. This builds GPU binaries "for all toolchain supported devices", so no back-end compile happens at runtime.
  - `metal-source -flatbuffers=json harvested.metallib -o d.mtlp-json` extracts the pipeline script from an archive harvested at runtime ([WWDC22 10102](https://developer.apple.com/videos/play/wwdc2022/10102/)).
  - Apple suggests one archive per major OS, chosen with `@available` ([WWDC23 10124](https://developer.apple.com/videos/play/wwdc2023/10124/)).
  - So **yes, a game can ship precompiled Apple-silicon GPU binaries**. The catch for a Vulkan/MoltenVK game: the descriptors MoltenVK builds (vertex descriptor, attachment formats, the implicit buffers it adds) must match the JSON exactly, or the lookup misses.
- **Metal 4** (macOS 26): `MTL4Compiler`, `MTL4Archive` and `MTL4PipelineDataSetSerializer` (`serializeAsArchiveAndFlushToURL:`, `serializeAsPipelinesScriptWithError:`) in the SDK. Not used by MoltenVK. [doc/src]

## 4. MoltenVK knobs (env var, or `VK_EXT_layer_settings` with `pLayerName="MoltenVK"`)

- **How to set them** [src/doc]:
  - `pSettingName` is the full `MVK_CONFIG_*` name; the value is read raw as the member type, e.g. `VK_LAYER_SETTING_TYPE_BOOL32_EXT` ([MVKInstance.mm#L383-L393](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKInstance.mm#L383-L393), [Config docs](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/Docs/MoltenVK_Configuration_Parameters.md)).
  - Order of precedence: build setting < env var < layer settings.
  - `vkSetMoltenVKConfigurationMVK` is the older private API.
- `MVK_CONFIG_SHOULD_MAXIMIZE_CONCURRENT_COMPILATION` (default **0**). When 1, it sets `MTLDevice.shouldMaximizeConcurrentCompilation` (macOS 13.3+): "use additional CPU threads (scaled automatically to the host machine) … for compilation tasks. Default is NO" (SDK `MTLDevice.h`; [MVKDevice.mm#L2433-L2437](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKDevice.mm#L2433-L2437)).
  - Read back `maximumConcurrentCompilationTaskCount` (logged in debug mode).
  - **Turn it on.** It raises how many of the app's parallel compiles MTLCompilerService runs at once. It does not make a single compile faster [doc + guess].
- `MVK_CONFIG_FAST_MATH_ENABLED`: 0 never / 1 always / **2 on-demand (default)**, where the shader's float-controls decide.
  - On Xcode 16+ builds this maps to `mathMode` Safe/Relaxed/Fast and `mathFloatingPointFunctions` (macOS 15+). Otherwise it maps to `fastMathEnabled` ([MVKDevice.mm#L4970-L5014](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKDevice.mm#L4970-L5014), [MVKEnvironment.h#L182-L185](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/Utility/MVKEnvironment.h#L182-L185)).
  - Effect on compile time is unmeasured. Fast math usually shrinks IR a little [guess].
- **`optimizationLevel` is hard-coded to `MTLLibraryOptimizationLevelDefault`** ([MVKDevice.mm#L5009-L5011](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKDevice.mm#L5009-L5011)). No knob exists.
  - `MTLLibraryOptimizationLevelSize` (macOS 13+) "limits size-expanding transformations, such as inlining and loop unrolling".
  - Apple: worth trying "whenever you encounter an unexpectedly long compile time". Blender saw up to 1.4× faster setup and ≤4% slower renders ([WWDC22 10102](https://developer.apple.com/videos/play/wwdc2022/10102/)).
  - **A one-line patch for the colleague's MoltenVK** (or an env knob); it fits the inlining problem.
- `preserveInvariance` is set only when the SPIR-V has position `Invariant` (`isPositionInvariant`). Leave it alone.
- `MVK_CONFIG_SHADER_COMPRESSION_ALGORITHM` (default 0): compresses the MSL that MoltenVK *keeps in memory* for later pipeline-cache export. It trades memory for CPU and has **no compile-time benefit** ([Config docs](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/Docs/MoltenVK_Configuration_Parameters.md), [MVKEnvironment.h#L302-L305](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/Utility/MVKEnvironment.h#L302-L305)). There is no separate `…SHADER_SOURCE_COMPRESSION` env var; the member is named `shaderSourceCompressionAlgorithm`.
- `MVK_CONFIG_SHADER_CONVERSION_FLIP_VERTEX_Y` (default 1): adds one negation to vertex shaders. Irrelevant to compile time; note it is part of the MSL options.
- `MVK_CONFIG_SHADER_DUMP_DIR`: writes `shader-<stage>-<hash>.spv` and `.metal` per conversion ([MVKShaderModule.mm#L428-L460](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKShaderModule.mm#L418-L470)). Use it to get the exact MSL for offline `xcrun metal -c` timing and for shipping metallibs. `MVK_CONFIG_DEBUG=1` logs the MSL and compile options.

## 5. Extensions

None of **VK_EXT_graphics_pipeline_library**, **VK_KHR_pipeline_library**, **VK_EXT_shader_object** or **VK_KHR_pipeline_binary** is in `MVKExtensions.def` or `Whats_New.md` at this commit. **`VK_EXT_pipeline_creation_cache_control` is supported** ([MVKExtensions.def#L167](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/Layers/MVKExtensions.def#L167)), which gives `FAIL_ON_PIPELINE_COMPILE_REQUIRED` and the externally-synchronized cache flag. [src]
- `VK_EXT_pipeline_creation_feedback` also exists, and MoltenVK sets `APPLICATION_PIPELINE_CACHE_HIT` ([MVKPipeline.mm#L2522](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKPipeline.mm#L2513-L2525)).
- KosmicKrisp (LunarG's Mesa Vulkan-on-Metal 4, macOS 26, Apple silicon, Vulkan 1.4 conformant) also lowers to MSL text, via NIR instead of SPIRV-Cross ([Mesa docs](https://docs.mesa3d.org/drivers/kosmickrisp.html), [Khronos](https://www.khronos.org/news/permalink/lunarg-at-xdc-2025-kosmickrisp-overview)). It has the same front-end cost class; its cache behaviour is unchecked.

## 6. How others handle it

- **Dolphin**:
  - Its native Metal backend beat MoltenVK and exposed a MoltenVK regression ([Progress Report Jul/Aug 2022](https://dolphin-emu.org/blog/6I)).
  - It uses ubershaders (one big interpreter shader, compiled once, then specialized shaders compiled asynchronously in the background) ([Ubershaders](https://dolphin-emu.org/blog/2017/07/30/ubershaders/)).
  - Lesson: **draw with something already compiled while the real pipeline compiles behind**. Weft's `warm_pipelines_behind` already does this.
- **Ryujinx on MoltenVK**: a disk cache of one pipeline state per guest shader, batch-built at launch on several threads. They saw low CPU use while doing it, and nobody pinned down a cause ([#1789](https://github.com/KhronosGroup/MoltenVK/discussions/1789)). The `_shaderCacheLock` and `@synchronized(mtlDevice)` findings above are likely candidates [guess]. Also, a pipeline that differs only in blend constants costs ~15 ms when that state is not dynamic.
- **Apple Game Porting Toolkit / Metal shader converter**: DXIL → Metal IR **at binary level, offline**, emitting a metallib, so the MSL front end never runs ("very fast because … conversion at the binary level"; "always aim to generate your Metal libraries … ahead of time") ([shader converter](https://developer.apple.com/metal/shader-converter/), [WWDC23 10124](https://developer.apple.com/videos/play/wwdc2023/10124/)). It takes DXIL only; there is no SPIR-V input. D3DMetal's own cache is undocumented.
- **Blender Cycles (Metal)**:
  - Runtime binary archives as above.
  - Hit exactly this inlining problem: commit [dc6b115](https://github.com/blender/blender/commit/dc6b115152014609bbef63afdebc5d19b422af63) (2026-11-18) marks `fresnel_iridescence_channel` `__attribute__((noinline))` on Metal because inlining one extra call "caused a significant compile time increase", and notes "an upcoming change will enable noinline globally on Metal".
  - Earlier, forced inlining gave ~1.1× render speed at ~4.5 min compile on M1 Max ([compat.h#L28-L35](https://github.com/blender/blender/blob/218c84a825788f461d4dd6c7183653f1dad868e3/intern/cycles/kernel/device/metal/compat.h#L28-L35)).
  - **This confirms that `__attribute__((noinline))` is honoured by Apple's Metal compiler** and is the lever the colleague's patch uses.
- **Apple guidance**:
  - WWDC20 10615: binary archives and harvesting.
  - WWDC21 10229: dynamic libraries, `[[visible]]` functions and `linkedFunctions.binaryFunctions` ("for fastest compilation … precompile function pointers to a GPU binary"), versus `functions`/`privateFunctions` for best runtime. Stitching skips the front end ([WWDC21 10229](https://developer.apple.com/videos/play/wwdc2021/10229/)).
  - WWDC22 10102: offline GPU binaries and `-Os`.
  - WWDC23 10124: per-OS archives and `FailOnBinaryArchiveMiss` for checking coverage.
  - Gotchas:
    - Dynamic-library results skip the system cache.
    - Binary function pointers need `maxCallStackDepth`.
    - An archive misses on any descriptor field difference.

## 7. Source-level advice for compile time and code size on Apple GPUs

- **Inlining is the multiplier.**
  - SPIRV-Cross forces `static inline __attribute__((always_inline))` on every non-entry function ([spirv_msl.cpp#L37](https://github.com/KhronosGroup/SPIRV-Cross/blob/aa217aeb6c9f0ace7a0ab233b28807edf45eb165/spirv_msl.cpp#L37), [#L12407-L12409](https://github.com/KhronosGroup/SPIRV-Cross/blob/aa217aeb6c9f0ace7a0ab233b28807edf45eb165/spirv_msl.cpp#L12407-L12409); the stated reason is metallib linking).
  - So a big helper called from N sites (or inside unrolled loops) is copied N times before LLVM runs.
  - Fixes, best first:
    1. Fewer *distinct call sites* of big helpers: loop over them instead of repeating calls, and pass a selector instead of duplicating.
    2. `noinline` on a few heavy, cold helpers (Blender's approach).
    3. `-Os`.
- **Loops**:
  - Unbounded or large-trip loops in WGSL become `for`; SPIRV-Cross keeps them. LLVM fully unrolls small constant-trip loops.
  - Avoid constant-trip loops whose bodies call big helpers (unroll × inline).
  - A loop with a runtime trip count stops unrolling. Use `-Os` to curb it.
- **Private arrays**: a dynamically indexed private array goes to the stack, "if you're using the stack, you've already lost". The compiler "aggressively unrolls any loop that is accessing the stack", which also bloats compile time ([WWDC16 606](https://developer.apple.com/videos/play/wwdc2016/606/)). Index with constants, or use `switch`/`select`, or keep data in buffers or textures. Naga's `var` arrays indexed by loop variables are the usual culprit.
- **Branching**: uniform branches are cheap at runtime; divergent ones run both sides. Avoid `switch` fall-through, which makes the compiler duplicate code ([WWDC16 606](https://developer.apple.com/videos/play/wwdc2016/606/)). Large `switch`es over material IDs, each arm calling inlined helpers, multiply code size. Prefer data-driven tables, or one shared evaluation with per-case parameters.
- **Specialize to shrink**: function constants and spec constants remove dead code, but each value set is its own compile. Under MoltenVK the function-constant path also serializes device-wide (section 1).
- **16-bit types** (`half`) cut registers and spills ([WWDC16 606](https://developer.apple.com/videos/play/wwdc2016/606/)). Compile-time effect is small.

## Ranked actions for a MoltenVK game

**(a) Cut the first-start compile**
1. **Shrink the MSL: drop `always_inline`, add `noinline` on heavy helpers, cut repeated call sites** (already in progress). Expected gain: by far the largest (the blow-up is ~530k lines). Caveat: some runtime loss. Blender lost ~1.1x of render speed without forced inlining; for weft's world shaders it is unknown.
2. **Patch MoltenVK: `optimizationLevel = Size`** (or an env knob) at [MVKDevice.mm#L5010](https://github.com/KhronosGroup/MoltenVK/blob/5189f8de86ec365860f63bf1da736815cfaea5cd/MoltenVK/MoltenVK/GPUObjects/MVKDevice.mm#L5010). Gain: Apple cites up to 1.4× on large, deep-call programs, maybe more where LICM explodes. Caveat: it can lose a few % at runtime; A/B frame time on the PC/Mac.
3. **Compile in parallel without MoltenVK's serializers.** Set `MVK_CONFIG_SHOULD_MAXIMIZE_CONCURRENT_COMPILATION=1`. Use per-thread VkPipelineCaches that are **empty**, not seeded (or `VK_NULL_HANDLE`), merging into the kept cache after. Avoid specialization constants on MoltenVK. Gain: up to ~cores× on 22 pipelines, wall-clock only (CPU time is the same). Caveat: memory per compile. MTLCompilerService runs out of process, so watch RAM with huge shaders.
4. **Don't block on it**: compile behind and keep the old pack on screen (done in weft). Use `FAIL_ON_PIPELINE_COMPILE_REQUIRED` to probe the cache.
5. **Ship precompiled metallibs (AIR)** made offline from the dumped MSL. Load them as `kMVKMagicNumberMSLCompiledCode` modules, or bypass MoltenVK for those pipelines. Gain: removes the entire front end (where LICM likely runs) on first start. Caveats: unsupported path; bindings must match MoltenVK's generated layout; rebuild on every shader or SPIRV-Cross change; the back end still compiles on device unless step (b)3 is also done.

**(b) Make the second start nearly zero**
1. **Give the game its own bundle id** (run it as a `.app`, or test whether an embedded `__TEXT,__info_plist` with `CFBundleIdentifier` is enough). Today the unbundled `weft` shares a system cache that is **full (1.15 GB) and evicting** [local]. Gain: a second start becomes system-cache hits for both library and pipeline, probably seconds. Caveat: the cache still dies on OS updates and is capped at 1 GiB per file per app [3p].
2. **Stop feeding a big MoltenVK pipeline-cache blob back in** (or keep it small and per-pack). It only saves SPIRV-Cross and forces a serial eager recompile of every entry at `vkCreatePipelineCache`. Never seed N thread caches from it. Gain: removes multi-second to minute stalls at cache creation and warm start. Caveat: you lose the SPIRV-Cross savings, which are small next to Metal's compile; time `spirvToMSL` to confirm.
3. **Own MTLBinaryArchive** (needs MoltenVK work, issue [#1765](https://github.com/KhronosGroup/MoltenVK/issues/1765)): attach an archive to each `MTLRenderPipelineDescriptor` in `MVKRenderPipelineCompiler` and serialize it to a file. Key it like Blender: shader hash + OS version string + GPU name + MoltenVK revision. Use fail-on-miss, then rebuild. Gain: back end ~ms per pipeline (Fortnite 28×; the #1765 test 4 s → 1.6 ms), independent of the system cache's eviction. Caveats:
   - Still needs the `MTLLibrary`, so combine it with a front-end cache: the archive-opened-as-library trick, or AIR from (a)5.
   - Misses after every OS build.
   - Apple discourages runtime-updated archives (corruption, disk management).
   - `main0` names collide.
4. **Offline GPU binaries per OS** (`metal-tt` with a harvested `.mtlp-json`) shipped in the bundle, so even the *first* start is near zero on supported devices, upgraded by the OS in the background. Caveat: the most build plumbing, and an exact descriptor match with what MoltenVK builds. Worth it only if the shader set is stable.

Uncertainties to measure first:
- Front-end vs back-end split (perf counters, section 1).
- Whether weft's pipelines use function constants.
- The bundle-id cache split.
- Whether `-Os` helps these particular shaders. Apple: "you will need to try both optimization modes and compare."
