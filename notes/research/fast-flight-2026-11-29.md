# Fast flight without pop-in, holes or hitches: how the Minecraft LOD and render mods do it

Research date 2026-11-29. Sources: each mod's default branch as of that date (downloaded as tarballs, read locally), plus docs and issue threads. Paths are relative to each repository's root.

## Licences checked first

| Mod | Licence | What that allowed here |
|---|---|---|
| Distant Horizons (gitlab.com/distant-horizons-team/distant-horizons) | LGPL-3 (`LICENSE.LESSER.txt`); logos under a separate `LICENSE-LOGOS.txt` | Read freely. Short quotes below. |
| Sodium (github.com/CaffeineMC/sodium) | PolyForm Shield 1.0.0 (`LICENSE.md`) | Reading and learning are allowed. Copying code into a product that competes with Sodium is not, so we take ideas and numbers only, never code. |
| Voxy (github.com/MCRcortex/voxy) | `LICENSE.md`: "All rights reserved. Do not redistribute." | Not open source. Reading is not forbidden, but no use or copying is granted. I read it for **method only**, the same way we treat Bliss: nothing quoted, nothing to port as code. |
| Nvidium (github.com/MCRcortex/nvidium) | LGPL-3 (`LICENSE.txt`) | Read freely. |
| Bobby (github.com/Johni0702/bobby) | LGPL-3 (`LICENSE.md`, `LICENSE.LESSER.md`) | Read freely. |

---

## 1. Distant Horizons (DH)

Core paths: `coreSubProjects/core/src/main/java/com/seibel/distanthorizons/core/...` (shortened to `core/...` below).

**Budgets and threads**
- GPU uploads run on the render thread under a time budget of **half a frame at the frame cap** (240 fps when uncapped). It is self-timed: each task's time is doubled to guess the next one, and the loop stops if that guess would overrun the budget. See `core/render/RenderThreadTaskHandler.java` (`runRenderThreadTasks`): "divide the time in half so we can only impact half of the framerate at worst".
- Building one section is a single chained job: read data, build CPU vertex buffers on a DH thread, then hand off to the render thread for upload. The build thread **joins** on its upload so thousands of staging buffers never pile up (`core/render/QuadTree/LodRenderSection.java`, `uploadRenderDataToGpuAsync`).
- Thread pools share one `PriorityTaskPicker`. The **"Render Loader" pool runs at a higher priority** than LOD building and world generation: "we want LODs to load in above all else" (`core/util/threading/ThreadPoolUtil.java`, `setupThreadPools`). The thread count and a per-thread run-time ratio are user settings (`core/config/Config.java`, `numberOfThreads`, `threadRunTimeRatio`).
- World generation requests are capped at `MAX_RETRIEVAL_REQUESTS_PER_THREAD = 20`, because a higher cap means "we may end up queueing tasks in the wrong location if the player is constantly teleporting/moving" (`core/file/fullDatafile/GeneratedFullDataSourceProvider.java`). New generation requests also stop while the render loader or the file handler is busy (`LodQuadTree.java`, around line 1035).

**Priority**
- Loading is **coarse first, then nearest**: `loadQueuedSections` sorts by detail level ("lower-detail LODs first") and then by Manhattan distance (`core/render/QuadTree/LodQuadTree.java`, around line 818).
- World generation picks the closest task by `distance / detailLevel`, again so low detail comes first (`core/generation/queues/WorldGenerationQueue.java`, around line 303). No step uses the frustum or view direction; DH loads in rings.

**Old geometry stays until its replacement is ready**
- A parent is disabled only when **all four children can render**. Otherwise the parent stays enabled and its children are hidden (`LodQuadTree.onDetailLevelTooLow`). Going the other way, `onDesiredDetailLevel` turns on a node and deletes its children only when the node itself `canRender()`.
- The root node is never rendered: "This is done to prevent flashing when moving across root node boundaries."
- Hysteresis: a node is accepted at the expected level **or one level finer** (`== expectedDetailLevel || == expectedDetailLevel - 1`), which also "fixes corners being cut out".
- Out-of-range nodes are mutated, not removed, because removing them would "flash low-detail LODs when moving into previously-loaded LODs" (`core/util/objects/quadTree/QuadTree.java`, around line 434).
- A rebuilt section swaps its buffer container only after the new upload finishes; the old one keeps drawing until then.

