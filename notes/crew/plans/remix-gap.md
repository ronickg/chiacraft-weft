# Remix gap list: feature by feature (2026-11-27)

Stage B of `rtx-parity.md`: reach feature parity with NVIDIA's RTX Remix as the Minecraft demo runs it
(`E:\RemixMC` on the 5090). This is groundwork, read only. No stage B code until Ronald OKs the stage A verdict.

Sources:
- `NVIDIAGameWorks/dxvk-remix` `main` at c63f9dd9eb (2026-11-26), read through `gh api` (nothing cloned): `RtxOptions.md` (1092 options), `src/dxvk/rtx_render/*`, `src/dxvk/shaders/rtx/*`. Many defaults are overwritten by the quality preset (`rtx.graphicsPreset` 5 = Auto) and by the Ray Reconstruction preset. Values below are Ultra's unless noted.
- The demo's own `rtx.conf`, its profile confs and its README.
- Our side: this branch at 88a48b365 (`rt.rs`, `rt_expand.wgsl`, `gpu_layout.rs`'s RT prelude, `denoise.rs`, `post.rs`, `mods/base/shaderpack/pathtrace.wgsl`, `world.wgsl`, `look.wgsl`, `sky.wgsl`, `video.rs`).
- The full reading, outside git: `~/Coding/chiacraft-archive/research/remix/remix_runtime_c63f9dd9eb.md` (and the demo's `demo_rtx.conf`).

## Licence

- GitHub reports dxvk-remix as **Zlib** because the repo's `LICENSE` is DXVK's (zlib/libpng, Rebohle and Ashton).
- NVIDIA's own code is under `LICENSE-MIT` (MIT, NVIDIA 2021-2023).
- Headers checked file by file. These are **MIT**:
  - all 41 `rtx_render` files read;
  - the integrator, lighting, resolve and geometry resolver;
  - `nee_cache.h`, the BRDF, froxel, light and surface-material files;
  - the tonemap, local tonemap, auto exposure, bloom, post fx and composite passes;
  - volume integrate, water sim, `sharc.slangh` and the NRC utilities;
  - `ACES.hlsl` (MJP's BakingLab, MIT).
- `volume_integrator_helpers.slangh` has no header; the repo licence applies.
- **NVIDIA proprietary, never copy:**
  - `rtxcr/rtxcr.slangh` and `rtxcr_material.slangh` (subsurface);
  - `rtxdi/RtxdiApplicationBridge.slangh`;
  - `external/NRD.slangh`;
  - the MDL files (`AperturePBR_*.mdl`, an NVIDIA EULA).
- **NVIDIA RTX SDKs licence:** the RTXDI, NRD, SHaRC, NRC, RTXCR and DLSS/NGX SDKs (we already ship DLSS through Streamline under its own terms). XeSS is Intel's.
- **Rule for us:**
  - MIT files may be studied and adapted, with NVIDIA's MIT notice kept beside any adapted code and noted in ENGINE_CHANGES.
  - Proprietary files and SDK internals: implement from the published papers (ReSTIR, ReLAX, SOTO/Burley, Hanrahan-Krueger), never from their code.
- The demo's material pack (RTX-Remix-Materials 0.61.0) and the mod are NVIDIA's: never committed, like the vanilla textures.

Impact is on the picture, 1 to 5. Size: S under a day, M a few days, L a week or more. "Pack" means the
`chiacraft` shader pack (mods/base); "engine" means `crates/engine` (each an ENGINE_CHANGES line).

## The table

| # | Feature | Remix (as the demo runs it) | Ours | Verdict | Impact | What it takes | Remix licence |
|---|---|---|---|---|---|---|---|
| **Integrator** | | | | | | | |
| 1 | Ray tracing the visible surface | Everything the game draws is in the scene: terrain, mobs, the held item (`rtx.viewModel.enable`), particles, water, glass. Primary rays walk through blended surfaces (32 interactions) and replace mirror and glass hits (PSR, PSTR, 10 bounces). | Hybrid: the raster G-buffer of opaque and cutout terrain within 384 blocks is relit by a compute pass. Water, glass, models, mobs, particles, LOD tiles and anything past 384 blocks keep their raster pixel. Fades back to raster from 288 blocks. | different | 5 | Engine L: models and mobs in the BLAS (instanced per entity), primary rays through translucent surfaces, LOD tiles in the PT. Pack L: PSR/PSTR in `pathtrace.wgsl`. | MIT (`resolve.slangh`, `geometry_resolver.slangh`) |
| 2 | Bounces | `pathMaxBounces` 4 (Ultra; 2 below), min 1; Russian roulette by throughput (max 0.9, first bounce ≥ 0.6); firefly clamps; SER. | One diffuse bounce (≤ 96 blocks), one reflection ray where roughness² < 0.5 (cone-jittered, not GGX-sampled); the cache stands in for the rest. | different | 3 | Pack M: a path loop with VNDF sampling, RR and clamps. | MIT (`integrator*.slangh`, `brdf.slangh`) |
| 3 | Radiance cache | SHaRC is the runtime's default (`integrateIndirectMode` 3). The demo raises its accumulation to 1000 frames (stale 1024) and also sets NRC options (600 m bounds), so NRC runs where the quality preset picks it. | Our own SHaRC-like hash grid: 1M cells, a block wide near the eye and doubling with distance, 1/4 of pixels feed it, eviction after 240 frames. | same idea | 2 | Pack S: compare accumulation length (ours about 24 frames against 1000) and the cell size. | SHaRC SDK: RTX SDK licence (ours is our own code) |
| 4 | Neural radiance cache | Present (CUDA-trained live). | None. | missing | 1 | Skip: needs CUDA interop; SHaRC is Remix's own default. | RTX SDK licence |
| 5 | ReSTIR GI | Mode 1, the fallback where SHaRC or NRC can't run. | None (plan M5). | missing | 1 | Only if the cache proves too blotchy. Pack L. | Host MIT; RTXDI internals proprietary: from the paper |
| 6 | Many-light direct (ReSTIR DI) | RTXDI: 4 initial samples, temporal and spatial reuse with visibility and ray-traced bias correction, best-light sampling, denoiser confidence. The demo enables sparse reuse. | Cheap biased ReSTIR: 8 RIS candidates from the cube's list (≤ 48 lights), last frame's reservoir at the same pixel plus 2 neighbours, no visibility in the weights, no motion reprojection. **11-27 (d2, storeroom at night):** debug 15 reads the drawn lamp hidden on nearly every surface, a torch's own table too: the candidates are weighed by level and Manhattan distance alone, so in a room ringed by lamps behind walls most draws are wasted. The room comes out dark with a blue floor (the night's sky share is what is left), where Remix's is warm throughout and ours with the lightmap's block light (`pt_emissive` 0) is close to it. The same noise is what DLSS (RR or not) takes out of the quartz and gold faces (d1). **11-27 (d3, 1fd61db79):** visibility reuse (a lamp its shadow ray finds hidden kept at weight 0, `core:pt_restir_vis`): the storeroom under SVGF goes from luma 19.2 to 39.9 (Remix 37.3), the lamps' own light (debug 19) from 19.6 to 47.1, lit pixels 28 % to 45 %, the blue floor gone; noise the same (0.57). Under RR it stays dark (21.4) and the floor turns a blue mirror: being isolated (d5). **d4 (6f373e392):** reprojection along the camera's motion (`core:pt_restir_motion`): walking forward, pixels with a full reservoir 96-97.5 % without, 99.7-99.9 % with; without it every moving edge loses its lamps in grey bands (debug 20), with it only speckle where something is uncovered. Under SVGF the pictures look alike (the denoiser hides the loss). **d5-d19 (through 848f0bce3):** most of "the storeroom darkens with time / under DLSS" was the pack's eye adaptation (post.wgsl auto exposure) settling on the debug views too: comparisons from d13 on hold it (`base:look_auto_exposure 0` after 20 s on the picture). What is left is a real fault in the spatial half of the reuse: with the per-sample caps off it overshoots (2.7× no reuse, then drifts), with them on it settles at about a quarter of no reuse; the temporal half alone sits near the uncapped light (d19: none 84.9, temporal 92.4, spatial 228 then 156). Three fixes modelled as right and measured as no help, each behind a switch and off: a per-draw cap near the block light (`core:pt_nee_near_cap`, d11/d18), zeroing and counting by one visibility test (`core:pt_restir_vis_det`, d15), counting a neighbour's draw only where the lamp is in its cube's list (`core:pt_restir_lists`, d18). Debug 25 shows where each drawn lamp came from. **Now:** spatial reuse off by default (`core:pt_restir_spatial` 0), to be rebuilt from the GRIS paper with proper MIS counting. The per-sample caps (`core:pt_nee_sample_cap`, `core:pt_nee_near_cap`) take about 25 % off no reuse's lamp light; kept on (fireflies). **d20 (848f0bce3, eye adapting as made):** the new defaults give SVGF 41.4 / 44.8 (again, after RR), RR 46.4, no reuse 40.7 / 41.4 (RR), the old full reuse 30.4 with whole faces black (the gold, the table, the iron): the black faces are gone and RR no longer darkens. Remix is 33.6. What still differs by eye: Remix's floor and table are warm from the lanterns where ours stay blue-dark, its amethyst spills purple over the walls with bloom, and our gold reads flat and bright (no material, row 14). | different | **5** (night interiors) | Pack M: reprojection along motion, visibility reuse, unbiased weights. | RTXDI bridge proprietary: from the paper |
| 7 | Emissive surfaces as lights | Hit by paths, and sampled on indirect bounces through the NEE cache (learned emissive triangles per cell). | Only a light block's lightmap level emits; glowing texels (`_e`, `_s` alpha) light nothing; the G-buffer has no emission channel (plan M2 step 5). **11-27 (11a06c492, d6):** in the path tracer a light block's own surface glows with its texture colour (by texel brightness: a torch's flame, not its stick), and a bounce ray that hits it brings the light back, so amethyst tints its neighbours purple as in Remix. `base:look_pt_glow` (0 off, 2 default; 1-2 closest to Remix, 4 blows out white); the lantern nave unharmed (clipped 0.04 → 0.08 %). Other glowing texels (`_e` on non-light blocks) still light nothing. | partial | 2 | Pack S: an emission channel. Pack M: emissive hits count in the bounce. | MIT (`nee_cache.h`) |
| 8 | Light shapes | Sphere (game point lights at r 4), rect, disk, cylinder, distant, dome; light shaping cones. | Flame points and block faces, calibrated to the lightmap (equal at 5 blocks), capped. | different | 2 | Pack S: physical falloff in a Remix mode, without the lightmap caps. | MIT |
| 9 | Sun and moon | A distant light (the game's, about 2°). | `rt_sun_soft`, 0.012 rad disc, moon by phase and height. | same | 1 | None. | MIT |
| 10 | Sparse rendering | On in the demo (quality 0.3, RTXDI reuse for inactive pixels): a share of pixels traced, RR fills in. | None. | missing | 0 (speed) | Stage C. | MIT |
| **Denoise** | | | | | | | |
| 11 | DLSS Ray Reconstruction | The default chain. It is fed the specular hit distance, combined primary+secondary specular albedo (the demo turns it on for water reflections) and demodulated roughness. | **11-27, 2b268f100 (this branch):** 8701b2865 ported by hand: RR gets the G-buffer's normals, roughness, albedo, specular albedo and hit distance (`set_pt_guides`), and our SVGF runs for non-RR (`Denoiser::run` + `pt_finish`). Dev still has guides estimated from the picture until this branch merges. Proof b2 (b1 ran without the pack: no PT): noise (|px - 3x3 median|) nave 9.69 raw, 3.34 SVGF, 4.68 RR; storeroom 3.45, 0.47, 0.59. At night (d1) DLSS, RR or not, darkens faces whose raw light is bounce fireflies (quartz, gold): the lamps' traced light (pt_debug 19) misses most of the storeroom the lightmap lights (14), including a torch's own table; the denoiser marks every pixel. So the night gap is the lamps' sampling (rows on lights), not the hook-up. | closer | 5 | Engine S-M: bring 8701b2865 over (guides from the G-buffer, `pt_finish`), then the combined specular albedo. | DLSS SDK (already in use) |
| 12 | Non-RR denoiser | NRD ReLAX diffuse+specular on demodulated signals, primary direct, primary indirect and secondary (PSR) instances. | SVGF-style denoiser built (`denoise.rs`), not connected: `path_trace(..., denoised = false)` always. | missing | 3 (non-RR cards) | Engine S: the same commit. | NRD SDK: from the paper |
| **Materials** | | | | | | | |
| 13 | PBR model | MDL AperturePBR parameters into fixed BSDFs: anisotropic GGX, height-correlated Smith, bounded VNDF, Hammon diffuse, thin film; unreplaced textures are roughness 0.7, metal 0.1. | LabPBR 1.3: roughness, F0, 8 metals, porosity, SSS share, normal, AO, height. A texture without maps is rough with F0 0.04. | same core | 2 | Pack S: Hammon diffuse and the legacy defaults in a Remix mode. | MIT (`brdf.slangh`); MDL EULA |
| 14 | The material maps | 2193 entries: 633 normal, 633 roughness/metal, 246 subsurface maps for vanilla's textures. | LabPBR maps load for any texture that has them; our own pack's coverage is not counted here. | different | 5 | Art L: maps for our textures (the game-art skill). For a like-for-like check, a local-only conversion of the demo's maps to LabPBR (never committed). | NVIDIA's pack: private only |
| 15 | Height and POM | Quadtree POM, 64 steps (unused by the demo: its pack has no height maps). | Height decoded, not used. | missing | 1 | Later. | MIT |
| 16 | Subsurface and thin opaque | RTXCR: diffusion profile, transmission, single scattering; thin opaque (leaves, grass) with diffuse transmission. The demo keeps thin opaque out of refractions and secondary rays. | Raster guesses only (`mat_through`, Bliss-style `leaf_sss` off by default); the path tracer ignores SSS. | missing | 4 (sunlit leaves glow) | Pack M: thin-opaque diffuse transmission in `pathtrace.wgsl` from spec.a. | RTXCR proprietary: from Hanrahan-Krueger and SOTO |
| 17 | Glass and water transmission | Translucent material: IOR, Beer-Lambert colour, thin-walled option, TIR-aware Fresnel, rendered through PSTR. | Water: screen-space refraction (IOR 1.33), depth absorption, raster. Glass: blended, no refraction. Neither is traced. | missing | 4 | With row 1: Pack L. | MIT |
| 18 | Coloured translucent shadows | On in the demo (direct and indirect, and in volumetrics). | Stained glass tints sun rays; water and panes pass sun whole. | same | 1 | Check tinted water in the PT. | MIT |
| 19 | Alpha | Alpha test with micromaps (off in the demo), stochastic alpha blend. | Cutout alpha from mip 2 (soft dapple); see-through casts solid when the hit buffer is full. | same | 1 | None. | MIT |
| **Volumetrics** | | | | | | | |
| 20 | Lit air | Froxel radiance cache (48 slices, demo out to 256 m), lit by volumetric ReSTIR with traced visibility, 128-frame accumulation; lamps and the sun both light it; god rays come from it. Atmosphere off in the demo. | Froxel mist (32 slices to 1500 blocks), half-size volumetric light and radial shafts, all from shadow maps; lamps don't light the air (only a raster glow). | different | 3 (lamp beams in caves, beacons) | Pack M-L: froxels lit by traced rays to the sun and to the cube's light list. | MIT |
| 21 | Underwater | `water.conf`: its own medium (transmittance 0.6 / 0.9 / 0.89 over 20 m, anisotropy 0.4). A single camera-keyed medium, so water seen from above has no lit volume (its README). | Raster underwater fog and the water body scatter. | different | 2 | Pack S: the demo's numbers in a Remix mode. | MIT |
| 22 | Situation profiles | Night and dusk EV max -0.5; rain and thunder fog to 10 m, local tonemap shadows 1.75 / 2.0, EV max -1; cave zone fog; settling between profiles. | Weather, cave and biome fog, Bliss-tuned. | different | 2 | Pack S: a profile table in the Remix mode. | demo confs |
| **Upscale and frames** | | | | | | | |
| 23 | DLSS SR / DLAA | Auto quality, preset by DLSS. | Same: Streamline on Windows, NGX on Linux, opt-in builds. | same | 0 | None. | DLSS SDK |
| 24 | Frame generation | DLSS-G, up to 2 interpolated frames; the demo presents on the graphics queue. | `core:frame_gen` is never read: not wired. | missing | 0 (fps) | Engine M: Streamline DLSS-G. Stage C. | DLSS SDK |
| 25 | Reflex | Low latency. | `core:reflex` 1 through Streamline. | same | 0 | None. | SDK |
| 26 | Other upscalers | NIS, TAA-U, XeSS. | FSR 1 EASU, Snapdragon GSR1, our TAA. | different | 0 | None. | |
| **Sky** | | | | | | | |
| 27 | Sky | The game's own sky draws, rasterised into a screen matte and a 1024 cubemap probe; no physical model. Lights the scene only on ray misses (no sky importance sampling). | Physical single-scattering sky (Rayleigh, Mie, ozone), a 128×64 sky-view each frame; miss rays read it. Also no sky importance sampling. | extra in ours | 2 | For the A/B: the vanilla sky colours (stage A's `--mc-121` sky) under the Remix mode. | MIT |
| 28 | Distance fade | `viewDistance` mode 3: coherent noise fade 358.4–409.6 m into the sky. | 1.21.1 fog (`--mc-121`) or our fog with distant terrain. | different | 2 | Pack S: the noise fade in a Remix mode. | demo conf |
| **Water and particles** | | | | | | | |
| 29 | Water surface | A translucent material with animated normals, PSR reflection and PSTR refraction; FFT water sim off; no caustics. | Screen-space or traced reflections (256 blocks), GGX glitter, procedural caustics, Bliss body scatter, wakes. | different | 3 | With rows 1 and 17. | MIT |
| 30 | Particles | Ray-traced "unordered" quads lit by the froxel cache; additive blends become emissive. | Raster quads lit by the lightmap, drawn after the PT composite. | different | 2 | Pack M: light particles from the froxel volume once row 20 is traced. | MIT |
| **Post** | | | | | | | |
| 31 | Tone curve | Local tonemapping (exposure fusion, guided upsampling): the demo sets exposure 0.214, shadows 1.4, highlights 2.5, sigma 3.5, offset -0.1, finished with the **non-legacy BakingLab ACES** (`useLegacyACES` False). | **11-27, 9eba6805d:** `look_remix_grade` 1 is the demo's: BakingLab's ACES (MIT, attributed in `look.wgsl`), three exposures (x 2^-2.5, 1, 2^1.4) through it in gamma 2.2, weights exp(-sigma^2 (l - 0.4)^2 / 2) with sigma 3.5, the fused luma over the pixel's own as its gain (eased under 0.007). Left out: Remix's Laplacian pyramid and guided upsampling; ours takes the weights from the bloom's blur round the pixel (same at large scale, softer at light/shade edges). 2 keeps the 11-26 try. | closer | 4 | Pack S: BakingLab's RRT/ODT fit and the demo's local tonemap numbers in `look_remix_grade`. | MIT (`ACES.hlsl`, local tonemap passes) |
| 32 | Auto exposure | Demo: average mode 0 (mean), speed 10, EV -2.5..+1.5, centre metering 0.75. Runtime default: histogram median, EV -2..5. | **11-27:** grade 1 maps the exposure pass's centre-weighted log mean to grey, clamped to -2.5..+1.5 EV100 in Remix's units (`base:look_remix_units`, our light's units in Remix's as EV: 6.5, fitted on the demo's day frames in r1. Below 2 the mean is mapped to grey and the picture comes out far too dark (luma 32-37 against 153-189), so the demo's day sits past its +1.5 EV clamp: a fixed exposure by day. Day poses at 6: -10 and -14 luma (the cherry pose is framed otherwise in the Remix frame, mostly white haze: the fit rests on the cathedral; at 12800 Remix's is still an orange sunset where ours is night blue, a clock gap of its own); the nave stays 56-68 darker under every grade, Bliss's too, so that gap is the light, not the grade), times 0.214. Left out: Remix clamps each pixel's EV before the mean and darkens off-centre pixels rather than weighting them; speed is ours (0.8-2.5 s). | closer | 3 | Pack S: mean mode, centre metering 0.75, speed 10 in the remix grade. | MIT |
| 33 | Bloom | Demo: 8 steps, threshold 250, burn 0.1, so nearly off by day; the night profile drops the threshold to 1 with burn 1.5. | 6-level pyramid always mixed in (`base:look_bloom` 1). **11-27:** grade 1 has none (the day's threshold 250 leaves none); the night profile (threshold 1, burn 1.5) is still to do. | partly | 3 | Pack S: threshold and burn per profile in the remix grade. | MIT |
| 34 | Post fx | Motion blur (4 samples), chromatic aberration 0.02, vignette 0.6 (`rtx.postfx.enable` default on; the demo leaves it). | None of these by default. | missing | 2 | Pack S: the three in the remix grade (check on the 5090 whether the demo's menu has them on). | MIT |
| 35 | Grading | Colour grading off. | White balance by sun height, split warm, sun saturation, Purkinje night shift. **11-27:** grade 1 has no Purkinje, no saturation after the curve (as the 11-26 try). The light's own grading (sun warmth, white balance) is before the exposure and stays. | partly | 3 | Pack S: all off in the remix grade. | |
| **Our extras** | | | | | | | |
| 36 | Not in Remix | Remix runs on any D3D9 game but only on RTX. | Soft raymarched clouds and their shadows, physical sky and sky events, procedural caustics, raster fallback (cascades, PCSS, contact shadows), Mac, Android and wgpu paths, traced LOD tiles to 1100 blocks. | extra in ours | | Keep. | |

## Order for stage B (biggest gap for the least work first)

1. **RR on real guides** (row 11, engine S-M): bring 8701b2865 from `claude/rt-path-tracing`; also fixes ENGINE_CHANGES.md:239's claim. Then the denoiser for non-RR cards (row 12) comes with it.
2. **The remix grade matched to the demo** (rows 31-35, pack S): the BakingLab ACES, the demo's local tonemap numbers, mean exposure with centre metering, bloom threshold 250 / burn 0.1 (night 1 / 1.5), our grading off. Then shoot one A/B against the demo at stage A's poses.
3. **Thin-opaque leaves and grass** (row 16, pack M).
4. **Traced water and glass** (rows 1, 17, 29, pack L) and **models, mobs and the held item in the BLAS** (row 1, engine L).
5. **Lit air from traced lights** (row 20, pack M-L), then particles from it (row 30).
6. **More bounces** (row 2), judged on a dim interior.

**Reordered 11-27 (d1, d2):** **better many-light** (row 6: visibility in the reuse, reprojection along motion) moves up to 3, before the leaves: at night the traced lamps miss most of an interior the lightmap lights, which also leaves the noise DLSS darkens. With it, glowing blocks as lights (row 7: amethyst, the demo's storeroom's main light).
7. Materials (row 14) run beside, as art work; the like-for-like check uses a private conversion of the demo's maps.
8. Stage C: sparse rendering, frame generation (rows 10, 24).

Not checked yet: the demo's in-game menu state (graphics preset, post fx), and whether its dome light is
light-sampled. Both can be read from the demo's Remix menu on the 5090, without typing into the Welcome box.

## What the Remix Minecraft demo turns on (E:\RemixMC, read 11-27)

The demo is the `rtx-remix-renderer-0.1.1` Fabric mod plus the `RTX-Remix-Materials-0.61.0` resource pack, with
the runtime's `rtx.conf` and per-situation profile confs. Values as shipped:

| area | what it sets |
|---|---|
| Materials | 2193 pack entries: 633 normal maps (`_n`), 633 specular/roughness maps (`_s`), 246 subsurface maps (`_sss`). Emissive from the vanilla texture's own light blocks. |
| Integrator | NRC (neural radiance cache, scene bounds 600 m, self-training attenuation 0.1) with SHaRC (spatially hashed radiance cache, 1000-frame accumulation) as its fallback; RTXDI with reuse, sparse rendering at quality 0.3. Bounces by quality preset. |
| Denoise / upscale | DLSS Ray Reconstruction (`combineSpecularAlbedo` on); the RR preset owns the DI sampling settings. Quality presets low / medium / high / ultra set bounces, volumetrics, the NRC tier and the DLSS profile. |
| Exposure and tone | Auto exposure, speed 10, EV -2.5..+1.5, centre metering; local tonemapper (exposure 0.214, shadows 1.4, highlights 2.5); bloom threshold 250, burn 0.1. |
| Volumetrics | Froxels to 256 m; atmosphere off (the sky is Minecraft's). View-distance fade 358.4-409.6 m. Scene scale 0.01 (1 block = 1 m). Opacity micromaps off. |
| Translucency | Translucent shadows on; thin-opaque subsurface for leaves, grass and the like. |
| Profiles | Night and dusk: EV max -0.5 (night also bloom threshold 1, burn 1.5). Rain and thunder: fog to 10 m, local tonemap shadows 1.75 / 2.0, EV max -1. Underwater: its own volumetric medium (transmittance 0.6 / 0.9 / 0.89 over 20 m, single-scattering albedo, anisotropy 0.4). Caves: a zone fog. Settling and view-distance blending when a profile changes. |
| Known limit (its README) | One global homogeneous medium keyed to the camera: water seen from above has no lit water volume. |

## Stage A: what is still outstanding (11-27)

| item | state | owner |
|---|---|---|
| Ice cave light by load order | Fixed: 06db07c8f, 820fdd006, b31b921d1. a14 (13 poses): cave 10,463 cells 100% equal to Minecraft's stored light; tb2 (there and back, stone placed while the cube is provisional) 100%, the stone's row dark as Minecraft's; m1w (storeroom, then the cave) 10,463 of 10,463 equal, mean 0.00. | rtx-parity, done |
| Shade under tree crowns | Fixed: crown 9,043 cells and the giant tree 146,893 cells 100% equal (b31b921d1: Minecraft's stored sky light for cubes the server never loads). | rtx-parity, done |
| Every pose a little brighter | Was +1.2 to +7.7 mean luma. Fixed: 1.21.1's lightmap under `--mc-121` (de376d47d) and leaves' dark mips from launch; a17: -1.1 to +5.6, most poses +1 to +3. The nave's rest is stale stored light in the demo world (vanilla draws it, we relight); rain's sky and fog are greyer than vanilla's. | rtx-parity: rain sky; the nave only if we keep imported light until a block changes |
| Canopy pose camera | The pose's view sits a little off vanilla's (eye height or the decimal teleport). | rtx-parity |
| Frozen lake through the ice cave's opening | More detail than vanilla's dark water. | rtx-parity |
| Stand-ins | Pointed dripstone, leaf litter, rails, ladders, candles, beds (air); fences and walls (full blocks); sculk sensors (stone). Missing-block batches 1-5 are in the branch but not yet seen in a run. | rtx-parity (the missing-blocks batches) |
| Far crowns and DH slices | Distant terrain is off in stage A shots; the far crown file and slices are its work. | Distant terrain builder |
| Demo world's missing chunks (water pose x >= 1232, z >= 240; vista peaks) | **Built 11-27 02:53:** `E:\stageA\demo_world_gen` = demo_world + 3,275 chunks of `bliss_m2_save` + `dh0.bin` (23,040 sections); Bliss's runs import it. Its DH data is real (with trees) only round the generated chunks; elsewhere coarse fill without features (lod-ab, 11-27), so far forests and the pink peaks need a save whose DH generator mode was FEATURES, then `build_gen.sh` again. | rtx-parity with Bliss builder |
| Bliss's trunk cells (x~298, z~73, y 156-199) | Their build lacks d3a3b68b2, so they see stored open-sky light; recheck on a build with the fixes. | Bliss builder, rtx-parity confirms |
| A cube saved at the loaded edge lacks side light | Possible (Weft bug) row, later. | rtx-parity, after stage A |
| Moon phase | `--mc-moon` matches; stage A shots unaffected. | done |
| Ready to merge | Merge dev, niced `cargo check --workspace --all-targets`, hash copied from git. | rtx-parity |
