# Bliss gap table: feature by feature (2026-11-26, re-read of Bliss v2.1.2)

Ronald (11-26): "pull that code again and then read it again. Then compare like the features to
ours ... see what's still missing ... why is stuff different". Then: "the more controlled we can do
our testing, the better we can figure out where the differences are": one change per A/B, with
everything else pinned.

**Source.** Ronald's instance runs **Bliss v2.1.2** (`chiacraft-archive/references/shaders/bliss/pack-v2.1.2`,
his settings in `ronald-settings-1106.txt`: Hejl, SATURATION 0.3, Sun_temp 4300, sun 250000,
moon 200, Haze 1.25, DOF 3, SSS_TYPE 3, his eight fog-hour values). The git clone
(`Bliss-Shader-git`) was fetched 11-26. Stable is still `81e403e` (21 Jan 2026), and 218 files
differ from v2.1.2. Unstable is `5609760` (23 Nov 2026, "add DH texture support"), 482 commits
ahead of Stable. **This table is against v2.1.2, the version in his shots.** Unstable's changes are not
matched.

**Licence.** "© Chocapic13, all rights reserved". Below is the method in words, maths and
file:line refs only; none of its code goes into the repo.

**Ours** is dev `c56b16a9d` with the defaults: `look_sky_phys` 1 and `look_chain` 1, so the land
lights from `light_on_bliss` and the sky from `atm_march`. The 11-25 list this replaces (in git
history) was written before most rebuilds landed. Many of its biggest gaps (the sky march, the
sun and ambient from the sky, the fog units and hour table, the clouds' three layers and lighting,
the water waves and glint) are now **same method**. The rows below say which.

**How the rows were made.** Five reads of v2.1.2 against today's code, one per area (fog,
lighting, clouds, water, sky and post), each with its full table below. Status: same / different /
missing / extra-in-ours. Impact 1-5 is my estimate of how much of the frame it changes in the
matrix poses. No impact has been measured yet: each one gets its measured share from a one-change
A/B (below) before any tuning.

## Top gaps across all areas, ranked by how much they change the picture

| # | Gap | Area | Status | Impact | What it takes |
|---|---|---|---|---|---|
| 1 | **Shade AO.** Bliss's corner AO curve min((1−o²)^5, SSAO^6) on indirect light only (vanilla levels 1 / 0.815 / 0.418 / 0.107). Ours is a linear 1 / 0.82 / 0.64 / 0.45 table (world.wgsl:4), with SSAO off (its denoise 4f9ad6cd1 is not in dev) and the post `contact` + `far_ao` passes darkening the whole colour, sunlit faces and fog included | lighting | different / extra | 4 | Pack: the curve (1 line); bring in SSAO's denoise; remove the two post passes |
| 2 | **Water floor not dimmed by the body.** Bliss also multiplies the floor by the body pass's mean transmittance (fogBehindTranslucent_pass.fsh:211, 274 → composite1.fsh:1333). Ours leaves it out (world.wgsl:1338), so shallows are 2-4× too bright ("Bliss lakes navy, ours light") | water | missing | 5 (water poses) | Pack, about 6 lines |
| 3 | **Fog droplets' Mie at 30×.** `BLISS_AIR` multiplies the 300·d·8 droplet term (look.wgsl:3575); Bliss scales only the plain air by 24·Haze (overworld_fog.glsl:261). Looking toward a low sun in mist the glow is about 3× and banks dim 20 % more | fog | different (bug) | 4 (mist, low sun) | Pack, 1 line |
| 4 | **Far (DH) crowns get no SSS.** Ronald's Bliss gives DH leaves SSS 1.0 whatever SSS_TYPE (DH_solid.vsh:73-76), so back-lit far forests glow; ours returns before any leaf term on far land (world.wgsl:641-646) | lighting | missing | 4 (vistas, low sun) | Pack, about 30 lines (reuse `leaf_sss`) |
| 5 | **Cloud grain.** Ours: half-size march (`core:cloud_res` 2), white-hash dither, one bilinear tap. Bliss: full size, blue noise / R2 dither, 5-tap depth-aware filter before TAA (composite3.fsh:133-185) | clouds | different | 4 (sky) | Pack mostly, plus a cost bench for cloud_res 1 |
| 6 | **Bloom radius.** Bliss gathers 7 mips (weights 1, ½, ⅓, 1/5.5, 1/8, 1/10, 1/12) out to about screen-wide: a soft veil and wide halo. Ours has 4-6 tent levels from half size, about 100 px | post | different | 3-4 | Engine: the level count (`post.rs` Pyramid); pack: the blur and weights |
| 7 | **Far (LOD) water still the old look.** `far_water_lit` (world.wgsl:2017-2039) uses the old navy ×0.35 and capped glint, so the colour and the sun path change at the LOD line | water | different | 4 (vistas over water) | Pack, about 15 lines |
| 8 | **Under water and Snell's window.** The surface from below is opaque teal (world.wgsl:1389-1393), and the under-water fog is hand teal with noise beams (look.wgsl:3858-3897). Bliss has per-colour absorption, an 8-step march and shadowed caustic beams | water + fog | missing / different | 4 (under-water poses only) | Pack, about +60/−35 lines |
| 9 | **DOF.** On in Ronald's profile (DOF_QUALITY 3, focal 1.9, autofocus on the centre depth; composite11.fsh:102-174); ours has none | post | missing | 3 | Engine post stage + pack, about 1 day |
| 10 | **Distant haze less blue.** Ours weights the air's added light by the per-colour transmittance (look.wgsl:3579); Bliss uses one grey running mean (overworld_fog.glsl:267). At 2000 blocks blue keeps 0.13 in ours, 0.43 in Bliss | fog | different | 3 (vistas) | Pack, 1 line |
| 11 | **Fog under a canopy or in a ravine.** Bliss weakens the fog's dimming by the eye's sky light cubed (overworld_fog.glsl:246); ours always applies it in full | fog | missing | 3 | Pack, about 6 lines (eye sky light is in the scene) |
| 12 | **Cave fog inverted.** Ours uses 1−x where Bliss uses x (composite3.fsh:385), and measures against the LOD distance, not the render distance | fog | different (bug) | 3 (caves) | Pack 1 line + one engine scene value |
| 13 | **Shadow map near resolution and leak snap.** Bliss's distorted 2048 map gives about 110 texels per block at the feet, against our 12.8. It also snaps the lookup to block centres where sky light is under 0.1, its only leak guard we lack | lighting | different / missing | 3 | Snap + bias: pack, 10 lines. Distorted map: engine, 1-2 days |
| 14 | **Plants lit from the top.** Every plant quad gets an up normal (world.wgsl:383); Bliss keeps the blade's own normal for the sun | lighting | different | 3 (grass, crops) | Pack, about 6 lines |
| 15 | **Cloud depth.** `soft_pixel` writes the old deck's depth (sky.wgsl:533-537): fog marches cloud pixels the wrong length, TAA reprojects them at the wrong height, and land past 4 km gets clouds over it | clouds | different (bug) | 3 | Pack, small |
| 16 | **Reflections.** No sky+clouds map, so off-screen reflections have no clouds. `reflect.wgsl` bends the reflection with the old waves and applies Fresnel twice ((1−F)²) | water + clouds + sky | different (bugs) / missing | 3 | Blend fix: pack, about 40 lines. Sky+clouds map: engine + pack, about 1 day |
| 17 | **Glass, ice and stained glass.** No Fresnel, sky reflection, glint or SSR; stained glass blends toward its colour instead of tinting what's behind | water | different | 3 (where present) | Pack + an engine blend change for the tint |
| 18 | **Bloomy fog from a second march** (`bank_hidden`) with no cave or storm terms; about 0.6 of the picture mixed to bloom underground at night | fog | different | 3 (caves) | Pack: ×(1−cave_k) now, then the main march's transmittance |
| 19 | Sharpening on HDR before the curve (Bliss: CAS 0.4 on display values) | post | different | 2 | Pack, about 20 lines |
| 20 | Coloured translucent shadows missing; water, ice and glass cast no sun shadow | lighting | missing | 2 | Engine, medium |

Smaller rows (impact 1-2: fog hour windows 0.8 MC hour early, rain border fog, fog behind
translucents, moon light × height, exposure metering, TAA, caustics, parallax and flowing water,
cloud reach and noise basis, sky-light gates on mobs and particles, lightning) are in the area
tables.

**Check first (could be a 3):** the sun path's lean. Bliss uses sunPathRotation −35
(settings.glsl:123); ours uses `.tilt(35.0)`, and the 11-25 cave shot had the lit sides swapped.
One noon shot of a lone pillar in both settles it.

## Extra layers of ours to remove (from the area tables)

- The post `contact` and `far_ao` passes (once SSAO is on).
- The `bank_hidden` second march.
- The froxel volume, still built at Max.
- The cloud shadow map (cloud_shadow.rs and `fs_cloud_shadow`). It still renders every frame although nothing reads it on this path.
- `soft_march` and its parts, the 64³ Perlin-Worley atlas, `cirrus()`, the blocky pack clouds.
- `reflect.wgsl`'s copy of the old waves, its 5-tap blur and its upward sky search.
- Rain rings on water.
- The lightning light on the ground and the global flash.
- The second sun lobe in rain.
- `placed_in_fog` / `held_in_fog` (ask first).
- The dead non-chain and non-`sky_phys` paths, about 450 lines.

## How each gap gets built and measured (one change per A/B)

- **Bliss side.** A live Bliss v2.1.2 on the 5090 in Windows: Prism instance `bliss212` (Fabric 0.20.1,
  Iris 1.8.14, Sodium 0.8.13, DH 3.3.3, Ronald's settings; data on `E:\bliss\mc`). It uses the RTX
  session's demo world, so stage 1 and stage 2 share poses. For an A/B, one Bliss setting is
  toggled in its `.txt` (for example SSS on DH, DOF_QUALITY −1, BLOOM_STRENGTH 0) and the same
  feature is toggled in ours. That gives each feature's measured share of the gap.
- **Pinned for every pair:** pose (position, yaw, pitch), FOV 70, 1920×1080, hour, weather, the MC
  vanilla textures, clouds off unless the clouds are tested, and exposure held (`base:look_auto_exposure 0`
  in ours, a fixed exposure in Bliss).
- **Score:** per pose, mean CIE76 ΔE and SSIM on luma (`tester-tools/sheets/lk_match.py`), plus
  each sheet looked at full size before a number is reported.
- Final per-pixel calls wait for the RTX session's report that the plain look matches.

## Build order

1. Quick pack fixes with a clear Bliss source (gaps 2, 3, 10, 11, 12, 14, 15 and the AO curve of 1),
   one commit each, A/B'd as a batch against the dev baseline, then one at a time where the batch
   moves a pose.
2. Far crowns' SSS (4), far water (7), cloud grain (5).
3. Engine: the bloom levels (6), then DOF (9), then the sky+clouds map (16).
4. Under water (8), shadow map (13), glass (17), coloured shadows (20).

## Built on `claude/bliss-parity-1126` (11-26)

| Gap | Commit | What | Left |
|---|---|---|---|
| 1, 2, 3, 10, 11, 12, 14 | 743a9b6ea | AO curve, water floor × body, droplet Mie, grey haze, eye-sky fog, cave fog, blade normals | 1: SSAO on by default once judged |
| 1 (SSAO) | fead39273 | SSAO denoise cherry-picked from look-speed (4f9ad6cd1); `base:look_ssao` 1 hands the `contact` and `far_ao` passes over to it | default still 0 |
| 19 | cfd060187 | CAS on display values | |
| 4 | 7e6dfad3d, 2484b14e1 | far crowns' SSS: the sun's, and the sky's from SSAO's second term (with `base:look_ssao` on) | |
| 7 | 5f2b3f72b | far water as the near water | |
| 5 | a8dcdf7a1 | IGN dither, 5-tap depth-aware gather | full-size march: a cost bench |
| 6 | d7abd08f6 | 8 bloom levels, Bliss's weights (engine) | |
| 18 | 14577e3e6 | bloomy fog × eye sky light | |
| 15 | 219ef8e39 | cloud pixels' depth at the low layer | |
| 13 | 765f0e242 | leak snap under low sky light | distorted map (engine) |
| 9 | d63340efd | DOF post effect `base:fx_dof` | |
| 8 | 029372028 | under-water absorption, 8-step march, Snell's window | |
| 17 | b08d1d895, 211055527 | glass and ice: Fresnel, sky mirror, glint; stained glass tints the solid world behind by its hue (Glass_Tint); over the sky the sky map (421debc0c) | the sky map has no sun/moon disc or stars: as Bliss's (deferred.fsh:260 marches the air alone, the clouds go over it; its glint draws the sun), so none to add |
| extras | b8a80baa9, f9290f0cc | no rain rings on water, no global lightning flash, one sun lobe in rain; the old cloud shadow map stays open (unread) | froxels (water's `mist_kept` reads them), `bank_hidden` (same method, a cost only), soft_march and its atlas, dead paths |
| 16 | 2a60ec70c | sky+clouds map (engine `client/sky_map.rs`); water and glass mirror it; `reflect.wgsl` swaps only the sky share (no double Fresnel, no upward screen search) | under cover the swap assumes the open-sky dimming |
| 20 | 7b8084cd0 | shadow tint maps in the near cascade (engine) and `fs_shadow_tint`; the Bliss sun term takes the nearest pane's colour | far cascade none |
| moon (ranked list #8) | 9ae586be8 | the night lit by phase alone (Bliss's linear \|4 - phase\|/4), from straight opposite the sun; the engine's night shadows from there too (`pack.cfg` `moon_opposite_sun`) | the drawn moon still lags by phase (kept); Bliss's night blue to confirm in a valid night shot |
| fog hour windows | 24c554015 | `day_ticks` undoes Minecraft's celestial warp (Newton), so Bliss's morning/noon/evening/night windows and the stars run on world ticks; they sat ~800 ticks early | |
| clouds off = none | b66822ed1 | `bc_on()` (`scene.soft_clouds.x`): with the clouds off, Bliss's cloud shadow (land, fog) and their share of the sky map and the sky's averages are gone too, as Bliss with VOLUMETRIC_CLOUDS off; rain at noon put the sun out with no cloud drawn | |
| sky gates on bodies (ranked list #9) | cb7dbf6a4 | `sun_on_body` on the Bliss path: the map, past it (L - 0.8) x 25, no sky-light gate under the map (particles already Bliss's in `light_weather`) | |
| sun path lean (verify) | 628e514ea | sign worked out: Iris/OptiFine's sky is Ry(-90) Rz(sunPathRotation) Rx(celestial), so Bliss's -35 puts noon at (0, 0.82, +0.57); ours `.tilt(35)` via Ry(heading 0) Rx(tilt) Rz(turn) gives the same. The A/B runs had `--mc-days`, which drops our lean entirely: they now run `--bliss-sun` (lean kept, Minecraft's clock); `day_ticks` reads the turn along the leaned path | |
| water floor fogged twice | 18875fa05 | with one fog on, the water's floor drops `haze_veil` and `mist_kept` (the one fog veils the whole pixel to the surface); the mist volume (`froxels`) is now unread on the Bliss path | the froxel pass still runs there: a cost only (`core:froxels` off on the Bliss path is a settings call) |
| exposure metering | 9333066c3 | on Bliss's chain: even weight over the central 70 % (ours weighed the middle 3x over the whole view), eased both ways at 0.95/frame (τ 0.33 s; ours 0.8 s up, 2.5 s down) | still the 1/64 level, 64 grid taps (Bliss 1/32, 50 R2 taps): small for a geometric mean |
| SSR: the normal it uses | 2ee6a2913 | on the Bliss path the post reflection takes Bliss's wave normal (a copy of the pack's `wave_bliss_normal` and its `bc_b` noise, same constants, since post effects can't call the pack), so the mirror ripples on the same pattern as the surface | none on the Bliss path (its composition was already the swap) |
| caustics (top-20 #5) | 70e6690b4 | on the Bliss path Bliss's: the floor point slid along the light to y 0, the three wave taps folded ((\|2n-1\|x2-1)^2), exp((1+5 sqrt large)(mean-0.5)); scales the floor's direct share by mix(1, C+0.25, clamp(depth)) | the direct share is estimated from the palette (the floor is the screen's lit copy); the beams under water too (next row) |
| flowing / sloped water | 2a1357ddd | on the Bliss path faces with \|n.y\| < 0.9995 take Bliss's waves looked up at xz - (y + 3t) x the face's way, turned from up onto the face | parallax: next row |
| water parallax | c8405d30e | on the Bliss path the wave lookup slides back along the view by 2h x 16.5 (one step, PW_DEPTH 1.5, 2 points), in the pack's water and in the screen reflection's copy | level faces only: Bliss's also runs on falls in their own frame |
| indoors gate on the sky mirror | b39c9c59d | on the Bliss path water and glass mirror the sky x (1 - (1 - min((lm - 0.6) x 3, 1))^0.5)^2: none under a roof (ours kept 0.15) | |
| SSR blur | e87e76df0 | on the Bliss path the water's screen reflection takes the hit's one sample, unblurred, as Bliss's (the 5-tap blur stays off that path) | Bliss reprojects last frame's picture; ours this frame's |
| fog behind translucents (tinted panes) | 8aaddd28d | on the Bliss path what a tinted pane (alpha 0.1 or more) shows behind it takes the one fog from the eye to it (`one_fog` on the solid copy's point, or to the march's far end for the sky map), then the pane the one fog to it in `fs_pre_taa`: Bliss's two passes | panes under 0.1 alpha and water still blend over the framebuffer (water has its own absorption); the fog march now compiles into fs_translucent (watch its compile time) |
| caustic beams under water | 06259857c | the under-water march's beams take Bliss's caustics (`caustics_bliss`, now in look.wgsl) at each step's world point, x mix(0.25, 10, bubble) + 0.75 as before; the ridged-noise stand-in is gone | |
| cloud march resolution | 4ee536844 | `core:cloud_res` is a part of the Effects quality row (Video: "Cloud detail", half or full): one ray per pixel at Max and Ultra, as Bliss's VL_RENDER_RESOLUTION 1.0; half below | the engine default stays 2 (no preset chosen): A/B runs pass `--config core:cloud_res=1`; cost to measure (`/videocosts`) |
| lamps' glow in the air | this commit | on the Bliss path `held_in_fog` and `placed_in_fog` give none (Bliss's LPV_VL_FOG_ILLUMINATION off); a held torch still lights the land | |
| far haze (Manager 11-26: "our clear and green far land vs Bliss's haze") | checked, no change | the air term matches Bliss term by term (rL/m coefficients x 24 x Haze 1.25, height falloffs, fogPhase x5 and Rayleigh phase, AveragedAmbientColor = land_ambient, grey running mean, land x atmosphereAlpha via CLOUDS_INTERSECT_TERRAIN, sky marched to 4096 on both sides). Measured on g3 coast_north (shaded 10 % of pixels, near to ~250 blocks): the haze adds blue +61 (ours) vs +67 (Bliss). What differs is (a) the far land itself (ours is not the demo world past the import: RTX's far grid) and (b) the shade under it: ours (16, 52, 20) green and twice as bright, Bliss (7, 26, 36) teal | (b) is the shade fill (AO / sky facing / SSAO): run h1 (debug 2 and 3 at coast_north, coast_east, cherry_noon) splits it |
| sun path (s1, 11-26) | checked | noon shadows fall north, morning shadows west, and the noon sun sits where aimed: matches Bliss's -35 | |
| night share on the Bliss path | 9b812417d | `palette_now` and the sky keep Bliss's night as marched | n3 (look_chain_night 0) = n1 (0.08) to the pixel: neutral at storeroom and lighthouse; the lighthouse gap (ours 12 21 39, Bliss 10 29 89) is elsewhere (moon light, the lamp) |
| bent near shadow map (`core:shadow_warp`) | 9b812417d, 58187c200 (texel fix), on by default again | Bliss's log distortion in the pack's shadow vertex stages and lookups, 128 blocks | w1: on, sunlit faces 60-120 blocks out went dark: the offsets used the bend factor f, not the bent texel (f^2 / (f - r f'), 3-4x larger there). w2 after the fix: the far faces lit as off, near shadows crisper, coast dE 18.3 on vs 18.7 off |
| far land light (ranked list #7) | deferred | the LOD mesh comes from worldgen samples with no light at all; far overhangs and lamps need the mesher to work out sky exposure per quad (engine, medium-large) | impact 2 |
| far-cascade tint | deferred (decided 11-26: kept out; a new Scene field in every prelude for a few pixels of tint past 80 blocks) | coloured shadows only within the near map's 80 blocks; a far tint needs its own cached pair, a fourth buffer set and a Scene field (~60 engine lines) for glass > 80 blocks off | low impact |
| import shapes in the A/B runs (g9, 11-26) | runs only | the runs drop `--import-mc-full-shapes` (RTX batch 3 brings stairs, slabs, walls and fences in their own shapes): mean dE 15.5 to 15.3, SSIM 0.743 to 0.759; nave_day SSIM 0.536 to 0.637, nave_sunset 0.658 to 0.780. Now the runs' default (`weft_run.sh` FULL_SHAPES=0) | nave_day floor still shaded and cooler (blue-grey) where Bliss's is sunlit warm: k6 takes debug 1, 7 and 17 there |
| (build) | 22ef0fcdd | the Windows crash: NVIDIA's Vulkan compiler (621.40) faulted (null read in nvoglv64.dll) building the `clouds` pipeline, whose shader took a bindless texture as a function argument (a8dcdf7a1's `cloud_view_depth`); indexed inside instead. The stack sizes tried (bf9dbeea0, 5918b2c9e) were not it and are taken out | |

---

## Sky, sun, moon, stars and the post chain: Bliss v2.1.2 against ours (11-26, dev c56b16a9d)

Read by the Bliss parity builder itself (the reader for this area never ran). Method only, no
Bliss code. Bliss paths: `pack-v2.1.2/shaders/`. Ours: `mods/base/shaderpack/`, the engine's
`crates/engine/src/post.rs`. Ours with `look_sky_phys` 1 and `look_chain` 1, which are the defaults.

**Since the 11-25 list.** The sky march (section 1 there), the sun's and the moon's light (2), the
ambient from the sky's average (3), the sun disc (4), Bliss's moon (5), the stars' fade (6) and
the rain sky (7) are all rebuilt to Bliss's method. Look in `atm_march` look.wgsl:554-597,
`atm_mean`/`atm_background` look.wgsl:604-665, `atm_rain` look.wgsl:626, the disc at
sky.wgsl:1400-1410, `bliss_moon`, and the stars at sky.wgsl:1088-1113. In the post chain, exposure,
Purkinje, Hejl and saturation were already Bliss's. What is left is mostly the wide bloom, DOF,
sharpening and TAA.

### 1. Table

| Feature | Bliss method (v2.1.2 file:line, Ronald setting) | Ours (file:line, setting + default) | Status | Why the pictures differ | Impact |
|---|---|---|---|---|---|
| Atmosphere march | Single scattering, 10 view × 4 light steps, Rayleigh (5.8, 13.5, 33.1)e-6, Mie 3e-6 HG g 0.8, Bliss ozone at 35 km, linear Rayleigh phase (0.1μ+0.28)/π, light ray along ½sun+0.1 at 1/ln2 depth, ground darkening (lib/ROBOBO_sky.glsl:95-165, deferred.fsh:247-267) | `atm_march` look.wgsl:554-597, the same constants and steps; planet 6371/6481 km vs Bliss's 6731/110 | same | Planet radius is harmless | 0 |
| Multiple scattering | Phaseless, ×low_sun 1-1.8, lit by 0.75 × last frame's average sky, floor (0.5, 0.75, 1)×0.0005 (ROBOBO:130-156, deferred.fsh:260) | `s_multi * background`, `atm_background(mean)` look.wgsl:590, 659; ATM_FLOOR look.wgsl:457 | same | Ours recomputes the average each frame instead of keeping a 6 % history: a little less smoothing | 0-1 |
| Sky map resolution and history | 256×256 equirect, v linear in y, 6 %/frame history (deferred.fsh:371-377) | 128×64 rows bunched to the horizon (`fs_frame_look`, sky.wgsl), no history | different (small) | Ours is sharper at the horizon and has no blue-noise jitter to average away | 0 |
| Sky + clouds map (for reflections and the average) | A second 256² map with clouds and VL fog (deferred.fsh:271-297) | none: reflections fall back to `sky_color` without clouds | missing | No clouds in water and SSR fallbacks (shared with the clouds and water rows) | 3 |
| Sun light on land | blackbody(4300)×250000 (Ronald)×T(25-step march)/2133, handover over ±2.9° (deferred.vsh:156-168) | `land_sun`, LAND_SUN 2.86 × 4300 K × T (look.wgsl:461-462) | same | | 0 |
| Moon light | blackbody(15000)×200 (Ronald)×\|4−phase\|/4, opposite the sun, no height factor | LAND_MOON, but × the moon's height and our orbiting moon (lighting.md) | different | Nights dimmer when our moon is low; lit side differs | 1-2 |
| Sun disc | drawSun: radius ~1-1.7°, edge smoothstep³, land sun /0.000882 × 0.62, cut by atmosphereGround (lib/sky_gradient.glsl:3-5, composite1.fsh:946) | sky.wgsl:1400-1410, the same (`look_sun_disc` 1) | same | | 0 |
| Moon disc | drawMoon: ~2° disc, 8 fixed phase lights, grey floor, hides stars (sky_gradient.glsl:7-32) | `bliss_moon` in the gradient replaces the body when `land_from_sky` (sky.wgsl:1391-1393) | same | | 0 |
| Stars | Hash grid ~0.19°, 1 % lit, ×10 × clamp(−2 sun.y) under the sky (stars.glsl, composite1.fsh:943) | sky.wgsl:1088-1113, the same fade and scale; our extras (Milky Way, aurora, meteors) stay | same (+ ours) | Our extras show where Bliss is a plain navy; kept by design | 1 |
| Twilight and night sky | Fake sun path, sky-lit floor, moon at −sun | From the march (palette floor removed) | same | Remaining twilight gap is in the land's light/exposure, not the sky | 0-1 |
| Rain sky | mix toward the sky's average × (0.7T+0.3), horizon-weighted, fades above the clouds (deferred.fsh:262-264) | `atm_rain` look.wgsl:626 | same | | 0 |
| Lightning | (77,153,255) point light at the bolt, falloff exp(−10(1−(1−d/300))) — v2.1.2 computes it but the land term is never added (lighting.md) | global flash on ambient look.wgsl:1034/1056, bolt and cloud glow | extra-in-ours | Brief whole-scene flashes Bliss lacks | 1 |
| Rainbow | none | sky.wgsl:968-1009 | extra-in-ours (feature) | Kept | 0 |
| Auto exposure | Geometric mean of luma, 50 R2 taps on the central 70 % of a 1/32 bloom mip, eased 0.95/frame; exposure 0.18/log2(2.5L+1.045)×0.62 (deferred.vsh:225-269) | `fs_exposure` post.wgsl:292 (geometric mean of the narrowest pyramid level, centre-weighted, τ 0.8 s up / 2.5 s down), `bliss_exposure` look.wgsl:399 | same curve, different metering | Metering area and easing differ; a sunlit edge or bright sky can shift the eye a little differently | 1-2 |
| Purkinje | rodExposure from the capped blue luma, blends dark pixels to (0.4, 0.7, 1)×5 luma (composite11.fsh:147-161) | `bliss_purkinje` look.wgsl:405 | same | | 0 |
| Tonemap | ToneMap_Hejl2015 (Ronald; default AgX minimal), 0.85 in, 1.75, white 3, then exact sRGB (color_transforms.glsl, composite11.fsh:164) | `hejl_bliss` look.wgsl:4309 + `finish_picture` look.wgsl:4417 | same | (`HEJL_TOE` is only on the non-chain path) | 0 |
| Saturation | SATURATION 0.3 (Ronald) after the curve, on exact-sRGB values, Rec.601 luma, CROSSTALK 0 (composite12.fsh:126-132) | `finish_picture` look.wgsl:4433-4441, 0.3 on gamma-2.2 values | same (≈) | Gamma 2.2 instead of the sRGB curve: darks a little more saturated | 0-1 |
| Bloom: source (built d7abd08f6: 8 levels, Bliss's weights) | 7 mips (composite4-10), bicubic reads; gather /3/bloomWeight (composite11.fsh:81, 140); weights 1, ½, ⅓, 1/5.5, 1/8, 1/10, 1/12 | Pyramid from half size, `core:bloom` 4 or 6 levels, 3×3 tent up with BLOOM_SPREAD (post.wgsl:243-284, post.rs:244) | different | Bliss's widest levels reach ~screen-wide: a soft veil over everything and a wide halo round the sun, sky and lamps. Ours stops at about 100 px | 3-4 |
| Bloom: how it is added | (mix(col, bloom, VL_abs) + bloom × lightScat) × exposure; lightScat = clamp(0.5 × E^0.2) × vignette(1.5−2r²) (composite11.fsh:137-154) | `chain_light` post.wgsl:535-560, the same formula | same | | 0 |
| Bloomy fog | VL_abs = (1−fog T) × BLOOMY_FOG 1.25 × 0.75 × (1+rain) × (1−0.3 purkinje) × edge (composite11.fsh:152) | `bloomy_fog` post.wgsl:457 from a second march (`bank_hidden`), no caves or storms (fog.md) | different | Covered in fog.md | 2-3 |
| DOF | DOF_QUALITY 3, focal 1.9 (Ronald); autofocus from the centre depth (rodExposureDepth.y), bokeh taps (composite11.fsh:102-174, lib/bokeh.glsl) | none | missing | Vistas get a soft foreground, close shots a blurred background, only in Bliss | 3 |
| Sharpening | CAS-like contrast-adaptive sharpening 0.4 (Ronald) on display values after the curve (composite12.fsh:105-124) | `sharpen_delta` post.wgsl:398, 4-neighbour, `look_sharpen` 0.4, on HDR before the curve | different | Ours sharpens light before the curve, so highlights sharpen harder and darks less; texel crispness differs (the leaf-texel gap) | 2 |
| TAA | Own TAA with variance clip and its own sharpening (composite5.fsh, TAA_jitter.glsl) | engine `taa.wgsl` | different | Softer or ghostier texels in one or the other; not yet measured | 1-2 |
| Vignette | Only inside lightScat | removed from ours | same | | 0 |
| Dither | color_dither on output (lib/color_dither.glsl) | `output_dither` post.wgsl:379 | same (kind) | | 0 |
| Motion blur | off by default | none | same | | 0 |

### 2. Top gaps in this area, ranked

1. **Bloom radius (3-4).** Bliss's 7 mips with its weights reach the whole screen. Building it means
   asking the engine for 7 levels (`core:bloom` 7, `post.rs` Pyramid) and adding Bliss's per-level
   blur and gather weights in `fs_bloom_up`. Engine change (small: the level count, one
   ENGINE_CHANGES row) plus pack, about half a day.
2. **DOF (3).** Ronald's profile has it on. It needs a post pass after the exposure with the centre
   depth as focus, Bliss's gather (bokeh taps scaled by circle of confusion). Engine pass (one more
   post stage reading depth) plus pack, about 1 day.
3. **No sky + clouds map (3).** It is shared with clouds and water: a 256×128 sky+clouds target baked
   with the frame look, read by reflections. Engine plus pack, about 1 day.
4. **Sharpening space (2).** Move it after Hejl and onto display values with Bliss's adaptive
   contrast. Pack only, about 20 lines.
5. **Exposure metering (1-2).** Bliss's 50 R2 taps over the central 70 % at 1/32, and its 0.95/frame
   easing. Pack only.

### 3. Extra layers of ours Bliss doesn't have

- The non-chain post path (`hdr_light`'s BLOOM_MIX, mist mix and the per-hour lifts, post.wgsl:581-660) and the non-`sky_phys` hand sky (`sky_color`'s palette path, the key colours in `palette_made`): dead by default, about 450 lines.
- The global lightning flash on the ambient and the sky (look.wgsl:1034, 1056).
- The blood moon's red cast (gameplay; keep it, off outside the event).

---

## Fog and haze: Bliss v2.1.2 against our shader pack (11-26, dev c56b16a9d)

Bliss is © Chocapic13, all rights reserved: method in words and maths only. `B/` =
`~/Coding/chiacraft-archive/references/shaders/bliss/pack-v2.1.2/shaders`, cited as `v2.1.2 <file>:<line>`.
Ronald's settings (`ronald-settings-1106.txt`) override defaults; what they do not set is Bliss's default.
Ours: `L` = `mods/base/shaderpack/look.wgsl`, `P` = `post.wgsl`, `W` = `world.wgsl`, `S` = `sky.wgsl`.
Live defaults: `base:look_fog_one` 1, `look_chain` 1, `look_cave_fog` 1, `look_shadow_reach` 128,
`look_mist_domes` 1 (`mods/base/src/look.rs:348-361`), so the live fog is `one_fog` (L:3590) in `fs_pre_taa` (P:181).

world0 pass map (verified): `world0/composite` = `dimensions/fogBehindTranslucent_pass`; `composite2` =
`dimensions/composite1` (lighting, border fog, fog behind translucents); `composite3` = `dimensions/composite2`
(the VL march); `composite4` = `dimensions/composite3` (upsample, cave fog, underwater, the blend, bloomy mult);
`composite12` = `dimensions/composite11` (bloomy fog mix). `deferred` builds the sky+clouds+fog map.

Earlier list (`notes/crew/plans/bliss-gap.md` "## Fog", 11-25) checked against today's code: its sections 1-6 are
largely built now (7689bf207 and after: /8 units, hour table, rain term, Bliss's air light, border fog, cave
detection). One claim there was wrong: Bliss's air **does** dim what lies behind it. `atmosphereAlpha`
multiplies the clouds' alpha (`v2.1.2 dimensions/composite2.fsh:417`), which is written to colortex14 (`:447`) and
read back as `cloudAlpha` in the blend `color *= vl.a*cloudAlpha` (`dimensions/composite3.fsh:306-316, 438`). Ours
now does the same (ee714a725, `air_grey`, L:3583). New bugs found in the rebuilt code are marked **BUG**.

### 1. Table

| Feature | Bliss method (v2.1.2 file:line, Ronald setting) | Ours (file:line, setting + default) | Status | Why the pictures differ | Impact |
|---|---|---|---|---|---|
| March: steps and spacing | 8 steps (`VL_SAMPLES` 8 default, `lib/settings.glsl:166`), exponential: d(u) = (11^u - 1)/10, weight dd = 11^u ln11/(8·10), u = (i + dither)/8 (`lib/overworld_fog.glsl:178-180`); early out at T < 1e-5 (`:336`) | Same formula, n = 8 hard-coded (L:3527-3548), early out at 1e-5 (L:3584). `look_mist_steps` (default 0) is not read by it | same | — | 0 |
| March: reach | Ray clamped to `max(far, dhRenderDistance)` with DH (`overworld_fog.glsl:95-99`); sky pixels marched to that clamp | Surfaces to their depth; sky to `max(params.y, 1500)` (L:3609-3610), `params.y` = max(view radius·16, LOD distance) (`crates/engine/src/client/environment.rs:191, 209`) | same (DH case) | — | 0 |
| March: jitter | `dither.x` = blue noise + golden ratio per frame (`dimensions/composite2.fsh:171-172, 371-372, 416`) | Interleaved gradient noise + 5.588·frame (L:3594-3596) | same (in kind) | Different noise pattern before TAA; both resolve | 1 |
| March: resolution and filter | `VL_RENDER_RESOLUTION` default 0.5 (`lib/res_params.glsl:16`), **Ronald 1.0**: full size, then a 5-tap depth-aware filter (centre + 4 diagonals, taps whose linear depth differs by > zMults.x, DH 0.01, dropped) (`dimensions/composite3.fsh:133-182, 313-316`) | Full size, no filter; TAA only | different | Bliss's fog noise is a little softer per frame; ours relies on TAA alone (shows on frozen-tick shots) | 1-2 |
| Density units | Optical depth = density·dd·(len/8) (`overworld_fog.glsl:104-105, 229`): per 8 blocks | `bliss_fog_density` returns d/8 (L:3497) | same | — | 0 |
| Uniform fog by height | exp2(-0.15·max(y - (FOG_START_HEIGHT+3), 0)) (`overworld_fog.glsl:18, 25`); **Ronald FOG_START_HEIGHT 50** → floor 53, halves every 6.7 blocks | Same, floor 53 (L:3418, 3481-3482) | same | — | 0 |
| Cloudy fog shape | value noise from noisetex, cells 36×18×36 (p/18, xz×0.5, `overworld_fog.glsl:3-13`); shape = 1 - n(p); erosion = 1 - n(p·(200, 200/48, 200) - 200·body) ; cloudy = max(clamp((shape-0.6)·2) - 0.4·erosion, 0)·exp(-0.05·max(y - 73, 0)) (`:31-35`). **Static in the world** (no time term outside storms) | Our value noise remapped to Bliss's measured spread (`fog_noise`, L:3467-3469), cells 40×18 and erosion 4.8×4.3 (L:3487-3491), same cut, 0.4 wear and fall; **drifts with the wind** at 0.6·wind·t (L:3486); evaluated only below y 193 (L:3484) | different (small) | Banks move in ours; Bliss's stand still. Shapes matched statistically, not texel for texel | 1 |
| Hour windows | `FogDensities` on `worldTime % 24000` (`lib/climate_settings.glsl:204-234`, enabled by `#define TIMEOFDAYFOG` in `dimensions/composite2.fsh:144`, `fogBehindTranslucent_pass.fsh:93`, `deferred.fsh:139`): morning ramps 22000→24000 and 0→2000, noon 0→2000 × 12000←10000, evening triangle 10000-12000-14000, night 13000→15000 … 21000→23000 (`:211-214`); `TOD_Fog_mult` 1 | Same ramps (L:3430-3437) on ticks made from the sun's angle, `atan2(sun.y, sun.x)` with 0 at the horizon crossing (L:3424-3427) | different (offset) | In Minecraft tick 0 has the sun about 12° up (its celestial-angle warp: (2d + 0.5 - cos(πd)/2)/3), sunrise on the horizon is ~785 ticks earlier. Ours puts tick 0 on the horizon, so every window sits ~0.8 MC hour earlier against the sun's height: the morning fog fades while the sun is lower, the evening fog builds while it is higher. Derived, not shot-checked | 2 |
| Hour densities | **Ronald**: uniform morning 0.1, noon 0 (default), evening 0.18, night 0.38; cloudy 0.45 / 0 / 0.09 / 0.24 (`lib/settings.glsl:172-182` defaults 0.01/0.05, 0/0, 0.05/0, 0.2/0.05). Per block: night uniform 0.0475 below y 53, 0.017 at y 63; morning cloudy core ≤ 0.045 | Same eight numbers (L:3478-3479) | same | — | 0 |
| Rain fog | (0.5·exp2(-0.3h) + exp2(-0.06h))·rainStrength·noPuddleAreas, × **RainFog_amount 0.3** (`overworld_fog.glsl:36`, `climate_settings.glsl:220`); not by hour; noPuddleAreas = 0 in dry and snowy biomes, eased 15 s (`shaders.properties:456`) | Same term ×0.3 (L:3496), gated by `rain_fog_at`: snow line height, snowing at the player, snow cover (L:3444-3447); no dry-biome gate | same (gate differs) | Bliss's gate is the player's biome; ours by height/snow. Same in rain where it falls | 1 |
| Daily weather / biome density | `Daily_Weather` **false** (Ronald), `PER_BIOME_ENVIRONMENT` **false** (Ronald): neither changes density | None; the gameplay air mist (`scene.weather.z`) no longer drives the one fog except storms | same | — | 0 |
| Biome rules (off for Ronald, for the record) | `climate_settings.glsl:133-196`, uniforms `shaders.properties:410-456` (60 s transitions): swamp (biomes 6, 52, 7) uniform 0.3 cloudy 0 colour (0.15, 0.25, 0.05); jungle (23-25) 0.1/0.2, (0.5, 1, 0.5); dark forest (11) 0.1/0, (0.3, 0.4, 1.0); mangrove flag; sand storm (5, 26-28, thunder on Iris) 0/0.5, (1, 0.3, 0.1); snow storm (31-34, rain) 0.01/0.5, (0.6, 0.8, 1). They override the hour densities within 128 blocks, fading out by 256 (`overworld_fog.glsl:219`), recolour the fog's direct and sky light to the biome colour at the light's luma (`climate_settings.glsl:175-194`) and tint the cave fog (`:135-154`). Ronald's file sets SWAMP/JUNGLE/DARKFOREST densities to 1.0, inert while the switch is off | None | n/a (off) | — | 0 |
| Sand and snow storms | Active regardless of PER_BIOME (`SNOW_STORMS`, `SAND_STORMS` on, `settings.glsl:245-246`): cloudy replaced by pow(1 - n((p - 15t)·(100, 100/48, 100)), 2) (× height fall for snow), uniform set to 1 at every height (`overworld_fog.glsl:38-43`), **then still × the hour weights**, so with Ronald's noon 0/0 a noon storm has no fog | `storm_fog_density` (L:3015-3022): our weather's storm layers × `air_mist()`, sand-coloured for dust (L:3536-3537, 3559-3567), at every hour | different / extra | Ours shows dust and blowing snow at noon where Bliss shows clear air; shape and colour are ours | 2 |
| Fog light: sun | LightColor = lightCol/80 × fogPhase(cosθ)·5, cosθ flips to the moon by lightCol.a; fogPhase = 1.5·2^(-15 l^0.3) + 2^(-6.25 √l), l = 1 - (c/2 + 1/2) (`overworld_fog.glsl:54-62, 119-134`, `composite2.fsh:397`) | `sun * bank_phase(mu) * lit`, same phase (L:3376-3379, 3523-3524, 3566); moon via `light_dir` (L:1370-1375) | same | Units through BLISS_UNITS 41 not re-checked here | 0 |
| Fog light: sky | Ambient = averageSkyCol/30 (texel (1,37), sky straight down) × (1 + 5·(dir.y/2 + 1/2)^4) × (eyeSky³·0.99 + 0.01) (`overworld_fog.glsl:124, 133, 174, 240`) | `bc_sky_read()` × same up-weight × `eye_sky_k` (L:3450-3455, 3526, 3606) | same | — | 0 |
| Fog light: shadow taps | One hardware-PCF tap per step; **`TRANSLUCENT_COLORED_SHADOWS` true (Ronald)**: tinted by shadowcolor0 behind translucents; 1 outside the map (`overworld_fog.glsl:186-209`) | `sun_reaches`: one hard depth compare, near then far cascade, faded to lit 96→128 blocks (`look_shadow_reach` 128) (L:3215-3243, 3529, 3550-3552); no colour | different | Shaft edges harder and grainier before TAA; no coloured shafts through stained glass | 1-2 |
| Fog light: cloud shadow | × GetCloudShadow_VLFOG (exp(-100 s²), plane +30) (`overworld_fog.glsl:214-216`) | `bc_shadow_of(.., true)` (fog variant, 7e97602e7) or the soft-cloud map (L:3554-3558) | same | — | 0 |
| Fog light: lightning | Positional bolt flash per step (`Iris_Lightningflash_VLfog`, `overworld_fog.glsl:239-240`) | Flash added to `p.ambient` everywhere (L:1034, 1056, 1330), reaches the fog through the sky light | different | Bliss's flash lights the fog around the bolt; ours lifts it evenly | 1 |
| Fog light: block light | `LPV_VL_FOG_ILLUMINATION` off (default, `settings.glsl:755`) | `held_in_fog` / `placed_in_fog` from the old `fog_here` density (L:4214-4259), called in `haze_lit` (L:3978) | extra-in-ours | Torches glow in the air in ours | 1 |
| Fog absorption vs the eye's sky light (built: `seen *= mix(1, kept, eye_lz)` in `fog_march`) | Scene transmittance: `totalAbsorbance *= mix(1, T_step, eyeSky³)` (`overworld_fog.glsl:173-174, 246`): with little sky light at the eye (canopy, ravine, indoors) the fog adds its (dimmed) light but hides almost nothing | `through *= kept` always (L:3565-3568) | **missing** | Under a forest canopy at dawn or night (eye sky 8/15 → 0.15) Bliss's land stays ~85 % as clear as with no fog; ours is hidden by the full fog | 3 |
| eyeBrightnessSmooth | Iris's smoothed eye light, OptiFine/Iris default half-life 10 s (no `eyeBrightnessHalflife` in the pack) | Engine `eye_sky`, time constant 1.5 s (`crates/engine/src/client/mod.rs:3713-3714`) | different | Leaving a cave or forest, Bliss's fog light comes back over ~10-20 s, ours in ~3 s | 1 |
| Cave guard | Density and air × `inACave = 1 - caveDetection` (`overworld_fog.glsl:173, 222, 266`); `OLD_CAVE_DETECTION` on (`settings.glsl:712`): eye sky 0 for 10 s, eased in 3 s / out 1 s (`shaders.properties:488-492`) | Engine `cave` (mod.rs:3716-3718, scene.cloud_shadow.z), `open = 1 - cave_k()` on density and air light (L:3459-3464, 3542, 3563, 3580-3581); `look_cave_fog` 1 | same | — | 0 |
| Cave fog | Added colour (0.1, 0.2, 0.5) × (1 - (1 - x²)^CaveFogFallOff), x = min(d/far, 1), **`far` = vanilla render distance**, **Ronald CaveFogFallOff 2.0**; × exp(-7·(dir.y/2 + 1/2))·0.999 + 0.001; × caveDetection; only out of water and below altitude 1500 (`dimensions/composite3.fsh:376-395`). Near the eye ≈ 0, rises with distance | **BUG** L:3636-3637: `near = d/end` then `k = 1 - (1 - (1 - near)²)²`, i.e. x replaced by 1 - x: **full at the eye, 0 at the far end**; and `end` = `params.y` = LOD distance (thousands of blocks), not the chunk radius, so x ≈ 0 everywhere in a cave | **different (inverted)** | Ours lays the full blue (0.1, 0.2, 0.5)/41 over every cave pixel looking level or down; Bliss's is nearly nothing within a few dozen blocks and grows only toward far walls (x = 0.39 → 0.28) | 3 |
| Air (haze) coefficients | rL = (5.8e-6, 1.35e-5, 3.31e-5)·airCoef.x, airCoef = exp2(-max(y - 70, 0)/(8000, 1200)·(6, 7))·24·atmosphereMult(DH 1.0, else 1.5)·**Haze_amount 1.25**·cloudPlaneCutoff = ×30 (`overworld_fog.glsl:127-128, 146-150, 257, 260`, `settings.glsl:216, 315-317`) | r_k = ATM_RAYLEIGH·30·exp2(-up/8000·6) (L:3415, 3572-3574) | same | — | 0 |
| Air: fog droplets' Mie | m = mC·(airCoef.y + **300·densityVol**) (`overworld_fog.glsl:261`): the droplet term is **not** × 24·Haze (only airCoef carries it), and not cut by the cloud plane | **BUG** L:3575: `ATM_MIE * BLISS_AIR * (… + 300 * d * 8)`: the droplets × 30 too | **different (30×)** | In a dawn bank (raw density 0.36): Bliss's droplet Mie 3.2e-4/block, ours 9.7e-3/block. Its light carries sunPhase² (156 at the sun), so looking toward a low sun ours adds ~1.5·sun/block of glow against the fog's own 0.56; Bliss's adds 0.05. Ours also dims the scene ~20 % more inside banks through `air_grey` | 4 |
| Air: cloud-plane cutoff | clamp((250 + max(eye - 150, 0)) - y, 0, 1) on airCoef only (`overworld_fog.glsl:250-254`; CloudLayer0_height 250 default) | `below = y < max(250, eye.y)` on both terms (L:3572) | different (small) | Between eye 150 and 250+ the cut sits lower in ours | 1 |
| Air light | Atmosphere = sun·sunPhase·sh·(rayPhase·rL + sunPhase·m) + AveragedAmbient·(rL + m)·(eyeSky³·0.99 + 0.01), × inACave; rayPhase = (0.1c + 0.28)/π (`overworld_fog.glsl:50-53, 266`); AveragedAmbient = averageSkyCol_Clouds/30 | Same (L:3577, 3506-3507, 3580-3581); air sky = `p.ambient` (L:3611) | same | — | 0 |
| Air in-scatter weight | (A - A·T)/(rL + m) × **scalar** atmosphereAbsorbance (product of per-step grey means) × fog T (`overworld_fog.glsl:264-268`) | × **per-channel** `air_through` × fog T (L:3579, 3582) | different | Far air's blue in-scatter is weighted by the blue transmittance in ours, by the grey mean in Bliss: at 2000 blocks 0.13 against 0.43 for blue. Ours' far haze (1000-4000 blocks, DH vistas) is less blue, greyer/yellower | 3 |
| Air dims the scene | atmosphereAlpha (grey mean product) × clouds' alpha → `color *= vl.a·cloudAlpha` (`composite2.fsh:415-417, 447`; `composite3.fsh:306-316, 438`) | `through * air_grey` (L:3507, 3583, 3641) | same | — | 0 |
| Fog behind translucents | Separate march (camera to the opaque surface behind) on translucent pixels, filtered, applied to the opaque picture before the translucents blend (`fogBehindTranslucent_pass.fsh:375-397`, `dimensions/composite1.fsh:1325-1333`); plus the main march to the translucent surface | Only the main march, to the nearest depth (P:174-193); nothing between the glass/water surface and what lies behind (water's floor uses the old `mist_kept` froxels, W:1527) | **missing** | Land seen through glass far off (or through a translucent block at distance) keeps no fog beyond the pane | 2 |
| Border fog | `fog = 1 - smoothstep(0, 1, clamp(3·(1 - d/dhRenderDistance)))` × exp(-10·(4·max(dir.y, 0))²), none on sky or under water, toward **SKY_GROUND** `averageSkyCol` (`settings.glsl:355`), on opaque (`dimensions/composite1.fsh:1305-1323`) and translucents (`all_translucent.fsh:688-827`, `DH_translucent.fsh:402-481`); `BorderFog` on (`settings.glsl:206`) | Same two factors, toward `bc_sky_read()` (L:3958-3976) in every surface shader via `haze_lit`; end = mix(params.y, max(params.y, 1500), rain-mist weight) (L:3964) | same (dry) / different (rain) | In rain the engine's rain mist pulls `params.y` to 170 and ours moves the border to 1500: with LOD beyond 1500 all land past 1500 is sky-coloured in rain; Bliss keeps the border at the DH distance | 2 (rain) |
| Bloomy fog: source | bloomyFogMult = vl.a (the march's fog T, air excluded) (`composite3.fsh:318, 440, 480`) | `bank_hidden`: a **second, unjittered 8-step march** of `bliss_fog_density` alone (L:3386-3402), read in post (P:457-473) | different | Same fog in principle, but see the next rows; costs a second march per pixel | 2 |
| Bloomy fog: caves and storms | Fog T already × inACave, includes storms | **BUG**: `bank_hidden` has no `(1 - cave_k())` and no storm term (L:3398) | different | In a cave at night (uniform 0.0475/block below y 53), after cave detection the drawn fog is gone but bloomy fog still mixes ~0.6 of the picture to bloom 20 blocks off: blurry caves; dust storms get no bloomy softening | 3 (caves) |
| Bloomy fog: formula | a = clamp((1 - mult)·**BLOOMY_FOG 1.25**·0.75·(1 + rain)·(1 - 0.3·purkinje))·clamp(1 - cdist^15), cdist = Chebyshev distance from centre ×2; mult = mix(T, T/2 + 1/2, rain); × clamp(1 - (5·drops)²); × 0.4 under water; 0 in powder snow (`composite3.fsh:432, 440, 446-449, 459`; `composite11.fsh:50-52, 152-154`; default 1.5, `settings.glsl:194`) | hidden·(1 - rain/2)·1.25·0.75·(1 + rain), drops term (P:457-473); no purkinje, no edge term, 0 in liquids (L:3387) | different (small) | No night reduction (purkinje), screen edges keep their bloom mix; underwater none instead of 0.4× | 1-2 |
| Fog blend order | Cave fog added → `color = color·vl.a·cloudAlpha + vl.rgb` → effects in front (`composite3.fsh:376-440`) | Cave fog added → `lit·through + f.rgb` (L:3632-3641) | same | — | 0 |
| Sky map fog (reflections, cloudy average) | `GetVolumetricFog` along each sky direction to 1024 blocks, sun ×2, /5 (`dimensions/deferred.fsh:273-299`) | `fog_march(_parts)` to 1024 in the frame look / sky map (S:1595, 1659) | same | — | 0 |
| Underwater fog | 8-step scatter march to min(d, 32): σ = Water_Absorb + Dirt_Absorb·(0.14 + 0.01) = (0.360, 0.184, 0.168)/block, scatter 0.15·0.7/π = 0.0334, sky × exp(-σ·f)·(dir.y·0.3 + 0.7)^1.5, sun × shadow × cloud shadow × fogPhase·5 × caustics × |sun.y|, all × clamp(eyeSky, 0.1, 1) (`composite2.fsh:229-325, 431-443`, `settings.glsl:12-22`); then absorption mix with fade exp(-0.001·d'²), d' = length(x, max(-y, 0), z) (`composite3.fsh:410-433`) | `under_water`: grey extinction 1/18 per block toward a fixed teal (0.04, 0.19, 0.15)·light·1.8, depth fade /28, 6 taps of ridged noise "beams" without shadow (L:3858-3900); the one fog is off in liquids (P:186) | **missing (hand-built)** | No per-channel absorption (red gone in 3 blocks, blue in ~6 at Bliss's σ), no lit scattering or shadowed shafts | 3 (underwater) |
| Lava / powder snow / blindness / darkness | Lava: colour (4, 0.5, 0.1); powder snow mix to (10, 15, 20); blindness and darkness factors (`composite3.fsh:451-466`) | Engine fog colour by `fog_amount` (L:3990-3993); others none | different | Engine fog, not the pack's | 1 |

### 2. Top gaps, ranked

1. **Fog droplets' Mie × 30 too strong (BUG, impact 4).** Bliss's droplet Mie is mC·300·densityVol, outside the
   ×24·Haze factor (`overworld_fog.glsl:257, 261`). Ours multiplies it by `BLISS_AIR` (L:3575). Every misty dawn
   and night toward the sun or moon gets a forward glow ~30× Bliss's droplet share (about 3× the fog's own sun
   scatter) and ~20 % more dimming inside banks. Fix: `m_k = ATM_MIE * (BLISS_AIR * exp2(-up/1200*7) * below +
   300 * d * 8)`. Shader-only, one line. Re-shoot the dawn sun-side poses after.
2. **Fog hides the land fully where the eye has little sky light (missing, impact 3).** Bliss mixes each step's
   scene transmittance toward 1 by eyeSky³ (`overworld_fog.glsl:246`). Forest floors, ravines, roofed places at
   dawn and night come out far clearer in Bliss. Fix: keep `through` for the in-scatter weight (Bliss's
   fogAbsorbance) and a second scalar `scene_t *= mix(1, kept, eyeSky³)` returned as alpha (L:3565-3568, 3507).
   Shader-only, ~6 lines. Optional engine: eye-sky half-life 10 s instead of 1.5 s (mod.rs:3714, one constant).
3. **Cave fog inverted and on the wrong distance (BUG, impact 3 in caves).** L:3637 uses (1 - x) where Bliss uses
   x, and `params.y` (LOD distance) where Bliss uses the vanilla `far`. Fix the formula (one line); for `far` the
   pack needs the chunk render radius (view_radius·16): no scene field carries it today, since `params.y`
   is max'd with the LOD distance (environment.rs:191). Engine: one scene float (small, ENGINE_CHANGES row) or a
   pack constant as a stopgap.
4. **Far haze less blue (different, impact 3 on DH vistas).** Bliss weights the air's in-scatter by its grey
   running mean, ours by the per-channel transmittance (L:3579). Beyond ~1000 blocks ours loses blue. Fix: weight
   by `air_grey` (already computed) instead of `air_through`. Shader-only, one line.
5. **Bloomy fog: second march without the cave or storm factor (BUG + extra, impact 3 in caves).** Quick fix:
   `* (1 - cave_k())` in `bank_hidden` (L:3398). Proper fix: `fs_pre_taa` writes the march's fog T (air excluded)
   to a channel post can read, delete `bank_hidden`, add purkinje (needs a 0..1 strength), the edge term and
   underwater ×0.4. Engine: maybe an R8 target or the pre-TAA alpha (the colour alpha currently passes `color.a`
   through, P:191); small. Saves one 8-step march per pixel.
6. **Underwater (missing in method, impact 3 under water).** Bliss's 8-step absorbing scatter march + the
   closed-form absorption mix (numbers in the table). Shader-only in `fs_pre_taa`'s liquid branch (P:186) plus the
   sky gradient's `in_water` case (S:1038); ~+50 / -40 lines; caustics can reuse our water caustics. Overlaps the
   water area: agree an owner.
7. **Border fog in rain (different, impact 2).** Root cause is the pack reading the engine's fog end, which the
   rain mist pulls to 170 (environment.rs:236-259). Fix: a scene field for the true render distance (same as gap 3's
   or `max(view, LOD)` unmodified), use it for the border, the sky span and the cave fog. Engine small.
8. **Fog behind translucents (missing, impact 2).** Needs the opaque depth before translucents: `Post::copy_behind`
   already gives `scene.behind` colour+depth for water. Either march in the translucent shader from its surface to
   the behind depth (costly per fragment) or a pre-translucent fog pass. Engine medium.
9. **Hour windows offset (different, impact 2).** Map our sun to Minecraft's ticks through MC's celestial-angle
   warp (tick 0 ≈ sun 12° up), or shift the windows by ~785 ticks. Shader-only, ~5 lines (L:3424-3427). Check our
   seasonal tilt does not move the horizon crossing first.
10. **Shadow taps (impact 1-2).** One PCF/filtered tap and coloured translucent shadows: belongs with the shadow
    area (shadow map colour target is engine work).
11. Small: 5-tap bilateral filter (shader, ~30 lines, post pass), cloud-plane cutoff raised with the eye (one line),
    static banks (drop the wind drift, L:3486), positional lightning in fog.

### 3. Extra layers of ours Bliss doesn't have (to remove)

- `bank_hidden` (L:3386-3402): a second fog march for bloomy fog (replace with the drawn march's T, gap 5).
- The froxel volume (`crates/engine/src/client/froxels.rs`, `fs_froxel_light/sum` S:1458-1500, `froxel_*` L:3646-3760),
  still built at Max (`core:froxels`, app.rs:3293) from the **old** density model; read only by `mist_kept`
  (W:1527, the water floor's veil) and `mist_over` (P:639, the non-chain bloom path).
- The old fog model, dead under the one fog but compiled: `fog_through*` (L:3249-3330), `fog_density_with`,
  `fog_banks*`, `fog_light`, `MIST_GOLD`, `mist_bounce`, `haze_veil`, `haze_lit`'s non-one-fog body (L:3981-),
  `under_water`'s noise beams, the `MIST_*` / `HAZE_SUN_GLOW` constants (L:760-916) and the options
  OPT_EVENING_MIST, OPT_MIST_TINT, OPT_MIST_DAWN_TINT, OPT_AIR_FADE, OPT_HAZE_SUN, OPT_LOW_AIR, OPT_BANK_DENSE/SUN/
  SHADE/FALL/EDGE/TOP, OPT_MIST_STEPS (L:263-384); `S:1066` still calls `fog_through_sky` (returns at once).
- Non-chain bloom: `BLOOM_MIX·(1 + air)` + `mist_over·0.6` (P:634-646).
- `held_in_fog` / `placed_in_fog` (L:4214-4259): torch glow in the air from the old mist density (Bliss: none with
  LPV fog off). Ronald's "a held torch must light the way" is about surfaces; ask before removing.
- Storm dust / blowing snow in the march (`storm_fog_density`, L:3015-3022, 3559-3567): our weather, at every
  hour; Bliss's storms are biome-gated and vanish at noon under Ronald's profile. Likely kept as gameplay; if kept,
  say so in the parity sheet.
- Wind drift of the cloudy fog (L:3486).
- The ground map (`core:ground_map`) is still built every frame and the pre-TAA pass, hence **all** fog, depends on
  it, tied to `look_mist_domes` (`mods/base/src/look.rs:368-373`, `crates/engine/src/post.rs:960`), though
  `one_fog` no longer reads the ground. Turning mist domes off removes the fog. Untie: run `fs_pre_taa` on its own
  switch and stop the map when nothing reads it.

### Where the pack still relies on engine fog

- Liquid detection: `in_liquid` = engine fog start < 0 or end < 8 (L:19-21); `in_water` = engine fog colour b > r
  (L:3854-3856). Lava and other liquids are the engine fog's colour mix (L:3990-3993; S:1042-1045).
- Rain strength from `fog_color.w` (L:24-30).
- Render distance from `params.y` (engine fog end): sky march span, border fog end, cave fog distance; the rain
  mist layer (`core:rain_mist`, environment.rs:236-259) changes it, and `environment.w` (its weight) is read to undo
  that for the border (L:3964).
- Dimensions without a sun (`!open_sky()`): engine fog, no march (P:186).

---

## Bliss v2.1.2 vs ours: LIGHTING (read 2026-11-26, dev c56b16a9d)

Bliss = `~/Coding/chiacraft-archive/references/shaders/bliss/pack-v2.1.2/shaders` ("© Chocapic13, all rights
reserved": method and numbers only, no code). Cited as `v2.1.2 <path>:<line>`. Ronald's profile =
`ronald-settings-1106.txt`. Ours = `mods/base/shaderpack/look.wgsl` (L), `world.wgsl` (W), `sky.wgsl` (S),
`mods/base/src/look.rs` (defaults), post passes `mods/base/assets/shaders/post{,_low}/`, engine
`crates/engine/src/client/mod.rs` (E).

**Which of our paths is the default.** `land_from_sky()` (L:721) = physical sky on (`base:look_sky_phys` 1)
AND the Bliss chain on (`base:look_chain` 1); both default 1 (look.rs `register`). So the default land
lighting is `light_on_bliss` (L:2799-2838), not the old `light_on` (L:2708-2797). Most of the 11-25 gap
list (`notes/crew/plans/bliss-gap.md` "## Lighting") has since been built on that path: sun from blackbody x
transmittance, Bliss NdotL, no sky-light gates on the sun, Bliss lightmap curve and sky facing, ambient from
the sky-with-clouds-and-fog average, neutral minimum light, Bliss block/held light, no near leaf SSS, no
emissive boost, sun GGX sheen, PCSS, contact shadows, Bliss rain smoothness. What is left is below.

**No LabPBR pack in Ronald's reference shots.** Iris binds a black default `_s` map and a flat default
`_n` map (assumption, as in the 11-25 list). With that, these profile settings do nothing on near blocks:
SSS_TYPE 3 (SSS = `_s`.b = 0, `all_solid.fsh:531-533`), LabSSS_Curve, EMISSIVE_TYPE 3 (`_s`.a = 0,
`all_solid.fsh:514-516`), Emissive_Curve, MATERIAL_AO (x (b/2+1/2) = 1, `all_solid.fsh:477-479`), POM
(heightmap = 1 - `_n`.a = 0: flat; `all_solid.fsh:349-398`), Porosity (porosity = `_s`.b/64 x 0.65 = 0,
`all_solid.fsh:546-553`: Porosity **removes** the rain darkening that the 0.4 default would give), sky/SSR
reflections when dry (`specular.glsl:234`: F0 0.02 x (1 - 1 x 1.3) < 0.01). They **do** act: Sun_temp,
sun/moon_illuminance, Sun_specular_Strength 10 (the sun lobe, roughness 1), TRANSLUCENT_COLORED_SHADOWS,
Rough_reflections / Specular_Reflections when the rain smooths the ground. **And on Distant Horizons
terrain SSS_TYPE 3 is ignored**: `DH_solid.vsh:73-76` writes SSS 1.0 for DH leaves and 0.5 for DH snow
(DH_SUBSURFACE_SCATTERING on, `settings.glsl:734`), `DH_solid.fsh:214-224` writes it and emission 0.5 for
DH illuminated blocks whatever EMISSIVE_TYPE (> 0). Far crowns in his vistas do glow.

### 1. Feature table

Status: same / different / missing / extra-in-ours. Impact 1 (barely visible) to 5 (dominant in the matrix shots).

| Feature | Bliss method (v2.1.2 file:line, Ronald setting) | Ours (file:line, setting + default) | Status | Why the pictures differ | Impact |
|---|---|---|---|---|---|
| Sun colour and strength | `deferred.vsh:160-168`: sun = blackbody(Sun_temp) x sun_illuminance / 4000 x the atmosphere's transmittance (25-step march, `calculateAtmosphere`); sunVis = (clamp(e,0,0.05)/0.05)^2; `composite1.fsh:908` / 80. Ronald: 4300 K, 250000 (default 6300 K, 128000) | L:697-708 `land_sun`: (1, 0.668, 0.426) x exp(-25-step `atm_toward`) x LAND_SUN 2.86 (= 250000/4000 x 150/80 / 41) x sunVis, ground at 0.998 R; fed through the frame-look palette texel 3 (S:1531, S:1560) | same | — (the old hand keys only on the non-chain path) | 0 |
| Moon light | `settings.glsl:345-348`: blackbody(15000 K) x moon_illuminance x \|4 - moonPhase\|/4 (linear in phase), /4000/80; moonVis by the **sun's** depth 0 to -0.05 (`deferred.vsh:161`); direction opposite the sun. Ronald: 200 (default 50) | L:707 LAND_MOON 0.00229 x moon_k; moon_k = `scene.moon.w` = (0.5 + 0.5 cos(phase x 45°)) x **smoothstep of the moon's own height** (E:4057-4091) x blood-moon cut; direction = our lagging moon (L:1370-1376) | different | ours dims a low moon and has no moon light when our lagging moon is down (a half moon is down half the night; Bliss lights every night by phase); phase 1/7 0.85 vs 0.75 | 2 |
| Facing term NdotL | `composite1.fsh:1005`: clamp((255 n.l - 15)/240, 0, 1), bumped normal; shadow bias uses the flat normal's (:1007) | L:2828 same formula (`light_on_bliss`); the wrap `sun_facing` (L:2654) only on the old path | same | — | 0 |
| Plants' facing (sun and sky) (built 743a9b6ea: `BLADE_N`, the blade's face toward the eye, takes the sun) | Grass/plants mask 0.60 (`all_solid.vsh:229`): sky facing forced to 1.5 + (flat n.y/2+1/2)^0.1 (`composite1.fsh:1115-1117`); the sun's NdotL uses the blade's own normal (Iris rebuilds quad normals: diagonal, horizontal), so roughly half the blades of a cross face the sun | W:383 every `QUAD_FLAT` quad (plants) gets the normal (0,1,0): sky facing 2.5 (matches Bliss) **and sun NdotL = sun.y** for every blade | different | ours lights all grass blades from the top at sun.y (0.82 at noon): even, bright grass fields; Bliss's blades split lit / unlit, darker and more textured meadows, darker at low sun | 3 |
| Shadow map: size, reach, distortion | `settings.glsl:125-126` 2048 over 128 blocks; `Shadow_Params.glsl:4-26` radial log distortion k 1.8, d0 0.04, d1 0.61 (~14x magnified at the centre, ~110 texels/block at the feet, ~30 at 16 blocks, ~6.5 at 128: my estimate); depth /6 | E:4719 near box +-80 blocks at `core:shadow_size` 2048 (E:4165): 12.8 texels/block everywhere; a second far map (`core:shadow_far`) past it | different | Bliss's shadows within ~30 blocks are 2-9x finer (crisp leaf dapples, fence posts, grass blades at the feet); ours are uniform and softer near, finer far | 3 |
| Shadow bias and leak fix | `Shadows.glsl:4-26` (Gri/Emin): offset the lookup along the **flat normal** by max(min(dist/128, 1), 0.05) blocks (x a low-res boost); where sky light < 0.1 the offset is replaced by a snap toward the block's centre (0.25 - 0.5 fract(pos + bias/4)) so cave seams can't leak; `composite1.fsh:1011` | L:1823-1843 `shadow_in`: offset n x texel x 1.2 x (2 - NdotL) (0.09-0.19 block, constant) + slope depth bias (0.03 + texel/2 x slope)/depth; **no sky<0.1 snap** | missing (snap) / different (bias) | the sky-light gates that used to hide leaks are gone on this path (W:551-556, W:521), so the snap is now the only thing Bliss has that we lack against seam leaks in caves under thin roofs | 3 |
| Shadow fade past reach + fallback | `composite1.fsh:1000, 1018-1019, 1048`: fade smoothstep(min((1 - d/144) x 5, 1)) (out between ~115 and 144); fallback clamp((L' - 0.8) x 25), L' the offset lightmap | W:492-504 fade smoothstep(reach x 0.8, reach + 16) with `base:look_shadow_reach` **128** (look.rs); W:425-433 `sky_sun_mask` / W:551-556 same fallback on the offset lightmap; x cloud shadow | same | fade starts ~13 blocks nearer (102 vs ~115) | 1 |
| Shadow filter (Variable_Penumbra / PCSS) | `composite.fsh:463-545` blocker search 4 CleanSample taps, smoothstep blocker weight, radius = clamp((z - blocker) x 1500, 0, 35)/35 x 25 + 5; `composite1.fsh:641-698` 13 taps, offsets accumulate x 0.3, hardware compare; 4-tap bilateral upsample (:538-595) | L:1894-1951 `shadow_pcss`, `base:look_pcss` **1**: same search/filter; hard step instead of the smoothstep weight; each tap the nearest of a 2x2 gather (crack closing); per-pixel/frame rotation for TAA | same (method) | penumbra in blocks matches; ours on a 12.8 tex/block map so the minimum edge is softer near the player (row above) | 1 |
| Screen-space contact shadows | `composite1.fsh:376-435` SSRT_Shadows (16 steps x 3 px, 6 in DH range, jittered start, 3.5 % linear-depth threshold), used at :1248-1251 as Shadows = min(map, SSRT), near and far (SCREENSPACE_CONTACT_SHADOWS on, `settings.glsl:143`) | L:1954-2010 `screen_contact`, `base:look_contact_sun` **1**, W:482-490: same march on **last frame's** solid depth (`scene.behind`) reprojected by `taa_prev`; only with TAA on; not under 1.6 blocks | same (method), different (source) | one frame late: thin lag/ghost on moving mobs and when turning fast; none with TAA off | 1 |
| Coloured translucent shadows | `composite1.fsh:658-693`: shadowtex0/1 + shadowcolor0; hue (normalised rgb) x alpha curve (1 - a^5)^0.2 tints DirectLightColor; Ronald: TRANSLUCENT_COLORED_SHADOWS on | none: the shadow pass draws solid and cutout only (`crates/engine/src/client/world_render.rs:386-388, 1146-1160`); water, ice, stained glass cast **no** sun shadow at all | missing | sunlight through stained glass is white and unshadowed in ours; under water/ice the bed has full sun (Bliss: tinted, and opaque-under-translucent kept) | 2 |
| Sky-light gates on the sun | none (OLD_LIGHTLEAK_FIX off, `settings.glsl:678`; `composite1.fsh:1050-1052`); eye-brightness `lightLeakFix` (:905) only on SSS (:1263) and water | gone on `light_on_bliss` (W:551-556 map, W:521 RT `cover` = 1). **Still gated:** mobs/models `sun_on_body` L:2147-2151 (min(map, smoothstep(0.3,0.8,sky)), guess smoothstep(0.8,1)); particles `light_round` L:2891 (x smoothstep(0.5,0.95)); water W:1428 | extra-in-ours (bodies, particles) | a mob or the player standing in a sunlit cave mouth or forest gap is darker than the stone it stands on | 2 |
| Lightmap curve (sky) | `composite1.fsh:810` L' = min(max(L - 0.05, 0) x 1.06, 1) (both channels); `diffuse_lighting.glsl:65-71` (L'^15 x 2 + L'^2.5) x 0.5 x ambient_brightness 1 x 0.7 | L:2809-2810, L:2821 same | same | — | 0 |
| Sky facing (hemisphere) | `composite1.fsh:1113-1121`: max((flat n.y/2+1/2)^0.1 + 1.5 (n/\|n\|1).y, 0.2 + 0.8 (1 - L')); with SSAO min(.., mix(0.95, 2.5, (1 - sqrt(1 - ssao))^2)) | L:2811-2820 same; the SSAO cap only with `base:look_ssao` (**0**) | same (without SSAO: different, see AO) | with SSAO off our tops under overhangs and in corners keep 2.5 where Bliss caps toward 0.95 | (in AO row) |
| Ambient colour (sky light) | `deferred.vsh:118-151`: 9 looks of the sky-with-clouds map (+fog) round (0.32, 0.9) up, x1.5/150; normalize(avg) x min(luma x 3, 2.5) x (1 - 0.7 rain), floor (0.5,0.75,1) x 0.0005; `composite1.fsh:909` / 30 | S:1536-1603 the same 9 looks of `atm_sky` + soft clouds (`bc_clouds`) + the fog march, settled in 4 rounds; L:709-716 `land_ambient` same normalisation and cap | same | — (old palette's hand keys only on the non-chain path) | 0 |
| Cloud shadow | sun only (`composite1.fsh:1269-1273`, CLOUDS_SHADOWS); sky light dims through the average | W:433, W:556 x `cloud_shadow` on the sun; the sky-light x mix(0.6,1) only on the old path (L:2762-2764) | same | — | 0 |
| Minimum light | `composite1.fsh:924` (1 + 0.7 n.v) x max(MIN_LIGHT_AMOUNT 1 x 0.01, nightVision x 0.1) (`diffuse_lighting.glsl:73`), x AO; neutral | L:2823-2824, L:2931-2935 `bliss_min_light`: same, / BLISS_UNITS 41, x shade; Brightness setting above its middle as night vision | same | — | 0 |
| Vanilla corner AO | `all_solid.vsh:199` o = 1 - vertex alpha (separateAo, `shaders.properties:7`); `composite1.fsh:1183` (1 - o^2)^5. With vanilla's AO brightness per corner 1/0.8/0.6/0.4 (0.2 per solid neighbour; my reading of vanilla) that is **1, 0.815, 0.418, 0.107**, on the indirect only | W:4 AO table **1, 0.82, 0.64, 0.45** (linear), L:2826 on indirect + lamps + minimum, not the sun | different | Bliss's inner corners and block-to-block creases go 2-4x darker in the shade (0.107 vs 0.45 at a full corner): deep crease lines under overhangs, at wall feet, in forests between leaf cubes; ours look flat-lit in shade | 4 |
| SSAO | `composite.fsh:239-302` (indirect_effect 1, `settings.glsl:99`): 7 CleanSample taps, radius gbufferProjection[1][1]/(3 (1 + clamp(z^2/50, 0, 5))) x 0.3, max distance^2 z^2 x share x 10 / mix(4, 50, ..), occlusion += clamp(n.dir) (1 - d^2/max); denoised (DENOISE_SSS_AND_SSAO, `settings.glsl:692`, composite.fsh:418), bilateral upsample; AO = min(vanilla curve, ssao^6) on indirect (`composite1.fsh:1180-1188`); also over DH terrain | L:2021-2108 `screen_ao` / `screen_ao_quad` (same taps on last frame's depth, 2 rings, quad average), **`base:look_ssao` 0** (off until its denoise pass: branch 4f9ad6cd1, not in dev; lksp_ssao1-6 hatch) | missing (off) | no SSAO darkening in grass, under leaves, at the foot of trees and walls; the sky-facing cap (row above) also off; replaced by our post passes (next row) | 4 |
| Post "contact" + "far AO" | none (Bliss has nothing past its SSAO) | `post_low/contact.wgsl:42-92` (8 dirs x 2, 1.2 blocks, up to 0.5, fade 24-64) and `post/far_ao.wgsl` (24 blocks to the haze, `base:look_ao_power` **4**): they darken the **whole colour** (sun, lamps, the already applied fog). They switch off only when SSAO is on (`post/contact.wgsl:11-13`, `post/far_ao.wgsl:12-14`), so **on by default** | extra-in-ours | sunlit faces near geometry darkened (Bliss never darkens the sun); far hills get a shade Bliss's far land lacks; different look of corners from Bliss's AO | 3 |
| GTAO / RTAO / SSGI | `PhotonGTAO.glsl`, indirect_effect 2-4: not used (profile = 1) | ours RT/path-tracing modes (off as made) | same (not used) | — | 0 |
| Leaf/plant SSS, near | none (SSS_TYPE 3, no `_s`: `composite1.fsh:823` LabSSS 0, so `SubsurfaceScattering_sun/_sky` (:711-753) return 0) | W:641-646: on this path leaves and plants return plain block light; `leaf_sss` (W:602-613) only with `base:look_leaf_light` **0** | same | — (old `leaf_through`, leaf-sun extra and lime cuts only on the non-chain path) | 0 |
| Leaf SSS, far (DH) crowns | DH leaves SSS 1.0, DH snow 0.5 (`DH_solid.vsh:73-76`, `DH_solid.fsh:220-224`): sun SSS from SSRT's occluded share (`composite1.fsh:1249-1261`: scatter exp(-10 x share), at least sqrt(shadow)), absorption exp(-(luma - albedo (1,1.1,1.2)) (20 - 19 depth)), phase 1 + 6 (2^(-25 sqrt(1-mu)) + 0.5 e^(-10(1-mu))) (~7x toward the sun), x LabSSS_Curve 1.3; direct = max(sun NdotL shadow, sun SSS) (:1288); sky SSS (:1214-1226) lifts shaded leaf faces to about 2.5 x ambient x sky^3 x AO | far terrain (`lod_color`, W:2144-) goes through `surface_light`, which returns before any leaf term on this path (W:641-646): **no** SSS on far crowns | missing | Bliss's far forests seen toward a low sun glow yellow-green with lit shaded sides (the 11-22 vista: 08:00 tops 149 138 84 vs ours 83 101 59); ours far canopy dark and flat at low sun | 4 |
| Block light curve, colour, day boost | `diffuse_lighting.glsl:24-63`: (1 - sqrt(1 - L'))^2 x 2, TORCH (1, 0.75, 0.65) (`settings.glsl:92-94`), x autoBrightness mix(1, 30, exp(-10 exposure)), added to the sky light; LPV off (`settings.glsl:746`) | L:2840-2861 `bliss_block_light`: same curve, colour for white light, same autoBrightness from the view mean, / 41, added. Lightmap **without** the -0.05 x 1.06 offset | same (tiny offset gap) | without the offset ours is a hair wider at the pool's edge (level 1-2 light shows where Bliss's is ~0) | 1 |
| Coloured block light | one torch colour for every light (LPV off) | engine RGB levels: coloured light keeps its colour (L:2853-2854) | extra-in-ours | design choice (keep); only differs near coloured lamps | 1 |
| Held light | `all_solid.vsh:263-265` 0.9 for any light item; `all_solid.fsh:316-329` torch L = max(L, 0.9 (1 - d/10)^1.5) (HANDHELD_LIGHT_RANGE 10, `settings.glsl:97`), same curve | L:2863-2872 `bliss_held_light` same, in the held light's hue | same | — | 0 |
| Block light in the air | none (LPV_VL_FOG_ILLUMINATION off, `settings.glsl:757`) | W:838 / L:4254-4259 `placed_in_fog`: the **old** `block_light` (warm ramp, x1.4, ^0.9) x fog, added on every surface, also on this path | extra-in-ours | a warm haze glow round lamps in fog; old warm curve mixed into Bliss's pale torch | 1 |
| Emissive blocks, near | none (EMISSIVE_TYPE 3, `_s`.a = 0; `composite1.fsh:438-447` mix(.., albedo x mix(5, 100, e^(-10 exposure)), emission^Emissive_Curve) never fires) | W:757-763 glow textures off on this path | same | — | 0 |
| Emissive and block light, far (DH) | DH keeps both lightmaps; DH illuminated blocks and block light >= 0.95 get emission 0.5 (`DH_solid.vsh:69-70`) -> mix weight 0.5^0.5 = 0.71 toward albedo x 5-100 | `lod_color` W:2152 sets far light to (sky 1, no block light): far lamps, lava, villages unlit; far overhangs and valleys under cover at full sky light | missing / different | far land at night has no lit windows or lava glow; far cliffs under overhangs read as open sky | 2 |
| Sun specular on land (dry) | `specular.glsl:160-177, 293-296`: GGX r = rough^2.5 = 1 (D 1/pi), F Schlick-ish exp2 form F0 0.02, vis 1/(LH^2 x 0.75 + 0.25), x raw n.l, x (sun x shadow x NdotL) x Sun_specular_Strength **10**, not by albedo | W:616-626 `bliss_sun_sheen`, W:771, only where a texture has no maps | same | ours uses the -15/240 cut NdotL twice where Bliss's second is raw n.l (grazing faces a hair dimmer) | 1 |
| Rain wetness / smoothness | `all_solid.fsh:332-342, 494-497`: smoothness = max(_s.r, rainStrength x noPuddleAreas x clamp((sky - 0.9) x 10)), F0 0.02; whole face, no n.y factor; Puddle_shape only flattens normals and drives Porosity, which is 0 here; reflections when smoothness > ~0.38 (`specular.glsl:234`), sky gated by clamp((sky - 0.8) x 7) | L:45-77 `rain_on_ground` with `base:look_rain_dark` **0**: same smoothness (L:145-147), mirrors `bliss_map_sky`; **plus** x (n.y/2+1/2) on sides, x the up-share (1+n.y)/2, x a fade below the horizon (Planner 11-26 fixes for pale slabs); SSR via `rain_mirror_alpha` W:1060 (`base:look_rain_mirror` 1) | different (small) | our wet walls mirror ~1/4 of what Bliss's do; flat ground matches | 1 |
| Rain sun highlight | the same one GGX lobe at the rain's roughness (`specular.glsl:293-296`) | W:1034-1057 `rain_sun` (Smith-visibility GGX, roughness (1 - w)^2) **added on top of** `bliss_sun_sheen` (roughness 1) | different | in rain the dry sheen is counted twice and the wet lobe has another normalisation: slightly brighter, softer sun streak on wet ground | 1 |
| Puddles, porosity darkening | Porosity on + no `_s` -> porosity 0: no darkening, no visible puddles (`all_solid.fsh:546-553`) | none on this path (puddles and darkening only with `look_rain_dark` 1) | same | — | 0 |
| POM | on in the profile but a no-op with flat default normals (`all_solid.fsh:10-22, 349-398`) | none | same | — | 0 |
| MATERIAL_AO | no-op without `_n` (`all_solid.fsh:477-479`, albedo x (b/2+1/2)) | `mat.ao` multiplies the light's AO where a pack has `_n` (W:745; `crates/engine/src/gpu_layout.rs:1499-1531`) | same for vanilla textures | — | 0 |
| Lightning light on land | computed but never added (`composite1.fsh:1003`, `LightningFlashLighting` unused in v2.1.2) | L:2819-2821 `lightning_glow_at` x curve added | extra-in-ours | a flash lights the ground in ours only | 1 |
| Night light | moon as above; ambient = moon-lit sky average; minimum 0.01; Purkinje in composite11 | moon via LAND_MOON; ambient from the moon-lit `atm_mean`; `base:look_chain_night` 0.08 scales only the seen sky's palette (S:1559), not the land | same (bar the moon row) | — | 0 |
| Caves | no lightmap gate on the sun; leaks stopped by the bias + sky<0.1 snap; facing floor 0.2 + 0.8 (1 - L') rises toward 1 in the dark; AO; 0.01 neutral minimum | facing floor same; minimum same; **no snap** (bias row); AO weaker (AO rows) | different | ours: cave corners lighter (AO), seam leaks possible where the map's texel straddles a thin roof | (in rows above) |
| Sun path lean | `settings.glsl:123` sunPathRotation -35 | `mods/base/src/lib.rs:256-260` `.tilt(35.0)` (noon toward +z) | same (worked out 11-26; the A/B runs had dropped it with `--mc-days`) | the 11-25 cave shot had the lit sides swapped vs Bliss; sign never checked against a pillar shot | (3 if wrong) |

### 2. Top gaps in this area (ranked)

1. **Corner AO and SSAO (impact 4).** Bliss shades the indirect light by min((1 - o^2)^5, SSAO^6): full
   corners near black (0.107), SSAO over grass, leaf masses and wall feet. Ours: a linear 0.45-1 table, SSAO
   off, and two post passes that darken everything instead.
   - Building it: (a) pack only, 1 line: W:4 table to Bliss's curve of vanilla's levels, about
     (0.107, 0.418, 0.815, 1.0) (check our engine's level order maps to 0/1/2 occluders + both sides); (b)
     turn `base:look_ssao` on once the denoise branch (4f9ad6cd1: Bliss's 4-tap depth-aware blur before the
     ^6) is merged: pack + one engine half-size pass, already written; (c) with (b) the post `contact` and
     `far_ao` go off by themselves. Size: small if 4f9ad6cd1 lands as is. Files: `world.wgsl:4`, `look.wgsl:2021-2108`,
     the look-speed branch's denoise pass, `look.rs` LOOK_SSAO default.
   - Do (a) first and judge it alone: with SSAO off it is the single largest shade difference.
2. **Far (DH) crowns' SSS (impact 4).** Ronald's Bliss gives every Distant Horizons leaf SSS 1.0 (sun and sky
   SSS) in spite of SSS_TYPE 3; our far canopy gets none on this path.
   - Building it: pack only, ~30 lines. In `surface_light` (W:641-646), for far crowns (`in.kind.y == 1u &&
     in.kind.w == 1u`) take max(direct, sun x SSS) with Bliss's scatter: depth from the contact march's
     occluded share (have `screen_contact` return the share as well as hit, ~5 lines) or from the shadow map
     past reach the mask; absorption and phase as `leaf_sss` (W:602-613 already has both: reuse with
     density 1, LabSSS_Curve 1.3, Bliss's phase x 6, no 0.25 cap); sky SSS: indirect = max(indirect, sky
     SSS x 2.5 ambient x sky^3 x AO) with SkySSS from our SSAO's second term (needs SSAO on) or 0 = full lift.
     Far snow 0.5 likewise. Check on the 08:00 east vista (11-22 numbers: Bliss tops 149 138 84).
3. **Shadow map near resolution + Bliss's bias and snap (impact 3).** Bliss's distorted map gives ~110
   texels/block at the feet; its offset is along the flat normal and grows with distance; under sky < 0.1 it
   snaps to block centres (the only leak fix now that our sky gates are gone).
   - Snap + Bliss bias: pack only, ~10 lines in `shadow_in` (L:1816-1891): offset rel by n x
     max(min(dist/128, 1), 0.05) (or keep ours near, Bliss's far), and where `light.x` < 0.1 replace it by
     0.25 - 0.5 fract(pos + bias/4). `shadow_in` needs the sky light passed in (callers W:546, L:2141, L:2149).
   - Distorted map: engine, medium (1-2 days): the shadow pass's vertex shader divides xy by
     ln(|xy| b + a) k (`world_render.rs` shadow pipelines + the pack's `vs_*` for the shadow pass), the lookup
     and PCSS scale by the same factor (L:1840-1950), one 2048 map over 128 blocks replacing the near map
     (the far map can stay for past-reach if wanted). Would also make the plant lift (W:409 PLANT_SHADOW_LIFT)
     and the edge-on discard (W:569) unnecessary.
4. **Post contact/far AO on the whole colour (impact 3).** They darken sunlit faces and the fog, which
   Bliss never does. Pack-side: switch both off on `land_from_sky()` regardless of SSAO (the skip condition
   at `post/contact.wgsl:11-13`, `post/far_ao.wgsl:12-14`, `post_low/*:95/157` drop the `options[20][1]`
   SSAO term), ~3 lines; do it together with item 1 so the shade does not lose all occlusion at once.
5. **Plants lit from the top (impact 3).** W:383 gives every plant quad an up normal, so the sun's NdotL is
   sun.y on all blades. Bliss keeps the blade normal for the sun and forces only the sky facing (isGrass).
   - Pack only, ~6 lines: keep the quad's own normal in `VOut` (or a flag), use it for the sun's NdotL in
     `light_on_bliss` (both sides: n or -n toward the eye) and the up normal for the sky facing. Check a
     noon and an 18:00 meadow.
6. **Coloured translucent shadows (impact 2).** Engine, medium: a translucent shadow pass into an RGBA target
   with its own depth (shadowtex0 = all, shadowtex1 = opaque), then ~25 lines in `shadow_in`/`shadow_pcss`
   (hue only, alpha curve (1 - a^5)^0.2). Also makes water and ice cast shade at all.
7. **Far land light (impact 2).** `lod_color` W:2152 forces sky 1 and no block light. Engine + pack, medium:
   carry the far tiles' sky and block light per vertex (the LOD mesher in `client/lod.rs`), then Bliss's
   0.5 emission on illuminated far blocks.
8. **Moon by phase only (impact 2).** Pack/engine, small: Bliss lights the night by phase alone with the moon
   opposite the sun. Use `moon_light()` without the height factor for the land's moon (E:4067-4071), and, for
   the 1:1 match, the moon's light direction opposite the sun (keep our lagging moon in the sky picture).
9. **Sky gates left on bodies and particles (impact 2).** Pack only, ~6 lines: `sun_on_body` (L:2147-2151)
   and `light_round` (L:2891) to Bliss's map x NdotL (and the (L' - 0.8) x 25 fallback) on `land_from_sky()`.
10. **Small ones (impact 1):** block lightmap offset (L:2825: apply min(max(L - 0.05, 0) x 1.06, 1)); one sun
    lobe in rain (roughness from `rain_smooth`, drop `rain_sun` when it applies); raw n.l inside the sheen.

Also verify, before tuning anything by eye: **the sun path's lean** (one noon shot of a lone pillar in both;
Bliss -35 vs our tilt +35, open since the 11-25 cave analysis).

### 3. Extra layers of ours Bliss doesn't have (to remove for the 1:1 match)

On the default path (`land_from_sky()`):
- Post `contact` (`post_low/contact.wgsl:42-92`, `post/contact.wgsl`) and `far_ao` (`post_low/far_ao.wgsl`,
  `post/far_ao.wgsl`, `base:look_ao_power` 4): whole-colour darkening, on while SSAO is off.
- `placed_in_fog` (L:4254-4259, W:838): lamp glow in the air from the old warm `block_light`.
- `lightning_glow_at` on the land (L:2820): Bliss v2.1.2 computes its flash light but never adds it.
- Sky-light gates on mobs/models (`sun_on_body`, L:2147-2151), particles (`light_round`, L:2891) and water (W:1428).
- Moon light x the moon's height (E:4069-4071) and our lagging moon as the light source at night (L:1370-1376).
- Plants' up normal for the sun (W:383).
- Far land forced to sky 1, no block light (W:2152) and its far normal softening (`far_soft`, W:714-720,
  `core:far_look` bit 2: normals leaned halfway up and corner AO removed from 48-160 blocks; DH has neither).
- Rain: the side-face factor, up-share and below-horizon fade in `rain_on_ground` (L:52-75) and the second
  sun lobe `rain_sun` (W:835).
- Shadow extras that exist to hide our coarse map: plant lookups lifted 0.7 block toward the sun
  (W:409, W:546-547), edge-on plant quads dropped from the caster pass (W:564-571), the 2x2 crack-closing in
  every PCSS tap (L:1938-1941). Keep until the distorted map exists.
- Keep (design, not Bliss): coloured block light, the far shadow map past 128 (off in the match by
  `look_shadow_reach` 128 anyway), the off-by-default `leaf_sss` option.

Dead weight on the non-default path (only live with `look_chain` or `look_sky_phys` 0; delete when the old
look is dropped): `light_on` (L:2708-2797: sky gates, rain hemisphere, cloud shade on sky, canopy fill and
tint, golden fill, AO on the sun, warm block light, `block_by_day`, blue floor light), `sun_facing` wrap
(L:2654-2659), `leaf_through` (L:2699-2706) and the leaf-sun extra / lime cuts (W:648-700, W:772-793),
glow textures (W:760-763), `held_light` pool (L:2663-2685), `light_strength` ramps (L:1542-1555),
`palette_made`'s hand keys (L:1182-1356).

---

## Clouds: Bliss v2.1.2 against ours (dev c56b16a9d), 11-26

Bliss is © Chocapic13, all rights reserved. Below is its method in words and maths only.

Paths:
- `VC` = `references/shaders/bliss/pack-v2.1.2/shaders/lib/volumetricClouds.glsl`. `dims/` = its `dimensions/`.
- `S` = `mods/base/shaderpack/sky.wgsl`, `L` = `mods/base/shaderpack/look.wgsl`, `P` = `mods/base/shaderpack/post.wgsl`,
  `W` = `mods/base/shaderpack/world.wgsl`.

Ronald's profile (`ronald-settings-1106.txt`):
- CloudLayer0/1/2_coverage 0.5 / 0.6 / 0.4, Rain_coverage 1.1, Daily_Weather false.
- VL_RENDER_RESOLUTION 1.0, sun_illuminance 250000, moon_illuminance 200, RainFog_amount 0.3.
- Everything else is Bliss's default (`lib/settings.glsl:359-412`): densities 0.5 / 0.5 / 0.1, heights 250 / 500 / 2000,
  15 steps, fbmAmount 0.5, Cloud_Speed 1, CLOUD_SHADOW_STRENGTH 1, HQ_CLOUDS, TAA on.

### The big change since the 11-25 gap list

The 11-25 list (`notes/crew/plans/bliss-gap.md` "## Clouds") compared Bliss with `soft_march` (one soft layer, SOFT_LIFT,
octaves, rims and so on). **That is no longer the default path.**

Today `land_from_sky()` (`L:721`, = `sky_phys_on() && bliss_chain()`) is true by default:
- `look_chain` 1 and `look_sky_phys` 1 (`mods/base/src/look.rs:354-355`);
- `core:hdr_world` 1 (`crates/engine/src/config.rs:786`).

On that path, `fs_cloud_trace` (`S:521-527`) calls **`bc_clouds`** (`L:2191-2513`). It is a near one-to-one rebuild
of `VC`: three layers at 250 / 500 / 2000, the cover, erosion and alto formulas, `DoCloudLighting`, the two lobes,
the 3 light taps, L1→L0 and alto shadows, `distantfog`, the fake Rayleigh, the hour factor on the sky light, the blend
order and the per-pixel cloud shadow.

So most of the 11-25 "Rebuild" items (sections 1-8, 10, 11) are **done**. What is left is what lies around the march:
- the resolution and dither;
- the depth the clouds write, and so the fog over them;
- the reach;
- reflections;
- the noise basis;
- a lot of dead old code that still runs or costs.

### 1. Feature table

| Feature | Bliss method (v2.1.2, Ronald setting) | Ours (default path) | Status | Why the pictures differ | Impact |
|---|---|---|---|---|---|
| Layer heights and thickness | Absolute slabs: L0 250-350, L1 `max(500, 350)`-600, alto plane 2000 (`VC:27-35`; settings 381/386/391). | `BC_L0` 250, `BC_L1` 500, `BC_WIDTH` 100, `BC_ALTO` 2000 (`L:2198-2201`). | same | - | 0 |
| Steps and step length | `15/sqrt(2^y)`, clamped to 15 (`VC:444`). Per layer `dir·100/\|y\|/steps` from slab entry (`VC:525-532`, `layerStartingPosition` `VC:401-416`). Extinction length `mult` = `\|dir·90/\|y\|/steps\|` (`VC:459-460`). | Same (`L:2450, 2484, 2467`, `bc_start` `L:2337-2340`). **Extra:** `bc_inside_step` (`L:2432-2443`) handles a camera inside a slab, which Bliss never does. | same (+ extra, needed) | Only when flying in a slab. | 0 |
| Earth curvature | `dir.y += 0.025·heightRelativeToClouds`, with `hRC = clamp(1-max(camY-250,0)/100)` (`VC:437, 450`). | Same (`L:2449-2452`). | same | - | 0 |
| Cover per layer, rain | `mix(cover, rainCover, rainStrength)`: L0 0.5→**1.1**, L1 0.6→0, L2 0.4→1.5. Density: L0 0.5→1.0, L1 0.5→0, L2 0.1→0.05 (`VC:41-47`). | `bc_cover` / `bc_density` (`L:2209-2217`), driven by `rain_amount()` = `scene.fog_color.w` (`L:24-30`). | same | Only if our `rain_amount` eases differently from MC's `rainStrength`. | 0-1 |
| Day / hour on cover | Daily_Weather **false**: fixed. No hour term. | Fixed (`L:2209`). | same | - | 0 |
| Wind | `cloud_movement = (worldTime + (worldDay mod 100)·24000)/24` in sample space (= ×4 in world, about 4000 blocks/day) (`VC:51`). L1 ×2 on swapped, negated axes (`VC:108-109`). Erosion moves by `movement/4` (`VC:196`). Alto moves by `movement` in world units (`VC:71, 74`). | `bc_drift` = ticks/6 (= 4·ticks/24) (`L:2218-2220`), L1 ×2 swapped and negated (`L:2264-2265`), erosion ×¼ (`L:2282-2283`), alto ×¼ (`L:2300`). | same | Bliss wraps every 100 days; ours doesn't. | 0 |
| Cover noise (2D) | L0: `large = B(xz_s/5000)`, `small = R(xz_s/500)`, with `xz_s = xz/4`. `cov = \|2·large-1.2\|·½-(1-small)` (`VC:102-104, 129`). L1: `\|B(-zx_s/10000)-0.8\| - B(-zx_s/2500)` (`VC:108-110, 142`). Uses its own 512² `noisetex`. | Same formulas (`L:2248-2272`). The channels are **value noise** fitted to the texture's mean and spread: R about 0.235 ± 0.31 (cell 117 blocks), B 0.5 ± 0.42 (cells 912 / 1823 / 456) (`L:2224-2241`). | different basis | Same statistics, but a different spectrum. Value noise is grid-aligned with bilinear-ish blobs, where Bliss's texture is blurred noise. Blob outlines and how they group differ. | 3 |
| Top / base ramps | L0: `Top = max(y-(top-75),0)/200 + max(y-(top-10),0)/15`, `Base = max(bottom+12.5-y,0)/50`, `final = max(cov+C - Top - Base·(1-rain), 0)` (`VC:131-137`). L1 squares Top and uses 15.5 (`VC:144-150`). | Same (`L:2257-2271`). | same | - | 0 |
| Erosion (3D grain) | `samplePos = pos·(1, 1/48, 1)/4`, leaning by `((y-(bottom+20))/20)^1.5` (`VC:196-198`). `densityAtPos` is the 2D texture stacked in slices (193-texel offset, z-lerp) (`VC:54-66`). Scales ×200 / ×600 on L0, ×100 / ×450 on L1 (`VC:200-203`; `upperPlane` = 1 below 349.5). `cloud = max(cov - ((n²)²)·0.5, 0)` (`VC:206-207`). LoD 0 drops octave 2 (`VC:202`). | Same chain (`L:2274-2297`). The grain is 3D **value noise** `noise3`, with cells (21.6, 17.3) / (7.2, 5.8) on L0 and (43.2, 34.6) / (9.6, 7.7) on L1: the right ratios (1/3, 1/4.5). | different basis | As above: the grain's texture and the edge fray differ a little. TAA averages most of it. | 2 |
| Base fade | Extinction × `clamp((y-bottom)/25)²` (`VC:357`). | Same (`L:2371`). | same | - | 0 |
| Altostratus | One sample at 2000 with step `5/\|y\|` (`VC:454-455`). `large = max(1-B(world/1e5)+C-0.7, 0)`, `medium = 1-B(world/7500 + (-large, 1-large)/5)`, `shape²` (`VC:69-79`). 2 light taps at `(1+j·dither)/(\|sunY/2\|³·0.995+0.005)` (`VC:317-324`), `skyScatter` 0.5 (`VC:326`). Drawn only on the camera's side (`VC:306-308`). Sun ×(1+3 rain) (`VC:559`). | `bc_alto` / `bc_alto_layer` (`L:2299-2307, 2397-2426`), cells 4557 / 342, offset ×1500. `cirrus()` is off on this path (`S:1155-1157`). | same | - | 0 |
| Phase lobes | `mieDay = phaseg(μ, 0.85) + phaseg(μ, 0.75)`, `mieMulti = phaseg(μ, 0.35) + 0.5·phaseg(-μ, 0.35)`. Single ×3.14, multi ×6.28 (`VC:230-233, 475-479`). | Same (`L:2324-2328, 2468-2471`). | same | - | 0 |
| Light taps / od | 3 taps at `20 + j·(20 + 20·dither)` along the sun, LoD 0, `od = Σ density·layerDensity` (`VC:365-368`). L1→L0: `2·L1dens·cumulus` at L1 base + 70·dither (`VC:373`). Alto→cumulus: `alto·0.1·(1-\|sunY\|)` (`VC:376-380`). | Same (`L:2375-2381`). | same | - | 0 |
| Powder / scattering | `powder = 1-e^(-10ρ)`, `direct = S1·e^(-10od) + Sm·e^(-3od)·powder`, `indirect = sky·mix(1, 2(1-sqrt(skyScatter³·ρ)), distantfog^(1-0.5 rain))` (`VC:246-249`). Integration `C += (L - L·e^(-mult·μE))·T` (`VC:385-388`). | Same (`L:2330-2335, 2383-2390`). | same | - | 0 |
| Sun colour into clouds | `lightCol/80` (`dims/composite2.fsh:397`, stored at `ivec2(6,37)` `dims/composite2.vsh:54`). Sun: `sunColorBase/4000·skyAbsorb` (`dims/deferred.vsh:164-168`). Moon: `moonColorBase/4000·moonVis`, `moon_illuminance` **200**. | `palette().sun` = `land_sun` (`L:697-707`; `S:526`), the same units by the comments' calibration. | same (calibrated) | Unverified numerically here. Night depends on `LAND_MOON` and `look_chain_night` 0.08. | 1 |
| Sky light into clouds | `averageSkyCol/30` (`dims/composite2.fsh:398`) = the sky straight down, `skyGroundCol` (`dims/deferred.fsh:214, 222`, texel (1,37)). Hour factor `mix(1, 1.25-0.75(1-sunY⁺)⁵, distantfog)` (`VC:499`). | `bc_sky_read` reads frame-look texel 5 = `bc_ground_sky` (`L:2516-2527`, `S:1611ff`). Hour factor `L:2476`. | same | - | 0 |
| L1→L0 sky occlusion | `mix(1, (1-L1dens)·0.8+0.2, (1-2^(-5u²))·distantfog)` (`VC:337-338`). | Same (`L:2357-2361`). | same | - | 0 |
| Distant fade / horizon | No alpha fade. `distantfog = mix(1, 1-2^(-\|y\|^mix(1.5,4,rain)·mix(100,35,rain)), hRC)` scales the sun terms and the sky gradient. Fake Rayleigh `exp(-1e4·rC·e^(-5\|y\|))` on the sun terms (`VC:484-497`). | Same (`L:2472-2475`). The old sky-colour fade, alpha fade and rain mist are skipped (`S:597-601`). | same | - | 0 |
| Reach on sky pixels | `CLOUDS_INTERSECT_TERRAIN`: cut at the pixel depth only if `length < far+80` (DH: `dh+512`) (`VC:287-296`). For sky the depth is the far plane (MC's is `far·4`, as `dims/composite1.fsh:385` shows), so **sky looks are not cut**. Clouds run to each slab's exit: a level look meets L0 at about 7.6-11.6 km and L1 at about 17-21 km. | `BC_SKY_FAR` **8192** cut (`L:2204`, `S:524`). | different | Our near-horizon band of L0 ends at 8.2 km, so the last 0-1.5° above the horizon is thinner. L1 is missing below about 1.6°. Mostly hidden by `distantfog` grey, but the band's top edge differs. | 2 |
| Reach past distant land | DH terrain cuts the clouds at its depth (`maxdist = dhRenderDistance + 512`). | Terrain past `SOFT_REACH` 4000 counts as sky (`S:524`), and the clouds write a depth of ≤4000 (`S:533-537`). Clouds **behind** a 4-8 km LOD mountain are marched and drawn **over** it. | different (bug) | A haze of cloud over the foot of distant LOD mountains. | 2 |
| March resolution (built: Max and Ultra trace at full size) | Composite2 at `VL_RENDER_RESOLUTION` **1.0** (profile; viewport `dims/composite2.vsh:51`), one ray per pixel, fused with the fog march (`dims/composite2.fsh:405-425`). The half-size deferred2 path is compiled out (`dims/deferred2.fsh:101, 123`; `dims/composite1.fsh:968`). | `core:cloud_res` **2** (`config.rs:694`): half each way, 4×4 Bayer sub-pixel per frame (`S:497-503`). `soft_pixel` reads it with **one bilinear tap** (`S:586`). | different | A quarter of Bliss's rays. The Bayer jitter turns into a 2×2 box blur after TAA, so edges and erosion grain are softer and blurrier than Bliss's. | 4 |
| Dither (grain) (built a8dcdf7a1: IGN start and taps on the Bliss path) | Start offset `Dither.y` = blue-noise texture + frame/φ (`dims/composite2.fsh:170-172, 372`). Light taps `Dither.x = 1 - R2(pixel + 2·frame)` (`:174-178, 371`). Both spatially low-discrepancy. | Start: white `hash(px)` + 0.618·frame (`S:514-515`). Taps: white hash + 0.7549·frame (`S:525`). | different | White-noise start offsets clump. TAA leaves a low-frequency mottling ("cloud grain") that blue noise doesn't. | 3 |
| Spatial filter | `BilateralUpscale`: 5 taps (centre + 4 diagonals), each kept where `\|Δdepth\| < zMults.x` (DH 0.01). Applied to fog+clouds rgb and cloud alpha (`dims/composite3.fsh:133-185, 313-315`). | None (bilinear only). | missing | Bliss's per-pixel noise is softened a little before TAA. | 2 |
| Temporal | Main TAA only. No cloud history. | With TAA, the trace passes straight through (`S:552-554`). Without TAA, our reprojected history (`S:545-581`). | same (with TAA) | - | 0 |
| Cloud depth / fog over clouds | Clouds are a layer **behind** the fog for every pixel: `fog.rgb + clouds.rgb·fog.a·atmosphereAlpha` (`dims/composite2.fsh:425`). On sky pixels the fog runs to the far clamp, so cloud and sky pixels get the same fog. | Clouds are drawn in the sky pass and **write a depth** at `soft_distance`, the **old soft deck's** height (`S:533-537, 597-601`). `one_fog` then marches each cloud pixel only to that distance (`P:191, 474-483`), while plain sky pixels march to `MIST_MARCH_FAR` / view distance (`L:3609-3610`). | different (bug) | A cloud (and the sky behind its thin edges) gets a different fog length from the blue next to it. That gives haze steps at cloud edges, and too little air over high near clouds or too much over the 4000-clamped ones. TAA also reprojects clouds at the wrong height when you move. | 3 |
| Cloud shadow on land | Per pixel, one plane per layer: L0 +30, L1 +50, alto 2000. `s = clamp(Σ cumulus_LoD0·dens + alto·0.1·(1-\|sunY\|))`, `2^(-100s²)`, sun and SSS only, no sun-height fade, moon too (`VC:610-639`; `dims/composite1.fsh:1268-1272`). | `bc_shadow_of(rel, false)` (`L:2310-2322`) through `cloud_shadow` (`L:2568-2573`) into the land, mobs, particles and water (`W:430-558, 1428, 2023`). The sky-light cut (`L:2744`) is not on this path (`light_on` returns early, `L:2710`). | same | - | 0 |
| Cloud shadow on translucents | `shadow³` (`dims/all_translucent.fsh:623`, `DH_translucent.fsh:380`). | `shadow¹` on water (`W:1428, 2023`). | different | Water and glass under thin cloud are a little brighter than Bliss's. | 1 |
| Cloud shadow in fog / sun shafts | `GetCloudShadow_VLFOG` (planes +30 / +30 / 2000, `e^(-100s²)`) on each of the 8 fog steps (`VC:642-668`; `dims/composite2.fsh:295`; `lib/overworld_fog.glsl:214-215`). Shafts come under the gaps, lit by `RainFog_amount` 0.3 fog. | `bc_shadow_of(dir·t, true)` on each `fog_march_parts` step (`L:3553-3554`). | same | - | 0 |
| Air above the cloud base | `cloudPlaneCutoff = clamp(250 + max(eye-150, 0) - y)` on the air's density (`overworld_fog.glsl:250-257`). | `BLISS_AIR_TOP` 250, `below = y < max(250, eyeY)` (`L:3422, 3572`). | same (≈) | It differs only for an eye at 150-250. | 0 |
| Clouds in the world's sky light | A 256² sky+clouds+fog sphere map (`dims/deferred.fsh:276-299`; clouds with `suncol·2`, `skyGroundCol/30`, per-frame φ dither). Averaged over 9 looks into `averageSkyCol_Clouds = norm·min(3 luma, 2.5)·(1-0.7 rain)` (`dims/deferred.vsh:138-151`). | The frame-look pass marches `bc_clouds` + fog along the same 9 looks with `map_sun = land_sun·2/1.875`, settled in 4 rounds (`S:1550-1605`). | same (≈) | Ours uses a fixed dither (0.5), which biases the cloudy average a little. | 1 |
| Clouds in reflections | Water and specular fall back to `skyCloudsFromTex` (the sky+clouds map) when SSR misses (`lib/specular.glsl:243-248`; `dims/all_translucent.fsh:785`). | SSR takes the screen's clouds where that sky is on screen. Otherwise it falls back to the pack's sky **without clouds** (`sky_color`, `L:1582-1587`; `W:2025`; `assets/shaders/post/reflect.wgsl:201-227`). | partly | Lakes looking out of the screen reflect clear sky under an overcast or cumulus sky. | 3 |
| Night / moon | No night branch: `WsunVec` flips to the moon opposite the sun (`VC:428`), with the moon's colour through the same function. | Same function. `light_dir` uses the **real moon position** (`scene.moon`, which lags by phase) (`L:1370-1375`). Sky light ×`look_chain_night` share. | same (+ small extra) | The moon-lit side of the clouds may face a different way from Bliss's. | 1 |
| Rain darkening | Only cover and density, the indirect exponent `distantfog^(1-0.5 rain)`, and the darker rain sky in the inputs. No albedo cut. | Same (`L:2333`). The old albedo, deck drop and `axes[0].y` cuts are only in `soft_march`. | same | - | 0 |
| Lightning | Not in the clouds (fog only). | The default path draws none in the clouds (`S:597-601`). The bolt still starts at the **old deck**: `scene.clouds.z + SOFT_LIFT·…` (`L:1506`), about 444, not 250. | different (ours) | Bolts start above the visible deck. | 1 |
| Rainbow over clouds | None. | `rainbow_on` over the clouds (`S:598`). | extra-in-ours (feature) | Ours by design. | 0 |
| Planar / vanilla clouds | `clouds=off` (`shaders.properties:1`). | Engine clouds only for `core:pt_plain` (`S:633-640`). The blocky pack path only with `core:soft_clouds` 0 (`S:641-806`). | same | - | 0 |
| Underwater / caves | Underwater the fog march replaces clouds (`dims/composite2.fsh:428-445`). `CAVE_FOG_DARKEN_SKY` is commented out (`settings.glsl:200`). | No trace in liquid or without open sky (`S:518`). | same | - | 0 |

### 2. Top gaps in this area, ranked

1. **Resolution, dither and filter: the "cloud grain" (impact 4 + 3 + 2).**
   - Bliss marches every pixel (VL 1.0), offsets the start by blue noise and the taps by R2, takes a 5-tap depth-aware
     average, then TAA.
   - Ours marches a quarter of the pixels with white-hash offsets, then a bilinear tap.
   - To build it:
     - (a) default `core:cloud_res` to **1** (engine config line `config.rs:694`; the cost is about 4× today's trace, so
       bench it; keep 2 as a lower setting with its ms shown);
     - (b) shader: replace the start hash with interleaved gradient noise or an R2 sequence over pixel+frame (`S:514`,
       `S:525`; IGN already exists at `L:3289`), and the tap dither with R2 (≈6 lines);
     - (c) a 5-tap diagonal depth-aware filter in `soft_pixel` reading the trace (≈20 lines, shader-only;
       `scene.behind` gives the depth).
   - Bliss's own way is to fuse the march into the `one_fog` post pass (`P:191`). That is engine work: the post pass
     needs the trace or must march itself, and it is the same as the fog section's pass move. Medium.
2. **Cloud depth and the fog over clouds (impact 3).**
   - `soft_pixel` writes a depth from the old soft deck (`S:533-537`), so `one_fog` marches cloud pixels a different
     length from the sky around them, TAA reprojects them at the wrong height, and far LOD land past 4 km gets clouds
     drawn over it.
   - Fix, shader-only and small (≈15 lines):
     - on the `land_from_sky` path, write sky depth (0, reverse-Z) for cloud pixels, so they are composited behind the
       fog exactly as Bliss does;
     - check that `sky_or_cloud` (`P:508-520`) still treats them as sky;
     - pass the real depth for terrain beyond 4000 into the trace (`S:524`: use `far` whenever `d > 0`, not only below
       `SOFT_REACH`).
   - For TAA parallax a better depth would be the first-hit distance from `bc_layer`, but Bliss itself uses sky depth.
3. **Clouds missing from off-screen reflections (impact 3).**
   - Bliss's fallback is its 256² sky+clouds+fog sphere map. Ours is the cloudless `sky_color`.
   - To build it: an engine-side small target (for example 256×128 equirect, or reuse the 128×64 sky-view LUT size)
     filled once a frame by a pack entry that calls `bc_clouds` + `fog_march` per texel (that work already runs for 9
     looks in the frame-look pass, `S:1576-1600`). Then `water`/`reflect.wgsl` read it in place of `sky_color` for
     reflections.
   - Engine plus pack: medium (+1 target and pass in `client/sky.rs` or `frame_look.rs`, ≈60 Rust and 30 WGSL lines,
     an ENGINE_CHANGES line). Share it with the water section.
4. **Noise basis (impact 3).**
   - The formulas are Bliss's, but they run on fitted value noise (`L:2224-2246`), not on a blurred tileable texture.
     Value noise's grid shows as squarish blob outlines and an even grouping.
   - To build it: generate our own 512² tileable blurred-noise texture with the same job (R low-mean blob channel,
     B mid channel, and a stacked-slice channel for `densityAtPos`), never Bliss's `noises.png`. It can replace the
     unused 64³ Perlin-Worley atlas in `crates/engine/src/client/soft_clouds.rs` (≈60 Rust lines changed). The shader
     then swaps `bc_value2` / `noise3` for texture reads (≈20 lines). This is also cheaper: 1 texture read in place of
     4-8 hashes per tap.
   - Engine small-to-medium. Compare with a look pair after the resolution change.
5. **Reach (impact 2).**
   - Bliss doesn't cut sky looks. Ours stops at `BC_SKY_FAR` 8192.
   - To build it: raise it to about 24000 or remove the cut on sky pixels. The `bc_alto_layer` comment (`L:2399-2401`)
     records a hard curve at 8192 from inside the low deck, so keep the inside-slab case cut and lift only the
     outside-slab case.
   - Shader-only, a few lines. Cost: the near-horizon looks already do their 15 steps either way.
6. **Small ones (impact 1):**
   - water's cloud shadow cubed as Bliss's (`W:1428, 2023`, 2 lines);
   - the lightning bolt's start at `BC_L0` on the Bliss path (`L:1506`);
   - a per-frame φ dither for the frame-look cloud average (`S:1581`);
   - `light_dir` opposite the sun at night for the clouds, if the moon-side mismatch shows in night looks.

### 3. Extra layers of ours that Bliss doesn't have (to remove)

Most of these are dead on the default path but still compiled, and some still **cost GPU every frame**:

- **The cloud shadow map, drawn every frame for nothing.**
  - `cloud_shadow_wanted = hdr && cloud_shadows` (`crates/engine/src/app.rs:3295`) still runs `fs_cloud_shadow`
    (`S:1678-1710`, a 6-step march over 512²) each frame.
  - Under `land_from_sky` every reader uses `bc_shadow` instead (`L:2540, 2571`).
  - Delete `crates/engine/src/client/cloud_shadow.rs` (93 lines), `fs_cloud_shadow`, `CLOUD_SHADOW_SPAN`,
    `cloud_shadow_uv`, the map branch of `soft_cloud_shadow` (`L:2528-2566`), and `core:cloud_shadows`, or at least
    gate the pass off when the pack uses Bliss's clouds.
- **`soft_march` and its parts** (`S:217-490`):
  - `SOFT_THICK` / `SOFT_STORM_THICK` / `CLOUD_SUN_HDR` / `CLOUD_SKY_HDR` / `CLOUD_BILLOW_HDR`;
  - `soft_slice` / `soft_noise` / `soft_at` / `soft_cover` / `soft_density` / `soft_low`;
  - `cloud_low_sun` / `cloud_sun_tint`;
  - the night cuts, rain albedos, deep fill and silver rim;
  - `SOFT_LIFT` (`L:1404`) and its use in the lightning base (`L:1506`).
  - All of these only run with `look_chain` or `look_sky_phys` at 0.
- **The 64³ Perlin-Worley atlas** in `soft_clouds.rs:24-155`: only `soft_march` reads it.
- **The non-Bliss half of `soft_pixel`** (`S:602-618`): the fade to sky colour, the rain horizon mist,
  `fog_through_sky(…, dir·220)` and the alpha fade from 0.5 of `SOFT_REACH`.
- **`soft_distance`'s old-deck depth** (`S:533-537`): replace it per gap 2. Also `SOFT_REACH`'s special case in
  `sky_or_cloud` (`P:508-520`) once clouds write sky depth.
- **`fs_cloud_resolve` and the two history targets** (`S:545-581`): only without TAA. Keep them only if a no-TAA mode
  must stay.
- **`cirrus()`** (`S:1149-1185`) and `look_cirrus_off`: already gated off under `land_from_sky`.
- **The blocky pack clouds** (`S:101-215, 641-806`): `cloud_cell`, `storm_field`, `storm_tower`, `cloud_lumps`,
  `cloud_height`, `cloud_density`, `SUN_SIDE`, the deck's breaks, and `cloud_cell_of` / `cloud_fuzz` (`L:2161-2183`).
  The engine's `fs_clouds` stays for `pt_plain`.
- **The froxel path's `soft_cloud_shadow`** (`L:3796`) and the sky-light ×mix(0.6, 1) cut (`L:2744`): dead under
  `look_fog_one` and `land_from_sky`.
- **Keep, by choice:**
  - `rainbow_on` over the clouds (`S:598`);
  - the night rod share `SKY_ROD_SHARE` / `display` (`S:624-628`);
  - `bc_inside_step` (needed: Bliss's camera never sits in a slab);
  - debug view 12.

### Check of the 11-25 list's claims against today's code

- Sections 1-5, 7, 8 and 10 described `soft_march`, `soft_pixel`'s fades and the shadow map. **All are replaced on the
  default path by `bc_*`** (`L:2191-2573`). Their "Rebuild" steps are done, except for deleting the old code (section 3
  above).
- Section 6 (sky light, L1→L0 occlusion, the cloudy sky-light map): done (`L:2357-2361`, `S:1550-1605`).
- Section 9 (resolution): still open. `cloud_res` 2 and the bilinear tap are unchanged. Our TAA now does the blending
  (`S:552`), as the list asked.
- Section 11 (shafts): done (`L:3553`).
- Section 12 (frame order): partly. Fog is laid over the clouds, but at the wrong depth (gap 2).
- Corrections to the 11-25 text:
  - Bliss's wind is about **4000** blocks a day in world terms, not 1000: `cloud_movement` is added in the /4 sample
    space.
  - Bliss's sky looks are **not** cut at the render distance: the sky's depth is the far plane at `far·4`, which is past
    `far+80`.

---

## Bliss gap, 11-26: WATER

Bliss v2.1.2 ("© Chocapic13, all rights reserved"): method only, in words and maths, no code.
Bliss paths are relative to `~/Coding/chiacraft-archive/references/shaders/bliss/pack-v2.1.2/shaders/`.
Ours is dev c56b16a9d (worktree ambient-life-a89e78). W = `mods/base/shaderpack/world.wgsl`,
L = `mods/base/shaderpack/look.wgsl`, R = `mods/base/assets/shaders/post/reflect.wgsl`.

**Which of our paths is live.** By default `land_from_sky()` (L:721) is true: HDR world on (`video.rs:296`),
`look_chain` 1, and `look_sky_phys` 1 (look.rs:354-355). That gives the Bliss-ported branches in W. The
`look_water_*` knobs default to absorb 1, foam 0, mirror 1 and body 0.35 (look.rs:230-234). Everything
behind `!land_from_sky()` is a non-default path, kept only for chain off or sky_phys off.

**Ronald's settings and water.** None of Bliss's water defines are changed in his profile: WATER_WAVE_STRENGTH
1, WATER_WAVE_SPEED 1, Dirt_Amount 0.14, SSR_STEPS 30, Refraction, SNELLS_WINDOW, WATER_CAUSTICS_BRIGHTNESS 1,
rayMarchSampleCount 2, `v2.1.2 lib/settings.glsl:9-37, 691`. His Specular_Reflections, Screen_Space_Reflections,
Sky_reflection, Rough_reflections, Roughness_Threshold 1.3 and **Sun_specular_Strength 10** feed
`lib/specular.glsl`, which is terrain's LabPBR path (`lib/specular.glsl:214-295`). They do **not** touch water,
whose path is `all_translucent.fsh:717-831` and has its own always-on WATER_REFLECTIONS,
WATER_BACKGROUND_SPECULAR, WATER_SUN_SPECULAR and SCREENSPACE_REFLECTIONS. Specular_Reflections also turns on
terrain Puddles (`settings.glsl:300-302`), and TRANSLUCENT_COLORED_SHADOWS colours glass shadows and the light in the
water march.

### 1. Feature table

| Feature | Bliss method (v2.1.2 file:line, Ronald setting) | Ours (file:line, setting + default) | Status | Why the pictures differ | Impact |
|---|---|---|---|---|---|
| Wave heightmap | `lib/waterBump.glsl:31-55`. Three taps of the noise texture's blue channel at tiles 48×12, 12×48 and 32×32, each turned by the golden angle. UV slides t·0.035·speed. Calm/rough mask W = max(noise(p/600), 0.1) offsets each tap by W/2. h = Σ/60·W. | W:1148-1160 `wave_bliss_height`, the same method on `bc_b`, an emulation of the noise texture's blue channel. Used when `land_from_sky()` (default). The old 4-layer `wave_height` (W:1113-1136: wind-turned, amplitude by wind, a fine 4th layer) runs off that path only. | same (default path); noise emulated | The look should match. The noise is an emulation, so the exact patch shapes differ. | 1 |
| Normal and distance filter | `lib/waterBump.glsl:57-91`. Forward differences over Δ = min(dist/224, 3) + 0.15, n = norm(dx, dz, 1−(dx+dz)²), then ×10 strength, `all_translucent.fsh:558-563`. | W:1164-1173: Δ, formula and ×10 identical. Non-default path: Δ = 0.12 + dist/200 with distance and glance flattening (W:1174-1187). | same | none on the default path | 0 |
| Parallax water | One-step offset of the lookup point along the view by 2h·view.xy·22·PW_DEPTH 1.5/PW_POINTS 2, `all_translucent.fsh:169-177, 557`. | none | missing | Near crests shift with the view angle in Bliss; ours are painted flat. Subtle. | 1 |
| Flowing / sloped water | On any face with \|n.y\| < 0.9995 the lookup moves along the face's xz by (y + 3t·speed), so the ripples run downhill, `all_translucent.fsh:554-555`. | Waves only on `top` (n.y > 0.5). Sides keep the plain face normal (W:1397-1408). No flow direction. | missing | Waterfalls and stream slopes are static mirrors in ours; in Bliss they stream. | 2 |
| Vertex wave displacement | LARGE_WAVE_DISPLACEMENT is off by default (`settings.glsl:705`). | none | same | n/a | 0 |
| Surface albedo | Water albedo 0, alpha 1/255 (`all_translucent.fsh:499-505`). No BIOME_TINT_WATER. All colour comes from the floor, the body and the reflections. | Default path: no surface colour either (body from `water_body_bliss`). The alpha path and far water still use the palette (W:1434-1448 shallow teal → `WATER_DEEP`, biome tint, texture pattern, 40 % grey, × `water_body` 0.35). | same near / different far | Far water and the no-copy alpha path keep the hand navy (see LOD row). | 2 |
| Water body (in-scatter) | `fogBehindTranslucent_pass.fsh:193-275, 325-330, 360-397`. A 2-step march with exp-11 spacing over L = min(2·dist, 12). ε = water + dirt·(0.14+0.1). Scatter = 0.24·0.7/π. Per step: ambient·(0.3v.y+0.7)·lightmap curve·e^{−εd·depth} + sun·shadow-map tap (coloured by glass)·cloud shadow·fogPhase×5·e^{−1.1εd·sundepth}. Integrated in closed form. Returns rgb **and α = mean(e^{−εL})** (`:211, :274`). | W:1274-1301 `water_body_bliss`: the same march, constants, phase (`bank_phase` L:3376) and closed form. It uses one surface shadow for both steps instead of per-step shadow-map taps, and returns rgb only. | same (rgb) / α missing (next row) | Per-step shadow taps: the shafts of shade under trees on the water body are missing in ours. Minor. | 1 |
| Floor through water: absorption | `composite1.fsh:888-891, 1059-1078, 1302`. Floor × mix(e^{−2εd}, e^{−8ε}, 1−e^{−0.1d}) with d = Vdiff·\|v.y\|, Vdiff = dist·mix(5, 2, (eyeSky + lm)²), so 2× outdoors. ε uses dirt 0.15. **Then `composite1.fsh:1325-1333`: floor·α + in-scatter**, with α = mean(e^{−ε·min(2·dist, 12)}) from the body pass. The floor is dimmed twice. | W:1334-1342: floor_t identical with the fixed factor 2, + body rgb. **No ×α.** | different | Bliss's floor goes dark much faster. 1 block down: α ≈ 0.54. Looking 60° down at 2 blocks deep: α ≈ 0.25 (ε = 0.419, 0.2605, 0.262 over 4.6 blocks). So Bliss's shallows are 2-4× darker than ours. This is the "Bliss lakes dark navy, ours lighter" gap. Indoors (low sky light) Bliss's factor rises to 5. | 5 |
| Caustics | `lib/waterBump.glsl:1-29`. The floor point is projected along the sun to the surface plane. The same 3 wave taps are folded to ((\|2n−1\|·2−1)²). C = exp((1+5√W)(Σ/3−0.5)), so up to ~0.05×-20× patches. Multiplies only the floor's **direct sun**: × mix(1, C·1 + 0.25, clamp(depth, 0, 1)) (`composite1.fsh:1081`). Under water also as beams in the march (`composite2.fsh:300-306`). | W:1256-1262: two ridged noise sets (pow 6, pow 8) on the floor's xz, no sun projection, ~1-block cells. **Added** to the whole bottom: bottom·floor_t·C·sun·shadow·e^{−0.25·through}·smoothstep·0.9 (W:1340). | different | Bliss: big soft bright and dark patches that drift with the waves and lean with the sun, and that darken as well as brighten. Ours: fine bright web lines, only brightening, scaled by the floor's total colour. | 3 |
| Refraction | `composite3.fsh:212-226, 323-325`. Screen-UV offset = (bump.xy/3)·mix(0.01, 0.1, (1−dist/128)²), with the 10× normal. It is rejected where the moved texel is not translucent. Also on glass, at 0.25 for entities. | W:1318-1331: true Snell bend (1/1.33), march ≤6 blocks, reprojected onto `scene.behind`, rejected above the surface. Water only. | different (ours more physical) | Similar wobble near, since both use the 10× normal. Bliss's fades to none by 128 blocks; ours keeps bending. Glass doesn't refract in ours. | 1 |
| Fresnel | Schlick-ish: F = mix(0.02, 1, (1 + n·v)^5) (`all_translucent.fsh:759, 777`). | W:1998-2002 `water_fresnel`. With `look_water_mirror` 1 (default) it is the same. The 0 setting gives ^4 from 0.04. R:81-84 has the same. | same | n/a | 0 |
| Sky reflection | The baked sky **with clouds** texture in the reflected direction, unlifted (`all_translucent.fsh:785`). Gated by "indoors" = (1−(1−clamp((lm−0.6)·3))^0.5)²: full at lm ≥ 0.93, 0 at lm ≤ 0.6. Below that the surface's own lit colour, which is black for water, stands in (`:753, :811`). | W:1460: `sky_color` (physical sky view, **no clouds**) in r with y·lift (lift 1 with mirror on), y ≥ 0.03, × mix(0.15, 1, brightness_curve(sky light)). | different | Off-screen clouds never show in our water, so lakes look plain blue under a cloudy sky. Under cover ours keeps 15 % of the sky where Bliss goes black. | 3 |
| SSR on water: march | In the water shader (`all_translucent.fsh:250-303, 795-807`). Clip-space march of mix(15, SSR_STEPS 30, F) steps to the screen edge against a quarter-res depth. Jittered, thickness bias. A hit samples **last frame's** picture reprojected, unblurred, and replaces the sky fully. Also runs **with the eye under water** (in-water bias). | R:116-252, a post pass. World-space march: 28 steps ×1.245 (16 ×1.5 on Low), 5 bisections, 5-tap blur growing with travel (0.002-0.014 UV). Edge, reach (view distance) and 300-700-block fades. A miss searches up the screen for sky pixels. **Skipped when the eye is in a liquid** (R:128). | different | Ours is softer and blurred at distance; Bliss is sharp. Under water Bliss mirrors the underwater scene in the surface; ours shows none. | 3 |
| SSR: the normal it uses | The same 10× bumped normal as the surface. | R:27-75 `reflect_swell`: a copy of the **old** 3-layer `wave_height` (wind-turned, glance-flattened ×0.15-1), not `wave_bliss_height`. | different (bug) | The mirrored hills wobble with a different ripple pattern from the surface's glint and refraction. The reflection's distortion doesn't follow the visible waves. | 3 |
| SSR: composition (Bliss path: same since the sky map, gap #16: a hit swaps the mapped sky for the screen's at F, alpha 0, a miss adds nothing; the bug below is only off that path) | One blend: (mix(sky, SSR, hit)·F·vis + sun) over the body·(1−F) (`all_translucent.fsh:809-825`; `composite3.fsh:369-370`). | R:254-261: col·(1−a) + mirrored·a, on top of `water()` which already holds sky·F + body·(1−F) + glint. The body ends up ×(1−F)², the sky stays at F(1−F), and the glint is ×(1−F). | different (bug) | Mid-angle water: the mirror is brighter and the body darker than Bliss's. With F 0.3 the body is −30 % and the sky's leftover +0.21. | 3 |
| Sun glint | Direct light (sun·N·L remapped·shadow·cloud shadow³) × GGX(r = 0.035^2.5, f0 0.02, Schlick exp2, visibility 1/(LH²(1−k)+k)). No cap (`all_translucent.fsh:306-324, 781-782`). Not × Sun_specular_Strength. | W:1496-1504 on the default path: the same GGX, F and visibility, × sun·N·L·shadow, no cap. Cloud shadow is once, not cubed. Non-default: α² 0.0016 + sparkle lobe, capped (W:1477-1491). | same (default) | Cloud shadow to the first power, not ³: a slightly brighter path under thin cloud. | 1 |
| Shore foam | none | W:1206-1222 `shore_distance`, W:1507-1515 foam × `look_water_foam` (default **0**, so off) | extra-in-ours (off) | none while off | 0 |
| Rain on water | No ripples on water. Rain only makes terrain puddles (Specular_Reflections → Puddles) and the bloomy-fog streaks (`composite3.fsh:446-448`). | W:1401-1405 + L:157-176 `rain_rings`: ring slopes added to the normal in rain under open sky. | extra-in-ours | Ours shows rain rings; Bliss's water stays smooth-rippled. | 1 |
| Surface from below (Snell's window) | F = clamp(1.5 + n·v)^25 (`all_translucent.fsh:772-775`). It is ~0 looking straight up and jumps to 1 at about 55-60° off vertical (a sharp edge). Outside the window it reflects SSR of the underwater scene, else the constant e^{−8ε}·clamp(sun.y·light) (`:788`). Inside the window the real sky, clouds and trees show through, refracted. | W:1389-1393: opaque (a = 1) `underwater_color()` teal × mix(0.6, 2.4, smoothstep(0.55, 0.85, −v.y)). Nothing is seen through it. | missing | Under water looking up: Bliss shows a round, sharp-edged window to the bright sky and the bank; ours shows a flat glowing teal sheet. | 4 |
| View from under water | Absorption: colour × mix(e^{−8ε}, e^{−ε·dist}, mean) mixed by exp(−0.001·d²) (d ignores upward distance) toward sun.y·(0.3v.y+0.7)^1.5·e^{−8ε} (`composite3.fsh:409-433`). Plus an 8-step march to 32 blocks: ambient + sun·shadow map (coloured)·phase×5·**caustic beams** (C·mix(0.25, 10, near-eye) + 0.75)·eye-sky level (`composite2.fsh:229-325, 431-442`). Bloomy fog ×0.4. Minimum light ×10 (`composite1.fsh:1071`). | L:3858-3897: hand teal (0.04, 0.19, 0.15)·(ambient·1.4 + sun·0.5)·1.8. Grey extinction 1/18 per block, depth fade /28. 6 noise "beams" with no shadow map and no phase. Exposure fixed 2.2 under water (L:4356). | different (hand-built) | Bliss: murky green-brown that loses red first and fades to a dark teal wall at ~25-30 blocks, with sun shafts that stop at shadows. Ours: bright mint, per-channel-neutral, beams through solid roofs. (Planner's lkmxO1 read.) | 4 |
| Water drops on camera | WATER_ON_CAMERA_EFFECT, default on (`settings.glsl:616`; `lib/gameplay_effects.glsl:63-90`): distortion drops on leaving water. | none | missing | brief lens-drop distortion after surfacing | 1 |
| Far / LOD water | DH water runs the same shader: the 10× Bliss normal (`DH_translucent.fsh:308-316`), albedo 0, F, sky, SSR (`:442`), GGX sun (`:456-457`). The floor and body come from the same deferred passes. | W:2017-2039 `far_water_lit`: the Bliss normal (via `wave_normal`), but body = `WATER_DEEP` navy × lit × 0.35, the old GGX α² 0.0025 × F × 0.25 **capped** 30 / 1.5 golden, sky with lift. No `water_body_bliss`. | different | Past the cubes the water switches to the old hand navy and a wider, dimmer, capped glint: a visible change in the water's colour and sun path at the LOD line in vistas. | 4 |
| Glass / ice / slime (translucent blending) | Glass, stained glass, ice, honey and slime are "reflective" (mat 0.7, `all_translucent.vsh:162`). f0 0.02, smoothness 1: Fresnel alpha boost, sky, SSR and GGX sun glint, the same as water (`all_translucent.fsh:723-831`). Background **multiplied** by the glass hue normalize(albedo)·0.9+0.1, then color·(1−a) + lit glass (`composite3.fsh:358-370`, Glass_Tint on). Refraction from the normal map (flat in vanilla). Coloured shadows through it (TRANSLUCENT_COLORED_SHADOWS true, Ronald). | W:1853-1867 `glass_lit`: lit albedo alpha-blended (Blend::Alpha), so a lerp toward the glass colour. Fresnel only for textures with a material map (`m.has`). No sky reflection, no glint, no SSR on vanilla-style glass or ice. Coloured shadows only with RT (W:509). (unsure) Flat glass or ice below the eye writes its alpha into the image, so R may treat it as water with the old swell (R:121-141). | different | Bliss's glass: pane tints what's behind by colour (a filter, darker), and reflects the sky and the sun at a slant. Ours: a milky see-through overlay with no reflection. Ice floors in Bliss reflect sky and trees. | 3 |
| Border-fog blend on water | F and alpha pushed to 1 and the colour to the border-fog colour at the far edge (`all_translucent.fsh:818-829`). | `haze_lit` once + `below` veiled again by `haze_veil` and `mist_kept` (W:1519-1528) | different | belongs to the Fog area | 1 |
| Water in the sun's shadow map | Water culled from the shadow map (`world0/shadow.vsh:274`). | not drawn in shadow passes (translucent has no shadow pipeline) | same | n/a | 0 |
| Boat wakes | none | engine `crates/engine/src/client/wake.rs` (Weft's) | extra-in-ours (engine) | Weft feature, not ours to remove | 0 |
| RT reflections | none | W:1464-1475 `traced_view` when `scene.rt.w` (core:rt_reflections) | extra-in-ours (option) | only with RT on | 0 |

#### The 11-25 gap list (bliss-gap.md Part A) against today's code

- **A1** (waves): now **same** on the default path (`wave_bliss_height/normal`, W:1148-1173). Still true: no parallax, no
  flow, and R still uses the old waves.
- **A2** (body): the **palette is gone from the near default path**. `water_body_bliss` (W:1274) is Bliss's march. Still true
  for far water and the alpha path. **New:** the floor is missing the body pass's α (row above).
- **A3** (refraction): unchanged.
- **A4** (sun): the **glint is now Bliss's** (W:1496). Still true: the sky has no clouds; sparkle and cap remain on the
  non-default path and in far water.
- **A5** (SSR double Fresnel): **still there** (R:254-261).
- **A6** (caustics): unchanged.
- **A7** (terrain sheen): not this area.
- **A8** (Snell's window): unchanged (W:1389-1393).
- **A9** (under water): unchanged (L:3858-3897).

### 2. Top gaps in this area, ranked

1. **The floor under water isn't dimmed by the body's transmittance (impact 5).**
   - Gap: Bliss multiplies the already-absorbed floor by α = mean(e^{−ε·min(2·dist, 12)}) before adding the in-scatter
     (`fogBehindTranslucent_pass.fsh:211, 274` → `composite1.fsh:1333`).
   - Build: have `water_body_bliss` also return dot(e^{−ε·len}, 0.335), and in `water_under`'s Bliss branch (W:1338)
     use bottom·floor_t·α + body. Apply the same α to the caustic term (W:1340).
   - Optional: Bliss's mix(5, 2, (eyeSky + lm)²) depth factor in place of the fixed 2.
   - Shader-only, about 6 lines, W only. Check against a shallow-lake A/B; expect shallows 2-4× darker, navier lakes.
2. **Far (LOD) water is still the old hand navy and the old capped glint (impact 4).**
   - Build: in `far_water_lit` (W:2017-2039), under `land_from_sky()`, use `water_body_bliss(in.rel, 12, clouds, in.light.x,
     in.clip.xy)` for the body and the Bliss GGX block from W:1496-1504 for the glint. Then delete `WATER_DEEP`'s use there.
   - Shader-only, about 15 lines. Factor the Bliss glint into a fn shared by near and far water.
3. **Under water: Snell's window and the view (impact 4 each, underwater shots only).**
   - (a) Window, W:1389-1393. Return a = clamp(1.5 + n·v_toward, 0, 1)^25 with n the downward face normal and the Bliss
     wave normal. Use rgb = e^{−8ε}·clamp(sun.y)·light. The translucent Blend::Alpha already shows the sky behind; refraction
     comes from offsetting by the 10× normal if wanted. About 12 lines. SSR from below needs R:128's liquid skip lifted plus
     a downward-ray case (+10 lines).
   - (b) View, L:3874-3897 `under_water`. Use Bliss's absorption mix (composite3:416-424) plus an 8-step exp-11 march to
     32 blocks: ambient·(0.3y+0.7)^1.5 + sun·shadow tap·`bank_phase`·caustic beams (reuse the Bliss caustic from gap 5),
     scatter 0.15·0.7/π, × eye-sky level. Shadow taps need `shadow_in` in the calling shader (world/sky have it; it runs in
     `haze` L:3989). Pass 0.4 into the bloomy fog (post.wgsl, Post area).
   - Shader-only, about +50 / −35 lines (L). Delete `underwater_color` and the 6 noise beams.
4. **SSR on water: wrong normal and double Fresnel (impact 3, wide reach since every lake shows it).**
   - (a) Port `wave_bliss_height/normal` (and `bc_b`) into R in place of `reflect_swell`'s old waves; drop the glance flattening.
     About 40 lines (R can't include L, so this is another copy). Better, and an engine change: the water pass writes its
     tangent xy into a spare channel (Bliss's TangentNormal), and R reads it.
   - (b) Composition: the water writes its F and its sky term (or R recomputes the sky term in the same direction) so `apply`
     does col − a·sky + a·mirrored. Or move the march into the water pass against `scene.behind` depth and last frame's TAA,
     as Bliss does (medium engine work: the translucent pass needs last frame's picture bound).
   - Also decide the 5-tap blur: Bliss has none.
5. **Caustics: method different (impact 3).** Replace `caustics()` (W:1256) with Bliss's sun-projected fold of the three
   `wave_bliss_height` taps and exp((1+5√W)(Σ/3−0.5)). Apply it multiplicatively to the floor's sunlit share only: with only the
   screen copy, bottom·(1 + sun_share·(C + 0.25 − 1)·clamp(depth)), with sun_share from the surface shadow. Shader-only, about
   20 lines.
6. **Glass, stained glass and ice (impact 3).** In `glass_lit`/`translucent` (W:1853-1891), for all glass and ice: F0 0.02
   Fresnel alpha boost, sky reflection (`sky_color`), and the Bliss GGX glint. Make the stained tint multiplicative: output
   premultiplied with a second blend factor, or the engine gives the translucent pass a dual-source / multiply blend. The
   multiply is an **engine** change (blend state, W `fs_translucent`); the rest is shader-only, about 25 lines. Coloured
   translucent shadows belong to the Lighting area (engine, shadow colour target).
7. **Reflected sky without clouds (impact 3).** Bliss reflects its sky+clouds texture. Ours `sky_color` has no clouds. This needs
   a low-res cloud term in the physical sky view texture, or a cloud lookup in `sky_color` for reflections. Engine and pack,
   medium (Sky/Clouds owners).
8. **Flowing water and parallax (impact 2).**
   - Flow: in `water()` let non-top faces take `wave_bliss_normal` at pos.xz − (y + 3t)·normalize(face.xz). About 8 lines,
     shader-only.
   - Parallax: the one-step offset before the normal. About 5 lines, shader-only.
9. **Indoors gating of the sky mirror (impact 2).** Use Bliss's (1−(1−clamp((lm−0.6)·3))^0.5)² going to 0 (W:1460) in place of
   mix(0.15, 1, brightness_curve). 1 line.
10. **Water drops on camera after surfacing (impact 1).** Post-pass distortion, about 20 lines in post.wgsl, plus an "exit water"
    timer (engine uniform or pack state).

### 3. Extra layers of ours Bliss doesn't have (to remove)

Default-path extras:
- **Rain rings on water** (W:1401-1405, L:157-176 `rain_rings`). Bliss's water has none. Remove, or keep as a deliberate
  ours-only option.
- **Foam**: `shore_distance` (W:1206-1222), foam and foam_all (W:1507-1515, 1516-1517, 1537), and `OPT_WATER_FOAM` /
  `look_water_foam` (default 0, dead code).
- **The bottom veiled twice**: `below *= (1 − haze_veil)…` and `mist_kept` (W:1519-1528). Bliss fogs the floor once in its own
  pass. This needs a Fog-area decision.
- **SSR stack in R**: its own wave copy `reflect_hash3/noise3/layer/height/swell` (R:27-75); normal from depth neighbours
  (R:135-141); 5-tap blur (R:233-240); upward sky search (R:208-216); `reflect_reach` square fade (R:104-111);
  `+0.15·(1−steep)·(1−reflect_bliss())` extra (R:247, inactive with mirror 1); the ^4 Fresnel arm (R:83).
- **Water's surface shadow** from the near map only, fading to sunlit (W:1417-1428). Bliss uses its normal shadow plus cloud
  shadow³. Probably keep; it's a fix for our far map.

Non-default-path extras (dead while chain and sky_phys are on; delete with the non-chain path):
- The old waves `wave_layer`/`wave_height` (W:1113-1136), the wind turn and wind amplitude, the fine 4th layer, the
  distance/glance slope flattening (W:1179-1187).
- The palette body: shallow teal, `WATER_DEEP` (W:2012), biome tint, texture pattern, 40 % grey, `water_body` / `OPT_WATER_BODY`
  0.35 (W:1430-1452). It is still used by the alpha path (W:1531) and `far_water_lit` until gap 2 lands.
- `WATER_SKY_LIFT` 0.85 and `water_sky_lift` (W:2007-2015); the ^4-from-0.04 Fresnel arm and `OPT_WATER_MIRROR` (W:1998-2005).
- The old glint: GGX α² 0.0016 × 0.25, the sparkle lobe α² 0.00012 near 12-40 blocks, the cap mix(40, 1.5, golden) and the horizon
  fade (W:1477-1491); far water's copy (W:2030-2036).
- The old absorption: `gone = exp(−(0.42, 0.11, 0.07)·through)` and the `OPT_WATER_ABSORB` switch (W:1332, 1343-1353).
- In the RT reflection branch: the 0.65 normal flattening off the Bliss path, and the +0.15 extra amount (W:1468-1474).

Keep (ours, not Bliss's, but justified):
- The physical Snell refraction (W:1318-1331).
- The depth probe for the alpha path (`water_depth`, PROBE_REACH).
- Weft's boat wakes (`wake.rs`).
- RT reflections (an option).

---


## Second series: the matrix in the demo world (11-26)

Ronald (via the Manager): score more than the 12 demo poses; the stage-2 matrix's world (`mc-world`, Linux side) is not on Windows, so "Use another world". The matrix's 10 scenes are placed in the demo world, away from the 12 demo poses. They are a new baseline, not comparable with the lkmx 17-21 dE. Scripts: `tester-tools/bliss-parity/gen_matrix.py` writes `m_ours.txt` and `m_bliss.txt`; pins as in the demo series, night at full moon. Spots are picked from the region files (top-block survey, cave and shore searches):

| shot | Minecraft /tp (feet), yaw pitch | time, weather |
|---|---|---|
| 1-mx_noon | 716.5 175 876.5, 300 12 (over the badlands) | 6000 |
| 2-mx_dawn | 708.5 154 884.5, 270 -6 (mesa top, toward sunrise) | 500 |
| 3-mx_dawn_vista | vista, 300 12 | 500 |
| 4-mx_forest | 942.5 72 22.5, 270 0 (east isle oak/jungle floor) | 6000 |
| 5-mx_night | vista, 300 12 | 18000 (full moon) |
| 6-mx_night_sky | vista, 300 -25 | 18000 (full moon) |
| 7-mx_rain | vista, 300 12 | 6000 rain |
| 8-mx_rain_ground | forest spot | 6000 rain |
| 9-mx_water | 1196.5 64 140.5, 0 0 (sand shore, open sea south) | 6000 |
| 10-mx_cave | 596.5 52 1006.5, 270 0 (badlands cave, mouth 6 blocks out) | 6000 |

Run m1 = the baseline (Bliss and ours). From then on, every score reports both series' means side by side.

**m1 (11-26, deploy-17, vs Bliss m1; void: Bliss ran with clouds and DoF on, see the settings note below): mean dE 18.6, SSIM 0.640** (demo series at the same time, g10: 14.7 / 0.763). Pairs in `images/bliss-parity/2026-11-26/m1_pairs`.

| shot | dE | SSIM | seen full size |
|---|---|---|---|
| noon | 14.6 | 0.634 | |
| dawn | 26.4 | 0.816 | Bliss's sun sits behind a bright cumulus deck; our sky is clear blue with a hard sun disc and cooler, darker shade |
| dawn_vista | 26.1 | 0.630 | |
| forest | 19.2 | 0.413 | same geometry; ours more cyan-teal on the right leaves and a lighter top-centre block |
| night | 11.1 | 0.808 | |
| night_sky | 9.6 | 0.835 | |
| rain | 34.8 | 0.327 | void (badlands: no rain in MC, see below); ours: thick white-tan fog over everything, a snowy peak and bright streaks; Bliss: dark grey sky with sun shafts, clear land to the horizon, no visible streaks |
| rain_ground | 15.4 | 0.536 | |
| water | 20.2 | 0.512 | ours has a tall fogged wall left of centre that Bliss doesn't (open river with trees): far-grid/import suspect, debug 7 next; plus heavy warm haze |
| cave | 8.2 | 0.890 | |

Leads from m1, after a look in the region files:
- **rain (void in m1, moved for m1r):** the vista stands in badlands, where Minecraft never rains (its dry biomes; Bliss's rain fog is gated by them too, noPuddleAreas), while our `/weather rain` rains everywhere for its time (`mods/base/src/weather.rs`). So Bliss drew a clear day under rain clouds and ours a full rain: a setup gap, not a look gap. The rain pose moves to plains at 1188.5 124 660.5, yaw 150, pitch 8 (640 blocks of generated, rainy biomes ahead; picked from `biomes.json`, the section-4 biome per chunk); chain_ad shoots it on both sides as m1r, which replaces m1's rain in the means.
- **dawn, dawn_vista, noon skies:** the series keeps the demo series' pins, and ours runs with clouds off (compare mode) while Bliss draws its clouds: the cumulus over the sun at dawn is a pin, not a gap.
- **Settings files, corrected (11-26, later):** exposure history is not the cause. Bliss eases its exposure 5 % a frame and its rods 1.5 % a frame (deferred.vsh; its Exposure_Speed option is unused), settled within about 460 frames, a few seconds; ours eases with tau 0.33 s and 1.1 s (post.wgsl, the same rates at 60 fps), so 6 s after the freeze is 5 time constants. Pose order can't carry over on either side; no settle change. The real cause: the demo series' Bliss (b1) ran on `tester-tools/bliss-parity/settings_base.txt` = Ronald's 11-06 + DOF_QUALITY=-1 + VOLUMETRIC_CLOUDS=false (the demo pins were already clouds off, DoF off), but bliss_run.sh's default was the bare `ronald-settings-1106.txt` (DoF 3, clouds on). m1's Bliss, p1, p2 and m2's Bliss ran on that: **m1 void** (Bliss clouds and DoF on), p1/p2 not comparable with b1, m2 (DoF on) to be reshot. bliss_run.sh now defaults to settings_base.txt, and to settings_clouds.txt for c* runs; b2 dropped (b1 is already clouds off). chain_ag: m2b (Bliss m2 on settings_base), then q0/q1/q2 on settings_base (`base_purk0.txt`, `base_bloomy0.txt`). The matrix's Bliss reference becomes m2b.
- **Pin check in the scorer (Manager, 11-26):** `score.py` reads each Bliss run's `pack_settings.txt` (the settings file it loaded) and each of ours' `script.txt` (its compare line) and `launch.cmd`, prints both sides' pins (DoF, clouds, cloud shadows; Bliss's tonemap and sun temperature) and refuses a pair whose DoF or clouds differ, or whose Bliss settings differ from `settings_base.txt` in anything but the pins and the keys an A/B names (`--ab=Purkinje_strength`). `--no-pins` scores old runs anyway. Checked: m1 refused (Bliss DoF and clouds on), b1 vs g10 accepted (14.7 / 0.763 as before).
- **Bliss lighthouse A/B p1/p2 (11-26): void, no control.** Linear means at the lighthouse night, sky band (top quarter): b1 (0.003, 0.017, 0.221), p1 Purkinje 0 (0.002, 0.008, 0.075), p2 bloomy fog 0 (0.003, 0.014, 0.088), ours g10 (0.004, 0.009, 0.044). Both p runs lost two thirds of b1's blue though each turned off a different thing, so the cause is shared: the p script jumps to the night pose from the daylight spawn and shoots after 25 s, before Bliss's auto exposure has risen; b1 came from the dark ice cave. b1's (and b2's) lighthouse reference therefore depends on the pose before it. Next: q0 (control), q1 (Purkinje 0), q2 (bloomy fog 0), one pose with 90 s to settle (chain_af, after b2). Sheet: `p_lighthouse_sheet.png`.
- **Pins from here (Manager, 11-26):** clouds off on both sides in both main series (ours: compare mode; Bliss: `settings_base.txt`, as b1 already was; vanilla clouds are off in its properties). The matrix's Bliss reference becomes m2b. Rain waits 120 s on both sides: Bliss's rain fog runs on Iris's `rainStrength` (Minecraft's rain level, +0.01 a tick, full in 5 s, no smoothing in the pack; overworld_fog.glsl), its puddles on `wetness` (Iris's 600-tick half-life: 0.94 at 120 s, 0.75 at 60 s); Bliss has no debug view for either, so the proof is the rule plus vanilla's streaks in the shot. m2 also shoots debug 7 at noon (`1-mx_noon_d7`) for the far land.
- **Cloud series (c1):** clouds on both sides (ours `clouds=1`, Bliss's own at Ronald's coverage 0.5/0.6/0.4): noon, dawn and sunset at the vista (sunset yaw 120, toward the west), rain over the plains; scored apart from the main series.
- **c1, the cloud series (11-26, pins equal, clouds on both sides): mean dE 20.7, SSIM 0.625.** noon 19.3/0.543, dawn 23.2/0.570, sunset 20.7/0.686, rain 19.7/0.699 (plains pose: same land on both sides now). Seen full size:
  - rain: Bliss's sky and fog are a warm neutral grey (sRGB mean 95 100 92) with a bright gap in the deck; ours are blue (63 81 97), sky, fog and land alike. The rain's light colour is the lead (the fog's sky light and the deck's colour under rain), method from Bliss's rain path. A tall wall on our right is again an ungenerated chunk (RTX).
  - noon: our cumulus are larger and cover more of the sky, and their shadow lies hard and dark on the near ground; Bliss's are small, scattered and their shadow faint. Cover/size per layer and the cloud shadow's strength (Bliss CLOUD_SHADOW_STRENGTH 1.0, but soft) are the leads.
  - c1's Bliss shots came back as extra1-4 (the stalled ssh lost keys.txt); renamed by their screenshot times, which match the keys' shot times.
- **Cloud cover input (Manager, 11-27):** the same on both sides. Bliss with Daily_Weather off takes its cover from its settings (volumetricClouds.glsl: 0.5 / 0.6 / 0.4, densities 0.5 / 0.5 / 0.1, rain to 1.1 / 0 / 1.5); our `bc_cover` / `bc_density` are those constants, changed only by the rain, nothing from our weather. What differs is where the clouds sit (Bliss drifts its noise texture by worldTime + day x 24000 from MC's day 0; ours drifts its fitted value noise by our ticks on day 21), so one frame is a different sample. c1 noon's upper sky reads 85 % cloud in ours, 32 % in Bliss (Bliss's 0.5 cover should give about 0.3). cs1 (chain_ah): 12 skies looking up (6 noon-hour times x 2 headings) on both sides, for the mean cover and blob size.
- **Rain light split (chain_ai):** our pack already takes Bliss's rain method (the land's fill from the sky averaged with clouds and the deep sunlit fog in it, which Bliss settles warm grey, 1 : 0.73 : 0.39), yet c1's rain is blue. cdr: Bliss debug_DIRECT and debug_INDIRECT (its own DEBUG_VIEW setting) at the plains rain pose with clouds on, ours debug 1 (sun) and 2 (sky light on white) there: which term stays blue.
- **water's wall and the vistas' snow peaks (RTX):** the region file has flat land at y 60-70 left of the water pose, and the chunks from x 1232, z 240 on were never generated; our engine fills ungenerated chunks with its own worldgen (a tall wall there, snowy peaks past the vista's z 2044 edge), while Minecraft generates them with vanilla's when Bliss stands there. Sent to RTX: re-import from the save the Bliss runs filled, or pre-generate.

## Open leads (11-26)

- **Coast south's mid hill (~200-256 blocks out).** In Bliss b1 its camera-facing sides are dark grey-purple, with only the tops lit. In ours (g5, g6, and v1 at 16 chunks) the same sides are lit warm tan/terracotta. The trees on it are tall green boxes in ours but acacia and jungle shapes in Bliss. Both runs use 16 view chunks; Bliss's v1 (DH 16) fogs it out at the border.
  - Suspects:
    - (a) the import maps the hill's blocks or its trees differently (RTX);
    - (b) the faces get sun in ours but not in Bliss. Past 144 blocks Bliss uses `shadow = clamp((skylight-0.8)*25)` times NdotL ((dot*255-15)/240); ours has the same fallback (look.wgsl 2944).
  - Next: a debug shot of the face normals and shadow there, plus the hill's blocks from the region file.
- **Vistas more saturated green, less blue haze** than Bliss at coast south and coast east (g6).
- **Back-lit faces lit (Manager on g6).**
  - At cherry_noon (yaw 135, sun ahead-left; noon shadows fall north per s1), the big tree's trunk and treehouse and the right hillside are bright tan in ours but deep shade in Bliss. The coast_south hill is likely the same thing.
  - k1 splits it per pose:
    - debug 1, sun only;
    - debug 2, fill only;
    - debug 7, where g marks the far grid and b the shadow map's cover;
    - debug 16, SSAO.
- **cherry_noon right third: tall bright-green and pink box columns.** The region there (x 460-560, z 30-230, y 120-220) holds mostly persistent jungle, oak and spruce leaves, red/white/pink terracotta, cherry and flowering azalea leaves, and dark oak wood.
  - Either the import's leaf stand-ins (RTX) or far-grid columns; k1's debug 7 tells which.
- **Sun glow at noon (cherry_noon):** toward the sun, ours goes greyish-brown at the top left where Bliss is white-blue. This is the peach-glow gap: the sky's Mie lobe and its colour.
- **Far-grid tree columns (RTX, 11-26):** a far cell holds one ground column, with the leaf top taken as its ground. `client::lod` extrudes that top down as a solid column with leaf-coloured sides; dh0.bin data does the same. Crowns draw properly only for the formula's trees (lod.rs `Crown`). The fix is to keep the ground under a crown and carry the crown in far::Cell, far.bin, far_square, from_dh and the lod far path. RTX's list, pending the Manager.
- **Lighthouse night (k5, 11-26): not the Purkinje.** Debug 6 (read from sRGB): our Purkinje strength 0.56, rods' mean 0.005 (Bliss units), exposure 1.5 (near the curve's cap, 1.76). Bliss's formula (composite11, deferred.vsh; same in ours) can't pass 0.83 even at zero rods, and its mix colour (0.4, 0.7, 1) is far less saturated than Bliss's picture. Measured linear (g9 vs b1):

  | region | Bliss | ours |
  |---|---|---|
  | sky top | 0.0008, 0.0134, 0.232 | 0.0009, 0.0034, 0.0115 |
  | sky low | 0.0021, 0.0154, 0.191 | 0.0012, 0.0048, 0.0166 |
  | water | 0.0005, 0.0037, 0.0233 | 0.0006, 0.0022, 0.0059 |
  | snow | 0.011, 0.042, 0.263 | 0.013, 0.041, 0.134 |

  Red matches everywhere and snow's green too. The gap is blue (and green in the sky): the night sky about 20x bluer in Bliss, and its sky-lit fill on snow 2x. **Cause found: the moon phase in the runs.** Ours ran at a quarter moon and Bliss at a full moon. `/season summer 8` puts our world on day 21, and our `/time set` keeps the day (builtin.rs `time`), so the phase is 21 mod 8 = 5: `moon_strength` 0.25. Minecraft's `/time set 18000` sets day 0 (phase 0, full: 1.0). So our night light, the moon-lit sky and its fill were all 1/4 of Bliss's. Test fix (no code): d_ours.txt's night poses now run at `/season summer 3` (day 16, phase 0), back to summer 8 after. g10 (full moon): lighthouse dE 29.8 to 22.3, SSIM 0.763 to 0.831; series mean dE 15.3 to 14.7, SSIM 0.759 to 0.763. Still open: Bliss's night sky and fog are a deeper, brighter blue (sky blue 89 vs our 48 mean), and its fog hides the cliff more. The Manager on the g10 pair at full size:
  - (1) Our lighthouse tower is lit pale grey-white all the way down. Bliss's is a dark blue silhouette with only the lamp room lit. The tower (x 429-435, z -102 to -96) is white in Minecraft too: calcite, quartz bricks, smooth quartz and white concrete, with deepslate bands. So the cause is its light, not the import's mapping: the lamp's block light spreading down the tower, or the moon on its face.
  - (2) The cherry crowns on the cliff glow pink in ours and are near black in Bliss. Suspects: moonlight on leaves too strong, or the leaves' SSS at night.
  - k7 (full moon): debug 1 (sun/moon only) shows the tower, cliff and crowns dark. Debug 2 (fill) lights them all pale: the cliff, the crowns and the whole tower evenly, while the lamp's block light shows only at the lamp room and two posts. So it is neither the moon nor the lamp: it's our night sky fill. Bliss's frame has them dark under a thick blue fog, so the lead is our night fog's density and colour (Bliss: Night_Uniform_Fog 0.38, BLOOMY_FOG 1.25) together with the fill's strength.
- **Nave day floor (k6, 11-26), open.** In ours, debug 1 (sun only) shows the nave floor with no sun, and debug 7 shows it all inside the near map (magenta): the map says shade. Bliss's floor is sunlit in a broad strip. The camera (205 112.3 322, look 270) faces +x down a nave floor at y 110 between walls up to y 175-181. In Minecraft's blocks (r.0.0, a ray per floor cell), a noon sun leaned 35° (0, 0.82, ±0.57) reaches 11 of 1375 floor cells from +z and 237 from -z, mostly blocked by stone-brick stairs, tuff and walls. So by the world's own geometry most of that floor is shaded at our noon sun, and Bliss's lit floor implies a different sun direction at 6000. Next: check Bliss's noon sun direction in this world directly, from a b1 shot's shadow edges against the blocks, before touching the map. Debug 16 in k1 was clamped to 14 (fixed in 25c21b3d3), so k1's SSAO shots are void.
- **Back-lit faces (k1-k3, 11-26), open:** the lit trunk at cherry_noon is the giant tree in the frame's middle, not RTX's treehouse (crown x 376-409, z 24-45, about 76 out, which matches Minecraft's light). The giant tree's trunk is acacia wood at x 298, z 73, y 156-199, with a cherry-wood crown up to y 231, about 170 blocks out along the view. k1's debug 7 draws it all red (b 0): past the map's reach (128 + 16) in ours, and past Bliss's (128 + 16) too. Out there both packs use only the lightmap mask, clamp((sky - 0.8) x 25), which needs sky light 13 or more. Minecraft's saved sky light beside the trunk is 0 at y 156 and 6-13 at y 186-196, so Bliss shades it. Ours lights it, so our sky light there must be 14-15. k6 (debug view 17, 589af04ae: r sky light, g the mask, b past) checks this. **k7 confirmed it** (k6's view 17 was clamped to 14): our sky light on the trunk faces reads about 0.9-1 (14-15), so the mask is 1. Sent to RTX (light and import, mclightcmp), per the Manager; no light code changes here. RTX (11-26): its box dump at cherry_noon (a13, 06db07c8f) is 79% equal to MC, with the brighter cells around x 288-303, y 144-175, z 64-95. Likely cause: those far cubes reach the client by send_far before the server settles them, with provisional open-sky light (14-15). Its tr1 checks whether they settle. Either our shots need a longer wait, or the fix goes where their first light comes from; RTX will send the fix. If confirmed, the cause is the sky light under the crown, the import's or ours (RTX's light compare covered only the treehouse box). **tr1 (RTX, 11-26):** all 96 cubes in the box are sent once from storage at join and never loaded or settled by the server at the cherry pose, so they keep the import's stored light: each cube lit alone, down its column only, no side light. A longer wait changes nothing (79% equal at 8 s and 60 s). Fix in progress at RTX: the import takes Minecraft's own stored SkyLight for every section. Take it with 820fdd006 (no formula-guessed light for server cubes after a teleport) when RTX calls it proven, then reshoot cherry_noon with view 17. RTX on the direction (11-26): both readings hold, on different builds. This branch lacks d3a3b68b2 (the import's column join), so every imported cube is stored as if under open sky (14-15 on the trunk faces, k7); with the join, tr1 reads 0 there where MC has 0-5. b31b921d1 (MC's stored SkyLight) should bring both to MC's. To take once proven: d3a3b68b2, 06db07c8f, 820fdd006, b31b921d1, 88a48b365 (report line only); RTX checks x≈298, z≈73, y 156-199 first. **Taken 11-27** (RTX: proven, 100 % of cells equal to MC's stored light in a14's 13 poses, tb2, m1w): cherry-picked onto this branch. Deployed after the sharing check's pair (chain_bx), then k8 (cherry trunk, views 0 / 7 / 17) and g11 (the demo series) on it.
- **Rain light split, result (cdr, 11-27).** The terrain terms are close. In direct (Bliss debug_DIRECT, ours debug 1) the land is dark under the rain on both sides. In indirect (debug_INDIRECT, debug 2) it is near neutral on both (ours a touch cooler, Bliss a little warm). The blue sits in the sky and the fog behind: Bliss's rain sky is one overcast grey-green cover; ours shows clear blue between the clouds, and the fog takes that blue. Our rain was full at the shot (the log reads rain 1.00 from 141 s; shots at 222 s). Our rain sky follows Bliss's deferred.fsh line exactly, scale included: its colortex4 holds sky/4000 x 150, so averageSkyCol x 4000 is 1.5 x the sky's mean, ours `1.5 * mean`. So the lead is the cloud cover in rain: Bliss's low layer at rain cover 1.1 closes the sky; ours leaves gaps. Next: cs1's cover statistics (Bliss rerun queued), then the low layer's coverage in rain (`bc_coverage`, the fitted noise spread). Images: images/bliss-parity/2026-11-27/cdr (cdr_sheet.png: ours left, Bliss right; direct top, indirect bottom). The right-hand peak exists only on our side, from the known ungenerated chunks.
- **m2b scored (11-27):** m2 (ours, before RTX's light fixes) against the clean Bliss m2b: **16.3 / 0.706** (the void m1 read 18.6 / 0.640). Rain 8.5 / 0.589, cave 4.6 / 0.890, dawn 11.6 / 0.931. Worst: night sky 31.7 (Bliss 3 24 111 against ours 4 19 59: the same night blue as the lighthouse) and water 25.4 (ours warm 175 161 137 against Bliss's grey-blue 145 150 155). The matrix series is reshot with the new build after deploy-18.
- **Refused runs (11-27):** chain_bk's q0, q1, q2 and cs1 (Bliss) never launched. bliss_launch.ps1 still had the one-game "weft is running" refusal (fixed to v2's one-Minecraft rule; backup .v1b). bliss_run's latest.log fallback then read the last game's join and passed them (fixed: a REFUSED launch exits 4, and the log counts only if written after the launch). They are re-run in chain_bl.
- **Lighthouse split (q0-q2, 11-27, after the launcher fix):** Bliss repeats itself: q0 against b1 is 0.6 / 0.996. Purkinje 0 (q1) moves it 4.3 / 0.944 and leaves it blue (7 22 85 against 10 30 89); bloomy fog 0 (q2) changes nothing at night (0.6). So Bliss's blue night is neither. With the full moon (s_shared) our ground now matches (bottom third 11 25 51 against Bliss's 7 21 57). The gap is the night sky's saturation: Bliss's top third is 9 35 125, ours 18 33 72.
- **Cloud cover (cs1, 11-27):** 12 fair-weather skies looking up, 5000-7000, both yaws. By eye (cs1/cs1_sheet.png, ours left): Bliss draws separate small cumulus over clear blue, about a quarter of the sky. Ours draws one big soft white cover with holes, nearly all of the sky at yaw 300 (mean rgb 196 186 177 against 157 168 179). A saturation measure (b - r)/b < 0.15: Bliss 0.39, ours 0.70. Bliss's three layers as ours models them (`bc_coverage`) should give about a quarter here, so another cloud system probably draws on top: compare's `clouds=1` restores every cloud setting (our cirrus `base:look_cirrus_off`, `core:soft_clouds`, Weft's `core:cloud_distance`). cs2 (queued after g11) turns them off one at a time at poses 1 and 7. Rain's blue gaps may be the same cause in reverse.
- **Far land in Bliss runs (11-27):** E:\stageA\demo_world has no DistantHorizons.sqlite, so every Bliss run builds its far land from nothing during the run (SURFACE_THEN_CHUNKS, FEATURES). Far forests in a Bliss shot depend on how long that run had been going, and demo_world_gen (from m2b's save) got mostly the surface pass. A DH pre-generation run (dh_bliss.txt: 180 s at each of the 15 pose spots, chain_bn) saves E:\stageA\demo_world_dh. Bliss runs then copy it (the same far land every run), and RTX rebuilds demo_world_gen from it.
- **Trunk light fixed (k8, 11-27, build 434c56969 with RTX's five commits):** the cherry trunk's view 17 went from white (k7: the sky-light-13+ mask on 92% of a 140 px trunk box) to magenta (19%). Sky light reads about 12-13 on the upper trunk, within Minecraft's 6-13, and the picture draws the trunk dark as Bliss does. Back-lit faces row: the cause is gone; g11 measures it. images/bliss-parity/2026-11-27/k8/k7_vs_k8_d17.png.
- **demo_world_dh (11-27):** saved after the DH pre-generation (chain_bn; its copy line needed the `if` bracketed in cmd and was rerun by hand). 1.55 GB, DistantHorizons.sqlite 1,302 MB (m2b's: 296 MB). RTX rebuilds demo_world_gen from it. Bliss runs can switch `from` to it once RTX confirms the far columns hold features.
- **g11 (11-27, build 434c56969 on demo_world_gen2):** **14.1 / 0.787** against b1 (g10: 14.7 / 0.763). Every pose is level or better: lighthouse 22.3 to 19.2 (SSIM 0.831 to 0.880), cherry_rain SSIM 0.592 to 0.667, nave_sunset 0.780 to 0.818, cherry_noon 17.0 to 16.2. Not one change: RTX's light fixes, the world with Bliss's far land, and the lighthouse at full moon (s_ours' season pin, in d_ours since) all moved together. Worst still nave_day 22.7 (sun direction, open) and lighthouse 19.2 (night-sky saturation).
- **Cloud sources (cs2, 11-27):** at cs1's pose 1 the low-saturation share goes 0.88 (all) → 0.88 (our cirrus off: no change) → 0.38 (`core:soft_clouds` 0) → 0.24 (`core:cloud_distance` 0, no clouds left). `core:soft_clouds` is the switch of our Bliss layers (`bc_on`), so the big cover is them, and Weft's own clouds (`core:cloud_distance`) drew on top in every clouds-on run (c1, cs1, cdr), where Bliss's vanilla clouds are off. Pinned: clouds=1 now comes with core:cloud_distance=0 (gen_matrix.py, c_ours, cs_ours, cdr_ours), and score.py refuses a clouds run without it (c1 refused). Pose 7's four shots read alike: compare mode left soft clouds off after pose 1's last line, so its "all" wasn't. Bliss ran on our inputs (cover 0.5 / 0.6 / 0.4, Daily_Weather off) and its coverage formula is ours line for line (volumetricClouds.glsl cloudCov). Our noise is fitted to its texture's statistics (11-25: 0.36 of the sky against 0.29), but the clouds stand in other places: its noises.png is all-rights-reserved, not ours to use. From one spot, cs1's yaw 300 looks into a cloudy part of our field (0.9-1.0 every hour) and yaw 120 is near Bliss's. Per-pose ΔE can't judge clouds. A cloud series needs statistics over many directions and spots (next: cs3, 3 spots x 8 yaws, both sides pinned).
- **nave_day sun direction (11-27).** From the source the lean matches. Bliss v2.1.2 (what the runs load) has `sunPathRotation = -35`, and settings_base doesn't set it. Iris's path Y(-90°)·Z(sunPathRotation)·X(skyAngle·360°) puts the 6000 sun at (0, 0.819, +0.574): 55° up, leaning to +z (that transform order is a reconstruction, not read from Iris's source). Base's sun tilt(35), heading 0, frame Ry(0)·Rx(35°)·Rz(turn 0.25 at noon under --bliss-sun) gives the same vector. b1's Bliss shot the nave at /time 6000 with the same tp. Bracket on the same build (one change each, vs b1): 35° 21.6 / 0.636, 17° 15.5 / 0.687, 0° 16.0 / 0.660, -35° 22.3 / 0.500. -35 lights the floor but also the right wall's upper parts, dark in Bliss. Not set from the score (Manager: the lean follows the source). By Minecraft's blocks this sun shades the floor (11-26 ray count: 11 of 1,375 floor cells). So Bliss's lit floor probably comes from its shadow pass missing the tall right wall. Suspect: OPTIMIZED_SHADOW_DISTANCE=1 (shadowDistanceRenderMul 1, Iris's shadow culling). A/B queued: Bliss nave nb0 (1, as b1) against nb1 (-1, every chunk in the shadow pass).
- **Upload race (11-27):** bliss_run uploaded keys, pack settings and desk scripts, and wiped the shared shot folder, before gpu_take mc. cs3's Bliss half ran nb0's keys and settings (it shot the nave). Now all of that happens after the slot is taken; cs3 Bliss is re-queued after nb1. deploy.sh now writes E:\bliss\deploy.lock and waits for no weft.exe from the tree and no non-mc bliss-parity slot before it fetches. weft_run waits on that lock and gives back a slot taken as it appears.
- **Night sky (11-27): brightness, not saturation.** m2b Bliss against m3 ours, full moon, sRGB means. mx_night_sky top third: Bliss 7 32 127, ours 3 14 48. mx_night top: Bliss 4 33 129, ours 4 23 70. Same hue (B/G about 3.5 both), ours about 3x darker in sRGB. Bliss's sky stays at 127 in both poses. Ours drops when the view turns to the sky. Read from source, these match: the march's moon term, ATM_MOON (200 / 250000), the 15000 K colour (Bliss's blackbody is sRGB-to-linear; ours is too), the exposure curve (its floor 3.05e-5 too, and at night both sit near the cap of 1.76), Purkinje and saturation 0.3. Offline, our march at zenith gives linear 0.10 0.28 1.0 (moon) and nothing from the sun. Bliss also has the night fog (Night_Uniform_Fog 0.38, Night_Cloudy_Fog 0.24), lit by the moon and the sky, which the night_sky shot's moonbeam suggests. Split queued: Bliss nf1 = settings_base with both night fogs 0, both night poses.
- **Water (m3 25.4): mostly a script artefact.** In the matrix the water pose follows the two rain poses. Ours eases its rain out over about 20 s, and the shot was taken about 14 s after /weather clear (log: rain 0.42 ten seconds before, 0.02 after), so a beige rain fog lay over the lake. gen_matrix.py now waits 60 s after a rain pose; water-only retake mw1 queued. Separately, at 1196.5 64 140.5 facing +z our world has a dark wall on the left that Bliss's doesn't (also in m2 on demo_world, so not gen2): import/world, RTX's.
- **World wall (RTX, 11-27):** caused by chunks Minecraft never finished in demo_world. Our importer keeps only full chunks, so our worldgen filled those (x > 1200 round the water pose). RTX's demo_world_gen3 takes the DH copy's finished chunks there (1,004 replaced). Ours now imports gen3 (weft_run.sh); runs from mw1 on use it. Any earlier pose near unfinished chunks differed for this reason.
- **Bliss shadow culling ruled out (nb, 11-27).** Bliss nave_day with OPTIMIZED_SHADOW_DISTANCE -1 (nb1, every chunk in the shadow pass) against 1 (nb0): 1.1 / 0.980, floor means 213 202 175 both. nb0 repeats b1 (1.2 / 0.981). Ours nd0 against either: 21.6 / 0.636. So Bliss lights the floor with its full shadow pass, and the open question is the sun vector itself (or our geometry). Sundial queued (chain_by): a 10-block pillar on a 41x41 stone platform at y 250 over the nave, shot from straight above at 6000 on both sides. The shadow's direction and length give each side's sun.
- **cs2 correction and cs3 (11-27).** The pin `core:cloud_distance=0` was wrong. With `core:soft_clouds` on, `fs_clouds` returns our Bliss layers before Weft's slab code, so Weft's clouds were never drawn over them. And `core:cloud_distance` gates the whole cloud pass (engine `client/sky.rs:829`, cloud_fog_end <= 0 skips the layer). So cs3's ours side drew no clouds at all: every sky clear, set aside as cs3/ours_noclouds. cs2's drop from "all" to "soft off" was just our layers turning off. The big cover in cs1 is our Bliss layers alone. Pin removed (gen_matrix, c/cs/cdr/cs3_ours). score.py now refuses a clouds run *with* core:cloud_distance=0. cs3 ours re-queued (chain_bz). cs3 Bliss (keys checked, 24 shots) by eye: separate cumulus and cirrus, cover 0.40 by the (b-r)/b < 0.15 mask (cloudstats.py: cover, patch size, count, brightness spread).
- **Run rule (Manager, 11-27, after three void runs: settings file, shared upload, cloud pin):** a pin's effect is read in the code before it is added (file and line). Any run with a new pin or a changed script gets its first shot opened full size before the rest is trusted. Pins read so far: nf1's Night_Uniform_Fog / Night_Cloudy_Fog = 0, climate_settings.glsl:217-233 (Night weight 1 at 18000; Daily_Weather and PER_BIOME_ENVIRONMENT off in settings_base, so nothing else sets the densities). The cloud pass gate is engine client/sky.rs:829.
- **Night fog ruled out (nf1, 11-27).** Bliss with Night_Uniform_Fog and Night_Cloudy_Fog at 0: mx_night_sky top third 7 33 129 (m2b 7 32 127); mx_night top 5 35 133 (m2b 4 33 129). The low mist over the land goes (shot 1 opened full size: nf_sheet.png, m2b / nf1 / ours m3), so the pin worked. Not the fog. The sky's units also match by source: stored raw / 4000 x 150 (deferred.fsh:270, 375), drawn / 30 (composite1.fsh:953) = raw / 800, background 2000 x averageSkyCol = 0.75 raw, floor (0.5 0.75 1) x 0.0005 x 2000 = our ATM_FLOOR x 32800. What's left is the ratio. At mx_night, ours has a darker sky (70 vs 129 blue) but a brighter land (50 29 31 vs 27 21 35), so it isn't one exposure. Either the sky or the land is off against the other. Next: the land's moonlight units (LAND_MOON assumes / 4000 x 150 / 80; check how Bliss's gbuffers read lightSourceColor) and the Purkinje's brightening of a dim blue sky (col goes toward lum x (2, 3.5, 5)).
- **Night land units also match by source (11-27).** composite1.vsh:52 reads lightCol from colortex4 (x 150 by the accumulate, deferred.fsh:375), and composite1.fsh:908 lights the land with lightCol / 80: our LAND_MOON's x 150 / 80. Ambient: averageSkyCol_Clouds (x 150 stored) / 30 (composite1.fsh:909) = x 5, our land_ambient's 0.122 = 5 / 41. So every term I can read matches: sky, moon, floor, feedback, land light, exposure, Purkinje. The sky-to-land ratio still differs on screen. Next is a measurement, not more reading: both sides at one fixed exposure (Bliss AUTO_EXPOSURE off with Manual_exposure_value; ours `base:look_auto_exposure` 0 held at the matching value), the night poses, reading sky and land pixels raw.
- **Water retake (mw1, 11-27):** the water pose alone (no rain pose before it), imported from demo_world_gen3: **9.2 / 0.781** against m2b Bliss (m3 was 25.4 / 0.632). Frame mean 138 147 146 against Bliss's 145 151 156. Opened full size (mw1_sheet.png): the cliff and the beige haze are gone. Left over: a pale blocky band of sandstone-coloured shapes on the far left horizon that Bliss doesn't show (possibly the far grid, or the unfinished strip at x 1488+ RTX named), and our shallow water shows more of the bottom (clearer near the shore).
- **Sundial (sd1, 11-27): the noon sun matches.** A pillar on a stone platform at y 250 over the nave, shot from straight above at 6000 (sd1_sheet.png, both opened full size). Both shadows run straight to -z with no sideways lean: Bliss 6.4 blocks from a 10-block pillar (0.64), ours 3.0 from 5 blocks (0.61). Ours is shorter because the fill's top 5 blocks fell in an unloaded cube ("5 blocks not loaded"). Both give about 55° up toward +z, as the source says. So the nave floor gap is geometry, not the sun. The 11-26 ray count blamed stone-brick stairs, tuff and walls; stairs and walls are partial shapes in Minecraft (a wall is a thin post), and the count took every non-air block as a full cube. Next: recount with shapes (stairs, slabs, walls, fences, panes as their boxes), then check whether our shadow map draws those blocks as full cubes.
- **Nave recount with shapes (11-27).** Stairs, slabs, walls, fences and trapdoors as their boxes; plants, glass, panes, chains, torches etc. as empty. 368 of 2,788 floor cells lit, against 358 with every block full. So partial shapes aren't it: full tuff, stone bricks and tuff bricks cast most of the shade. Mapped over the view (x 206-250, z 300-345), the floor is shaded everywhere except a strip at z 300-305 and a few cells, which agrees with our debug 1. With the sun confirmed by the sundial, Bliss's bright floor may not be direct sun at all. Queued (chain_ca, after cs3 ours): Bliss nave in debug_DIRECT (nb2: DirectLightColor x NdotL x Shadows + 0.5, composite1.fsh:1288, 1351) and debug_INDIRECT (nb3). Script: tester-tools/bliss-parity/navecount.py (reads a region copy under mca/).
- **cs3 cloud statistics (11-27), our clouds back on (shot 1 opened full size).** Noon, 3 spots x 8 yaws, 35° up. Bliss gave 23 of 24 shots (c_315 missing), so 23 pairs. cloudstats.py, means Bliss / ours:
  - **cover** 0.40 / 0.60
  - **patch size** 1.7 / 3.8 % of the frame
  - **patches** 33 / 21
  - **brightness spread** (std of cloud luma) 25 / 32
  - **p10-90** 60 / 81
  By eye (cs3_sheet4b.png): Bliss draws many small cumulus plus wisps of a high thin layer; ours draws fewer, bigger, sheet-like masses with brighter tops and darker bellies, and little of the thin high layer. Per spot: a 0.35 / 0.68, b 0.35 / 0.73, c 0.51 / 0.38, so our cover varies by place more than Bliss's. Next: the low layer's coverage cut and noise scale (`bc_coverage`, the fitted noise's feature size), and whether our third (high, thin) layer is drawn at all. Table: cs3/cloudstats.txt.
- **Bliss nave in its debug views (nb2 / nb3, 11-27; nb_debug_sheet.png, opened full size).** debug_DIRECT: Bliss's floor *is* sunlit, broadly, and so is the left wall; the right wall is dark. Our debug 1: floor shaded. By MC's blocks (navecount.py on demo_world_gen3's r.0.0, identical to the copy used), the floor in view is shaded with the sun toward +z (368 of 2,788 lit) but lit in bands with the sun toward -z (1,082 of 2,788), the bands where Bliss's is bright. So the sundial's "toward +z" reading is doubtful. It assumed the frame's top is +z at MC yaw 0 / pitch 90 and at our look 180 / -89.9, and the landmarks beside the platform (the rose-window front left of it) suggest +z may sit on the left instead. sd2 queued (chain_cb) with markers: a 3-high stack 16 blocks toward +z, a 2-block bar 15 toward +x, platform at y 240 so the pillar sits in one cube, ours filled after the teleport up (sd1's fill missed y 256+ from the nave).
- **cs3 lead (11-27, source read).** Our `bc_coverage` matches Bliss's cloudCov line for line (volumetricClouds.glsl:81-140): layer 0 abs(L x 2 - 1.2) x 0.5 - (1 - S) + cover, layer 1 abs(L - 0.8) - S + cover - 0.5, the same top and base ramps. The sample scales are consistent with samplePos = pos / 4 (line 214) and its /5000, /500, /10000, /2500 lookups (ours 912, 117, 1823, 456 blocks, one B-channel feature size throughout). So the formulas aren't the gap. It's in the noise (our fitted value noise against its texture: marginals were matched 11-25, but not feature shape or joint spread) or the layer mix. By eye ours has big sheet masses (layer 1's look) where Bliss has small cumulus. Next split, one change each: Bliss with CloudLayer1_coverage 0 (LAYER1_COVERAGE, line 135) against ours with layer 1 off (needs a `base:` setting on bc_cover(1u): a code change, own commit). That gives layer 0 alone on both sides.
- **Marked sundial (sd2, 11-27; sd2_sheet.png, opened full size): the sun leans toward +z on both sides, as the source says.** Platform at y 240 (x 185-225, z 302-342), a 10-block pillar at 205/322, a 3-high stack 16 blocks toward +z and a 2-block bar 15 toward +x, shot from straight above. In both shots the +z stack is at the image top and the +x bar at the left, and both pillar shadows run to -z. So sd1's reading stands and the nave's lit-band pattern (which needs the sun toward -z by MC's blocks) is not explained by the sun. Bliss lights a floor its own blocks should shade: next is its shadow path (composite1.fsh:1018 falloff by shadowDistance+16, :1045 ComputeShadowMap, :1048 mix with LM_shadowMapFallback, :1249-1252 screen-space shadows), read before any A/B pin.
- **Bliss's shadow map at the nave (nb4, 11-27; opened full size).** Read first: the shadow distance is 128 (settings.glsl:126) and the floor in view is within 45 blocks of the camera, so `shadowMapFalloff` is 1 and the lightmap fallback (composite1.fsh:1018, 1048) doesn't apply. DEBUG_VIEW=debug_SHADOWMAP draws Shadows x 30 + 0.5 over the frame (composite1.fsh:1336) and, with the HUD hidden (the shot's F1), the shadow map's colour in the left half (final.fsh:110). The map, seen from the sun, shows the nave's checkered floor itself with the grey walls round it, and nothing over it; the frame's floor is white (Shadows 1). So in Bliss's loaded world nothing above the floor faces the sun: the roof blocks MC's region file has at y 137-159, z 344-364 are not in its shadow pass, and not, it seems, in its world. Queued (chain_cd): nc, a plain shot from the floor at 220 112 330 toward the sun and straight up, both sides, to see whether those blocks exist in each world.
- **nb4 correction (11-27).** The left-half panel is `shadowcolor1`, and Bliss's world0/shadow.fsh writes only gl_FragData[0] (shadowcolor0). So the panel is not the shadow map and says nothing about casters; set it aside. What stands from nb4 is the frame: Shadows x 30 + 0.5 is white over the floor, so Bliss's shadow term there is about 1, the same as debug_DIRECT showed. (`shadow.culling = reversed` in shaders.properties is only under LPV_ENABLED, off in settings_base.)
- **Nave casters exist on both sides (nc, 11-27; nc sheets opened full size).** From the floor at 220 112 330, toward +z 55° up and straight up: the same open-roofed nave, the same tall facade toward +z with spires, on both sides. From there the facade stands between the floor and the sun on both sides.
- **Noon sun place (ns, 11-27; sheets opened full size).** From open air at 205 260 322, MC yaw 0 pitch -55 (ours look 180 55): both suns at frame centre (Bliss's about 5 px higher at 960x540). Straight up: both discs at the same spot near the frame's bottom edge. The sun direction matches. Seen in passing: our sky at that height is a darker, greyer blue than Bliss's toward the zenith (top-left fifth: Bliss 102 145 205, ours 79 116 154; bottom-right fifth, nearer the horizon: Bliss 129 162 212, ours 138 171 194), and our disc is a hard white circle where Bliss's is a small bright core in a wide glow (sky gap, after the nave).
- **Next (chain_cg, after the fixed-exposure night pair):** nm, the nave floor from straight above at y 200 in the sun-only views on both sides (Bliss debug_DIRECT, ours look_debug 1), to map where each side puts the facade's shadow.
- **Zenith blue and sun glow: the air over the sky (11-27, source read).** Bliss adds its air haze (overworld_fog.glsl:257-266: Rayleigh rC x airCoef, Mie with fogPhase x 5, airCoef 24 x Haze_amount 1.25 with DH) over the sky march, and for sky pixels marches it to max(far, dhRenderDistance) (:94-95), 4096 blocks at Ronald's DH 256 chunks. Its cut at the cloud base (:249-253) is compiled only with CloudLayer0 and VOLUMETRIC_CLOUDS, so with clouds off (settings_base, every day pose) its air has no top, halving every 1333 blocks up. Ours: the same terms and constants (BLISS_AIR 30, ATM_RAYLEIGH), but the sky marched to max(view distance, 1500) and the air always cut at max(250, eye y) (look.wgsl `fog_march_parts`). Looking up, our blue haze spans y 70-250, Bliss's thousands of blocks. Built as `base:look_air_sky` (970cdf502; 1 as made: sky to 4096, no top while our clouds are off, Bliss's eye-raised cut while they're on; 0 before). Queued: Bliss ns with DH 16 chunks (chain_ch: its span drops to 256, so its zenith should go toward ours if this is the cause), then ours ns with air 1 and 0 (chain_ci).
- **Cloud split built (11-27).** `base:look_cloud_l1` 0 (3d10ef48a) turns our upper cumulus layer off, as Bliss with CloudLayer1 undefined. cs4 (chain_cj): the 24 cs3 poses, lower layer alone on both sides (Bliss settings_clouds + CloudLayer1=false).
- **Nave floor timeboxed (Manager, 11-27):** nm (chain_cg) is the last run on it; if it doesn't name the cause, it's recorded as "Bliss lights a floor its blocks shade, cause unknown", for Ronald to decide whether to copy.
- **Night at one exposure (fx, 11-27; both shots opened full size, the pins held).** Bliss AUTO_EXPOSURE off with Manual_exposure_value 1.733253 and Purkinje 0 (deferred.vsh:266, composite11.fsh:146); ours `base:look_exposure_fixed` 1.733253 (7118b69a4). Bliss stays blue with no Purkinje (as q1). sRGB means:

  | Pose | Region | Bliss | Ours |
  |---|---|---|---|
  | mx_night_sky | top third | 11 42 160 | 2 11 60 |
  | mx_night_sky | bottom third | 5 24 111 | 8 26 78 |
  | mx_night | top third | 1 29 153 | 1 18 79 |
  | mx_night | bottom third | 34 24 47 | 46 15 17 |

  So it isn't the exposure. At one exposure our night sky is far dimmer, and our land is red, with none of the blue fill on Bliss's land. Bliss shows a wide moon glow at the frame top. That fits the air-over-sky lead: Bliss's haze is lit by the moon (fogPhase x 5) and its ambient over 4096 blocks with no top, where our air stopped at 1500 and y 250. Queued: fx_air1 (chain_ck), ours at the same fixed exposure with `look_air_sky` 1.
- **Nave from above (nm, 11-27; nm_sheet.png opened full size: Bliss debug_DIRECT, ours look_debug 1, ours picture).** From 228 200 322 straight down, the sun-only views put the arches' and the facade's shadows on the floor in nearly the same pattern. One difference stands out: ours draws wide black rims round the arches and pillars, the shadows grown outward by a block or more, where Bliss's edges are thin. Seen low along the nave (nb), those grown edges could cover the strips Bliss leaves lit. **Closed per the timebox: "Bliss lights a floor its blocks shade (by MC's region file, with the same sun and the same blocks on both sides), cause unknown"; lead: our shadows' grown edges (PCSS / bias / normal offset), for Ronald to decide whether to chase or copy.**
- **Control: Bliss's sky with DH at 16 chunks (ns_dh16, 11-27; sheet3 opened full size, Bliss DH 256 / DH 16 / ours).** With the haze span cut from 4096 to 256 blocks, Bliss's blue goes grey-teal toward ours: ns_sun top-left fifth 102 145 205 → 101 133 167 (ours 79 116 154); straight up, centre 150 177 217 → 133 153 179 (ours 78 115 154). The wide glow round its sun narrows but stays; ours has none, only a hard white disc. So the long air march over the sky is most of the zenith blue, as the source read said. The glow is a second term: Bliss's air Mie (fogPhase x 5) near the eye, which ours has too, so our disc and its surround need their own look (next, after the air A/B: our ns with look_air_sky 1 and 0, chain_ci).
- **The air over the sky, A/B (ns_air1 / ns_air0, 11-27; build 709c7d54b, sheets opened full size).** Ours with `base:look_air_sky` 1 against 0, the ns poses (open air at y 260, noon), against Bliss ns:

  | pose | air 1 dE / SSIM | air 0 dE / SSIM |
  |---|---|---|
  | 1-ns_sun | 1.9 / 0.988 | 19.5 / 0.889 |
  | 2-ns_up | 2.4 / 0.984 | 21.0 / 0.914 |
  | mean | **2.2 / 0.986** | 20.2 / 0.902 |

  With it, both the zenith blue and the wide glow round the sun come out as Bliss's (frame means 144 173 211 against 146 173 214). The glow was the air's Mie (fogPhase x 5), which our old cut at max(250, eye y) removed entirely when looking up from y 260. The disc itself was already Bliss's drawSun (sky.wgsl:1471). Kept as made (1). Next: the whole day matrix on this build, to see what it does to every day pose (clouds-off poses get the air's full height).
- **look_air_sky's cost (Manager, 11-27): no cost line, no bench.** The march's sample count is unchanged (8 steps per pixel in `one_fog`, 8 in `bank_hidden`, each with the same shadow-map tap and exp2s). Only the step length over sky pixels (1500 → 4096 blocks) and one select on `bc_on()` per step change, so the cost should be about zero. It's a Developer-page correctness switch, not a Video quality step, so it has no cost row (video.rs FEATURES / video_costs TABLE). Our scripted looks log no frame times (only testkit `bench`/`bench_bg` do), so m4 can't measure it. The final-candidate bench before merge will catch it if this is wrong.
- **Night with the new air (fx_air1, 11-27; sheets opened full size: Bliss / ours air 1 / ours air 0, all at fixed exposure 1.733253, Purkinje off).**

  | pose | region | Bliss | air 1 | air 0 |
  |---|---|---|---|---|
  | mx_night_sky | top third | 11 42 160 | 0 10 89 | 2 11 60 |
  | mx_night_sky | bottom third | 5 24 111 | 3 10 61 | 8 26 78 |
  | mx_night | top third | 1 29 153 | 2 24 114 | 1 18 79 |
  | mx_night | bottom third | 34 24 47 | 66 36 41 | 46 15 17 |

  The air lifts our night sky toward Bliss's (still about two-thirds of its blue). Three gaps remain:
  - Bliss's wide moon glow at the frame top has no match in ours.
  - Our low mist band is thinner.
  - Our land gains about +20 on every channel, a near-grey veil, where Bliss's land is lit blue.

  So at night our air's light is too neutral: Bliss lights its air with the moon's 15000 K colour and the moonlit sky's average. The direct / sky split (fxd/fxi, chain_cl) says which of ours is off.
- **Cloud split, lower layer alone (cs4, 11-27; pins read: Bliss pack settings CloudLayer1=false, ours `base:look_cloud_l1=0`; shot 1 opened full size, cs4/shot1_sheet.png).** Bliss lost focus at shot 13 ("Minecraft lost focus; no keys sent") because our cs4 game started in the other slot 30 s later, so only pairs 1-12 (spots a and b) count. Shots 13-24 are re-queued alone (cs4b, chain_co). cloudstats.py means, Bliss / ours:

  | measure | Bliss | ours |
  |---|---|---|
  | cover | 0.33 | 0.39 |
  | patch size (% of frame) | 1.17 | 1.60 |
  | patches | 32 | 27 |
  | brightness spread (std) | 21.0 | 26.6 |
  | p10-90 range | 53 | 71 |

  So the upper layer wasn't the cause: with layer 0 alone, ours still covers more, in fewer, bigger masses, with more contrast (brighter tops, darker bellies), plus a hazy blob round the sun. Spot b is worst (b_000 cover 0.46 / 0.68, patch size 1.23 / 3.96; b_135 cover 0.12 / 0.46); spot a is close or under. Since the coverage formula matches Bliss's line for line, the next lead is the low layer's 2D noise: its fitted value noise (look.wgsl:2345-2361) matches the texture's marginals (0.36 of the sky against 0.29 by the old fit) but not its feature size. Next, one change: the noise cell scale for layer 0, scored by these statistics over all 24 poses once cs4b lands. Table: cs4/cloudstats.txt.
- **Arch rims chased (nr, 11-27; nr_sheet.png opened full size: ours debug 1 with pcss / contact_sun / ssao each off in turn, every other switch named).** None of the three moves them: mean |Δ| against the debug-1 baseline 3.5 (pcss 0), 1.0 (contact 0), 2.7 (ssao 0) luma, and the share of near-black pixels stays 26.2 %. Seen against our picture (nr/ours/1-nm.png) the "rims" are the arches' and pillars' side walls, facing away from the sun: in our sun-only view they are 0 (4.8 % of the frame under luma 8), with no air in front of them. Bliss's debug_DIRECT adds 0.5 to everything (DirectLightColor x NdotL x Shadows + 0.5, composite1.fsh:1351): its turned-away walls sit at the same navy as its cast shadows (0 % under luma 8), so no rim shows. **Closed: not a shadow-filter, SSAO or contact artefact, but a difference between the two debug views.** The picture itself shows the walls in sky light, grey-blue stone. The nave floor stays as closed (cause unknown).
- **Night red land, found (fxd/fxi, 11-27; night_split_sheet.png opened full size: Bliss picture / ours picture / Bliss debug_INDIRECT / ours debug 2, fixed exposure 1.733253).** The spot is a badlands biome: the red is the terracotta's own colour, not a red light. Our moon light (debug 1) is blue (land 5 10 31). The gap is the sky light: Bliss lights the land deep blue (debug_INDIRECT land 11 30 106), ours nearly neutral (debug 2 land 84 85 108). Under grey light the terracotta stays red (46 15 17); under Bliss's blue it goes a muted purple (34 24 47). Bliss's debug_DIRECT has the +0.5 offset, so at a fixed exposure its fxd shots are white and unusable. Our sky light at night is `land_ambient` of the nine-look average with the fog folded in (sky.wgsl:1780-1786). Bliss's is averageSkyCol_Clouds (deferred.vsh:144-151), which normalises the average's hue and keeps it. Next: na (chain_cr), our sky light read out by debug 13 (post.wgsl:125) at the night pose, plus debug 2 with the mist and the air over the sky off, to see whether the fog in the average or the air in front greys it.
- **Cloud split, all 24 pairs (cs4 + cs4b, 11-27; cs4b Bliss ran alone, no lost focus).** With the lower layer alone the two sides now agree on average:

  | measure | Bliss | ours |
  |---|---|---|
  | cover | 0.34 | 0.35 |
  | patch size (%) | 1.54 | 1.48 |
  | patches | 31 | 27 |
  | brightness spread (std) | 23.4 | 29.6 |
  | p10-90 | 57 | 78 |

  Per spot, ours covers b more and c less (our noise puts the clouds in other places, as expected: its texture isn't ours to use). So the lower layer's cover and size are right; it is a little more contrasty. With both layers on (cs3), Bliss goes 0.34 → 0.40 and ours 0.35 → 0.60, patch size 1.5 → 1.7 against 1.5 → 3.8: **the over-cover is our upper layer**. Its formula is Bliss's line for line (volumetricClouds.glsl:140-150, B channel at /2500 and /10000, cover 0.6 both sides). Next: `base:look_cloud_l0` 0 (the lower layer off, new) for cs5, the upper layer alone on both sides (Bliss CloudLayer0=false). The earlier cs4 row above (12 pairs) read the per-spot bias as a whole-layer one.
- **m4, the whole matrix with the air over the sky (11-27; build 709c7d54b + cloud_l1, look_air_sky 1; shot 1 opened full size, m4_sheet.png: Bliss m2b / ours m3 / ours m4 at noon, night sky, water).** Against Bliss m2b, mean **11.8 / 0.765** (m3 16.0 / 0.719):

  | pose | m3 dE / SSIM | m4 dE / SSIM |
  |---|---|---|
  | 1-mx_noon | 15.9 / 0.716 | 11.9 / 0.738 |
  | 2-mx_dawn | 11.6 / 0.934 | 9.8 / 0.955 |
  | 3-mx_dawn_vista | 11.4 / 0.770 | 10.4 / 0.789 |
  | 4-mx_forest | 19.0 / 0.397 | 19.0 / 0.398 |
  | 5-mx_night | 19.8 / 0.866 | 15.6 / 0.886 |
  | 6-mx_night_sky | 31.1 / 0.849 | 19.2 / 0.900 |
  | 7-mx_rain | 7.8 / 0.593 | 7.2 / 0.761 |
  | 8-mx_rain_ground | 13.4 / 0.545 | 13.7 / 0.542 |
  | 9-mx_water | 25.4 / 0.632 | 6.5 / 0.791 |
  | 10-mx_cave | 4.6 / 0.890 | 4.6 / 0.890 |

  The noon sky is now Bliss's blue (frame 159 152 153 against 151 142 156). The night sky is bluer (blue 59 → 75, Bliss 111) but still without Bliss's moon glow at the frame top. Water is mostly the script's 60 s after rain plus the import (m3's left wall is gone), not the air. Unchanged: forest (19.0, the far land and leaves) and rain ground. Worst now: forest, night sky, night land (the sky light's hue, above).
- **Night sky light read out (na, 11-27; shots opened full size).** Debug 13's land swatch (post.wgsl:125, texel 4) decodes to a strongly blue light, hue 0.11 0.28 1.0, as blue as Bliss's land in debug_INDIRECT. Debug 2's land doesn't change with the mist off (83 90 115) or the air over the sky off (83 90 115). So neither the fog in the average nor the air in front greys it. Debug 2 is LIGHT_ALL - LIGHT_SUN (world.wgsl:901): the sky light plus lamps plus the minimum light (`light_on_bliss`, look.wgsl:3000). The minimum light is grey on both sides: Bliss's MinimumLightColor vec3(1) x MIN_LIGHT_AMOUNT 0.01 (composite1.fsh:895, diffuse_lighting.glsl:73), ours 0.01 / BLISS_UNITS. So the grey is the floor showing through a sky light too weak to cover it. Bliss's night sky light (averageSkyCol_Clouds, from a brighter night sky) swamps the floor and paints the land blue. **The night red land is the night sky's brightness again** (ours about 2/3 of Bliss's sRGB blue at the top, row 963): fix the sky's moonlit average and the land follows. Leads, in order: Bliss's wide moon glow (its Mie round the moon, above the frame in both night poses) has no match in ours, and it lifts Bliss's nine-look average; then the moon_k of the day the poses use.
- **The moon glow (nn, 11-27; nn_sheet.png opened full size: Bliss / ours, straight up and 60° up at 716.5 175 876.5, time 18000, fixed exposure 1.733253, Purkinje off).** Ours has the glow: a wide soft halo round the disc, about as wide as Bliss's (the moon sits a little to the right in ours, the lean). So the glow is not the gap. The gap is the sky away from the moon. Bliss's is an even bright blue edge to edge (corner 0 10 124, centre 2 37 160); ours falls off to a dark navy away from the moon (corner 0 7 83, centre 3 32 128). That is about 0.4x in linear at the corners and 0.8x near the moon. So our night sky is mostly the moon's single scattering and its glow, and it lacks Bliss's even floor of light, which looks like multiple scattering or a floor. Lead: our multiple scattering at night is lit by the settled average (`atm_mean`, 0.75 x mean over ATM_FLOOR). Bliss's averageSkyCol is floored at (0.5 0.75 1) x 0.0005 (deferred.vsh:149-152) before it lights its multiple scattering. Check whether Bliss's night average sits on that floor, and whether our ATM_FLOOR (3.05e-5, row 969's unit chain) is the same light.
- **Night land sky light against Bliss's own (11-27).** Bliss's tex4 capture from 11-25 (images/bliss-stage2/2026-11-25/bliss_tex4/night_moon_s.png, n.png: a capture build of the pack drawing its averages as log2 swatches, the coding our debug 13 copies; at 165.5 200 168.5, time 18000) has its land swatch (averageSkyCol_Clouds / 30, x 68-131 at y 270-334) at sRGB 120 134 152. Ours (na, debug 13) is 112 126 143. Decoded (e = px / 255, log2 v = 28 e - 24): Bliss -10.8 / -9.3 / -7.3, ours -11.7 / -10.2 / -8.3. **About one stop: our night land's sky light is about 0.5x Bliss's, at the same hue** (r:g:b 0.09 : 0.26 : 1 against ours 0.10 : 0.28 : 1). The left swatches aren't the same quantity any more (row in post.wgsl:121). Caveat: another spot, and the 11-25 world's moon phase isn't recorded. It agrees with the sky itself (nn: about 0.4x away from the moon). So both point at the moonlit average, the fixed point that lights the multiple scattering. A same-pose reading needs the capture build again on the PC: it isn't in the instance's shaderpacks, and no copy is on the Mac.
- **Same-pose capture: our night poses ran on a blood moon (cap, 11-27; capture build Bliss_tex4cap.zip, a local measurement edit kept out of the repo, at mx_night, mx_night_sky and nn_up, time 18000; ours debug 13 at the same poses).** Bliss's swatches are the same at all three poses, decoded (e = px / 255, log2 v = 28 e - 24):
  - Land ambient, texel (0,37) / 30 (composite1.fsh:909): Bliss 0.00186 / 0.00541 / 0.0289. Ours in Bliss's units (texel 4 x 41, `land_ambient`): 0.0015 / 0.0044 / 0.0159. So Bliss is **1.24x in red and green and 1.8x in blue**, a bluer average, not the "one stop" of the 11-25 cross-spot reading (that one put two different quantities side by side).
  - Moon on the land, lightCol (6,37) / 80 (composite1.fsh:908): Bliss 0.0405 / 0.0549 / 0.0934, the 15000 K hue. Ours (`land_sun`, swatch 6, x 41): 0.0049 / 0.0067 / 0.0114, the same hue at **0.12x**. LAND_MOON (0.00229) is Bliss's 7.47 / 80 / 41 exactly, so the 0.12 is moon_k: `mix(1, 0.12, smoothstep(0.5, 1, blood_moon()))`, the blood moon's totality.
  - **Cause: `/season summer 3` (day 16), the "full moon" fix of row 945, is seed 1's first blood moon** (vitals events.rs `tonight`: day 16 is a moon day past BLOOD_MOON_FROM_DAY and its roll is 0.029, under 1/3). So every night pose of ours since that fix ran with the moon's light at 0.12, and with its sky light and average lit by that dimmed moon: d, m, mfx, mfxd, na, nn, s, k6, cap. Day 24 (`/season summer 11`) is phase 0 with no event (roll 0.606); seed 1's next blood moons are days 40, 48, 56, 80 and 104.
  - Rerun queued: cap2 (ours at summer 11, chain_cz). The night rows above (night sky about 0.4x, night red land, "one stop") are to be re-read on day 24 before any change to the sky.
- **cap2 (11-27, ours at summer 11 = day 24, full moon, no event; the same three poses; shot 1 opened full size).** The moon on the land (swatch 6, x 41): 0.0414 / 0.0566 / 0.096 against Bliss's 0.0405 / 0.0549 / 0.0934, **a match (1.02x)**, so LAND_MOON and moon_k are right once the night isn't a blood moon. The land's sky light (texel 4) is unchanged from day 16, to three figures: the blood moon's 0.12 is only in `land_sun` (sky.wgsl:1705), while the average takes `sky_k` = phase alone (sky.wgsl:1714), full on both days. So the land-ambient gap stands as measured: **Bliss 1.24x in red and green, 1.8x in blue** (ours 0.0015 / 0.0044 / 0.0159 in Bliss's units against 0.00186 / 0.00541 / 0.0289). Our night average is greyer and dimmer than Bliss's. Ronald's settings leave AmbientLightTint at its default. Leads for that blue: the night fog in Bliss's map (Night_Uniform_Fog 0.38, lit x 5 by the cloudy average), which ours adds through `fog_march_parts`; then the nine looks' sky itself (nn: ours about 0.4x away from the moon). Every earlier night pair of ours at summer 3 had the moon's own light at 0.12x on the land, which is likely most of the dark and red night land; to be reshot at summer 11.
- **Where Bliss's night average gets its light (code read, 11-27, before any run).** The land's average is nine looks of the clouds-and-fog map (deferred.vsh:144, skyCloudsFromTex), and each look is built in deferred.fsh:274-298 as `sky * clouds.a + clouds / 5`, then `x atmosphereAlpha`, then `sky * fog.a + fog / 5`. GetVolumetricFog (overworld_fog.glsl:65-260) adds two lights along 1024 blocks:
  - The fog itself (`cloudVol`, Night_Uniform_Fog 0.38 in Ronald's settings), which hugs the ground. The nine looks all point up (y = 1 + 0.9 n.y, z = 0), from the camera's height, so they cross little of it. nf1 agrees (night fog 0 barely moves the sky).
  - The haze (`Atmosphere`, :256-263): Rayleigh `rC x airCoef.x` and Mie `mC x (airCoef.y + 300 density)`, `airCoef` = exp2(-(y - SEA_LEVEL) / (8000, 1200) x (6, 7)) x 24 x atmosphereMult (1.0 with DH) x Haze_amount (1.25). It is lit by the moon through the fog's phase and by **averageSkyCol_Clouds x 5 itself**, so the land's average feeds its own haze and settles where the two agree. That self-lit Rayleigh is a blue gain.
  - Ours models both: `fog_march_parts` with BLISS_AIR (24 x 1.25, look.wgsl:3803-3804) and the four-round settle of `per x amb` (sky.wgsl:1770-1783). So the code doesn't show a missing term. The next step is a measurement: the haze's share of the average on each side, read as Bliss's capture swatch with Haze_amount 0 against default, and ours with the air's light off in the average, after the nx reshoot.
- **cs5, the upper cloud layer alone (11-27; Bliss CloudLayer0=false, ours `base:look_cloud_l0` 0; 24 poses; both shot 1s opened full size; cloudstats.txt).** Mean cover **Bliss 0.15, ours 0.54** (3.6x), patch size 1.0 % against 2.8 %, spread 22 against 32. Bliss's cover leans on the sun: 0.24-0.36 toward it, about 0 away from it (shots 4-6, 12-14). Ours is 0.4-0.8 everywhere. So the lower layer matches (cs4) and the over-cover is all the upper layer, as cs4 implied. What it isn't, checked offline against Bliss's noise texture (statistics read from it, nothing taken into the repo):
  - **Its cover noise:** the upper layer's `abs(large - 0.8) - small + cover - 0.5` over our value-noise stand-in leaves cover > 0 on 0.349 of the layer against 0.348 over Bliss's B channel, with mean cover 0.059 against 0.058 and the same spread (sd 0.181 / 0.182).
  - **Its erosion noise:** densityAtPos mixes G and R, and G is R moved 193 rows (correlation 1.0), so our R-modelled `bc_r3` (sd 0.134 against 0.132) is right.
  - **Its scales:** from the texture's half-correlation (B 13.75 texels, R 17.25) and our value noise's (0.65 cell), the cells should be 1653 / 413 for the upper layer and 826 / 104 for the lower one. Ours are 1823 / 456 / 912 / 117, all about 10 % large in both layers, so the clouds come out a little big but no more of them, and the lower layer matches with the same factor.
  - **Its settings:** Ronald's CloudLayer1_coverage is 0.6 and density 0.5 (default), fbmAmount 0.5. Ours are the same.
  - What's left is how the layer is drawn, not where it is. The sheet (cs5_sheet.png: a_000, a_225, b_180) shows Bliss's upper layer as small, scattered puffs in a clear blue sky (milky only round the sun at a_000) and none overhead. Ours is a large opaque deck overhead with big patches round it. Eye height is the same (y 175 both), and so is the view march's code (renderLayer, the same for both layers, and our lower layer matches). The step that turns cover into what's seen is where they part. Leads, in order: how opaque a thin cover is in ours (the view march's density per step, `mult` 90 / |y| / steps against ours), Bliss's curvature (`dV_view.y += 0.025 x heightRelativeToClouds`) and its step count falling with height (`maxIT / sqrt(exp2(y))`), then the haze. Next: our layer 1 at density x 0.25 and x 0.5, one pose each (a pin, no code change), to see whether thin cover turning opaque explains the size and cover gap before reading further.

- **Night poses at summer 11 (nx, 11-27; build as m4/g11, the night rows of the matrix and the demo series at day 24: full moon, no blood moon; nx_sheet.png opened full size: Bliss / old ours / nx).** These are now the night numbers:

  | pose | old (summer 3, blood moon) dE / SSIM | nx dE / SSIM | sRGB mean Bliss / nx |
  |---|---|---|---|
  | 5-mx_night | 15.6 / 0.886 (m4) | 15.6 / 0.886 | 13 26 80 / 22 27 60 |
  | 6-mx_night_sky | 19.2 / 0.900 (m4) | 14.4 / 0.950 | 3 24 111 / 6 26 90 |
  | 4-storeroom_night | 5.5 / 0.830 (g11) | 5.5 / 0.830 | 64 42 14 / 70 45 14 (indoors, lamps) |
  | 6-lighthouse_night | 19.2 / 0.880 (g11) | 15.9 / 0.897 | 10 29 89 / 17 33 71 |

  The sky brightened (mx_night_sky blue 75 → 90, Bliss 111). The land did not move: mx_night's lower half is the same to 0.1 sRGB at the moon x 0.12 and x 1 (the lighthouse's too). So the moon's direct light is a small share of our night land, and the land's look (ours warm red-brown 39 27 37 in the lower half, Bliss dark blue) is its sky light, as cap2 read (1.24x R/G, 1.8x B under Bliss's). The night-average lead stands; the blood moon only cost the sky.
- **cs6: the upper layer's density is not the over-cover (11-27; pin `base:look_cloud_l1_density`, e2c20ac41; cs5's 23 poses, ours only, against cs5's Bliss; cs6_sheet.png opened full size: Bliss / ours x 1 / ours x 0.25).**

  | density | cover | patch size % | n |
  |---|---|---|---|
  | Bliss | 0.15 | 1.01 | 19.8 |
  | ours x 1 (cs5) | 0.54 | 2.80 | 21.7 |
  | ours x 0.5 | 0.52 | 2.65 | 22.5 |
  | ours x 0.25 | 0.48 | 2.05 | 25.6 |

  At a quarter of the density the deck is a little thinner, but it stands where it stood: the same patches, still white. Where Bliss has clear sky (a_225, b_180 overhead), ours has a deck at every density. So the gap is where the layer is visible at all, not how opaque it is. Code read, all equal to Bliss's v2.1.2:
  - the march's set-up (steps 15 / sqrt(exp2(y)), mult 90 / |y| / steps, the 0.025 curve, the layer step 100 / |y| / steps, the start), and renderLayer's step (muE = cumulus x faded, the three light taps, DoCloudLighting);
  - the cover (LAYER1_COVERAGE is CloudLayer1_coverage 0.6: Daily_Weather is off in Ronald's settings) and its heights (500-600; ours BC_L1 500, width 100);
  - the erosion's scales (densityAtPos at samplePos x 100 for the upper layer: 1.44 blocks a texel, slices 34.6 blocks; second octave x 450: 0.32 and 7.7; ours c1 43.2 / 34.6, c2 9.6 / 7.7 as cells).
  Next: x 0.1 and x 0.05 (queued) to see where the cover starts to drop. If it only goes at near zero, ours is opaque far too early per unit of density; if not, the difference is in the noise fields themselves (our value-noise stand-in against its texture), and a debug view of cover > 0 against the erosion is next.
- **The upper layer's over-cover may be sampling, not the layer (11-27).** Thinner still: x 0.1 cover 0.41, x 0.05 0.36 (x 1 0.54, Bliss 0.15). At x 0.1 the deck turns translucent but keeps its footprint (cs6_01 a_225 opened full size). Debug 12 (cs7) shows the deck is the upper layer, green, near opaque. Offline (scratchpad l1sim.py / l1view.py: Bliss's cloudCov + cloudVol over its noises.png, read offline for statistics only, against our bc_coverage + bc_cumulus over our value noise; the march as in the game):
  - straight up, the footprint at alpha > 0.05 is 0.19 for Bliss and 0.16 for ours;
  - from the camera, over random camera spots, the expected cover is 0.19 / 0.20 (alpha > 0.3: 0.17 / 0.17).
  So the formula and its noise give Bliss's cover. cs3 and cs5 shoot from 3 spots only, and the upper layer's cells are 1.8 km: each spot's 8 yaws see a few cells, so each side's cover is about 3 samples (cs3's c spot even reverses: ours 0.15-0.56 against Bliss's 0.39-0.64). Queued: cs8, the upper layer alone at 10 spots 10 km apart, y 260, straight up and 35° north and south, both sides.
- **The night land's sky light: fixed, the haze in the map with the clouds off (cap3 / cap4, 11-27; fix 2d48634fe; cap4_sheet.png opened full size: Bliss cap / ours cap2 / ours cap4).**
  - **The split.** Bliss cap3 (Haze_amount 0, the air haze of overworld_fog.glsl:257, in its map too) takes its land light from 1.86 / 5.41 / 28.9 to 2.53 / 6.80 / 23.0 e-3. So its haze tints the night land blue: about -26 % red and green, +26 % blue. It also carries most of its night sky on screen (straight up, blue 156 → 61). Ours with `base:look_air_haze` 0.0001 (db27ddc24, a measuring pin) loses its sky the same way (124 → 42), but its land light did not move at all.
  - **The cause.** sky.wgsl built the average's fog and air only when `scene.frame_look.z` was set, and the engine sets it only while the soft clouds are on (frame_look.rs: z = the clouds' entry). With them off, as in every parity run (both sides pin clouds off), our land light was the clear sky's nine looks alone. Bliss's map (deferred.fsh:274-298) runs GetVolumetricFog over every look whether its clouds are on or not.
  - **The fix.** The fog and air go over the nine looks always, with the clouds clear when off. Nothing changes with clouds on.
  - **Result (cap4, ours on 2d48634fe, the cap poses at summer 11), the land light in Bliss's units:**

    | | R | G | B |
    |---|---|---|---|
    | Bliss cap | 1.86 | 5.41 | 28.9 e-3 |
    | ours cap2 (before) | 1.46 | 4.58 | 15.5 e-3 |
    | ours cap4 (fix) | 1.84 | 4.94 | 28.4 e-3 |

    That is 0.99 / 0.91 / 0.98 x Bliss's, where row 1073's 1.24x / 1.8x gap stood. The sky followed (its air is lit by that light): sRGB blue straight up 124 → 149 (Bliss 156), mx_night_sky 111 → 137 (Bliss 144), mx_night frame 72 → 92 (Bliss 95).
  - **Still open:** the near land at mx_night stays warm terracotta where Bliss's goes dark blue-grey, with the same sky light. So it is how the surface takes the light, not the light: the moon's direct share (small, nx) or the dark land's colour (Purkinje, the minimum light). Next.
- **nx2: the night poses on the fix (11-27, 2d48634fe, summer 11; nx2_sheet.png opened full size: Bliss / nx / nx2).**

  | pose | nx dE / SSIM | nx2 dE / SSIM | sRGB mean Bliss / nx2 |
  |---|---|---|---|
  | 5-mx_night | 15.6 / 0.886 | **6.9 / 0.893** | 13 26 80 / 21 25 74 |
  | 6-mx_night_sky | 14.4 / 0.950 | **1.8 / 0.953** | 3 24 111 / 4 23 108 |
  | 6-lighthouse_night | 15.9 / 0.897 | **6.9 / 0.924** | 10 29 89 / 14 34 100 |
  | 4-storeroom_night | 5.5 / 0.830 | 5.5 / 0.829 | indoors, unchanged |

  The night sky is Bliss's. At the lighthouse, the sky and the sea fog took Bliss's deep blue. Still apart: our tower is lit pale (row 946), and the land and cliff tops stay warm red-brown where Bliss's go dark blue (mx_night's terracotta, the lighthouse cliff's top). That is how the surface takes the light, not the sky light. Next.
- **The warm night land, found: a grey floor (nx3, 11-27; fixed exposure 1.733253, summer 11; patches at mx_night, linear).**
  - Ruled out first:
    - The moon: Bliss's direct light is lightCol / 80 = 0.041 / 0.055 / 0.093 (tex4cap texel (6,37), composite1.fsh:908), ours `land_sun` x 41 = 0.041 / 0.057 / 0.096.
    - The albedo: at noon (m2b against m2) the terracotta patches are 1.00-1.16 x Bliss's in every channel.
    - Purkinje: off on both sides (Purkinje_strength 0, the compare pins).
    - Bliss's indirect formula (doIndirectLighting): the same as ours.
  - The split: ours debug 2 (sky alone, on white) at the terracotta is near neutral, lin 0.149 / 0.174 / 0.350. Bliss's debug_INDIRECT is deep blue, 0.006 / 0.022 / 0.209: 25x our red, with the sky texel itself matching (cap4).
  - Cause: `light_on_bliss`'s floor, max(Bliss's minimum light, brightness_curve(scene.light.x) x 0.25). `scene.light.x` is the dimension's ambient, which the engine keeps at 0.04 at least (environment.rs:190) even for the overworld's 0. So a grey 0.0026 lay under every surface: 10x Bliss's minimum light (0.01 / 41) and more than the night's whole sky light.
  - Fix: `dimension_floor()`, the ambient floor only where a dimension has its own (above the clamp). Also in `light_round`'s land-from-sky branch. nx4 (nx2's poses) on it; the storeroom's lifted corners may be the same floor.
- **cs8: the upper layer alone at 10 spots 10 km apart (11-27; cs8_sheet.png opened full size).**
  - Cover over the 30 looks: Bliss 0.12, ours 0.42. Not sampling.
  - Offline, the "up" look itself (70° fov from y 260, slanted rays, 15/sqrt(2^y) steps, 40 spots; scratchpad l1up.py): Bliss's formula over its texture 0.20, ours over our noise 0.13 (alpha > 0.05). So our shader draws about 3x its own formula's cover in the game. Its code reads the same as the simulation (noise, hash, cover, erosion, march).
  - Ours, seen full size: a smooth deck with contour rings in its thin parts and smeared, outlined shapes. Bliss: scattered cumulus.
  - Next, cs9 (ours only): cs8's first 3 spots as they were, then with core:cloud_res 1 (full-res trace, no half-res resolve). cs9r: the same with the shader clock running (--record 1): are the rings the march's frozen dither?
- **Scoreboard sb1 (11-27, branch at 4d6c89e78, d's 12 poses against Bliss b1 as g9; night poses at summer 11; sb1_sheet_1/2.png opened full size).** Mean dE 15.3 → 11.2, SSIM 0.759 → 0.816. Per pose g9 → now: cherry_noon 17.0/0.784 → 9.2/0.835, cathedral_dawn 12.8/0.849 → 12.2/0.873, nave_sunset 15.6/0.780 → 10.5/0.826, storeroom 5.5/0.830 → 3.7/0.894, icecave 9.1/0.862 → 15.4/0.926 (ours bluer: 30 52 110 vs 32 56 92), lighthouse 29.8/0.763 → 6.7/0.939, cherry_rain 8.5/0.611 → 4.1/0.778, nave_day 22.9/0.637 → 21.9/0.647, coast_south 13.2/0.810 → 9.5/0.833, coast_east 16.6/0.708 → 14.5/0.715, coast_north 16.6/0.714 → 13.2/0.754, coast_morning 15.8/0.756 → 14.0/0.778.
- **coast_east's pale cliffs are light, not mapping (11-27).** Casting each pixel of sb1 / b1 into demo_world (scratchpad facecol.py; region files from E:\stageA\demo_world), the cliffs and the arch are minecraft:tuff, stone, deepslate and andesite, all mapped by name to base blocks drawn in the vanilla pack's own textures. Per block and face, mean sRGB ours / Bliss: sunlit faces match (packed_ice y+ 180 186 208 / 174 182 205, z+ 191 198 218 / 190 197 217). The faces the noon sun misses do not: stone x+ 143 131 141 / 60 79 129, tuff x+ 144 130 137 / 49 70 121, mangrove wood x+ 136 109 110 / 44 54 99, packed_ice z- 152 156 184 / 124 137 176. So our shaded faces get about 2x Bliss's light there, and it is warm, where Bliss's is the sky's blue. At cherry_noon the same faces match (stone x+ 111 117 150 / 110 118 149). That points at light that depends on what surrounds the face, such as a bounce off the wide sunlit ice field. Split queued (chain_do, ds): coast_east and coast_north, Bliss debug_DIRECT / debug_INDIRECT against ours look_debug 1 / 2, both at fixed exposure 0.036.
- **coast_east cause found: our far look (11-27; ds, ds7, ds8).** The noon split (ds: Bliss debug_DIRECT / INDIRECT against ours look_debug 1 / 2, exposure 0.036) shows our sky light near Bliss's on the cliffs (stone west faces 110 137 193 / 85 121 179). It is the sun: from about 120 blocks out ours lights every face alike, where Bliss leaves the west faces dark. Not mist (ds8: mist pinned off, same). Not mapping, and not unfinished chunks (all full in gen3). Debug 7 puts the cliff band past our sun map, but the cause is `core:far_look` (default 7, Ronald 11-06 after Voxy / DH): bit 2 leans every cube face's normal halfway up from 48 to 160 blocks (world.wgsl `far_soft`, `shade_soft_lit`), so a west face takes N.L about 0.58 of the noon sun. Bit 4 fades textures to their average colour from 64 to 192 blocks, which turns the jagged tuff into a smooth beige wall and likely the lighthouse's stripes into plain white. Bliss does neither. One-change scoreboard sb2 (sb1 + `core:far_look 1`, plants still thin) queued (chain_dr).
- **sb2 (11-27): `core:far_look` 1 (from 7), one change against sb1, all 12 poses.** Mean **11.2 / 0.816 → 10.1 / 0.835**. coast_east 14.5 / 0.715 → 6.8 / 0.836, cherry_noon 9.2 / 0.835 → 6.5 / 0.886, coast_south 9.5 → 8.4, coast_north 13.2 → 12.4, nave_day 21.9 → 21.2; none worse by more than 0.3 (nave_sunset 10.5 → 10.8). Opened full size (sb2/10-coast_east_b1_sb1_sb2.png, 1-cherry_noon_…): the cliffs are dark and jagged as Bliss's, the lighthouse has its stripes back, cherry_noon's right slope is no longer beige. Left: the tall pink and green distant-terrain columns where Bliss has hills (cherry_noon's right edge, coast_east's top). Open: the default is Ronald's (he asked for the far look on 11-06), so parity runs pin `core:far_look 1` from now on.
- **nave_day: contact shadows and PCSS ruled out (nh, 11-27, far_look 1).** What shades the floor, by MC's blocks (scratchpad naveocc.py on gen3, sun (0, 0.819, 0.574)): 2,454 of 2,463 visible floor tops are shaded, mostly by blocks at y 145-149 (deepslate brick top slabs, tuff, tuff bricks, deepslate brick stairs: the facade's and arches' tops). One run, each as is / `base:look_contact_sun` 0 / `base:look_pcss` 0, at the nave_day pose and nm's from above. The sun-only views are the same in all three: from above, our wide dark rims round the arches are unchanged (nh/1-nm_d1_asis_nc_np.png). From the low pose the floor stays dark (nh/8-nave_day_d1_asis_nc_np.png, opened full size). So the rims come from the map lookup itself: normal offset, the leak guard's pull to the block's middle under sky light 0.1, or the cascade's texel size. The nc / np pictures are void: shot 3 s after a sun-only view, auto exposure had not settled (ΔE 55.9 against 25.0 as is). Later scripts wait 15 s after a debug view before a picture.
- **nave_day settled: Bliss lights through geometry; ours is right by the blocks (11-27).** Both sides run the same sun. Bliss b1 has /time set 6000 at tp 205 112.3 322, with sunPathRotation not overridden (the source's -35). Ours sb2 / nh have /time set 6000 with `--bliss-sun`, and the marked sundial sd2 gives both suns 55° up toward +z. Marching from each visible floor top toward the sun through gen3's blocks (naveocc.py), lit out of 2,463: sun (0, 0.819, 0.574), Bliss's and ours: **9**; the opposite lean (0, 0.819, -0.574): 491; straight up: 2,351. Bliss's lit floor looks like an unleaned sun, though its own sundial shadow leans. So its shadow pass misses the facade's and arches' tops at y 145-149, about 35 blocks over the eye; the cause is unknown, and OPTIMIZED_SHADOW_DISTANCE is ruled out (nb). Not ours to copy: nave_day stays a known gap and the leak guard / offset A/B is dropped. Our wide rims from above (nm, nh) are left as a separate small item.
- **Settle is flat; mid-run A/Bs were void from sticky compare overrides (st, 11-27).** Shot 5, 15, 30 and 60 s after the freeze, nothing changed between them: icecave 15.2 / 15.2 / 15.3 / 15.3, cherry_noon 6.5 at all four, the same as sb2. So the scoreboards (one compare line per run) are deterministic and sb's 6 s settle stands. The swings came from testkit's compare: an override from one `compare on` line stayed set through every later line that left it out. ic's coast_east and cherry_noon "as is" shots ran with look_air_sky 0 and look_air_haze 0 left on. nh's nc / np pictures were still debug view 1, which is why they were dark, not exposure as noted above. Fixed in 5e60c69ac: each line is the whole set, and a key the last line set and this one leaves out goes back to its value from before compare mode. Earlier A/Bs that changed overrides mid-run (ds8, nh, ic, and older ones of that kind) are suspect. Read as such, ic hints that look_air_sky 0 takes icecave 15.0 → 12.0, and both air pins off take cherry_noon 6.5 → 11.4. ic2 reruns it on the fixed build. Queued (chain_dv): deploy 5e60c69ac, then sb3 (12 poses on the new build: far_look default 1, the comparison set, RTX's picks), then ic2.
- **icecave: the cave's sky light was blue, the map's haze lit as if outdoors (is, icap, 11-27; icecave_split_sheet.png opened full size: Bliss / ours sb3 / Bliss debug_INDIRECT / ours debug 2, both at fixed exposure 0.036).**
  - **The split.** No sun reaches the walls on either side: ours debug 1 is black there; Bliss's debug_DIRECT is its flat +0.5 offset. So the whole gap is sky light. Bliss's indirect on the walls is near grey (wall_r 29 37 41, floor 37 47 51); ours has the same red and green and far more blue (24 33 60, 32 42 71).
  - **Not the formulas.** Our `light_on_bliss` is Bliss's composite1.fsh:1110-1128 term by term (lightmap curve, sky facing, SSAO cap, minimum light). Minecraft's stored sky light at the walls is 9-11 (`skylight.py` on the demo world's region file), so the sky light carries most of the wall.
  - **The land light itself (icap: ours debug 13, Bliss's tex4cap build, noon).** At cherry_noon both average alike (r:g:b ours 0.40 : 0.54 : 1, Bliss 0.43 : 0.59 : 1). At icecave Bliss's goes grey (0.74 : 0.93 : 1) and ours hardly moves (0.47 : 0.59 : 1). Bliss's map runs the same GetVolumetricFog as its screen (deferred.fsh:292), so its fog light and its air's sky light take the eye's sky light cubed x 0.99 + 0.01 (overworld_fog.glsl:174, 240, 266): about 0.3 at the cave mouth. Ours passed 1 there (sky.wgsl's map march), so the cave kept the open air's blue haze. That entered with 2d48634fe (the map's fog and air with the clouds off), which is why icecave went 9.1 (g9) to 15.4 (sb1).
  - **Fix b6502945a:** the map march takes `eye_sky_k()`. Outdoors it is 1, so open poses shouldn't move. Scoreboard sb4 (sb3's 12 poses) queued (chain_dz).
  - **sb4 (b6502945a, deployed as 535156688; 5-icecave_b1_sb3_sb4.png opened full size):** icecave **15.5 / 0.928 → 3.9 / 0.935** (sRGB 30 52 111 → 34 55 95, Bliss 32 56 92). The ice reads as Bliss's lighter steel blue with its pale speckle. The other 11 poses are unchanged to 0.1 (cherry_rain's SSIM 0.778 → 0.814 is the rain). **Mean dE 10.1 → 9.1, SSIM 0.836 → 0.839.** Left at icecave: the lime blocks at the right where Bliss has trees (the world, not the light).
- **Two small icecave items (Manager, 11-27, from sb4's sheet), listed for later:**
  - **The island's trees through the cave mouth: far stand-ins on both sides.** By the demo world's region files they are jungle trees (jungle_leaves and jungle_log) 300-360 blocks out. Both sides draw 16 chunks (Bliss's options.txt renderDistance:16, ours `--view 16`), so both show a far LOD there: Bliss's Distant Horizons, ours the far grid read from DH's dh0.bin (mc_import.rs `far::from_dh`, `client/lod.rs`). The jungle biome isn't a stand-in in the import log. Ours is pale and flat (green pixels mean 191 219 143, G 10-90 % 209-228), Bliss's darker and textured (134 188 93, G 117-250). Lead: how the far grid colours and lights a leaf column (one averaged colour, lit faces, no leaf shading), not the near leaf texture or tint. Owner: the far-grid work (stage 1 / LOD), not this table's light chase.
  - **The left ice spire at the cave mouth blooms whiter in ours than in Bliss.** Not measured yet. Bloom levels and weights match by source (row "Bloom: source"), so look at the spire's own brightness first (sun on packed ice + our exposure in the dark cave).
- **Dawn mist at coast_morning: lit bluer, not thinner (mf / mf2b, 11-27; fixed exposure 0.036; mf_sheet.png opened full size).** Over the ground Bliss's fog-off shot shades, our mist is as bright in red but bluer: whole picture −2 +15 +33 linear (×1000) against Bliss.
  - **Pins.** `/air 0 mist` (compare's `mist=0`) doesn't reach the fog march's fog: its density comes from the hour alone (`bliss_fog_density`), so mf's "off" was the full fog. Measuring pins added (5aeacb02a): `base:look_fog_amt` (the fog's density) and `base:look_fog_sky` (its sky light), 1 as made, 0.0001 for none. Bliss: Morning_Cloudy/Uniform_Fog 0, and ambientLight_only (the sun off in the fog and the map; deferred.fsh:284).
  - **The split, over shade (linear ×1000):** fog-off base Bliss 17 29 33, ours 21 40 45 (+4 +11 +12: the shade fill under the mist, row 139's (b)). The fog itself: Bliss 252 147 45, ours 245 152 66 (−7 +5 +21). So about a third of the extra blue is the shade fill, two thirds the fog's light. Sun-lit fog over sunlit ground matches (Bliss 169 66 17, ours 161 58 17). Our fog's sky-lit share is bluer: r:g:b 0.32 : 0.66 : 1. Bliss's (mfa − mfaz, which also takes out the land the fog hides) is 0.5 : 1 : 0.92.
  - **Next (mcap, queued):** the fog's sky light itself at dawn, Bliss's averageSkyCol / 30 (texel (1,37), tex4cap swatch 0) against our `bc_sky_read` (texel 5, debug 13's left swatch), at coast_morning and cathedral_dawn.
- **The dawn mist's blue is the dawn sky's own blue (mcap, 11-27; tex4cap against our debug 13, decoded swatches).** Hue r:g:b (the units differ by a constant):

  | dawn pose | fog's sky light: Bliss averageSkyCol / 30 | ours (texel 5) | land light: Bliss | ours |
  |---|---|---|---|---|
  | coast_morning (1000) | 0.80 : 1 : 1 | 0.54 : 0.80 : 1 | 1 : 0.86 : 0.80 | 0.93 : 0.86 : 1 |
  | cathedral_dawn (500) | 0.86 : 1 : 0.93 | 0.50 : 0.74 : 1 | 0.93 : 0.93 : 1 | 0.74 : 0.74 : 1 |

  - **Not the sampling.** Our nine looks are Bliss's (deferred.vsh:121-147 through sphereToCarte / cartToSphere: elevation y = 2v − 1 with a sin(πv) horizontal, which is `atm_mean_dir`'s cos(yπ/2); east-west by the sign of x). The two x = 0 looks' heading is ambiguous in Bliss (atan(−0, −0)); ours takes +z.
  - **The sky pixels say the same.** Linear screen r:g:b, Bliss / ours: cathedral top right 0.30 0.59 1 / 0.21 0.47 1, top middle 0.38 0.64 1 / 0.28 0.53 1, by the sun 0.91 0.93 1 / 0.83 0.85 1; coast_morning top 0.77 0.85 1 / 0.65 0.73 1. Noon matched (icap), and the mist's sun-lit share matches at dawn (mf2b). So it is the low sun's sky: less red and green in ours, and through the nine-look average it tints the fog's sky light and the land's.
  - **Next:** our `atm_march` against Bliss's sky at a low sun (its multiple scattering and the ground's share, method only), read at fixed looks on both sides.
- **The low sun's sky: the multiple scattering's background was 150x Bliss's (dk / am, 11-27; fix in this commit, pin `base:look_atm_multi` 2983e65b8).**
  - **The cause.** Bliss lights its multiple scattering with averageSkyCol x 2000 (deferred.fsh:260), and its averageSkyCol is 1.5 x the stored sky (raw / 4000) / 150 (deferred.vsh:145): 0.005 x the raw average. Ours took 0.75, the / 150 left out (`land_ambient`'s 12.3 leaves it out the same way: still open, below). An offline port of our march at a 5° sun gives the nine-look average 0.47 : 0.70 : 1 at 0.75 and 0.81 : 1 : 0.96 at 0.005: mcap's ours and Bliss's.
  - **dk** (fixed looks, fog off, exposure 0.036, 1000 and 500, 4 headings x pitch 15/45/89): brightness within 2-3 % at every look, ours bluer at all of them (r -0.07, g -0.09 against blue; straight up 0.23 : 0.48 : 1 against 0.29 : 0.57 : 1). With 0.005 the drawn sky moves only a sixth of that (0.24 : 0.50 : 1) and 2-3 % darker: the drawn sky's own gap is mostly elsewhere (once-scattered light, or the two tone curves: these are screen values).
  - **am** (as made / 0.005, Bliss mfn and b1): land light coast_morning 0.93 : 0.86 : 1 -> 1 : 0.93 : 0.93 (Bliss 1 : 0.86 : 0.80), cathedral_dawn 0.74 : 0.74 : 1 -> 0.86 : 0.80 : 1 (Bliss 0.93 : 0.93 : 1), its level kept (capped); the fog's sky light (texel 5) 0.54 : 0.80 : 1 -> 0.63 : 0.86 : 1 and 180x lower. dE / SSIM coast_morning 13.6 / 0.779 -> 12.4 / 0.768 (mean blue 121 -> 104, Bliss 106), cathedral_dawn 12.1 / 0.877 -> 10.9 / 0.878 (blue 139 -> 135, Bliss 126). Sheets `am/sheet/*_am.png` opened full size: the mist in the shade golden as Bliss's where ours was blue-grey, the far mist at the cathedral warmer; no artefacts.
  - **With the clouds on it fails (clk2, 11-27; corrected A/B, the pin's range raised: Config::set clamps, clk's "old" ran at 4).** dE before -> 0.005: noon clouds 11.2 -> 14.1 (blue 200 -> 184, Bliss 207), dawn west clouds 23.3 -> 27.7 (shade dark tan, Bliss cream), coast_morning 14.0 -> 15.7, cathedral_dawn 22.8 -> 20.0. Our cloud lighting is Bliss's term for term (bc_lighting = DoCloudLighting, phases, scatter, distant, the sky's hour factor), so an input is short: **ccap** (tex4cap2, decode checked on swatches 1, 2^-10, 2^-20: exact) puts Bliss's clouds' sky light (1,37)/30 at 0.14-0.31 of their sun (6,37)/80 (a lower bound: the sun swatch saturated at 16; ccap3 / 4096 queued), ours 0.03-0.04 at 0.75, 0.0002 at 0.005. Its levels are far above what my reading of its code gives (sky ~3, land ~7): the reading of its units is wrong somewhere; measured numbers rule.
  - **Own rows (Manager, 11-28, clk3 dawn-west sheet):** (1) **the dome away from a low sun**: deeper, darker blue than Bliss's pale milky blue (dk, clouds off, fixed exposure: west at 1000, pitch 15/45, ours 0.18 : 0.46 : 1 / 0.14 : 0.41 : 1 against 0.25 : 0.56 : 1 / 0.21 : 0.51 : 1, the same brightness; the 0.005 average moved it a sixth of the way). Not the clouds' or fog's sky light (that feeds only `bc_clouds` / the fog march): the once-scattered sky, or the two tone curves (screen values); to be split with a linear readout of both domes. (2) **the clouds' warm cream** across the whole cloud in Bliss, ours white with grey shade: with the clouds' sky light fix below, then judged again.
  - **gs (11-28, stopgap build, pin `base:look_ground_sky`):** ccap3 (exact, sun / 4096): Bliss's clouds' sky / sun 0.075 noon, 0.059 dawn west and coast_morning, 0.045 cathedral_dawn; ours (stopgap) 0.049 / 0.039: x1.52 short. But x1.8 is worse at 3 of 4 (coast_morning 13.8 -> 15.0, cathedral 21.7 -> 22.1, dawn west 22.6 -> 22.8, noon 11.3 -> 10.8): our clouds' sky light is blue (0.54 : 0.74 : 1 at noon and dawn) where Bliss's is 0.63 : 0.86 : 1 noon, 0.80 : 1 : 1 dawn, so more of it adds blue. The dome does not move with it (0.15 : 0.42 : 1 at both; Bliss 0.21 : 0.51 : 1). Its blue is the clear sky's average's (the nine looks drawn at the stopgap's 0.75): the dome row is upstream of the clouds' hue. The march's constants all match Bliss's (Rayleigh, Mie, ozone, scale heights, blackbody(4300) = 1 : 0.668 : 0.426 linear). The contradiction left: Bliss's dawn average hue says a small multi factor (0.005), its straight-down level (all multi) a large one. **Next: tex4cap4**, Bliss's sky map raw (the straight-down texel and the nine average looks): its effective factor from its own numbers.
  - **ccap4 (11-28, tex4cap4: Bliss's sky map raw) settles the contradiction.** Texel (1,37) is skyGroundCol itself (not / 150). Straight down / the nine looks' mean: 0.57 coast_morning, 0.56 dawn west, 0.41 cathedral_dawn, 0.74 noon; the mean is warm at dawn (0.8 : 1 : 0.93) and the down sky takes its hue (0.8 : 1 : 1 dawn, 0.63 : 0.86 : 1 noon). So Bliss acts as 0.005 for its looks and about 0.75 for straight down: one sky, two lights.
  - **Variant C (9ba1a113f; replaces the stopgap):** the looks at 0.005 x their mean (`atm_background`), straight down at 0.75 x it (`ATM_DOWN_K` 150), so the dome and texel 5's clear looks are no longer drawn at 0.75. vc (dE, before / B / C): coast_morning 14.0 / 13.8 / 13.7, cathedral_dawn 22.8 / 21.7 / **19.6**, noon clouds 11.2 / 11.3 / **12.7 (worse)**, dawn west 23.3 / 22.6 / 22.5 (SSIM .563 -> .545), coast_morning clouds off 13.6 / 13.1 / **12.1**. The clouds' sky / sun 0.043 noon, 0.034 dawn against Bliss 0.075 / 0.059 (x1.75 short), hue 0.63 : 0.86 : 1 (Bliss dawn 0.8 : 1 : 1). The dome barely moves (west p45 0.16 : 0.42 : 1 against Bliss 0.21 : 0.51 : 1): the dome row stays its own. Sheets: noon C's open sky upper right greyer than before (where noon loses). gs2 (ground_sky x1.75 on C) queued.
  - **as (11-28, 133cccf4a): the sky's average in Bliss's 10 steps (4 toward the sun).** Ours marched its nine looks in 4 (2): offline (steps.py) that gives 0.75 : 1 : 1.15 at a 15° sun, 10 (4) 0.82 : 1 : 0.93, Bliss measured 0.80 : 1 : 0.93 (its map: deferred.fsh calculateAtmosphere(.., 10, ..), jSteps 4; its jittered start overshoots offline, so the mid-step sample is kept). The sky straight down is grey x the average (opaque: 13 km under the ground), so the clouds' and fog's sky light took the blue: texel 5 at dawn 0.63 : 0.86 : 1 -> **0.80 : 1 : 1 (Bliss 0.80 : 1 : 1)**. dE (C / 10-4 / 10-4 x1.75 ground_sky): coast_morning 13.7 / 14.0 / 13.9, cathedral_dawn 19.9 / **18.1** / 18.3, noon 12.7 / 12.8 / 12.3, dawn west 22.6 / 22.9 / 22.1, coast_morning clouds off 12.1 / **11.3** / 11.9. By eye (as/sheet): the clouds now Bliss's cream with tan shade (the cream row closes with it); the dome unmoved, still deep blue (its own row: the average already matches Bliss's, so what is left is over the sky, Bliss's haze on its map, or the curve). x1.75 (ccap3's level gap) mixed: kept open, not made. Planet radius (Bliss 6731 km, a typo for 6371) changes nothing offline (radius.py).
  - **The hard edge round the noon sun (Manager's clouds list): not our Bliss layers.** Debug 12 at n-noon (as): the altostratus's opacity is soft and under 0.1 there, the cumulus none; the edge is in another layer. Next: pin `base:look_cirrus_off` and Weft's own slab at the same look.
  - **Patches, not whole frames (Manager, 11-28: the views show different clouds).** `skypatch.py` splits each image's sky into clear (b > r + 0.04 in sRGB) and cloud, per height band, each side on its own. as (10-4) against clk, linear r:g:b and Y. **Clear dome**: noon the hue matches (0.64 : 0.80 : 1 against 0.65 : 0.80 : 1), ours 0.67-0.82 x as bright; dawn west ours about 2x darker and bluer (top band 0.35 : 0.65 : 1 Y 0.13 against 0.74 : 0.90 : 1 Y 0.32; horizon band 0.62 : 0.85 : 1 Y 0.34 against 0.68 : 0.91 : 1 Y 0.45). **Clouds**: brightness close (dawn west 0.53-0.58 against 0.55-0.60), ours a little redder (r/b 1.5-1.6 against 1.3-1.4; noon 1.2 against 1.1). **Cover** differs both ways (noon ours 0.54-0.62 against 0.16-0.43, dawn west top 0.20 against 1.00, cathedral_dawn sky 0.6 against 1.0): the same cover constants, a different sample of the noise (Bliss drifts by worldTime + day x 24000, cs1): its own row, judged over many skies as cs1 did, not per view.
  - **The dome alone matches; what lies over it does not.** dk (clouds off, morning fog 0, both sides) west p45: Bliss 0.21 : 0.52 : 1 Y 0.345, ours 0.17 : 0.46 : 1 Y 0.305 (as made 10-4: 0.17 : 0.46 : 1 Y 0.305): Bliss's bare dome is as deep a blue. Its pale milky clear sky at dawn west comes with its clouds and fog on: the altostratus sheet, the morning fog over the sky, or the haze. **ds** (chain_eq) splits it: Bliss with morning fog 0 / CloudLayer2 off / Haze 0, ours made / fog off / clouds off, at dawn west and cathedral_dawn.
  - **ds (11-28): the clear sky between the clouds, not the dome.** Dawn west clear-sky patches by height band (top / middle / low), Y and r:g:b: Bliss as made 0.32 / 0.36 / 0.45 (0.74 : 0.90 : 1 at the top); morning fog 0 the same to 0.001; altostratus off 0.30 / 0.34 / 0.45 (a little bluer, 0.67 : 0.86 : 1, still pale); haze 0 0.30 / 0.34 / 0.43. Ours as made 0.13 / 0.22 / 0.34, fog off the same, clouds off 0.29 / 0.33 / 0.36 (0.18 : 0.45 : 1). So in both, turning the clouds on veils the gaps (deep blue -> paler); Bliss's veil keeps the gaps' brightness, ours halves it. Ours on / off per pixel in the gaps: blue 0.31-0.57, red 0.63-1.5: about 0.27 grey kept at the top band plus a little cream light. The clouds' sky light x1.75 does not touch it (0.126 -> 0.128). **vl** (chain_er): which layer casts it, ours per layer and debug 12, Bliss with each cumulus layer off.
  - **vl (11-28): the pale sky is Bliss's lower layer seen from beneath; ours has none overhead** (vl/vl_sheet.png). Dawn west, camera at y 200 under the 250-350 layer. Bliss CloudLayer0 off: the same upper clouds stay but go white-lavender, and the sky turns bright blue (Y 0.42-0.45, 0.52-0.58 : 0.65 : 1). CloudLayer1 off: a thin streaked cream veil across the whole sky, pale (Y 0.25-0.38, 0.46-0.59 : 0.75-0.84 : 1). So its milky sky and its clouds' cream both come from layer 0 drawn thin everywhere above the eye. Ours: look_cloud_l0 off changes nothing (layer 0 is drawn only near the horizon, debug 12); upper off leaves no cloud but the sky stays slate (Y 0.13 against 0.29 with clouds off). With clouds on the air's haze is cut at the cloud plane on both sides (Bliss's cloudPlaneCutoff, our `look_air_sky`); Bliss fills that with layer 0's veil, ours with nothing. **The dome row is our layer 0 missing overhead**: its cover from our fitted noises (`bc_r` 117, `bc_b` 912) against Bliss's noisetex is next (its share of thin positive cover above the eye).
  - **l0s / hz (11-28): our bare dome is the gap, not a darkening cloud pass.** l0s (layer 0 alone, haze cut at the plane on both sides): Bliss's clear sky Y 0.27-0.30, ours 0.16-0.17. hz takes the haze away on both sides (Haze_amount 0 against `look_air_haze` 0.0001, chain_et), dawn west top / middle / low: Bliss clouds off 0.218 / 0.263 / 0.338, layer 0 alone 0.236 / 0.290 / 0.364; ours clouds off 0.105 / 0.133 / 0.191 and layer 0 alone the same to the third place. So our cloud pass darkens nothing where it draws nothing; our sky without haze is 1.8-2.1x darker on the screen at Bliss's hue, and our haze, uncut, makes up for it (0.105 -> 0.289 at the top: dk's match was two errors cancelling).
  - **mb (11-28): the cause, Bliss's march as its code runs it** (8e8f53bb3, `base:look_atm_bliss`). Our sky marched as an integrator should; Bliss's own differs in four ways (ROBOBO_sky.glsl, deferred.fsh/.vsh, method only): (1) each of its 10 steps takes the air at the step's start + 0.34 x blue noise, not its middle, so the first step counts ground air over a tenth of the path; (2) the ray toward the sun runs along sun x 0.5 + 0.1 unnormalized; (3) its sky map's texels march along cartToSphere's non-unit looks (0.87 long at 30°); (4) the light scattered more than once is lit by averageSkyCol x 2000 = 0.75 x the raw average for every look (our 0.005 was a fit to its average's hue on our midpoint march). Its sky map's average measured (ccap4 texel 1) is 1.46x our port's at the same hue; the literal port (bmarch.py) gives 0.81 : 1 : 0.93 against its 0.80 : 1 : 0.93 at 0.9x the level, and lifts our dawn west dome 1.98 / 1.94 / 1.71x at 50 / 30 / 10° up, where Bliss's on-screen lead was 2.07 / 1.98 / 1.77x. Also its sunColor (25 steps, noise 0: the step's start): the land's sun 0.94 : 0.90 : 0.79 of ours at dawn (`base:look_land_sun_at`). Run mb (chain_eu): dawn west haze 0 pair and the four views, new / old / old land sun.
    **Result (mb, 11-28, mb/mb_dawnwest_sheet.png): the bare dome matches.** Dawn west haze 0 clouds off, clear sky: Bliss Y 0.228 0.44 : 0.79 : 1, ours 0.234 0.42 : 0.77 : 1 (old 0.111 0.37 : 0.70 : 1); the old march's dark brown band at the horizon is gone. Whole-frame dE (SSIM) old -> new: coast_morning 14.2 -> 13.6, cathedral_dawn 17.7 -> 16.2, noon 13.2 (0.692) -> 9.1 (0.733), dawn west 23.1 (0.550) -> 18.6 (0.609), coast_morning clouds off 10.8 -> 10.8. Land sun at step starts against middles: 13.6 / 16.2 / 9.1 / 18.6 against 13.9 / 16.7 / 9.0 / 18.6: kept. Left with clouds on: cover (Bliss's lower layer at dawn west draws many thin streaks where ours draws few) and Bliss's paler, creamier sky over its clouds: the cover row and the veil next.
  - **fb (11-28): cover, the noise's shape** (272283fd3, `base:look_cloud_fbm`). The altostratus field's statistics already matched (alto.py over Bliss's texture read locally against our port: 0.31 / 0.32 of the plane over 0.01, the same mean and percentiles), but its picture did not: Bliss's texture holds detail down to a texel, our one-octave value noise is smooth inside its cell, so our sheets and cumulus came out as round blobs where Bliss's break into streaks and wisps. `bc_bf`: 4 octaves at 0.5 from 1.2x the cell fit the B channel's spectrum by octave band (0.031 0.134 0.336 0.359 0.106 0.027 against 0.027 0.126 0.370 0.355 0.092 0.024); the R channel is narrower and stays one octave. Used for the clouds' B reads only (layer 0's large, layer 1, the altostratus), not the caustics. A/B (fb, fractal / one octave): coast_morning 13.6 / 13.6, cathedral_dawn 13.6 / 16.1, noon 6.9 (0.765) / 9.1 (0.733), dawn west 19.2 (0.690) / 18.5 (0.611). cs3f, the 24 noon skies against cs3 Bliss (cloudstats.py, Bliss / ours): cover 0.40 / 0.39 (cs3 ours 11-27 0.60), patch size 1.71 / 2.34 (3.84), patches 33 / 23 (21), brightness sd 24.7 / 26.5 (32.4). fb/fb_sheet.png. Left by eye: Bliss's denser field of faint wisps (dawn west's lower-layer shot, round the noon sun): al (chain_ew) puts the altostratus alone on both sides, haze 0. Slot 93 was `look_atm_steps` (10 / 4 kept). Noted for later (Manager): the land under the haze in hz row 1 is a brighter, more saturated green in ours.
  - **Interim (stopgap, Manager 11-28): variant B** (clk3): the average at 0.005, the drawn and down sky at the old 0.75 (`ATM_BG_STOPGAP`). Never worse than as made, a little better: coast_morning 14.0 -> 13.8, cathedral_dawn 22.8 -> 21.7, noon 11.2 -> 11.3, dawn west 23.3 -> 22.6; clouds off 13.6 -> 13.1, 12.1 -> 11.6. The golden mist of 0.005 is not kept (it came from the fog's tiny sky light). Next: the clouds' sky light to Bliss's ratio, then the fog's, then one scale.
  - **Open:** (a) the clouds' sky light (the sky straight down, `bc_ground_sky`) fell about 180x with it, and compare mode had the clouds off: check with the clouds next. (b) `land_ambient`'s 12.3 (x150 too) keeps the land's sky light at its 2.5 cap where Bliss's likely isn't: a level gap to measure. (c) The drawn sky's remaining blue at dawn (dk).
  - **al / alc / ed (11-28): the altostratus, the noon sun, cloud edges** (272283fd3, measuring only). **Altostratus**: alone on both sides (layers 0 and 1 off, haze 0) over the 24 cs3 noon skies, Bliss's covers much of the sky in wisps, ours hardly shows: cloudstats cover 0.45 / 0.26 (ours with no sheet sits at about 0.25). Not where it was sampled: the definitions match Bliss's code line by line (coverage 0.4 from CloudLayer2_coverage with Daily_Weather off, density 0.1, height 2000, step 5 / |y|, one sample, DoCloudLighting, sun x (1 + 3 rain)), and offline (altoview.py, its texture read locally) both fields give the same expected opacity over these views, 0.027 / 0.032 mean over 150 random spots, 0.03-0.07 at the run's spots. But that is too thin for what Bliss shows, and its offline opacity map at the shot's spot and wind (cloud_movement 250, day 0) does not line up with its wisps, so something in Bliss's sheet is not in my reading. alc2 (chain_ey) measures it: ours at spot b as alc, clouds off and debug 12 (the opacity), Bliss there with clouds off, so each side's sheet is its shot less its clear sky. alc/sheet/alc_sheet.png. **The noon sun**: ours is Bliss's drawSun already (OPT_SUN_DISC: the same 1.8-3.2 x 0.0093 rad limb, x 0.62). Bliss's large glow is its altostratus crossing the sun, lit by the forward lobe (phaseg 0.85 + 0.75 there about 20x the light, against 0.09x at 90 degrees): in al's and alc's noon shots the glow sits exactly where its sheet does. It comes with the sheet. **Cloud edges**: not resolution: ed's cloud_res 1 against 2 differs by 1 / 255 on average (the 5-tap gather still spans a texel each way at full size). Our cumulus code matches Bliss's (cloudCov, cloudVol's LoD-1 erosion, fbmAmount 0.5), and its erosion noise (R and G channels) is smooth: half-correlation 18 texels, 0.045 / 0.014 / 0.001 of the variance in the 8 / 4 / 2 texel bands, so one octave is right there. At 1:1 (ed/edge_pair.png, ccap4 Bliss noon against ed ours) Bliss's outlines break into small lobes and cloudlets, ours are smooth with a fine checker grain along the edge. Still open. Also seen: a faint regular grid about 16 px across in the bright sky round our sun (ed/grid_zoom.png), already there in clk3 (11-27), not from the march change.
  - **alc2 / alc3 (11-28): why our altostratus hardly shows, split in two** (68789beb1: debug views 20 / 21, the sheet's density x 10 / its light x 4, measuring). Each side's sheet is its shot less the same view with clouds off (spot b, 8 yaws). Bliss's adds warm sunlight, +34 / +15 / +4 over 26-32 % of the sky in views 10-12, nearly nothing in 14-16 (its large field is patchy too). Ours adds the same warm tint per unit (+27 / +11 / +3) but over 0-1 % of the sky; x 10 density or x 4 light gives isolated patches, still no veil. Fitting each side's offline opacity map (fitm.py, their noises read locally / our port) to its measured sheet over the wind offset: Bliss correlation 0.69 at m -575 (so the reading of its code holds), ours 0.59 at m 20700. With the offset fitted: (1) **where the field sits**: at spot b Bliss's sheet has opacity 0.033 on average, 21 % of the sky over 0.05; ours 0.005, 2 %. Over 150 random spots the two fields average the same (0.027 / 0.032), so this is our camera sitting in a thin part of our field, not a defect; the alc 24-sky cover (0.45 / 0.26) is that placement. (2) **the light**: Bliss adds 144 (red, 8 bit) per unit opacity, ours 95 (0.66), partly exposure (its sky 1.15x brighter in the shot), the rest matching ccap3's clouds' sky light at 0.69 of Bliss's. alc4 (chain_fa) tries `base:look_ground_sky` 1.44 at spot b. Ruled out on the way: premultiplied alpha in the noise texture (its A is uniform 0-1; premultiplied it turns the sheet to white-noise grain, nothing like Bliss's). Sheets: alc2/sheet, alc3/sheet.
  - **alc4 / gs3 (11-28): the clouds' sky light x 1.44, not taken** (`base:look_ground_sky`, measuring pin). At spot b it lifts our altostratus's light per unit opacity 95 -> 112 (Bliss 144, about 125 at our exposure). Over the 4 views against ccap4 Bliss (dE (SSIM), as made / x 1.44): dawn west 19.4 (0.682) / 19.6 (0.670), coast_morning 13.8 (0.729) / 14.1 (0.724), cathedral_dawn 13.9 (0.740) / 13.9 (0.735), noon 7.2 (0.758) / 7.2 (0.752): a shade worse everywhere, since the cumulus take the lift too. The sheet's remaining light gap is not the shared sky light; left open with the cloud edges.
  - **lc (11-28): the low cumulus's lobes and cloudlets: its large field, offline first** (60e457fff, `base:look_cloud_fbm` 3, measuring). Our layer 0 is Bliss's cloudCov / cloudVol line by line, so the gap is the noise. Term swaps over Bliss's texture (read locally, scratchpad cumswap.py / cumswap2.py, y 290): our large field (`bc_bf` at 912) is what gives fewer, bigger patches. Bliss's small field and erosion with our large give 0.033 cover and size 10.0 against Bliss's 0.022 and 6.8. Our small field or our erosion in Bliss's leave it as is. Its scale is right (autocorrelation by lag the same as the texture's B at /5000 within 0.03) and so is its sd. Its low tail is wrong: p1 / p2 / p5 0.096 / 0.133 / 0.196 against 0.102 / 0.149 / 0.216, and the cumulus grows where the large field is low (|2 large - 1.2|). Over six 4 km windows: Bliss 0.017 cover in patches of 4.5 cells; ours at spread 0.874 gives 0.029 in 5.5, at 0.82 0.024 in 4.8, at 0.74 0.017 in 4.5. Pin 3 sets 0.74 for layer 0's large field only (the altostratus keeps 0.874, its cover fitted there). A fractal small field leaves the edges' perimeter / area where it was (cumrag.py). **Result (chain_fd, lc/sheet): not taken.** dE (SSIM) against ccap4, as made -> pin 3: dawn west 19.4 (0.683) -> 18.8 (0.598), coast 13.8 (0.729) -> 13.9 (0.737), cathedral 13.8 (0.738) -> 16.4 (0.732), noon 7.2 (0.758) -> 9.3 (0.726). A new field moves every cloud, so a per-pixel score mostly measures where they land (at noon pin 3 put a cloud's soft sheet over the sun; at cathedral it opened the sky where Bliss is overcast). The fit should be judged by cover statistics over the 24 cs3 skies, not the 4 views. Edge width at noon 11.4 -> 10.2 px (Bliss 9.0); cathedral 4.0 -> 3.9 (4.2). Full size (noon_edge_crop.png): Bliss's edges are cauliflower, small lobes and many cloudlets; ours are smooth round rims, with a 2 px checker along them (noon_res_x4.png). cloud_res 1 only weakens the checker (grain 0.39 -> 0.29), so its source is mostly the march's dither: ours shifts IGN in place each frame, Bliss holds a spatial noise still and moves its value by frame/phi, with R2 for the light taps. lg tests that (8858ac8f7, `base:look_debug` 22 / 23).
- **Lead (Manager 11-28, after the cloud edges): shade colour.** material-maps saw sun-lit ground's shade filled with a strongly saturated cyan sky light; the player's shadow on sand reads deep teal (images/material-maps/2026-11-28/mm18c_sheet.png). Compare our shade against Bliss's at the same hour and spot. material-maps' seam-fix branch adds a minimum softness for thin sun-shadow slivers in the pack's shadow code, a small merge with look.wgsl.
- **Artefact rows from the content sheet** (Manager, 11-28, audit/gs_vs_ccap4_content.png full size). Each one is its own row, ahead of tuning:
  - **n-noon: pale disc around the sun.** Ours has a big pale haze blob around the sun with a visible edge (top right of the
    disc), plus the faint grid. Bliss's glow fades out smoothly. Artefact: find which pass draws it (sun glow, bloomy fog,
    cloud trace near the sun), with debug views before any change.
    - Measured (11-28, from shots already taken; rf/notes/ours_noon_stretch.png): **the grid** is a screen lattice of exactly
      15.00 px (128 x 72 cells on the 1920 x 1080 shot, the same period at every height, so not the clouds' world noise), thin
      bright lines 1-2 px wide at x = 7-8 and y = 6-7 mod 15. It is in every noon shot of ours since as (lag-15 correlation
      0.9-0.97) and none of Bliss's (0.06). It stays with bloom off (es), mist off (es), `core:cloud_res` 1 (ed), the march
      dither swapped for IGN or a white hash (lg 22/23), and with the altostratus alone (al, weaker). It goes with the soft
      clouds off (mb noclouds) and in debug view 12 (the layers' opacity in place of their light), so it is in the clouds'
      **light**, not their cover. No 128-wide or 15-px screen target found in the pack or engine yet (the froxels are 8 / 4 px,
      bloom mips 120 wide, the sky view and sky map are direction panoramas). Next: one debug run, clouds on at noon, each
      layer alone with its light split (sun / sky / bounce), to find the term carrying it.
    - **nd (11-28, build 3bf596132): corrected.** The lattice has the same strength (15 px fold amplitude 1.06-1.15) in every
      shot: as made, clouds lit by the sun alone (24) or the sky alone (25), the altostratus hidden (27), each cumulus layer alone.
      So it is not in the clouds' light: debug 12 had also turned the fog off (`fs_pre_taa` skips it in views 7, 11, 12). The cause is
      bliss_source_diff.md row 1: `one_fog`, `fog_through_banks` and `shadow_pcss` dither by IGN of a virtual 2048 x 1152 pixel,
      which skips a cell every 15 px on 1920 x 1080 (x = 7-8 mod 15, the measured phase). Fix: `base:look_fog_px` (be625b737;
      1 the world's own pixel, as Bliss's; 2 as before), A/B fx queued after rf (pre-merge build + the setting, a4ccc0c18).
    - **The disc's edge**, a lead in code: `soft_pixel` (sky.wgsl) discards where the clouds' cover is under 0.004. Faint
      haze lit by Mie's forward lobe beside the sun is bright enough that cutting it at a cover step can show as a ring.
      Check in the same run (the cut at 0.0005).
      nd: the cut at 0.0005 (26) changes nothing round the sun beyond the frame's dither (1.5 levels, as elsewhere), only faint halos
      round small cloudlets, and this pose's sun has a smooth profile (no edge). Row 2 of bliss_source_diff (the fog's span switching
      from the cloud's depth to 4096 at the same line, f16 transmittance) is the next lead, after row 1.
      Row 2 built (5de96df04; pre-merge c34771d65 at slots 97/98): the trace stores opacity (f16 keeps 1e-5);
      `base:look_cloud_cut` 1 Bliss (no 0.4 % cut) / 2 as made; `base:look_fog_cloud_span` 1 Bliss (the pre-TAA fog marched
      past a cloud pixel to the land or the sky's 1500) / 2 as made (to the cloud). A/B r2 (noon: made / cut 1 / cut 1 + span 1)
      queued after fx (chain_fs).
    - **Row 3, sunlit slate's cyan (built 0a164102d; pre-merge 042170586 at slot 99):** `base:mat_sky_bliss` 1 Bliss (a texel
      mirrors the sky only where F0 (1 - 1.3 r) > 0.01, the sky map at the mirror direction, gate (L - 0.8) x 7, replacing the
      diffuse by F0 + (1 - F0) Fresnel) / 2 as made (every texel added >= 15 % x Fresnel of the zenith's blue). A/B in the same
      r2 run: mm26a's slate wall at 10:00, soft clouds on.
    - **fx (row 1's A/B) void:** the pre-merge engine passed only 96 pack options ("97 options, only the first 96 reach the
      shaders"), so slot 96 read missing in both shots (pairs differ by ~1 level, frame noise). The pre-merge branch now carries
      the engine part of 2121cc404 (848f2e9ef, 192 options); rows 1-3 rerun in one launch (fr2, chain_ft). Every run's proof
      now greps "only the first".
    - **fr2 (11-28, pre-merge 848f2e9ef, no "only the first"; fr2/ours, sheets in fr2/sheets):**
      - Row 1 **closed**: noon's 15 px fold amplitude (sky, top third) 0.313 as made → 0.006 with `look_fog_px` 1; lag-15
        correlation 0.05 → −0.17 (no lattice). Coast morning shows none either way (0.06 / 0.05).
      - Row 2 **closed**: a x8 high-pass round the sun (row2_sun_highpass_x8.png) shows, as made, small hard-edged faint cloud
        cut-outs beside the disc; the Bliss cut turns them into soft faint cloud, cut + span leaves none. Edge energy 1.60 → 1.33
        → 1.18. The bright ring at the disc itself is the same in all three: it is the sun's own disc and bloom (the noon sun row).
      - Row 3: Bliss's sky reflection makes the wall's mid-tones 1-3 levels bluer (mean +1.5 +2.3 +2.8), not less; neither
        shot shows a cyan cast at this pose. Bliss's method kept as the default; no Bliss shot of this wall exists to score it
        against, so it stays open until a Bliss slate pair (rf3 or later).
      - Not in fr2: the slate script's `base:pom_test` fill is unknown on this build (one strip of wall missing, no effect).
      - **sl (11-28, the Bliss slate pair; sl/sheets/sl_pair.png, posted):** chain_gi. Bliss half: stock v2.1.2, clk_settings,
        demo_world_gen3, test-only resource pack `respack_slate/slate_test.zip` (our slate_tiles texture, _n and _s on
        deepslate_tiles; Bliss loaded it: "Reloading ResourceManager: vanilla, file/slate_test.zip"); `bliss_run.sh` RESPACK
        put options.txt back and deleted the zip (checked after: resourcePacks:[]). The same wall at the same blocks, 10:00, day 0,
        two views (mm26a's, ours look 20 -35 = MC 160 35; square on). **No cyan on either side**, with Bliss's rule (1) or as
        made (2). Slate mean rgb (view b, the same pixels): Bliss 109 94 72, ours 1: 135 126 105, 2: 134 123 102; blue
        minus red -37 / -30 / -32; darkest 20 % 48 38 26 / 67 62 53. Most of that is the whole frame (far land 1.25x
        Bliss's, the slate 1.33x), not the slate. **Row 3 proposed closed** (Bliss's rule stays the default). Two things it
        shows: (a) Bliss's bevel tops catch sharp sun glints (view a's bright lines; its GGX sun lobe x Sun_specular_Strength
        10, specular.glsl:294-295) where ours are evenly lit: a sun-specular row; (b) at 10:00 our frame is about 1.3x
        Bliss's at the same fixed exposure 0.036. Content not matched in this pair: floor, iron and ice are our own textures
        (`/tk fill base:*` doesn't take the mc package's), vanilla in Bliss; only the slate is the same on both sides.
    - **rf sheets (11-28, valid: iris.properties enableShaders=true; rf/sheets, sent to Ronald).** The Manager's rows from them:
      - **Water shadow (coast), ahead of any mist tuning:** our near water has a hard-edged dark shadow (about x 1300-1550,
        y 650-1000); Bliss keeps the water under even haze. Debug run cw queued after fr2 (chain_fu): views 0/7/1/3/4/5, to tell a
        surface shadow from the fog's.
        cw (11-28, 848f2e9ef): inconclusive. The water's pixels skip the debug views (world.wgsl's debug returns are on the
        land's path; the patch reads the same 66-70 grey in views 0, 1 and 7), so they can't split the patch. The land views
        do show the low 7:00 sun ahead casting the wooded hill's long shadow toward the camera. cw2 (chain_fy, after hl) splits
        the water's own parts in one launch: as made / screen reflections off / shadows off / Bliss mirror / both off.
        **cw2 (11-28, 747e7d9c7; cw2/sheets, posted): closed, it follows the mist.** Only shadows off removes the patch
        (reflections off and Bliss's mirror leave it as is): it is the wooded hill's sun shadow on the water at 7:00. In
        Bliss's shot that water lies under a mist bank. Mean rgb over the patch (x 1300-1550, y 700-950): Bliss 128 112 92,
        ours with Bliss's noise (rf2 _bn) 135 120 99, ours with our own noise 78 74 63, shadows off 87 86 73. With the mist
        where Bliss's is, the water matches; nothing of the water's own to fix.
      - **Far land is not like for like (dawn, cathedral):** both draw 16 chunks near (Bliss options.txt renderDistance:16, ours
        --view 16); past that Bliss draws DH at 256 chunks (DistantHorizons.toml lodChunkRenderDistanceRadius = 256) of the real
        world, ours our LOD (coarse block steps on the pre-merge build; on the merged branch the pack's far tiles aren't drawn yet).
        Noted on both sheets. Tune mist and haze on near land only until lod-ab's far tiles are in.
      - **Noon sun:** ours a crisp disc and wide halo, Bliss's softer inside cloud. Check disc size and bloom alone once the clouds
        match (after rows 2 and 4a).
    - **rf2 (11-28, built 2b26ff5a1 = eef36e6 + notes (deploy-42.log); "bliss noise: E:" logged, no options dropped; rf2/sheets, posted):**
      each sheet Bliss | _new / _made | _bn / _fbm2.
      - **Cloud placement and cover: the noise texture, nothing else.** With Bliss's noises.png (`_bn`, test only) and
        section 5's clock, all four views put the cumulus, the wisps and the altostratus where Bliss's are: noon's sun sits in
        the same cloud with the same streak at its left, dawn west has Bliss's two big masses, cathedral Bliss's overcast
        sheet over the tower. The coast's mist banks follow too, and with them most of the hard dark patch on the near water
        (the water-shadow row): it softens toward Bliss's even haze. Sky share not blue (b - r < 35, a rough cover):
        dawn west Bliss 0.91, _bn 0.92, _new 0.26, _made 0.29, _fbm2 0.35; noon Bliss 0.75, _bn 0.77, _new 0.62, _fbm2 0.84
        (its blur mass); cathedral saturates (haze). Our procedural noise puts less cloud in other places; the clock alone
        doesn't fix it.
      - **look_cloud_fbm stays 1 (Bliss's method).** `_fbm2` is no closer to Bliss in any view; at noon it grows a large
        soft blurry mass over the left half (lod-ab's low mass), so 2 stays a test pin.
      - Next: our own noise to Bliss's statistics. noises.png can't ship (all rights reserved), and placement only matters
        for A/B work, which `--bliss-noise` covers. What players see is its statistics: per channel histogram and spectrum at
        the scales the clouds and fog sample. Measure those locally and tune bc_bfk / bc_bf / bc_r (and the fog's
        density noise) to them; asked the Manager whether that measurement is fine under the licence rules.
      - **Manager's targets (11-28):** (1) the shipped noise is judged by its distribution over many skies (cs3's 24 and
        random spots), never per view; (2) every per-view sheet for Ronald uses `_bn` (Bliss's noise, test only) as ours, like
        the MC textures, with one line under it saying so: the sheets judge light, colour, haze and effects, not where clouds
        fall; (3) one ours-only set of skies with our own noise at four times, to read like Bliss's skies in general.
      - **Layer 0's cover (5f5dedb87):** over 150 random 4 km windows at y 290 (cover20.py, Bliss's texture read locally;
        test tooling in tester-tools/bliss-parity with cumswap2.py and cumulus.py) Bliss's layer 0 covers 0.025 of the plane
        (p10 / 50 / 90 0.012 0.022 0.044, patches 5.6 cells), ours at spread 0.874 0.031 (0.012 0.028 0.051, 6.1). Spread
        0.81 gives 0.025 (0.009 0.022 0.041, 5.4), and at y 265 0.063 against Bliss's 0.063 (0.874: 0.074). The six windows
        behind lc's 0.74 had put Bliss's at 0.017. Default 0.81 for layer 0's large field; the altostratus keeps 0.874.
      - **Device lost, found and fixed (747e7d9c7):** hl and cw2 lost the 5090's device (nvlddmkm 153 at 19:05 and 19:38)
        2 s after the pack's shaders loaded; rf2, the only run with `--bliss-noise`, did not. `bc_alto` and the fog's shape
        read Bliss's noise through WGSL `select`, which evaluates both sides, so without the texture `bn_tex` indexed
        textures[0xffffffff]. Both are branches now, and `bn_tex` returns grey with no texture. Any build from eef36e6 to
        5f5dedb87 has it (never merged into dev). hl, sk and cw2 rerun on the fix (chain_gd; the lost runs kept as _lost).
      - **hl (11-28, 747e7d9c7, no device loss; hl/sheets, posted): lod-ab's low smudge.** Bliss's layer 0 sits at y
        250-350 as ours (settings.glsl:381, volumetricClouds.glsl:27-29; look.wgsl BC_L0 / BC_WIDTH), so a y-330 camera
        is inside it on both sides. At 8:00 Bliss draws white-grey wisps just below the camera and white cumulus, no bank.
        Ours with our own noise (`_new`) at this spot: white low wisps too, no smudge. With `look_cloud_fbm` 2, toward the
        sun (east), a large smooth olive-grey blob lies over the water: no grain at its edges, darker than any Bliss cloud
        there. That is lod-ab's smudge's look. hl2 (chain_gf) splits its light at that pose: debug 24 / 25 / 12. Also on
        the sheets: the far land differs (snowy ranges in ours where DH shows sea and islands; the known far-land row), and
        hard-edged terrace walls at our LOD's left (lod-ab's).
        lod-ab (11-28): both are the import's edge. demo_world_gen3 is generated only to about x -1104 on hl's row; past
        that our LOD draws our own worldgen. lod-ab is pregenerating a copy out to DH's square (x -4096..6144, z
        -5120..5120): MC world E:\stageA\lodab_mcserver3\world, our save E:\lod\crowns\run\saves\lod_g3full (copy into
        our tree's run\saves, run with REUSE). Built with biome-table: use it only on a build with biome-ids merged. Far-land
        rows (dawn, cathedral, hl) rerun on it once lod-ab says it's ready.
        Bliss half: only after lod-ab says ready, robocopy E:\stageA\lodab_mcserver3\world to E:\stageA\demo_world_gen3_full and
        point BLISS_WORLD there (a client writes to any world it opens; the pregen and import use that folder until then).
      - **hl2 (11-28, 747e7d9c7, chain_gf, no device loss; hl2/sheets/hl2_split.png, posted): the smudge is fbm 2's, sun-lit.**
        East pose, `look_cloud_fbm` 2, mean rgb over the blob (x 800-940, y 740-840 of 1920x1080): as is 171 170 168, sun
        alone (debug 24) 165 159 154, sky alone (debug 25) 133 155 175. Debug 12 puts it in layer 0 (red), part opaque: a
        thin smooth sheet just above the water, lit mostly by the sun, the water showing through it (hence its grey-olive).
        Its light is Bliss's method; its shape is fbm 2's density (no detail erosion, so no grain at the rims). The shipped
        `look_cloud_fbm` 1 draws none at this pose (hl `_new`). Closed for the shipped look: lod-ab's smudge came from an
        fbm-2 run. (Its 0 soarers were the spot's, not the command's: see ce.)
      - **sk (chain_gd, after hl's retry):** the shipped noise's skies, ours only, as cs3 ran it: cs3's 24 noon skies (for
        cloudstats against cs3 Bliss) and its 3 spots x 2 yaws at 500, 1000 and 12000.
        **Result (747e7d9c7, 42 shots, sk/sheets, posted):** cloudstats over cs3's 24 noon skies, Bliss / ours: cover
        0.40 / 0.37 (cs3f at 0.874: 0.39), patches 32.7 / 23.9 (22.7), size 1.71 / 2.23 % of the frame (2.34), luma sd
        24.7 / 26.7. The 0.81 spread moved size and count a little toward Bliss's; ours still draws fewer, larger clouds,
        the open cloud-edge row (Bliss's cauliflower lobes and cloudlets against our smooth rims). By eye at 6:30, 7:00 and
        18:00 the skies read like Bliss's in kind: scattered cumulus, wisps, warm low light, sun glow through thin cloud.
        Seen: a few large soft masses with round holes (the |2 large - 1.2| fold, in Bliss's formula too), softer than any
        Bliss cloud at full size.
      - **The sky's red-brown specks: our birds (content, not the look).** Full size (sk 1-cs3_a_000 at 323, 129) it is a
        soaring raptor, the animals mod's ambient soarers (`ambient.rs`: eagles / vultures as particles round the player;
        sk's log "soarers: 3"). Minecraft has none, so Bliss's shots never do. Comparison scripts now send
        `chat /ambient force` (nothing forced to fly) after the mob rule: hl2, rf2, hl, cw2, sk, fr2, cw. hl2 checks it
        works under spectator (`tell` skips spectators).
      - **Next row (Manager 11-28): cloud edges, lobes and cloudlets**, with a listed bug: round holes in large soft masses
        (sk 7:00 and 18:00 rows); Bliss's skies have none, so where its formula holds the same fold something else differs.
      - **ce (11-28, f186b74ae = dev bd486251e merged, chain_gg; ce/sheets): the cloud-edge row and the round holes.**
        **Holes, offline** (tester-tools/bliss-parity/holes.py, holes_round.py; Bliss's texture read locally, 150 random 4 km
        windows, enclosed clear areas of 4+ cells of 8 blocks): Bliss's fields hold as many as ours. Layer 0 at y 290 19.5 /
        19.4 per 10k cloud cells (y 265 20.3 / 20.5); layer 1's plane cover 318 / 300 holes of 100+ cells, roundness (4 pi A /
        P^2, grid-corrected) median 0.56 / 0.60, rim cover 4 cells out 0.042 / 0.039. So round holes are in Bliss's formula
        and texture too; whatever hides them in its skies is in the render. **In game** (ce/sheets/ce_hole.png): sk's 7:00
        spot c yaw 090 hole is layer 0's (opacity red; gone with layer 0 off, unchanged with layer 1 off).
        **Two run faults:** (1) `/ambient force` doesn't clear the birds under spectator: `tell()` skips spectators, so the
        forced nothing never lands once a script is in spectator (ce: 3 soarers). Scripts now switch to creative, force,
        wait 5 s (60 ticks), and go back to spectator (all *_ours.txt). (2) ce_bn ran `--bliss-noise` without
        `base:look_bliss_noise=1` on the compare lines, so it is a second copy of ours (identical but for birds: the render
        repeats). ce2 (chain_gh) reruns it with the noise on and `look_cloud_day` 1, so the noon rims pair 1:1 with cs3 Bliss.
        **ce2 (chain_gh, Bliss's noise on, birds 0; ce/sheets/ce2_pairs.png, ce2_rims_x1.png, posted).** It does not pair
        cloud for cloud with cs3 Bliss: cs3's Bliss ran on demo_world on another day (even spot b's terrain differs), so the
        clock puts its clouds elsewhere. In kind, though, the three read alike: at 1:1 Bliss's noon cumulus are soft puffs
        with some small lobes and cloudlets, and so are `_bn`'s and the shipped noise's (ce 17's has lobed rims and cloudlets).
        With le's edge widths (all within 1.5 px of Bliss's at Max raster), the "smooth rims against cauliflower" seen before
        was the half-size trace (`cloud_res` 2, before lg) and a few hand-picked views. **Proposed closed** (Manager's call):
        cloud edges match in kind at Max. The round holes are Bliss's too: its own fields have as many (offline above), sk's
        is layer 0 seen from below, and big ones are rare in both (layer 0 at y 290: 4 / 1 of 100+ cells over 150 windows).
        Not a bug against Bliss; keeping them is following Bliss. A plain-sky grain check (high-pass sd on cloudless
        patches): Bliss 1.29 / 1.33, ours 0.46 / 0.78, `_bn` 1.07, so no grain in ours to chase.
        **ce3, the same clouds at 1:1** (no new run: rf2's `_bn` pairs cloud for cloud with rf's stock Bliss, both at Max raster;
        ce/sheets/ce3_rims_pair_x1.png, posted): noon and dawn-west rims match lobe for lobe, cloudlets included. Our march,
        erosion and light draw Bliss's rims exactly, given its noise. What's left of the row is the shipped noise's
        statistics: sk's cs3 skies give fewer, larger clouds than Bliss's (patches 23.9 / 32.7, size 2.23 / 1.71 % of the
        frame). Next: an offline sweep of layer 0's patch count and size over 150 windows against Bliss's texture.
        **The shipped noise's counts, offline** (tester-tools/bliss-parity/patches.py, patches1.py, smalltune.py; Bliss's texture
        read locally as the measuring stick only, never shipped; 150 random 4 km windows, patches per window / mean size):
        layer 0 at y 290 Bliss 267 / 5.9, shipped 275 / 5.6; at y 265 447 / 8.8 against 402 / 10.1 (Bliss's small field
        swapped in: 448 / 9.1, so that term is the lever there; large or erosion swapped: no gain). Layer 1 at y 530 (32 m
        cells) 418 / 19.3 against 406 / 21.5, cover 0.129 / 0.140 (small and large each half). Our own small field swept
        (cell 117 / 100 / 85, spread 0.62 / 0.72, 1-2 octaves, 60 windows): two octaves at cell 100 give 446 / 9.6 at y 265
        but 312 / 5.4 at y 290 (Bliss 267 / 5.9). No variant fits both heights better than the shipped one, which is within
        about 10 % of Bliss everywhere. So sk's whole-sky gap (patches 23.9 / 32.7 over 24 skies) is mostly its 3 spots'
        placement, as alc2 found for the altostratus (its field averages 0.027 / 0.032 over 150 spots). Shipped noise kept.
    - **bliss-diff round 2 (sections 5-7), built 11-28:**
      - Section 5, cloud placement: `base:look_cloud_clock` 1 Bliss (drift = (time of day + (day mod 100) x 24000) / 6 from the engine's
        new `Scene.sky_event.w`; 2 as made, the whole tick count mod 2^20, ~80 000 blocks off at rf's day ~20) and `base:look_cloud_day`
        (d + 1 pins day d; rf's Bliss is day 0 → 1). c834c8065, slots 124-125, ENGINE_CHANGES line.
      - Section 6: `base:look_fog_still` 1 Bliss (the cloudy fog fixed in the world; 2 drifting with the wind), e4a6eb99c, slot 126;
        `base:look_sharpen_first` 1 Bliss (CAS on the curve's output, then the saturation; 2 as made), 8e87c36e3, slot 127.
      - **Test tooling, like the MC textures:** `base:look_bliss_noise` (eef36e66e, slot 128; Ronald 11-28 "Yes, test only"). The
        launch flag `--bliss-noise <png>` reads Bliss's noises.png once from the local reference copy
        (chiacraft-archive/references/shaders/bliss/pack-v2.1.2/shaders/texture; on the 5090 E:/stageA/bliss_noises.png) into
        `Scene.cloud_shadow.w`. The cumulus cover and grain, the altostratus and the cloudy fog then sample it as Bliss does. Never in
        git, never shipped or packaged, off by default; a missing file logs one warning and our noise stays. For comparison runs only.
      - Proof: rf2 (chain_fv after cw) on eef36e66e, each rf view `_new` (all Bliss defaults, cloud day 1), `_made` (every new
        setting at 2) and `_bn` (`_new` with Bliss's noise) in one launch, against the valid rf Bliss shots.
    - **rf (11-28): the Bliss half was void.** Iris had shaders off (enableShaders=false in the shared bliss212 instance,
      left by a vanilla run), so it rendered vanilla Minecraft. bliss_run.sh now turns them on in every non-vanilla run and
      records iris.properties with the shots. Rerun chain_fr; the void shots are in rf/bliss_void_vanilla.
  - **2-cathedral: overcast missing.** Bliss's whole top is a warm overcast sheet; ours is clear blue with one cumulus. This is
    the altostratus gap (placement and 0.66 light), and the biggest visible difference on that view.
  - **12-coast: mist too light and flat.** Bliss's banks are darker and deeper, with more contrast between the near trees and
    the haze; ours is paler and even.
- **gm (11-28): presets against each other** (build 8db081add; runs at images/bliss-parity/2026-11-28/gm/ours_1056, sheets in gm/sheets).
  - Max traced (RT shadows soft, RT reflections) against Max raster: mean |diff| 0.8 / 2.3 / 1.8 / 1.1 (dawn west / coast /
    cathedral / noon), the same picture side by side. At least as good: OK.
  - Ultra (path tracing, DLAA 13, RR) against Max raster: 1.0 / 3.0 / 9.3 / 1.3. Cathedral fails "at least as good"
    (cathedral_right_raster_vs_ultra.png, full size). Each item is a row (Ultra preset bug, path tracer: RTX parity's area):
    - shade under the canopy and on the shaded cathedral wall nearly black (mean 135 to 124); Bliss and raster keep it lit;
    - neon green leaf edges and leaf tops (saturated glow, not in raster or Bliss);
    - dark speckle (dotted grain) across leaf faces.
- **gh (11-28): High against Max** (build 6e88266, gh/ours, sheets gh/sheets/<view>_max_vs_high.png). Mean |diff| raster
  1.6 / 2.7 / 1.0 / 1.9 (noon / cathedral / dawn west / coast), traced 1.5 / 2.2 / 1.0 / 2.3; Max 0.1 to 0.9 brighter. Side by
  side the same picture; Max's shade edges are sharper (4096 map, contact 2). Nowhere does Max look worse than High: OK.
- **le (11-28): `base:look_cloud_fbm` 3 / 4 against as made, Max raster** (build 6e88266, le/ours, sheets le/sheet/<view>.png,
  crops le/sheet/dawn_edges_x2.png; against ccap4, so for the record). The sharpest cloud edges' 10-90 % width, ours as made / fbm3
  / fbm4 against Bliss: dawn west 10.6 / 9.5 / 10.2 against 9.1 px, noon 9.0 / 9.0 / 9.0 against 8.2, coast 5.9 / 5.7 / 5.8 against
  5.4, cathedral 5.5 / 5.5 / 5.5 against 5.7. Neither pin moves the edges by a pixel or the picture by eye; both stay off (as made).
  The difference that shows on dawn west is the **cover**: Bliss's sky there is about four times ours in cumulus (big banks over the
  top half; ours a few small puffs and one bank at the corner), and its puffs have crisp cauliflower rims where ours fade into wisps.
  The rf pair (stock Bliss) decides the cover row.
- **Setup audit (11-28, Manager OK).** Pairs from now on: stock Bliss v2.1.2 (no tex4cap strip), Bliss on demo_world_gen3
  (the world ours imports), animals cleared before each shot (`/tk clear_near`), no dead keys, build at 25bd97706 or later
  with stdout.log checked for config warnings. ccap4's scores are kept for the record only (its patch strip was in them).
- **Lead (Manager 11-28, with the shade colour): stained glass.** lod-ab's cathedral at 7-vd_cathedral (images/lod-ab/2026-11-28/final_pair_lu32.jpg): same content as Bliss's, but ours reads more saturated and more opaque, a near-renderer glass translucency difference.
  - Checked (11-28): lu32's left column is **vanilla + DH with Iris shaders off**, not Bliss (lod-ab's reference), and ours ran
    with RT/LOD pins of lod-ab's own. So the pair is our pack (or no pack) against vanilla's alpha blend, not Bliss's glass.
    Vanilla's window reads dark and grey (plain alpha over a dim nave); ours glows orange. That belongs to the shader-off look
    (the van row in the settings map), and to RTX parity for its traced runs.
  - Bliss's method, re-read (`composite3.fsh:358-370`, `all_translucent.fsh:487-513, 723-825`): behind × (normalize(albedo_lin)·0.9
    + 0.1) once a ≥ 0.1, then × (1 − a') + lit glass, where a' = a + Fresnel·(1 − a). Our row-17 build has the same Glass_Tint
    shape. The real Bliss-against-ours check needs a glass pose with the pack on, in both. It is queued after sh, at the cathedral
    window from inside the nave (gl, not yet written).
  - **ld (11-28): the rims' lobes and cloudlets are the grain's missing fine octaves** (f9831f19f, `base:look_cloud_fbm` 4, measuring). Offline at y 290, 1 block a pixel, Bliss's coverage under each erosion (ld/erode_offline.png, scripts beside it): Bliss's texture breaks the rims into cauliflower lobes and small cloudlets, while our one-octave `bc_r3` leaves smooth rims with worms along the grid. The texture's R / G spectrum by band (256 to 2 texels) is 0.010 0.150 0.519 0.262 0.045 0.014 0.001; one octave at the cell gives the body (0.506 0.311) but too little below 32 texels (0.017 0.005), and the n^4 erosion turns exactly those small bumps into lobes. `bc_r3f` takes 3 octaves at 0.5 from 1.2 x the cell, turned, with the same spread: 0.477 0.264 0.067 0.012. Rim perimeter / area: Bliss 0.288, ours 0.244 -> 0.273. Only the view's taps get it (lod 1); the light taps keep one octave. In-game run queued: chain_ff, the 4 views against ccap4, plus edge crops.
  - **lg (11-28): the checker isn't the dither; it is the half-size trace, and our compare runs never ran at Max** (8858ac8f7, `base:look_debug` 22 / 23, measuring). Bliss's dither scheme (a still start noise moved by frame / phi, taps 1 - R2) with an IGN start / a white start against as made: dE (SSIM) on the 4 views within 0.1 (dawn west 19.3, coast 13.8, cathedral 13.8, noon 7.2 all three). Noon edge width 11.4 / 11.4 / 10.8 px, and the 2 px checker on the rims stays in all three (lg/sheet/noon_x4.png). The runs' launch line sets no preset, so every Bliss parity run so far traced the clouds at `core:cloud_res` 2 (the default, half size each way). Bliss traces every pixel, and so does our Max and Ultra (`effect_quality`). ed's cloud_res 1 shot is mostly free of the checker (grain 0.39 -> 0.29). From ld2 on, cloud A/Bs pin `core:cloud_res 1`. The dither variants aren't taken: no score change.
- **Runs at Max from 11-28 (Manager: comparisons test at the Max preset).** Until now every Bliss parity run used the PC's test-config with no preset, because no preset applies under a script. Against Max (step 3, on the 5090):
  - shadow map 2048 / 4096
  - contact 1 / 2
  - traced shadows 0 / 2
  - traced reflections off / on
  - volume, froxels, shafts 1 / 2
  - far AO 1 / 2
  - bloom levels compare bloom=1 (4) / 2 (8)
  - post_low true / false
  - cloud_res 2 / 1

  Same in both: view 16, lod 256, scale 1, shadows 2, reach 128, warp 1, reflect 2, HDR. The pairs keep DLSS off and DoF off. No launch switch applies a preset, so gm pins Max's parts in one `--config` and puts `bloom=2` on the compare lines. Since Max on the 5090 traces shadows and reflections (Bliss rasters), each view is shot both ways. Results that may move: cloud edges, grain and cover (half-size trace); mist, banks and shafts (froxels / volume 1); the noon glare and haze glow (4 bloom levels); shadow edges, contact and nave rows (2048 map, contact 1, half-size effects); the four gs views' dE baselines. Sky-colour and sun-disc rows measured with clouds off stand. gm (chain_fh) re-scores the 4 views at Max as the new base.
- **How rows close from 11-28 (Ronald via Manager: "we dont need to be 1 to 1 to bliss, like 99 percent there is good enoguh").** Rank gaps by what a viewer sees side by side at full size, fix those, and close a row once the pair can't be told apart at full size, even if dE isn't zero. No decimal tuning. When no visible gap is left, say so and propose what's next. The visible ranking is redone on gm's Max-raster base.
  - **What 99 % means (Ronald via Manager, 11-28): "when comapring the 2 that colors etc different pictures look nearly one to one, and that the effects etc are correct and no bugs or no image issues".** Priority:
    1. Colours and the overall picture nearly one to one on every view: sky, light, shade, water, foliage tint.
    2. Every effect present and behaving right: clouds, fog, shafts, bloom, reflections, shadows.
    3. No artefact in ours that Bliss doesn't have (checkers, teeth, seams, rings, banding, speckle, hard edges). Each full-size pair is inspected, and every artefact becomes its own row ahead of small tuning.
  - **lc and ld void (11-28).** `base:look_cloud_fbm` was registered with the range 0-2 and the config clamps, so pins 3 and 4 ran as 2, the one-octave B noise (the fb variant). ld4 and lc3 scored identically, which gave it away. The range is 0-4 since b557289ad. lc's "not taken" and ld's in-game result are withdrawn (ld's offline finding stands). Redone as le (chain_fj: deploy, then pins 1 / 3 / 4 at Max raster on the 4 views, after gm and gh); ld2 (running on the old build) is void too. lg and alc3 stand: `look_debug` is registered 0-24.
- **cm, offline (11-28): top-down, the shapes differ more than the counts** (images/bliss-parity/2026-11-28/cm/offline/topmaps.png, 4 km windows at 8 m a pixel; Bliss's texture read locally as a measuring stick only). Counts match within ~10% per layer (above), but the maps don't look alike:
  - Layer 0 (y 280): Bliss's puffs sit in **clusters**: rounded cauliflower clumps of 5-15 puffs with clear sky between the groups. Ours scatters the same number of puffs more evenly, as **strings and speckle**: thinner, stringier shapes, more isolated single cells, fewer solid clumps. So our coverage field lacks Bliss's low-frequency grouping, and our erosion breaks the puffs up too much.
  - Layer 1 (y 530): close in kind. Both have large solid masses with soft rims; ours are a little more ragged at the edges and break into more satellites.
  - What to tune in our field: stronger large-scale cover modulation (cluster the puffs) and less high-frequency erosion at layer 0, holding cover and count. The cm sheets (12 poses: shipped, _bn, Bliss) will check this by eye before any change.
  - **Which term (11-28, clusters.py, topmaps_l0_terms.png): the small field.** The pair correlation says ours clusters as much as Bliss's (8.6 / 4.8 / 2.7 at 16-48 / 48-128 / 128-320 m, ours 10.0 / 6.1 / 3.4), so grouping isn't the gap; the puffs' shape is. Swapping one term at a time: with Bliss's small field, our puffs turn round and compact like Bliss's; with Bliss's erosion they stay ragged. Its small field holds 0.051 / 0.015 of its variance at 128-64 / 64-32 m, our one octave 0.006 / 0.002.
  - **Candidate, ours (61e70c8aa, `base:look_cloud_small` 2, measuring):** `bc_rf`, 3 octaves of our own value noise at 0.5 from 1.2 x the 117 cell: 0.060 / 0.010 in those bands, patches 443 / 311 a window at y 265 / 290 (Bliss 457 / 307, shipped 404 / 295), cover 0.066 (Bliss 0.064). Top-down (topmaps_l0_cand.png) its puffs are rounder and more compact than shipped's, a step toward Bliss's, still a little more ragged. In-game: chain_gm2 (deploy, then cm2: shipped / _s2 at cm's 12 poses), after cm.
- **sl2 (11-28): the bevel glints come back with Bliss's sun lobe; the bigger gap is relief depth** (sl2/sheets/sl2_a.png, sl2_a_crops.png; ours _new; deployed 8fe2727a8b).
  - `base:mat_sun_bliss` 1 (the default since 8fe2727a8) puts Bliss's bright top-bevel lines on the tiles, as made (2) has almost none. 99.5th-percentile luma: Bliss 224 / 226, sun 1 240 / 246, sun 2 220 / 236 (views a / b), and ours is 1.1-1.2x brighter overall (the sb row). Bliss glints on every row; ours mostly on the upper rows.
  - **Relief:** our slate tiles stand out as deep steps with dark ledges and lit side faces; Bliss's read as flat tiles with bevels. The Bliss reference runs with Ronald's settings, POM_DEPTH 0.05 (all_solid.fsh:368-379: the march's depth in tile units, so a 20th of a block); ours is a quarter block (`base:mat_pom_depth` 1). 53b985b42 lets the pin go to 0.1; sl3 (chain_gn, after cm2) shoots 0.2 against 1.
  - Also seen: Bliss's grout is black, ours is lit tan; and the floor under the wall is world content mapped to our sandstone (Bliss's is Minecraft's). Both come after the depth.
- **Content fix (11-28, Manager: "the floor still differs"): our PC tree never had the vanilla pack.** sl / sl2 filled the floor with mc:stone on our side and minecraft:stone on Bliss's (both logged 323 blocks), yet ours drew our 32 px stone. weft_run.sh passes `--resource-pack mcvanilla`, but `E:\bliss\chiacraft\run\resourcepacks` held only plants_3d, so the pack was skipped without a log line and every base or mc block in our Bliss-parity shots drew our own textures. Seeded at 23:15 from `E:\chiacraft\run\resourcepacks\mcvanilla` (482 files; `E:\stageA\mcvanilla` has only 152). Slate is not in its MAP, so our slate stays ours on both sides. Runs from sb_ours on have vanilla content. Earlier pairs (sl, sl2, ce*, rf*, hl*) compared Minecraft's textures against ours on the land; their sky and cloud findings stand, and their land colours should be re-read.
  - **Same content, proven (Ronald via Manager, 11-28: "be more sure u comparing aples to apples").** weft_run.sh now counts the files of every named resource pack in the tree before taking a slot and stops the run as VOID if one is missing or empty. The count goes to the run's packs.txt and proof.txt. bliss_run.sh writes Minecraft's "Reloading ResourceManager" line plus the respack zip's file count the same way, and marks the run VOID if no line is logged. Before reading any pair, shot 1 is opened full size beside the reference's: every block, floor, plant and far-land area must be the same texture and world. A difference voids the pair, to be fixed, never reported as a gap. Sheet captions say what is identical and how it was checked.
  - **Findings that rested on land colours (re-read on the new runs):**
    - sl: the frame 1.3x / far land 1.25x and the slate mean rgb (Bliss's vanilla floor and land against our textures). This is the sb row itself; sb reruns with the pack.
    - sl2: the floor note is void. The glints, relief depth and grout stand, because the slate is the same texture on both sides (test respack).
    - rf: the mist and haze rows judged on near land, and the "far land not like for like" note. The far part waits for lod-ab's world anyway.
    - gm: preset dE scores are ours against ours (same textures on both sides), so they stand.
    - These stand (sky, clouds or water only): hl, hl2, sk, ce, ce2, ce3, rf2's cloud placement, and cw2 (the water patch is the hill's sun shadow; it follows the mist).
  - **Pending (Manager 11-28): RTX's map.rs commit.** About 12 lines in `crates/mcimport/src/map.rs` (with mc_set.rs blocks) so 1.21.1 blocks import as themselves (polished andesite, andesite and diorite shapes, deepslate ores, magma, netherrack, raw iron block, crying obsidian, cut sandstone, polished granite, packed mud, large fern, kelp, tall seagrass). Those lines are not mine to edit. When RTX sends the hash: merge it into this branch, deploy, and re-check one first shot full size against Bliss's before reading any pair. cm2 and sl3 each carry their own shipped shot, so a deploy between cm and cm2 keeps each pair on one build.
- **sb (11-28): where the "1.3x frame" comes from** (sb/sheets/sb_a.png, sb_b.png, posted; Bliss sbas / sbd / sbi, ours sb rerun on 8fe2727a8b). Content proven: floor stone vanilla on both (ours mcvanilla 482 files, Bliss "vanilla, file/slate_test.zip"); slate our texture on both; iron and ice vanilla; shot 1 checked full size. The far land differs (gen3 through DH against ours), so only the floor and the wall are read. The debug views aren't equal in absolute terms: Bliss's DIRECT is Direct_lighting + 0.5 (composite1.fsh:1351-1354), ours `look_debug` 1 is the sun light alone. Read them as ratios within a frame.
  - **Floor (sunlit stone): ours 1.14 / 1.18x Bliss's (views a / b, linear luminance) and cooler**: Bliss 226 202 163, ours 234 214 185.
  - **Indirect light: Bliss's is warm, ours neutral grey.** On the floor Bliss's is 230 219 204, ours 220 220 221; on the iron 191 175 155 against 175 176 178. That is the colour half of the floor gap: Bliss's ambient carries a warm tint (its sky and ground bounce), ours none.
  - **The slate wall is the big part: 1.5-2.2x.** The iron beside it gets the same direct light on both sides (view b direct: 243 against 253, both near clip). Bliss's slate gets clearly less than its iron (194 against 243), darkened in blotches a few tiles wide, while ours gets about as much as the iron (239). So Bliss darkens the slate's direct light by material (its POM self-shadow or the shadow test on the POM-shifted surface; the source is next), and our deep POM (0.25 block against 0.05) lights its ledge tops. sl3 (POM 0.2) is queued; then Bliss's term from source.
  - **Source reading (11-28), the two sb leads:**
    - *Slate darkening:* Ronald's settings run SSS_TYPE 3, where Bliss takes the _s blue channel raw as subsurface scattering (all_solid.fsh:531-533). Our slate's _s blue is 48-64 (about 0.2), which LabPBR means as porosity (under 65), so Bliss treats our slate as SSS 0.2. That flags ComputeShadowMap's SSS path (composite1.fsh:1045) and Direct = max(NdotL x Shadows, Direct_SSS) (:1288). Bliss's POM also writes depth (all_solid.fsh:394), so its screen-space contact shadows (:1249-1252, on by default) see the relief. chain_gp runs Bliss's DIRECT view twice, with SSS_TYPE 0 and with SCREENSPACE_CONTACT_SHADOWS off, to tell which one makes the blotches. If it is the SSS misread, Bliss's slate is darkened by reading our texture wrongly, and the pair should be judged with SSS_TYPE 0 or a slate whose _s blue is 0.
    - *Indirect colour:* Bliss's ambient is the average of its sky-with-clouds texture over 9 directions near the zenith (deferred.vsh:118-151), normalised, luma x 3 capped at 2.5, times AmbientLight tint 1 1 1 (Ronald's settings keep the defaults). It enters as doIndirectLighting (diffuse_lighting.glsl:65-75, lightmap curve x 0.7). Ours is the palette's ambient, 40 % greyed (CHAIN_AMBIENT_GREY, look.wgsl:1303-1307), with no clouds in it. A candidate to try after sl3: our ambient as the same 9-direction average of our own sky with clouds (`sky_map_at`), behind a pin.

## cm, clouds three ways (11-28/29): Bliss, ours with Bliss's noise (_bn, test only), ours shipped

Ronald (via Manager): "its more bliss clouds i want to match". Sheets: `images/bliss-parity/2026-11-28/cm/sheets/cm_<pose>.png`
(12 poses, posted). Same on both sides: pose, time, world gen3 imported, vanilla textures (pack lines in both logs), Max raster,
fixed exposure 0.036, cloud day 0. Not the same: land past 16 chunks (Bliss DH, ours our LOD), so read sky, clouds, near land.

- **_bn matches Bliss cloud for cloud** at all 12 poses (sky cover 0.74 both). Our method (shapes, layers, erosion, light) is
  Bliss's; what differs in shipped is only the noise field.
- **Shipped shows less cloud here**: 0.44 mean against 0.74; near clear at 04 dawn west, 06 afternoon north, 08 dusk east,
  12 early west; more at 01 and 10.
- **But not less cloud on average**: offline over 400 random 2 km windows at y 265, cover mean 0.065 shipped / 0.068 Bliss,
  sd 0.047 / 0.053, windows over 0.15: 7% / 9% (`patches.py` terms). Patch counts and sizes match (patches_out.txt). So at
  these poses shipped simply drew a clearer patch of weather. With Bliss's large field our spread is 0.056 / 10%: Bliss's large
  field gives slightly more big decks and clear gaps, a small real difference.
- **Next**: cmd (chain_gr), the same 4 poses at cloud days 3, 9, 20 on both sides, so 12 more skies each, judged as sets by
  eye (unpaired: each side's weather differs by design). _bn at those days proves our day pin follows Bliss's clock.
- Other visible differences to check in cmd: sun disc crisper with a wider glare on ours (03, 09); dusk west Bliss golden and
  heavy, ours lighter with a pink band (07; cover differs there too, so judge it again on a cloudy dusk).
- (11-29, lod-ab) `core:shadow_far_trees` turns on by default once lod-forest-density (ad6e9568c) is in dev: far forest
  impostors shade the ground past look_shadow_reach. When this branch merges that dev, add `core:shadow_far_trees=<v>` to
  the MAX config in the chains so every pair of ours runs with one value, and check what Bliss+DH does past its shadow
  distance before picking it.
- (11-29) **Slate blotch is not cloud shadow.** Bliss DIRECT with CLOUDS_SHADOWS=false (sbdcs) keeps it in place; cloud
  shadows only dim the whole frame 7-10% (mean 196 -> 209, 202 -> 222). Faint blotches on the plain panel too: a direct
  lighting term, not the slate texture. Contact shadows (sbdnc) and SSS 0 (sbds0) did not remove it either. Direct is
  max(colour·NdotL·Shadows, colour·SSS) (composite1.fsh:1288), so left: NdotL (normal map, POM) or the shadow map's filter.
  Queued chain_gs: POM off (sbdnp), variable penumbra off (sbdnv).
- (11-29, RTX parity) More of the comparison set on claude/rtx-parity-1126, to take via dev (not cherry-picked):
  mc_set.rs e2444575d (batch 5: bell, tripwire, torchflower, trapdoors ...) and 8bee3b4ff (16 coloured beds, beds::shape);
  map.rs 26aa51d2d (tripwire) and a3ad85d70 (beds). After the merge, re-check one first shot.
- (11-29) **cm2, look_cloud_small 2**: sky cover at cm's poses 0.45 against shipped 0.44 (Bliss 0.74). Same weather, puffs
  change only where low cloud exists. _bn still matches Bliss exactly. Not a fix for the cover question; cmd answers that.
  Sun read for cmsun: Bliss's drawSun is a disc with a soft edge from 1.8 to 3.2 × 0.0093 rad (about 1.0-1.7° radius),
  times 0.62 / 0.00088 of the sun colour (lib/sky_gradient.glsl:3-5). Its glare is all bloom. Ours (sky.wgsl:1502, with
  OPT_SUN_DISC at 1) draws the disc alone; compare our glow lobes (look.wgsl:1907-1943) in the clouds-off pair.
- (11-29) **The slate blotch is Bliss's POM.** sbdnp (POM off, cloud shadows off, DIRECT view) loses the blotches and the dark
  bevels; only grout lines stay. Iris writes POM=false as the default (no line in pack_settings_used), settings.glsl leaves POM
  undefined, so the run is valid. Its soft, multi-block shape looks like the shadow map read at the POM-shifted depth
  (gl_FragDepth, all_solid.fsh:394) rather than a texture relief: an artefact of Bliss's at grazing sun, not a material.
  Question for Ronald via Manager: match it, or match Bliss's look without it (our POM self-shadow only).
- (11-29) **Slate blotch: closed as a Bliss artefact.** Ronald (via Manager): "Match without it". We don't copy Bliss's POM
  shadow blotch; our POM keeps only its own shading. Relief depth follows sl3.
- (11-29) **cmd, many skies** (4 poses x cloud days 3, 9, 20; sheets cmd/sheets, posted). Cover mean Bliss 0.60, _bn 0.60,
  shipped 0.56. Over all 24 poses Bliss 0.67, shipped 0.50, but cm's 12 share one spot and one day, so they count as fewer
  samples. _bn matches Bliss at every day: our day pin follows Bliss's clock.
- (11-29) **Sun, clouds off (cmsun): VOID.** The frame's land band was all far land (200 m up, the frame's bottom 5° under
  the horizon, over 2 km out: DH against our LOD), so haze and exposure differ for other reasons (Manager). The disc and glow
  numbers (within 1-2 levels, our core about 8% smaller) are not proof. Reshot as cmsun2 (chain_gv): (0 110 600), sun about
  15° up, pitch 12, near land in the frame.
- (11-29) **Artefact, shipped only: ring loops at thin cloud edges** (cmd d09 afternoon north, zoom_curl_d09.png). The
  fine erosion `|bc_r3(q, c2) - k|` (look.wgsl:2755) traces the contours of one octave of value noise, which close into
  loops round each lattice extreme (7-10 blocks). Bliss's texture doesn't make neat loops. Candidate: the 3-octave erosion
  (`bc_r3f`, look_cloud_fbm 4), tested in cmr (chain_gu) with the dusk set: 12000 west, 11500 east at days 3, 9, 20.
- (11-29) **sl3b, slate relief depth** (rerun after the OOM; sheets sl3_a/b_wall, cropped to wall and floor). 0.2 (Bliss's
  POM_DEPTH 0.05 in our units) looks closer than 1, whose stepped bulges and deep under-shadows Bliss doesn't have.
  **Artefact in ours:** one-texel bright dashes along block seams inside the POM sun-shadow band (zoom_seam_pom02;
  fainter at 1). Suspect the texel-shadow walk `pom_wrap(uv + ldir * rise)` (world.wgsl:1487) wrapping across the tile's
  edge onto the far row. sl4 (chain_gw) splits it: shadow off (mat_pom 1), smooth march (mat_pom_sharp 0), depth 0.5.
  The 0.2 default waits for the seam fix.
- (11-29) **Slate POM treated as a bug (Ronald on sl3_a_wall: "ours is visually worng idk looks buggy").** Manager's list,
  full size: (1) grout bright tan, as if lit flat; (2) at 0.2 tiles look like stacked panes, grout drawn over the tile
  edges, edges doubled; (3) seam dashes; (4) at 1 stepped bulges, chipped edges; (5) tile faces flat and washed out.
  Facts so far: slate_test.zip's three maps are byte-identical to ours. Grout texels: albedo 38 42 46, height 1/255,
  one texel wide (rows and columns 7, 15, 23, 31). Tile tops sit at heights 75-100 / 255, so the whole face lies about
  65% down and only the grout is lower. _n is DirectX y as the engine reads it, and POM_WALL's signs are right in the
  texture frame. Slate takes the sharp walk (stepped: 0.27 of its height changes big). chain_gw3 (ahead of gv2): ours at
  0.2 sun alone, sky alone, specular off, POM off, texel shadow off, smooth march, 0.5; Bliss INDIRECT (sbdi).
- (11-29) **cmr: dusk and the rings.** On the cloudy dusk west (d03) ours with Bliss's noise is Bliss's colour (sky mean 228
  210 181 against 228 211 180), so cm_07's lilac was the clear sky, not the light. Shipped's dusk clouds look softer than
  Bliss's cauliflower edges, the same as at noon. **Ring loops fixed:** fbm 4 (3-octave fine erosion) removes them
  (rings_zoom). Now as made, 8bbc823b5 (`look_cloud_fbm` 0 keeps the one octave for A/Bs); shadercheck4 all ok. Cost:
  2 more noise3 per erosion read; read from the next look's frame times.
- (11-29) **Slate grout fixed: sl5 cause, sl6 before/after** (sl6/sheets, posted). sl5's debug 17 (texel colour under white
  light) read the slate right; 18 (colour x its own light, no shine) had dark grout, so the tan was the sun and its x10
  highlight. Bliss's direct view: grout 46 with POM, 218 without. Its POM writes the shifted depth (all_solid.fsh
  gl_FragDepth) and its shadow lookup moves out by clamp(dist/128, 0.05, 1) blocks (Shadows.glsl), so texels deeper than that
  fall in the face's own shadow (the blotch is this test's edge). Ours: `base:mat_pom_deep` (pom_uv, read raw; off by default).
  2 (cut from 0.6 of the offset) gives black grout (darkest 8%: 93 before, 48, Bliss 17); 1 (centred) barely moves it (89).
  At depth 1 every sunlit face loses its sun (tile tops deeper than the offset), so it pairs with depth 0.2.
  **Default decided (Manager):** mat_pom_depth 0.2 + mat_pom_deep 2, switched on in the commit that closes the seams (issue 3).
  - **Row: slate tile brightness** (issue 5). Hue matches (tile Lab a/b: ours 2.1/18.5, Bliss 2.0/17.7); lightness doesn't
    (L* 70.8 against 50.7; the floor 86.7 against 82.5). Over the wall, L p90 211 against 193 but p50 138 against 94: most of
    the gap is Bliss's tiles losing part of their sun to the same POM shadow test (its direct view: tiles 210 with POM, 255
    without), the rest our highlight (diffuse alone 154, about +40 with it). Next: both debug views at half exposure (the
    tops clip at 0.036), then decide between a wider cut and a weaker highlight on slate.
  - **Row: bloom halo along the grout** (Manager, sl6 zoom): with the grout black, our bloom spreads a warm glow over every
    line; Bliss has none. Next: fix 2 at bloom 1 against 2, then our bloom's threshold and radius against Bliss's
    (composite11).
- (11-29 ~18:25) **PAUSED (Ronald, via Manager: the 5090 and the crew go to speed and LOD pop-in).** Branch head as committed
  with this note; dev c06b19963 and 17f52e1ea merged in (join fix, wall_foot_fix out, the crash marker read once). Last tree on
  the 5090: 78669c062. Every new option below is off by default, so the branch draws as dev's look does.
  Chains: gx12 (sl8) and gx14's cmsun3 pair had already taken slots when the pause came, so those three games were left to
  finish; gx14 was stopped before cme2 and sl7. A watcher removes E:\gpu.wait.bliss-parity when they end. No chain queued.
  Where each item stands:
  - **sl8, the slate's dashed line along a block edge** (Ronald's crop; pom-maps' slices: only on the y 201 edge, with POM
    off too). sl5's toggles: gone only with normals off (contact, SSAO, sharpen, reflections and the highlight leave it).
    Cause (pom-maps' reading, agreed): `mat_normal` differentiates `fract(in.uv)`; a 2x2 quad on a face's edge runs its
    helper lanes just past the face, where fract wraps a tile, so that quad gets a wrong frame. Fix `base:mat_seam_uv`
    (2cd0ab0a5, notes 78669c062): the frame from in.uv. Also `base:mat_shadow_flat` (e4c4b0572): the sun's lookups with the
    face's normal, not the mapped one (Bliss's shadow fix). sl8 shoots flat 0/1 x seam 0/1, POM off and 0.2 + deep 2.
    On resume: read sl8 (images/bliss-parity/2026-11-29/sl8/ours, if the run finished), check its first shot full size, then
    switch the ones that clear the dashes on together with mat_pom_depth 0.2 + mat_pom_deep 2 (the seam commit). pom-maps'
    pd1 (bricks, stone bricks: block edges against interior mortar) confirms the seam cause on other textures.
  - **cmsun3, low-sun haze, fog off on both sides** (Manager: ours milkier and greyer, near trees dull, fewer shafts at
    cmsun2). If it finished, read it against Bliss's half: if the milk stays with fog off, it is a row (haze or shaft
    strength at a low sun); researcher's lead: our cloudy fog +10-18% denser below y 80, and our bloom add on auto exposure
    under look_exposure_fixed (post.wgsl:783).
  - **cme2, cloud edges: shipped / look_cloud_fbm 5 / Bliss's noise (bn2)** at d03, d09, d20. Not run. If fbm 5 looks like bn2,
    it becomes the default (Manager). Captioned sheet with capsheet.py.
  - **sl7, slate tile brightness and the bloom halo**: ours at half exposure 0.018 (plain, sun, sky, d18, no highlight, bloom 1
    and 2) beside Bliss's plain / DIRECT / INDIRECT at 0.018 (sb_*_half.txt). Not run. Decides a wider cut or a weaker
    highlight on slate; the halo row then goes to our bloom's threshold and radius against Bliss's composite11.
  To resume: deploy the branch head (deploy.sh), then one chain: sl8 if not read, cme2, sl7 + the Bliss half-exposure set
  (chain_gx14.sh's steps after cmsun3 are the template). Give each concurrent chain its own GL_WHO suffix
  (bliss-parity-<chain>), with deploy.sh's match widened to ^bliss-parity (Manager 11-29), so waiters don't share a place.
  The POM-on-every-texture plan (notes/research/pom-all-textures-2026-11-29.md) builds on mat_pom_deep, the seam fixes and
  the tile brightness row.
  - (18:36) **sl8 ran but shot nothing:** the tree's first game (78669c062) spent 192 s importing the world and 409 s warming
    its pipelines (5113 s of compiling), and the 900 s game limit stopped it before the first shot. On resume, rerun sl8
    on the same tree (now warm) or give a fresh tree's first run 1800 s.
  - (18:40) **cmsun3 landed, not yet read** (images/bliss-parity/2026-11-29/cmsun3): ours exit 0, six shots (new, noclouds,
    bn1mist at morning_east and afternoon_west); Bliss's noclouds at both poses. On resume: first shots full size, then the
    captioned sheet and the milk question against Bliss's half. My wait mark is gone; no bliss-parity slot held.