**Fades and transitions**
- **Vanilla to DH fade** (`vanillaFadeMode`: NONE, SINGLE_PASS or DOUBLE_PASS) is a full-screen pass that reads the depth buffers of both MC and DH and blends with `smoothstep` over distance (`core/src/main/resources/assets/distanthorizons/shaders/fade/gl/vanilla_fade.frag`, `dh_fade.frag`; enum in `api/.../EDhApiMcRenderingFadeMode.java`).
- **Dithered near clip** (`ditherDhFade`): LOD fragments closer than a clip distance are discarded through a noise threshold over `smoothstep(uClipDistance, uClipDistance*1.5, viewDist)`. It dithers rather than alpha-blends because dithering "works for both opaque and transparent rendering" (`shaders/terrain/gl/frag.frag`, lines 149-171).
- **Overdraw prevention** is the near clip plane for LODs, set as a fraction of the vanilla render distance: auto mode uses 0.2 to 0.9 by render distance, and 0.2 with shaders (`core/util/RenderUtil.java`, `getNearClipPlaneInBlocks`). The config comment warns that a high value "may cause holes ... most likely to appear when flying through unloaded terrain."

**Fast movement**
- Camera speed is a 40-sample rolling average of camera displacement over time (`core/api/internal/ClientApi.java`, around line 451).
- **`reduceOverdrawWithFastMovement`**: from 10 blocks/s up to 100 blocks/s (`MAX_SPECTATOR_SPEED`), the near clip shrinks linearly to as little as 0.2 of its normal distance, so LODs are drawn closer and cover vanilla chunks that have not loaded yet (`RenderUtil.java`, `DynamicOverdraw`: `MIN_SPEED = 10`, `MIN_OVERDRAW_RATIO = 0.2`).
- **`pauseIfMovingQuickly`** (added in 3.0.0): above `ROCKET_ELYTRA_SPEED (30) - 10` = 20 blocks/s, the world-gen and update-propagator pools stop, so loading already-made LODs gets every thread (`ThreadPoolUtil.worldGenThreadsCanRun`, `cameraMovingFast`). The update propagator is also paused whenever the LOD builder's backlog exceeds 200 × its pool size.
- No path prediction: nothing loads ahead along the velocity.

