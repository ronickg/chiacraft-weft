# Mac look test, 12-02: why close trees looked flat on Ronald's Mac

Tester session for the Manager. Mac: Apple M3 Max (Metal via MoltenVK/wgpu).

**Build:** (local dev has since moved to 438ee5c36, the sky-hole fix, not tested here.) CI run 46871874421, commit 44677194939e4be8548ebd904e54baf92fb52131 (the public dev of local
dev d67aa8c65), signed macos-arm64 dmg. Every run went through `notes/crew/tester-tools/gamerun.sh`,
one game at a time, in a copied run dir (`--run-dir`); Ronald's own config and saves were not touched.

Pictures: `~/Coding/chiacraft-archive/images/mac1202/2026-12-02/`. Tools and scripts:
`~/Coding/chiacraft-archive/tester-tools/mac1202/` (`mrun.sh`, `gen/sweep.py`, `gen/swsheet.py`,
`gen/swdiff.py`, `sheet.py`, `pcrun.sh`).

## Verdict

1. **Ronald's "ugly, flat" session ran with the shader pack OFF.** His `latest.log` and `preview.png`
   show the pack chosen at start, then turned off on the Shader Packs screen (~7.6 s in), with
   `shader_pack` empty on quit, all screen effects 0 and render scale 0.50. That is the plain
   vanilla-like world shader: flat face shade, no shadows. He then picked High and Max on the
   Graphics page. **They did nothing**, because every preset part lives in the pack, and the page
   doesn't say so. Reproduced at his spot: `r3r4_ronald_off_on.png` (left: his config as he left it;
   right: the same with the pack on).
2. **With the pack on, his config (Max) and the defaults look alike** (`r1r2_default_off_on.png`).
   There are no shader errors, fallbacks or "disabled" lines in any Mac run log. The pack compiles
   and runs on Metal.
3. **Even with the pack on, `core:hdr_world` (default on) makes close trees look flat**: bright,
   bleached, low contrast. Close crowns turn a uniform lime with no darker side faces. With
   `hdr_world=false` the greens are deep and the crowns read as solid shapes. Mean |RGB| diff 42.9
   (view A) / 39.9 (view B), with 88% of pixels changed: `hdr_on_off_A.png`, `sheet_start.png`.
   `core:bloom=0` changes the whole frame too (30.5 / 24.6, 99% of pixels). It is darker and has
   more depth, so the HDR exposure seems to depend on the bloom pyramid (the log-luma in its alpha,
   `post.wgsl` `fs_exposure`). Whether this is Mac-only: see "5090 reference" below.

## Method

Fixed spot, seed 7076992937586266411, time 9000, clear weather, ticks frozen, mist pinned with
`/air 0.0 1 0 mist`, 1280x720, view 16, `--shader-pack chiacraft`, mob spawning 0, spectator.

- **View A**: close trees at 5–15 blocks, sun to the side (`/tp 84 89 149`, `look 0 -5`).
- **View B**: forest edge with water and a hill (`/tp 64 87.6 149`, `look 270 -8`).

Each settings row was set live with `set_config`, one at a time, then reset. Start-only settings
(`hdr_world`, `aa`) got their own launches. The diff is mean |RGB| (0–255) against Ronald's value,
with the % of pixels changing by more than 8. **Noise floor: about 1.0–1.5** (TAA, frozen ticks).

## Settings, by group

Sheets show A and B per row, labelled `key=value`. Every sheet was opened full size.

### Presets: `sheet_presets_1.png`
All presets apply (each logged). Low vs Max looks much alike at these daytime views: the gap is in
shadow reach, far AO and volumetrics, which these views hardly show. **Minecraft look** on turns
the pack, AA and RT off (dark, vanilla). Off brings back pack=chiacraft and aa=1, correctly.

### Shadows: `sheet_shadows_1.png`, `sheet_shadows_2.png`
| row | A | B | note |
|---|---|---|---|
| shadows=0 vs 2 | 17.42 | 9.67 | trees go flat: the biggest single "depth" setting |
| shadows=1 vs 2 | 1.68 | 1.67 | no difference close up |
| shadow_size=1024 vs 4096 | 6.28 | 3.69 | softer, blurrier leaf shadows |
| shadow_size=2048 vs 4096 | 3.54 | 2.09 | |
| shadow_warp=0 vs 1 | 3.08 | 1.72 | |
| look_shadow_reach 64 / 256 vs 128 | 2.25 / 2.02 | 2.06 / 1.34 | |
| fx_contact 0 / 1 vs 2, look_contact_sun 0, look_pcss 0, shadow_far 1 | ≤1.6 | ≤1.3 | at noise in these views |

