# The Minecraft look (branch mc-look, 12-02)

One row at the top of Graphics ("Look" heading on settings-menu-cleanup's grouped tab): **Minecraft look**,
on/off. On, the game is drawn as vanilla Minecraft Java 1.21.1 draws it.

## What it does

`mods/base/src/mc_look.rs` (base) and `core:mc_look` (engine, `app::api::mc_look`):

- **Turns off and remembers** (`mc_look_was`, put back when the look goes): the shader pack (with it sun
  shadows, bloom, grade, exposure, mist, soft clouds, cloud shadows, screen effects), ray-traced shadows and
  reflections, path tracing, anti-aliasing (vanilla has none; AA changes at the next start, as its own row
  does). A preset applied while the look is on keeps its values for later; choosing a shader pack turns the
  look off.
- **The engine's plain look** (already vanilla's: face shade, AO, sRGB light, gamma fog and water) plus,
  under `core:mc_look`: 1.21.1's lightmap and sky darkening, quick rain onset, fancy leaves, the sun's path
  straight overhead, the moon opposite the sun, clouds ending a little past the view.
- **Base**: Minecraft's biome colours for leaves, grass and water (`seasons.rs`, as `base:mc_leaf_colours`),
  no fireflies or wind life.
- **Kept as the game's** (not look): days and seasons, the moon's phase, the held torch's light, distant
  terrain (the view rows set it; with distant terrain off the fog is vanilla's cylinder at the view distance).

Engine changes: `notes/ENGINE_CHANGES.md`, "The Minecraft look".

## How it is checked

Tools in `~/Coding/chiacraft-archive/tester-tools/mc1202/` (5090 Windows, every game alone through gpulock):

- `poses.txt`: 15 poses in the RTX demo world (Minecraft coordinates): day, canopy, forest, snow, water x2,
  sunset x2, dawn, night x3 (torches, lanterns), caves x2, rain.
- `gen.py` writes `mc_van.txt` (vanilla), `mc_plain.txt` (ours, shaders off: before) and `mc_look.txt`
  (ours, the look on: after). Same pins on both sides: fov 70, view 16, no distant terrain, no upscaler,
  brightness 0.5, summer, mobs off, F1, `/time set`, `wait 1`, `/tick freeze` per pose.
- `mc_chain1.sh` (`RUN=r2 SKIP_VAN=1` reuses a vanilla set): deploy the branch, vanilla 1.21.1 (Prism,
  fancy, AO, biome blend 2, mipmaps 4, clouds on), plain, look. Ours imports the demo world with
  `--mc-121-blocks` and the `mcvanilla` pack (vanilla 1.21.1 block textures and, since r2, its sun, moon
  and clouds pictures; local only, never shipped).
- `sheet.py <run dir> <tag>`: `pair_<pose>.jpg` (vanilla | look, full size, unmarked), `three_<pose>.jpg`
  (vanilla | before | after), `sheet_all.jpg`, `numbers.md` (CIEDE2000 mean and share over 10, luma,
  saturation, on a 480-wide copy).

Sheets: `~/Coding/chiacraft-archive/images/mc1202/2026-12-02/sheets/` (r1), `sheets_r2/` (r2), `sheets_r3/` (r3) and
`sheets_r4/` (r4, mc-look2, the final; its vanilla and before sets are r1's and r3's, `chain4.sh`). `chain_def.sh` checks the default look (chiacraft pack, the look off) on the branch against the dev commit
under it (`r3_def` vs `r3_defbase`).

## Results

r1 (before = shaders off, after = the look, commit 344077d):

| pose | before dE00 | before >10 | after dE00 | after >10 |
|---|---|---|---|---|
| 1-day_cherry | 5.1 | 18% | 4.4 | 16% |
| 2-day_canopy | 7.0 | 19% | 5.6 | 16% |
| 3-forest_oak | 5.8 | 10% | 7.8 | 28% |
| 4-snow | 3.9 | 9% | 2.8 | 8% |
| 5-water_coast | 5.9 | 19% | 2.4 | 5% |
| 6-water_morning | 6.0 | 19% | 2.4 | 5% |
| 7-sunset_coast | 6.5 | 21% | 5.4 | 21% |
| 8-sunset_nave | 4.3 | 6% | 3.2 | 6% |
| 9-dawn_cathedral | 7.9 | 28% | 8.3 | 34% |
| 10-night_storeroom | 2.2 | 2% | 1.5 | 2% |
| 11-night_lighthouse | 3.1 | 0% | 1.5 | 0% |
| 12-night_coast | 3.0 | 0% | 1.2 | 0% |
| 13-cave_mine | 2.6 | 3% | 2.3 | 2% |
| 14-cave_ice | 3.0 | 4% | 1.6 | 2% |
| 15-rain_cherry | 7.4 | 31% | 7.1 | 30% |

r3 (before = shaders off, after = the look, commit d43a926b5):

| pose | before dE00 | before >10 | after dE00 | after >10 |
|---|---|---|---|---|
| 1-day_cherry | 6.3 | 23% | 5.0 | 17% |
| 2-day_canopy | 7.1 | 19% | 5.3 | 13% |
| 3-forest_oak | 5.8 | 10% | 2.1 | 1% |
| 4-snow | 4.8 | 14% | 3.4 | 11% |
| 5-water_coast | 6.0 | 19% | 1.7 | 1% |
| 6-water_morning | 6.0 | 19% | 1.7 | 1% |
| 7-sunset_coast | 6.0 | 18% | 3.8 | 11% |
| 8-sunset_nave | 4.3 | 6% | 3.0 | 5% |
| 9-dawn_cathedral | 4.9 | 13% | 3.5 | 10% |
| 10-night_storeroom | 2.2 | 2% | 1.5 | 2% |
| 11-night_lighthouse | 2.8 | 0% | 1.0 | 0% |
| 12-night_coast | 3.0 | 0% | 1.2 | 0% |
| 13-cave_mine | 2.6 | 3% | 2.3 | 2% |
| 14-cave_ice | 2.9 | 4% | 1.3 | 0% |
| 15-rain_cherry | 8.0 | 35% | 7.4 | 33% |

r4 (after = the look on mc-look2, commit 9a982e4; before as r3):

| pose | r3 after dE00 | r4 after dE00 | r4 >10 |
|---|---|---|---|
| 1-day_cherry | 5.0 | 4.3 | 16% |
| 2-day_canopy | 5.3 | 5.2 | 13% |
| 4-snow | 3.4 | 2.9 | 10% |
| 7-sunset_coast | 3.8 | 3.4 | 10% |
| 9-dawn_cathedral | 3.5 | 3.4 | 10% |
| 15-rain_cherry | 7.4 | 7.2 | 28% |

r5 (commit 5cafc62, sunsets and nights again, `chain5.sh`, `sheets_r5/`): 7-sunset_coast 3.5, 8-sunset_nave 3.0,
11-night_lighthouse 1.0, 12-night_coast 1.2.

The other poses as r3. Rain's number is mostly the drops' places (each run's columns fall at their own phase).

(r2 and r3's "before" carry vanilla's sky pictures, r1's base's own, so their before numbers differ from r1's.)
The day shots' remaining numbers are mostly the clouds' places (below).

Fixed after r1:
- **Jungle leaves** (3, 9): base's evergreens share one tint, which the Minecraft colours set to spruce's
  fixed grey-green, so an imported jungle stood grey-green beside vanilla's bright jungle green. Now each
  biome gives its evergreens its own Minecraft foliage colour, spruce's only in conifer biomes, the
  mangrove's in mangrove swamps (`seasons.rs` `mc_evergreen`; also fixes `base:mc_leaf_colours`).
- **Sun, moon, clouds pictures**: the comparison drew base's own sky pictures (a bigger bright sun square,
  other cloud shapes); the test pack now carries vanilla's (test data only).

Fixed after r2:
- **Clouds' fog** (1, 4, 14): fogged by distance as before, ours ran to the horizon as hard thin slats; now
  vanilla's terrain fog on them (cylinder at the view distance, in sRGB values, alpha kept), the pale band
  over the horizon (`common.wgsl` `trace_cloud`, `Scene.behind.w` bit 8).
- **Clouds' height**: Weft's 224.33, vanilla 1.21.1's 192.33; ours stood 32 blocks higher and the fog took
  their undersides too soon (peach undersides at sunset).
- **Stars**: 129 of 255 against vanilla's 64 at midnight; now vanilla's.

All of these apply only with the look on (`api::mc_look`, bit 8); the default and Bliss looks keep their
clouds and stars. Checked (`chain_def.sh`, `sheet_def.py`, `sheets_def/`): the default look (chiacraft pack) on
the branch against dev a21001d under it, all 15 poses dE00 0.14-0.40 (rain 0.89: where the streaks fall), the
same clouds at the same height and the same stars; the only places that differ are birds and rain.

## Gaps left

Fixed on mc-look2 (12-02, r4; all only with the look on):
- **Cloud alpha**: vanilla's 0.8. 1.21.1's fancy clouds draw their depth first and then colour only where a face is
  nearest, so one face shows; Weft's 0.96 (stage 1's "faces stack") hid the sky. Checked on r3's rain shot: vanilla's
  underside 106 110 117 = 0.8 of its 111 grey over the 103 113 137 sky; ours at 0.96 was 110 111 112. This was also the
  rain clouds' "warmer grey": the same underside without the sky through it.
- **Sunset sun**: vanilla adds sun.png (opaque, a dim square glow up to 40 of 255 round an 8-texel core) to the
  screen's sRGB values; ours added it in linear light, where 40 of 255 is nearly nothing and the yellow rim stayed
  yellow. Now added as vanilla's blend does, the sky behind made again in the body's pixel (`sky.wgsl`), with the
  exact sRGB curve both ways (r4 used pow 2.2, which turned the picture's 1/255 border into 6/255: a pale hard-edged
  square round the sun; r5, 5cafc62, fades softly as vanilla's). The moon's faint blue halo (in vanilla's
  moon_phases.png itself) now shows as vanilla's does (r5 poses 16, 17: overhead and low, ours only).
- **Rain**: Weft left out the 3 nearest rings of columns, where vanilla's wide near streaks are (its rain.png's
  1-texel streaks a block from the eye); now vanilla's whole 21 by 21 square, faded to its corners, not stopped at the
  clouds.
- **Ice cave wall**: not a difference. Brightened three times the left walls match within 1-3 of 255; the shot's
  remaining number is the sea through the mouth (below).

Left:
- **Clouds' places**: vanilla moves them by a client tick counter from launch (`ticks * 0.03`), so where a cloud stands
  differs run to run; not a look difference.
- **The sea's far floor** (7, and through the ice cave's mouth): vanilla's seabed shows through the water out to the
  fog: dark kelp against a lighter fogged floor. Ours is inverted: pale kelp against navy. Ruled out (mc-look3):
  the water's mix (vanilla's, in gamma); loading and occlusion (r4_diag: simulation distance 16, occlusion culling
  off, the same); content (the demo save has every chunk from x 224 to 832, z -384 to 48 at status full, the floor's
  sand, clay and kelp in them; checked in the region files); time to load (r6 pose 7w waits 60 s before freezing,
  the same). Left: a render difference, how the deep floor far off is lit or drawn under our water (its sky light
  through the water, `far_water`'s dark bed taking over, or the water face's alpha far off). Its own item.
- (fixed on mc-look3) **Night sky**: the fog and sky colours went linear with pow 2.2, which crushed the dark end
  (vanilla's night fog 10 12 20 came out 3 4 13); now the exact sRGB curve (`environment.rs` `to_linear`, the
  sky's gradient). r6: 10 11 20 against vanilla's 10 12 20; night poses dE00 0.9 and 0.9.

For RTX parity (`mc_set.rs`, theirs; not the look):
- redstone torches drawn as unlit torches;
- powered rails drawn as plain rails;
- three of four candles missing in a group;
- vanilla's particles don't show (cherry petals, campfire smoke, redstone dust).

## Merging

- settings-menu-cleanup is merged in (dev 4cda2f3): the look's row stands under a "Look" heading at the top of
  the grouped Graphics tab.
- The Shaders and RTX switches (settings-three-switches) should go off with the look as the pack and ray
  tracing do here (`mc_look.rs` `turn_off`).