Known user reports: holes at the vanilla edge while flying an elytra come from vanilla chunks arriving too slowly or from overdraw prevention set too high ([answeroverflow thread](https://www.answeroverflow.com/m/1403379094304981148), [DH changelog 3.0.0](https://modrinth.com/mod/distanthorizons/version/3.0.0-b-1.21.1?dep=1)).

## 2. Sodium

Core paths: `common/src/main/java/net/caffeinemc/mods/sodium/client/...`. Ideas and numbers only (PolyForm Shield).

**Budgets**
- The upload budget per frame is the larger of **30 % of the average frame time** (`FRAME_DURATION_UPLOAD_FRACTION = 0.3f`) and a fixed minimum (`MIN_UPLOAD_DURATION_BUDGET = 10_000_000L` ns; the comment says 2 ms, the value is 10 ms). It also has a byte cap from the staging buffer (`render/chunk/RenderSectionManager.java`, `updateChunks`).
- Tasks are admitted using **estimators**: `JobDurationEstimator`, `MeshTaskSizeEstimator` and `UploadDurationEstimator` are trained on finished jobs. Each submitted task consumes `getEstimatedUploadDuration()` and `getEstimatedSize()` from the budget before it runs. Worker capacity is limited as well: `threads × frameDuration − queued job duration sum` (`compile/executor/ChunkBuilder.getTotalRemainingDuration`).
- Builder threads: `clamp(max(cores/3, cores-6), 1, 10)`, at thread priority NORM-2 (`ChunkBuilder.getOptimalThreadCount`).
- GPU arena defragmentation also runs under a per-frame copy budget (`gpu/arena/ArenaAggregator.java`, `DefragBudget`).

**Priority**
- `render/chunk/lists/TaskCollectingTree.java` computes one score per pending section (lowest goes first): `PROXIMITY_FACTOR = 3` × distance / max distance, a second proximity term up to `CLOSE_DISTANCE = 50`, **`WITHIN_FRUSTUM_BIAS = -3`**, and an ageing bonus of **one point per 5 s waiting** (`PENDING_TIME_FACTOR`) so nothing starves. Sections outside the frustum are still built, only later.
- There are three urgency classes (`DeferMode`): ZERO_FRAMES (block this frame), ONE_FRAME and ALWAYS (deferred). Sections within 16 blocks always count as important, and none beyond 64 blocks do (`NEARBY_REBUILD_DISTANCE`, `IMMEDIATE_PRESENT_DISTANCE`). Between those, a section counts only if it or a neighbour is visible.

**Keeping old geometry**: a section keeps drawing its last mesh until the new build is uploaded. Only empty or unloaded sections draw nothing.

**Fade-in**: each section stores the time it first appeared. The vertex shader computes `clamp((now - t) * u_FadePeriodInv, 0, 1)` and the fog function fades the colour **from the fog colour** (`fogValue = max(1 - fadeFactor, fog)`) (`resources/assets/sodium/shaders/blocks/block_layer_opaque.vsh` lines 50-52, `include/fog.glsl`). The period comes from vanilla's chunk fade option, new in 1.21.9: "Chunks now fade in instead of appearing out of nowhere" ([MC-303872](https://mojira.dev/MC-303872)). A section fades only once (`RenderSection.consumeFade`).

**Fast movement**: nothing specific beyond the time-ageing score and the frustum bias.

## 3. Voxy (method only, all rights reserved)

- **GPU-driven traversal.** A compute shader walks the LOD node tree each frame using frustum plus Hi-Z occlusion. A node whose projected size is above a threshold (`subDivisionSize`², user setting) descends. If its children have no meshes yet, it **renders itself and writes a request** into a GPU request queue, flagging the node so the request is not repeated. The queue is read back and handed to the CPU node manager (`client/core/rendering/hierachical/HierarchicalOcclusionTraverser.java`, `resources/.../shaders/lod/hierarchical/traversal_dev.comp`). Requests therefore come only from nodes that are **visible and unoccluded**: view priority falls out of the traversal for free.
- **Backpressure.** The request queue size allowed each frame shrinks **quadratically** with the mesh generator's backlog against a target of 4000 tasks: zero new requests at 4000 queued, all of them at 0. This keeps the build queue short, so it never fills with work for places the camera has already left.
- **Build priority** favours coarse levels, with the two finest levels treated as equal (`building/RenderGenerationService.java`).
- **Vanilla/LOD seam.** It draws back-face AABBs of the vanilla chunks that are loaded into depth/stencil, so LOD is cut away exactly where real chunks exist (`rendering/bounding/ChunkBoundStore.java`, `BoundRenderer.java`). A distance fade runs in the composite (`post/blit_texture_depth_cutout.frag`, `fadeParams`). This is the closest match to our per-column mask.
- No velocity prediction was found.

## 4. Nvidium (LGPL-3)

- A Sodium backend using NV mesh shaders, fed by Sodium's own scheduler, so its build priorities are Sodium's.
- **One 32 MB persistently mapped upload stream** committed once a frame (`NvidiumWorldRenderer.java`, `util/UploadingBufferStream.java`).
- **Automatic geometry memory**: the arena is sized from free VRAM (`GL_GPU_MEMORY_INFO_CURRENT_AVAILABLE_VIDMEM_NVX`) minus 1 GB, at least 2 GB (`NvidiumWorldRenderer.java` around line 123). When it is full it logs "Terrain arena critically out of memory, expect issues with chunks" (`managers/SectionManager.java`). There is no graceful fallback.
- **`region_keep_distance`** (default 32 = vanilla behaviour): sections leaving Sodium's range are **kept on the GPU** up to a larger distance, so turning back or circling never re-uploads (`mixin/sodium/MixinRenderSectionManager.deleteSection`, `RenderPipeline.java` around line 198).
- **Temporal pass**: a second raster pass draws sections that were not visible last frame but are this frame (`renderers/TemporalTerrainRasterizer.java`, `shaders/terrain/temporal_task.glsl`). This closes the one-frame holes that occlusion culling from last frame causes when the camera turns or moves fast.

## 5. Bobby (LGPL-3)

- A client-side cache of every chunk the server sent, shown as "fake chunks" beyond the server's view distance.
- **Main-thread budget: 1/4 of the frame time** at the fps cap (120 when uncapped), checked every 10 items (`mixin/MinecraftMixin.java`: "1/4 of frame time as our max budget"; `FakeChunkManager.update`).
- Load jobs are sorted **nearest first** and run on an 8-thread pool. A job that leaves range before it starts is cancelled (`FakeChunkManager.java`, `LoadingJob.BY_DISTANCE`, `cancelLoad`; `util/LimitedExecutor.java`).
- **Unload delay** (`unloadDelaySecs = 60`): chunks that leave range are unloaded only after 60 s, so short back-and-forth movement does not reload them (`BobbyConfig.java`).
- **Real chunks replace fake ones in place.** A real chunk unloaded by the server is copied and a fake one put back in its slot (`mixin/ClientChunkCacheMixin.java`, `bobbyChunkReplacements`). Nothing is ever empty.
- FREX "Flawless Frames": a recorder can ask for blocking loads (`util/FlawlessFrames.java`). The same idea suits our scripted runs.

## 6. General techniques (brief)

- **CDLOD** (Strugar 2010, [repo](https://github.com/CarsF/CDLOD)): per-vertex geomorphing in a morph band near each LOD ring's outer edge, so levels meet continuously and never pop. It needs a regular height grid per tile, which our tiles have as heights. Related: progressive buffers ([Sander & Mitchell](https://cse.hkust.edu.hk/~psander/docs/progbuffer.pdf)).
- **Geometry clipmaps** (Losasso & Hoppe 2004): nested rings re-centred toroidally around the camera, updated incrementally. Movement costs a strip, not whole tiles.
- **Dithered (screen-door) cross-fade**: both LODs drawn for a short time with complementary dither masks. DH does this at its near clip; we already do it between a parent and its children (`LOD_FADE` = 250 ms).
- **Hysteresis**: separate split and merge thresholds (DH accepts "expected or one finer").
- **Streaming that knows about motion** (Cesium 3D Tiles, [docs](https://cesium.com/learn/cesiumjs/ref-doc/Cesium3DTileset.html)):
  - `cullRequestsWhileMoving`: do not request tiles likely to be unused by the time they arrive.
  - `preloadFlightDestinations`: load at the flight's end point.
  - `foveatedScreenSpaceError`: load the screen centre first while moving, then the edges after `foveatedTimeDelay = 0.2` s.
  - `progressiveResolutionHeightFraction = 0.3`: a quick pass at reduced resolution first.
  - `dynamicScreenSpaceError`: coarser near the horizon.
  - `loadSiblings`.
  This is the most complete public model of "quality drops while moving, refinement once you stop".

---

## 7. Where we stand (from `crates/engine/src/client/lod.rs`)

Already in place:
- A parent or its children stand in until the replacement is made.
- A dithered 250 ms parent/children transition (`LOD_FADE`, `transitions`).
- Coarse first, then nearest, in `wanted`.
- A time budget for uploads plus `FAR_TILES_PER_FRAME = 32`.
- A memory floor that recovers over time.
- `remembered`, which protects recently seen tiles from eviction.

Gaps compared with the mods:
- `select()` refines **only inside the camera frustum**: FOV ×1.1, the "guard" camera. Turning while flying therefore reveals tiles that exist only at `max_level`.
- `LodView::similar` reselects after 2 blocks of movement, so at 50-100 blocks/s it reselects every frame or two. Up to `IN_FLIGHT = 256` jobs go into an unbounded channel and **cannot be cancelled**. At speed many of them finish for places already behind the camera (the problem DH's cap of 20 and Voxy's backpressure solve).
- Finished tiles are uploaded in **arrival order** (`done.try_recv()`), not in priority order.
- A failed upload into the full quad pool **trims and raises the floor** after the fact. Nvidium shows the end state of having no slack: holes.
- The cube/tile seam is a hard per-column cut (`mask`, `fs_lod`). New cube sections appear with no fade, and the mask does not change with speed.
- Nothing predicts the flight path, and nothing lowers quality while moving.

## 8. Ranked changes for smooth fast flight

1. **Velocity-aware selection: look ahead and lower detail while fast.** Measure camera speed as a rolling average (as DH does).
   - Select for the camera moved ahead by `v × t_lead`, with `t_lead` ≈ the build plus upload time, around 0.3-0.5 s. Take the union with the current view.
   - Lower `tiles_per_screen` with speed: for example ×0.5 at 30 blocks/s and ×0.25 at 100.
   - Raise the `similar` threshold with speed, so selection runs at a steady rate instead of on every frame.
   - Gain: **high**. Removes most holes ahead of the camera and cuts churn 2-4× at speed.
   - Cost: low to medium, all in `select`/`pick`.
   - Modelled on: Cesium (`preloadFlightDestinations`, `dynamicScreenSpaceError`, `foveatedScreenSpaceError`) and DH's speed average.
2. **Backpressure plus dropping stale requests.**
   - Make `IN_FLIGHT` adaptive: scale it down quadratically as the backlog grows, as Voxy does, or hold a small cap per worker like DH's 20.
   - Workers check a shared "still wanted" generation or set before they mesh, and skip jobs that are no longer wanted (as Bobby's `cancelLoad` does).
   - Gain: **high** at elytra and spectator speeds, because workers spend their time on what is in front.
   - Cost: low (an atomic set or epoch per key).
   - Modelled on: Voxy, DH `MAX_RETRIEVAL_REQUESTS_PER_THREAD`, Bobby, Cesium `cullRequestsWhileMoving`.
3. **Upload in priority order with an adaptive budget.**
   - Drain `done` into a small heap ordered coarse-first, in-frustum, nearest. Upload from the top until the budget runs out.
   - Budget = max(30 % of the average frame time, a floor), using a per-quad upload-time estimator instead of a fixed `FAR_TILES_PER_FRAME`.
   - Gain: **medium to high**. Holes in view close one to several frames sooner, and the frame time stays flat.
   - Cost: low.
   - Modelled on: Sodium (`FRAME_DURATION_UPLOAD_FRACTION`, estimators) and DH's self-timed render-thread loop.
4. **Never let the quad pool fill.**
   - Keep a soft cap, around 85 % of the ~12.6M quads.
   - Above it, evict before uploading: first the finest tiles behind the camera or out of range, then remembered tiles by `last_used`. Never evict a tile that is the only cover for its area.
   - When the pool is nearly full, refuse refinement (keep the parent) instead of uploading and then trimming.
   - Gain: **high** for the "gray patch" and trim holes.
   - Cost: medium.
   - Modelled on: Sodium's arena and defrag budget, Nvidium's VRAM-sized arena (and its failure mode as the warning), DH's rule that a node switches only when its replacement can render.
5. **A 360° base ring plus turn guard.**
   - Always keep every tile of level `max_level-1` or `max_level-2` inside the reach: a cheap base, as DH's rings and Sodium's out-of-frustum builds give.
   - Widen the guard FOV in the direction of the yaw rate.
   - Turning at speed then shows medium detail at once instead of the coarsest.
   - Gain: **medium**.
   - Cost: low (a quad budget for the ring).
   - Modelled on: Sodium (`WITHIN_FRUSTUM_BIAS` instead of a hard cull) and Nvidium's `region_keep_distance`.
6. **Soften the cube/tile seam and make it speed-aware.**
   - Fade new cube sections in over about 0.3-0.5 s. Use a dither, not fog, because our tiles sit behind them.
   - Set a column's mask bit only once its cubes are meshed **and** on the GPU. Clear it only once the tile is resident.
   - While fast, pull the mask's reach inward so tiles cover columns whose cubes are still meshing.
   - Gain: **medium**. Removes the visible pop and edge holes of the cube front.
   - Cost: low to medium (one shader term and a per-section first-seen time).
   - Modelled on: Sodium's fade-in, DH's `reduceOverdrawWithFastMovement` and `ditherDhFade`, Voxy's loaded-chunk cutout.
7. **Pause non-essential work while fast.**
   - Above about 20 blocks/s, defer stale-tile remakes (`stale`), merged-cell or forest/structure detail passes, and cache writes. Run tile loads or builds and cube meshing first.
   - Gain: **medium**. Frees worker time exactly when it is short.
   - Cost: low.
   - Modelled on: DH `pauseIfMovingQuickly`, its paused update propagator and its higher-priority "Render Loader" pool.
8. **Split/merge hysteresis and a 2-step refine.**
   - Accept a tile at its wanted level or one finer before splitting or merging (as DH does).
   - Refine at most one level per transition while fast.
   - Gain: **low to medium**. Less churn at the budget edge.
   - Cost: low.
   - Modelled on: DH `expectedDetailLevel - 1`, Cesium's `progressiveResolution`.

Not recommended now: CDLOD geomorphing between tile levels. The dither cross-fade already hides the pops, and morphing would need matching vertex grids across our quad-merged meshes. Note it as an option if the 250 ms dither reads as shimmer in flight.

## Sources
- DH: https://gitlab.com/distant-horizons-team/distant-horizons (files above); https://www.answeroverflow.com/m/1403379094304981148; https://modrinth.com/mod/distanthorizons/version/3.0.0-b-1.21.1?dep=1
- Sodium: https://github.com/CaffeineMC/sodium; https://mojira.dev/MC-303872
- Voxy: https://github.com/MCRcortex/voxy (method only)
- Nvidium: https://github.com/MCRcortex/nvidium
- Bobby: https://github.com/Johni0702/bobby
- Cesium3DTileset: https://cesium.com/learn/cesiumjs/ref-doc/Cesium3DTileset.html
- CDLOD: https://github.com/CarsF/CDLOD; progressive buffers: https://cse.hkust.edu.hk/~psander/docs/progbuffer.pdf