### Shade: `sheet_shade_1.png` … `sheet_shade_4.png`
| row | A | B | note |
|---|---|---|---|
| look_ssao=0 vs 1 | 8.05 | 4.72 | crowns lose inner darkening: works |
| look_leaf_holes=0 vs 1 | 2.37 | 1.67 | works, small |
| fx_far_ao, look_ao_power, mat_sss, leaf_light, leaf_sun, canopy | ≤1.6 | ≤1.4 | at noise by day |
| look_shade=0, look_fill=0 | ≤1.2 | ≤1.2 | **did not take**: min 0.5 clamps them |
| mat_normals / specular / pom | ≤1.5 | ≤1.2 | expected: no material maps on these blocks |
| hdr_world=0 (live) | 1.23 | 1.17 | start-only, so a live change does nothing (see the launch rows) |

### Post: `sheet_post_1.png` … `sheet_post_4.png`
| row | A | B | note |
|---|---|---|---|
| bloom=0 vs 2 | 30.53 | 24.64 | **whole frame darker and deeper**: exposure tied to bloom |
| bloom=1 vs 2 | 2.46 | 1.84 | |
| render_scale=0.5 vs 1 | 8.51 | 5.68 | soft, smeared leaves |
| render_scale=0.65 vs 1 | 6.39 | 4.40 | |
| soft_clouds=0 vs 1 | 7.60 | (void) | blocky clouds, more saturated sky; the B shot faced the ground (script glitch) |
| look_sharpen 0 / 1 vs 0.4 | 2.36 / 3.24 | 1.68 / 2.29 | works |
| fx_reflect, fx_volume, froxels, fx_shafts, fx_dof, fx_bloom, post_low, cloud_res, cloud_shadows, upscaler | ≤1.6 | ≤1.5 | at noise by day. Reflections show in the water region. Shafts need the sun on screen. No DOF blur was seen |

### Start-only launches: `sheet_start.png`, `hdr_on_off_A.png`
| launch | A | B | note |
|---|---|---|---|
| hdr_world=false vs true | 42.9 | 39.9 | **the flat-tree look**: see the verdict |
| aa=0 vs 1 | 12.08 | 7.17 | aliased leaf edges |
| aa=2 vs 1 | 1.56 | 1.13 | same as 1 |

### Fantasy: `sheet_fantasy_1.png`, `sheet_fantasy_2.png`
By day, all of these are at noise (≤1.7): storybook, glow, biome air, wind life, motes, sparkle,
brightness, `look_saturation=0.5`. This is expected:
- storybook only acts at golden hour and night (`look.wgsl:1515`, `:5388`);
- glow, motes and sparkle need night or close lights;
- wind life is pinned by the testkit's frozen shader time;
- `look_saturation` is clamped at min 0.7, so 0.5 did not take;
- `brightness` is a dark-scene lift.

`fov=90` (44.6) is the expected framing change. The dawn/night run checks the atmosphere rows:
see below.

### Dawn and night: `sheet_atm_*.png`
Dawn (`/time set 500`, natural mist) and night (18000). Diffs:
- dawn fx_volume 0: 1.18 / 1.16; froxels 0: 1.51 / 1.39; fx_shafts 0: 1.06 / 1.10; fx_bloom 0: 1.21 / 1.19;
  biome_air 0: 1.25 / 1.18; storybook 0: 1.51 / 0.90;
- dawn fx_dof 0: 1.88 / 2.33 (B 6.3% of pixels): DOF acts a little on the far edge;
- night brightness 0 and 0.5 vs 1: 3.73 / 7.62 (14% / 34% of pixels): works;
- night fx_glow 0, fx_night_sky 0, storybook 0: ≤1.0 at these views (no lamps, stars too small at 1280x720).

In dawn light, volumetrics, froxels and shafts stay at noise at both views. The dawn sun glare and the
haze are there with or without them. No broken rows; no errors in the run log.

## 5090 reference (is the HDR wash-out Mac-only?)
**Not Mac-only.** `hdr_mac_vs_pc.png`: the same launches on the 5090 (tree E:\mc1202\mc, d470832e3,
same look code). Diffs:
- Mac vs PC, HDR on: 3.99 (A) / 1.85 (B);
- Mac vs PC, HDR off: 2.47 / 1.20;
- HDR on vs off: PC 42.0 / 39.8, Mac 42.9 / 39.9.

The bleached, flat HDR look is the HDR world's own look on every GPU. No Mac-specific path is
involved.

## Far trees pale (the Manager's lead, gland ft0)

Mac, seed 1, the ft0 still pose (0 200 0, look 270 -6, time 2000, lod 256), Ronald's config.
Sheets:
- `ft_base_sheet.png`: pack on, off, on with aa=0;
- `ft_snow_compare.png`: snowfield crops, x2;
- `ft_fog_sheet.png`, `ft_fog2_sheet.png`: the fog toggles and `look_debug 3`.

- **Reproduced on the Mac.** Pack on: snowfield spruces (impostors and far cubes) are pale grey-blue.
  Pack off: solid dark green. The darkest 10% of the snowfield strip (the spruces) is RGB
  118 119 147 with the pack on and 46 38 30 with it off. The near forest moves far less (darkest
  55 69 84 vs 46 47 29).
- **It is a colour lift, not see-through coverage.** aa=0 gives the same 117 118 146, so TAA
  averaging the impostors' thin coverage against the snow is ruled out. The leaf path is ruled out
  too: `look_ssao`, `look_leaf_light` and `shadows` don't change it.
- **It is the distance veil.** `look_debug 3` (fog + air opacity) reads about 0.54 on the near
  forest and 0.74 on the snowfield (grey 138 / 189 of 255; 163 on the spruces themselves). Even the
  hill 30–60 blocks off shows clear opacity.
- **What doesn't move it** (all within 1 level of the base): hdr_world=false (it turns grey
  instead of warm), the mist pinned (`/air 0.0 1 0 mist`), `fx_biome_air 0`, `fx_volume 0`,
  `froxels 0`, `look_fog_amt 0`, `look_air_haze 0`, and fog 0 with haze 0 together. At noon (6000)
  `look_debug 3` is identical and the strip is lighter still (darkest 149 136 150).
- **So** the veil doesn't scale with `bliss_fog_density` or the air's `BLISS_AIR`, which those two
  pins multiply, and doesn't follow the hour. Either it comes from another term in `one_fog`
  (`look.wgsl:4321`: the fog march's sky/ambient light, `sky_march_span`, or the land-from-sky
  border), or the `look_fog_amt`/`look_air_haze` pins don't reach the shader live. **Next step for
  the pack owner:** check that those two pins take (`look_opt(OPT_FOG_AMT)`, `OPT_AIR_HAZE` 102/103)
  with a launch `--config`. If they do, bisect `fog_march_parts`' `through`/`air_grey` at 100–400
  blocks against Bliss+DH at the same distance. I didn't find the single line.
- Side bug: in the pack-on, aa=1 run, every shot after `set_config core:fov 30` drew only the sky (7
  shots over about 20 s, `ft_zoom_sheet.png`). With aa=0 and with the pack off, the same script drew
  the land. TAA or the pack's history after a live FOV change looks suspect.

## Broken or misleading

1. **Pack off, and the Graphics page doesn't say so.** With the pack turned off on the Shader Packs
   screen, presets and every effect row stay clickable and look active but change nothing.
   `video.rs` `row_note` only notes the Minecraft look, not "pack off". **This is how Ronald ended
   up on a flat vanilla look while picking Max.**
2. **HDR world looks bleached and flat by day** at the default exposure; close crowns lose their
   side shading (`hdr_on_off_A.png`). bloom=0 also shifts the exposure (`sheet_post_*.png`).
3. **Clamped ranges:** `look_shade`/`look_fill`/`look_leaf_sun` (min 0.5), `look_canopy` (0.2),
   `look_saturation` (0.7). The menu cannot reach "off" for these, so check that the minimums are
   meant.
4. render_scale 0.5 (his saved value) visibly smears close leaves. That is expected, but it adds to
   the "flat" impression.

## Proposed fixes (not done here: engine and pack owners)

- **(a) UI, small, `mods/base/src/video.rs`:** in `row_note`, also return a note when
  `!shaderpack::is_ours(&SHADER_PACK.get())` (a new short key, e.g. `video.base.pack_off_short`:
  "Shaders off"). Better still, have picking a preset, or a "Shaders" row on the Graphics page, turn
  chiacraft's pack back on.
- **(b) HDR exposure:** look at auto exposure for daytime greens (`post.wgsl` `fs_exposure`,
  `EXPOSURE_REF`) and at why exposure follows `core:bloom`. A target that keeps crown side faces
  darker (or Hejl's toe) should bring back the solid look. Check against `hdr_world=false` at view A.
- **(c)** Decide whether the clamped minimums above are meant.
- **(d) Far veil:** see "Far trees pale". First check that `look_fog_amt`/`look_air_haze` take
  (launch `--config`), then find which `one_fog` term gives about 0.5 opacity at 100 blocks by day.
- **(e)** Look into the FOV change with TAA that leaves the land undrawn (`ft_zoom_sheet.png`).

## See-through cubes with `core:cube_fade_band 0` (Manager's CI question, 12-02)

CI's software Vulkan drew water, ice and slime only through the fading pipelines and lost them at band
0. **On the Mac (M3 Max, the same CI dmg) they draw at band 0**, pack off and pack on.

Scene: a stone slab in open air at y 238–240 (seed 42, Ronald's config copy), with a 3x3 water pool,
two ice blocks, a slime block, and two empty pits that each get a fresh water source shot 2 s later
(ticks frozen, so the source stays one block). Two launches, band 32 and band 0, pinned with
`--config`; the run log confirms "the launch holds core:cube_fade_band = 0". The pack is turned on
live mid-run.

Sheet: `fw4_sheet.png` (`fw4_band{32,0}/{off,on}_{static,water2s}.png`). The four band-0 shots look
the same as band 32. Script: `tester-tools/mac1202/scripts/fade_water4.txt`.

Script trap: fills sent before the `/tp` (from spawn) failed silently because the chunks weren't
loaded yet, which cost three tries (fw, fw2, fw3). Build a scene after `tp` + `loaded`.
