# Is the RTX mode physically correct? Controlled scenes with known answers

Ronald, 12-03: "is there ways to prove it's working correctly and accurately? ... specific controlled
environments ... especially like in a dark place with a torch, different lights. We also support
different colors ... how glass interacts ... and also like of course shadows too."

The rule (Ronald, 12-03): the references (Remix, Bliss) are not 1:1 targets. The light transport must
be physically right, and where a reference differs from the right answer, the right answer wins.

## How we measure

- `core:pt_probe N` (engine, `world_render/rt.rs`): the path tracer's own output (`pt_out`) for each
  pixel, averaged over N frames, written to `pt_probe_<n>.bin` beside the shots. It is linear and
  taken before the denoiser, the air and the tone curve. The diffuse light it holds is the light a
  white surface there would send back: E/π in the world's light units, whatever the surface's own colour.
- Debug views 30/31 (`pathtrace.wgsl`) give each pixel's world position and normal, so a probe's
  pixel maps to an exact point of the scene. View 32 is the white furnace (white surfaces, a sky of
  1, no other light), view 33 the cosine-weighted integral of the sky a surface faces
  (`pt_sky_quadrature`, 24 x 24 midpoints of `pt_sky_miss`). Other views read the parts of the
  light: 19 the lamps' traced light, 14 the lightmap's block light, 18 the sun (plus block and floor
  light) at a quarter, 17 the indirect light at a quarter, 1 the albedo, 0 the whole diffuse light.
- Scenes are built with `/tk fill` in the flatlands, with ticks frozen, in RTX mode
  (`core:path_traced=1`, `rt_shadows=2`, `rt_reflections=1`, `hdr_world=1`, Max). Scripts and
  analysis: `~/Coding/chiacraft-archive/tester-tools/rt-accuracy/` (`gen_s2.py` writes `s2.txt`; `probe.py`,
  `analyze_s2.py`, `analyze_s2b.py`); runs: `~/Coding/chiacraft-archive/images/rt-accuracy/<date>/<run>`.

## What the code computes, scene by scene (read before the runs, 12-03)

The path tracer (`mods/base/shaderpack/pathtrace.wgsl`) is not a free physical integrator. It traces
visibility (sun, lamps, one bounce, a radiance cache) through the look's own light model (`light_on`:
Bliss's sky facing, the lightmap's curves, a minimum light). Each scene therefore checks two things:
whether the tracing itself is right, and where the light model departs from physics by design.

| scene | physics | what the code does | prediction |
|---|---|---|---|
| Torch / glowstone in a sealed room | E = I cos θ / r² (a sphere source: the same outside it) | `pt_block_direct`: the lamp's colour at the lightmap's level, x strength x cos x min((25 + r₀²)/(d² + r₀²), 3), x a window (1 − (d/e)²)² that reaches 0 at e = the light level (15 blocks), then capped to 1.25 x the lightmap's block light there (`pt_nee_near_cap`), and none at all where the lightmap has no block light | inverse square only near the lamp; at 9 blocks about 0.4 of it from the window alone; nothing past Minecraft's 15-step diamond |
| Light through walls | none | the shadow ray to a point on the lamp; the lightmap is blocked by opaque blocks | 0 in the sealed room next door |
| Red + blue lamps | light adds: E(both) = E(red) + E(blue), per channel | the draws add up in expectation (RIS), then the cap uses the lightmap, which takes each channel's brighter lamp, not their sum | close to additive where the two don't overlap the same channel |
| Sun penumbra | the sun's disc is 0.53° across: radius 0.00465 rad; a blocker H up gives a penumbra about 2 x 0.00465 x H / cos²θ wide | `PT_SUN_CONE` = 0.012 rad (world.wgsl `SUN_CONE` the same) | penumbra 2.6 x too wide |
| Stained glass's coloured patch | the patch's colour is the glass's transmission, the same filter that colours what is seen through it | `rt_sun` gives the colour mix(1, texel, alpha), but the path tracer then takes `dot(sun, 1/3)`: the sun's light is grey | a grey patch, no colour |
| Clear glass's frame | the opaque frame blocks the sun completely | shadow rays read the texture's alpha at mip 2 (`RT_ALPHA_MIP`, linear): the 32 px glass frame reads at most 0.5 there | frame shadow lets at least half the sun through |
| Leaves | light only through the transparent texels; each gap throws a sun image (a pinhole) | the same mip-2 alpha: 45 % of the oak's opaque texels let more than 10 % through | spots blurred and the leaf's shade lifted; average still right (mip keeps the mean) |
| Glass reflectance | Fresnel for n = 1.5: 4 % at normal, 9 % at 60°, 39 % at 80° (one surface) | world pass (`glass_lit`), not traced: Schlick from F0 0.04, reflecting only the sky (`water_sky`), never the room | the formula is right; a pane indoors mirrors the sky, not the room |
| Glass offset (refraction) | a 1-block slab at 45°, n = 1.5: 0.33 blocks of offset | no refraction for glass (only water bends) | none |

## Measured (run s2, 12-03, 5090, exe 38790da51, 1280 x 720)

Run dir `~/Coding/chiacraft-archive/images/rt-accuracy/2026-12-03/s2` (`analysis.txt`, shots). Every
number is a probe mean, linear, over the frames given; "answer" is the physics, or the code's
own reference where the test is of the tracing (sky plate, furnace).

| scene | answer | measured | verdict |
|---|---|---|---|
| Sky plate, `look_pt_sky_seen` 0: a white plate 40 up, sky only; traced indirect (4 x view 17, 512 frames) against the sky's cosine integral (view 33) | ratio 1 | (0.2367 0.2972 0.3662) vs (0.2367 0.2969 0.3668): 1.000 / 1.001 / 0.998 | pass (within 0.2 %) |
| Sky plate, `look_pt_sky_seen` 1 | ratio 1 | (0.1020 0.1491 0.1943) vs (0.1012 0.1484 0.1946): 1.008 / 1.004 / 0.999 | pass (within 1 %) |
| White furnace, open field with a box, wall, trench (view 32, 512 frames) | 1 everywhere | mean 0.9991, median 1.0000, 1st percentile 0.9956; 0.41 % of pixels off by > 5 % (edge pixels) | pass |
| Penumbra, roof edge 20 up, sun 35.0 deg from the zenith, `look_sun_cone` 0 (0.012 rad) | 10-90 % width of a 0.012 rad disc: 0.491 blocks | 0.490 | pass (1.00) |
| Penumbra, `look_sun_cone` 4.65 (the real sun, 0.00465 rad) | 0.190 | 0.180 | pass (0.95; half a pixel on the floor) |
| Glowstone 4.5 up in a sealed stone room: traced lamp light x r^3 / h (inverse square and cosine: constant) | constant | 1.00, 1.08, 1.00, 0.98, 0.97, 0.92, 0.83 at 0-6 blocks out, then 0.25, 0.14, 0.09, 0 at 7-10 | inverse square holds to 7.5 blocks of distance (x 6), then the reach window and the lightmap cap cut it (by design: Minecraft's 15-step reach) |
| Torch on the floor (flame 0.6 up) | constant | 1, 2.3, 4.5, 7.5, 13.8 at 0.5-3 blocks, 13.1 ... 5.3 at 4-10 | fails near the flame: within 2.9 blocks the light is flat with distance (`pt_nee_falloff`'s `PT_NEE_HOT` 3 plateau: (5² + r²)/(d² + r²) capped at 3), so a torch's pool is 13 x too dim at its foot against 3 blocks out; past 3 blocks inverse square, then the window |
| Sealed room beside the glowstone | 0 | traced 0.00000 (max), lightmap 0.00000; whole diffuse 0.00014 (the look's minimum light) | pass: no leak |
| Red + blue lamps 6 apart: traced light (view 19) of both against red alone + blue alone, per channel | 1 | blue 0.94-1.09; red 0.98-1.01 near the red lamp, 0.84, 0.73, 0.66, 0.56 towards the blue one | fails: red is lost where the blue lamp is near (see below) |
| the same, lightmap (view 14) | 1 | 1.00 (it takes each channel's own light) | pass |
| Clear glass 3 x 3, 4 up: sun through (view 18 over the open floor), `look_rt_alpha_exact` 0 / 1 | frame texels (alpha 1) 14.4 % of a face; two faces 0.73-0.86 at this sun | 0.732 / 0.789 | exact cut matches the cutout pass's own picture (texels under 0.5 are holes) |
| Red / blue stained glass, the same | per face mix(1, c, a): two faces about (0.54 0.28 0.28) | red (0.569 0.289 0.289) / (0.564 0.305 0.305); blue (0.29 0.33 0.57) / (0.31 0.34 0.56) | pass: the patch keeps the glass's colour (was grey before 8da290f5b) |
| One oak leaf block 4 up; a 5 x 5 one-layer crown 12 up | per face 0.19 (81 % opaque); a slanted ray crosses about 3 faces: 0.01-0.04 | block 0.027 / 0.019; crown 0.023 / 0.020, no lit spots | consistent with the leaf cube (a full leaf on each face); no dapple from one layer at noon |

### Coloured lamps: why red is lost

`pt_block_direct` draws one lamp a pixel a frame (RIS) and returns its light over the chance it was
drawn. `cs_trace` then caps that one draw at 1.25 x the lightmap's block light *luminance* at the
surface (`pt_nee_near_cap`, `core:pt_nee_near_cap` 1). A cap on a single draw, below what the draw
carries, takes light out of the mean. Near the blue lamp the red one is drawn rarely, so its draws
are large, and the luminance they are held to barely rises with the blue light (blue's luminance
weight 0.07, red's 0.21). Red's draws are cut, blue's are not: exactly the measured pattern.

The fix (83c3c1227): the near cap now holds each lamp's own light before its draw is weighed by its
chance (`pt_near` in `pt_block_direct`), for the pixel and the bounce alike.

### Runs s3 and s4: the cause and the fix measured (12-03, 5090, shared slot)

Same scene as s2: red lamp at x 57, blue at x 63, 4 up; traced lamp light (view 19, 256 frames)
along the floor, both lamps against red alone + blue alone. C1 = `core:pt_nee_near_cap` 1 (as
shipped), C0 = 0. Run dirs `.../2026-12-03/s3` (exe 38790da51, before) and `.../s4` (exe
b47644be2, after); `analyze_c.py <run> <index> C1 C0`.

| x | 55.5 | 57.5 | 59.5 | 60.5 | 61.5 | 63.5 | 65.5 |
|---|---|---|---|---|---|---|---|
| s3 C1, red both/sum (before) | 0.98 | 0.99 | 0.83 | 0.75 | 0.61 | 0.61 | 0.59 |
| s3 C0, red (cap off) | 1.02 | 1.01 | 1.02 | 0.98 | 0.97 | 0.88 | 1.00 |
| s4 C1, red (after the fix) | 1.01 | 1.01 | 0.98 | 1.00 | 0.95 | 0.96 | 1.23* |
| s4 C1, blue | 1.04* | 1.03 | 1.05 | 1.06 | 1.08 | 1.01 | 1.05 |

\* where that lamp's light is under 0.0001 (noise). Cap off restores additivity in s3, so the cap
was the cause; with the per-lamp cap, red and blue add within the 256-frame noise (about 5 %). The
whole diffuse (view 0, 256 frames, with bounce) adds within 10-15 % in both arms: its noise, not a
bias (the ratios scatter both sides of 1). **Pass.**

Sealed white room, eye inside, furnace sky 1 outside (view 32, 256 frames, s3 `F_closed`; s2's
eye was in the ceiling): answer 0, measured mean 0.00014 (the look's minimum light), max 0.042 over
921 600 pixels. The same room from outside (`F_outside`): mean 0.980. **Pass: no light through
walls in the furnace either.**

### Run s5: the torch's near plateau, before/after for Ronald (12-03, 5090, exe b47644be2)

Three arms, same camera, auto exposure off, midnight. A = today (`look_pt_lamp_hot` 0, so
`PT_NEE_HOT` 3, near cap on); B = plateau off (`look_pt_lamp_hot` 1000); C = plateau off and
`core:pt_nee_near_cap` 0. T = a torch on the floor of the sealed room; W = a wall torch (flame
2.6 up) in a cobblestone room with furniture. Lamp light (view 19, 256 frames) x r^3/h, relative
to 3 blocks out (T) or 3.6 out (W); physics is 1 everywhere until the reach window. Sheet:
`.../2026-12-03/s5/sheet_torch.png` (rows T, W; columns A B C, 1280 x 720 each).

| arm | T at 0.5, 1, 1.5, 2, 3, 4, 5, 6, 8 blocks | T whole light at the foot / 3 off | W floor 0.6 ... 6.6 from the wall |
|---|---|---|---|
| A today | 0.07 0.17 0.33 0.54 1 0.96 0.88 0.80 0.60 | 0.259 / 0.060 | 0.58 0.72 0.78 0.98 1 0.93 0.85 0.76 |
| B plateau off | 0.12 0.36 0.81 1.03 1 0.95 0.87 0.79 0.59 | 0.427 / 0.060 | the same as A |
| C plateau + near cap off | 0.23 0.74 1.04 1.04 1 0.95 0.87 0.79 0.59 | 0.840 / 0.060 | 0.92 1.11 1.10 1.05 1 0.94 0.85 0.76 |

- Past 2 blocks every arm is the same: the change only touches the pool at the flame's foot.
- The plateau alone (B) makes a floor torch right from 1.5 blocks; within 1 block the near cap
  (1.25 x the lightmap's block light) still holds it down. A wall torch's floor is far enough from
  the flame that the plateau never acts there (A = B); the near cap is what flattens it.
- With both off (C) the floor torch is right from 1 block out and its foot is 3.2 x today's; the
  wall torch shows a bright patch round itself on the wall and floor near the wall up to 1.6 x.
  The 0.23 left at 0.5 blocks is most likely the lamp's own softening radius in `pt_nee_falloff`
  ((at^2 + r^2)/(d^2 + r^2)), which keeps a point light finite at its source.
- Nothing changed by default; Ronald picks.

### Run s6: arm D, the flame as a sphere light (12-03, 5090, exe 13ad36fad)

s5's arms plus D: `base:look_pt_lamp_sphere` 0.09 (option 156, a torch's 2 x 2 x 3-pixel flame as a
sphere of the same volume), plateau and near cap off. D is sampled by solid angle over the cone the
sphere fills (`pt_sphere_draw`): exact inverse square outside it, bounded by its own radiance inside,
and it skips `pt_nee_cap`, the per-draw cap of 1.5 (`core:pt_nee_sample_cap` 1, on by default). That
cap is what still held C at 0.23 half a block out, not the softening radius (its share there is 6 %).
Sheet: `.../2026-12-03/s6/sheet_torch_abcd.png` (rows T, W; columns A B C D).

| arm | T r^3/h at 0.5, 1, 1.5, 2, 3, 4, 6, 8 | T whole light at the foot | W floor 0.6 ... 6.6 |
|---|---|---|---|
| A | 0.07 0.17 0.33 0.54 1 0.96 0.80 0.60 | 0.26 | 0.58 0.72 0.78 0.98 1 0.93 0.85 0.76 |
| B | 0.12 0.36 0.80 1.03 1 0.95 0.79 0.59 | 0.43 | as A |
| C | 0.23 0.74 1.05 1.04 1 0.95 0.79 0.59 | 0.84 | 0.92 1.11 1.10 1.05 1 0.94 0.85 0.76 |
| D | 1.01 1.06 1.06 1.04 1 0.94 0.79 0.59 | 3.65 | as C |

D is the physics from half a block out (the 0.79 and 0.59 past 5 blocks are the reach window, the
same in every arm). The wall torch's floor is 2.6+ blocks from the flame, so there D = C.

Noise near the flame (ring 0.3-1.3 blocks from it, whole light, 8 one-frame probes; the shot after
TAA): relative spread per pixel T 0.13 / 0.01 / 0.03 / 0.05 (A B C D), W 0.65 / 0.53 / 0.64 / 0.63;
speckles over 4 x the ring's mean: none in any arm but WA (0.9 per 1000 px-frames); in the shots
none. The clamps take out no noise here: the sphere light, sampled by solid angle, is as quiet as
today. (A one-frame probe is the tracer's own output, before TAA.)

### Run s7: the default confirm (12-03, 5090, exe 88f746b9a, no lamp settings set)

`base:look_pt_lamp_sphere` 0.09 is the default since 88f746b9a, and a flame's light skips the near
cap too. Run with defaults only (`s7.txt`, arm Z):

| | T r^3/h at 0.5, 1, 1.5, 2, 3, 4, 6, 8 | T at the foot | W floor 0.6 ... 6.6 |
|---|---|---|---|
| s7 Z (defaults) | 1.00 1.06 1.06 1.04 1 0.94 0.79 0.59 | 3.60 | 0.58 0.72 0.78 0.98 1 0.93 0.85 0.76 |
| s6 D | 1.01 1.06 1.06 1.04 1 0.94 0.79 0.59 | 3.65 | 0.92 1.11 1.09 1.05 1 0.93 0.85 0.76 |

The floor torch matches D. The wall torch does not: it is the same as A, because it is not listed as a
flame (bit 30 of its light word, set only from bit 24 of a listed light, `world_render.rs`
`set_body_lights`; the mesher's `emitter` never sets it). So it takes the glowing-block path (a
0.5-block light aimed at its faces) and keeps the near cap; in s6 D's wall-torch change came from
`core:pt_nee_near_cap` 0 for every lamp, not from the sphere. Why the floor torch is listed as a
flame and the wall torch is not is open (follow-up). Noise: TZ ring rel. spread 0.053 (D 0.052), WZ
0.655 (A 0.653), speckles as before.

### Runs s8 and s9: every flame a flame (12-03, 5090, defaults only)

a4aac13aa lists a torch, candle or lantern as a flame (`Content::light_small`, bit 24 of the
mesher's light word); 14e716a8b stops a sphere flame's shadow ray where it enters the lamp's own
block (s8: ended at the sphere, a lantern's own frame and glass darkened the floor round it to 0.04
half a block out). s9, exe 14e716a8b, r^3/h relative to 3 blocks out at 0.5, 1, 1.5, 2, 3, 4, 6, 8:

| lamp | s9 | note |
|---|---|---|
| floor torch (T) | 1.03 1.07 1.06 1.04 1 0.95 0.79 0.59 | as D |
| wall torch (W, floor 0.6 ... 6.6 off the wall) | 0.89 1.08 1.07 1.04 1 0.94 0.85 0.77 | D 0.92 1.11 1.09 1.05 1 0.93 0.85 0.76 (s7, before a4aac13aa: as A) |
| lantern on the floor (L) | 0.82 1.01 1.06 1.04 1 0.95 0.79 0.59 | s8 0.04 0.28 0.69 ...; the 0.82 half a block out is the lantern's own footprint |
| soul torch (S) | 1.07 1.15 1.13 1.09 1 0.88 0.55 0.22 | level 10: the reach window closes nearer |

Fire and campfires stay whole lights. The wall torch's sphere sits at its block's (0.5, 0.6, 0.5): the
lamp word has no facing, so it is about 0.3 block off the tilted flame, and the wall behind gets a
bright spot round it (per-pixel spread 0.076 over single frames, the shots clean). Seen in passing:
the soul torch's model draws with the missing-texture checker (not lighting).

## Handoff (12-03, to living-fire): what is left of the lamps' accuracy work

Two pieces, both in the lamp list:

1. **light_small from the FLAME tag.** Today `Content::light_small` (`crates/engine/src/content.rs`)
   says a block is a small flame when its name has torch, candle or lantern in it. Living-fire's
   `flame` tag (`abi::comp::FLAME`, `mods/base/src/blocks.rs` `FLAME_TAG`) covers torches, candles,
   lanterns, campfires, fire and the furnace. Make light_small "has the FLAME tag and is not
   block-sized": leave out fire, campfires and the furnace, which fill their block and should stay
   whole lights (lit from their faces). Then drop the name test.
2. **The wall torch's flame point.** A small lamp's sphere sits at its block's (0.5, 0.6, 0.5)
   (`pathtrace.wgsl`: `pt_block_direct`'s `pt_sphere_draw` call, and `pt_nee_target`,
   `pt_nee_tests`, `pt_res_sees`, now `pt_lamp_mid` on living-fire). The lamp word has no facing, so
   a wall torch's sphere is about 0.3 block from its tilted flame (vanilla's leaning model in
   `crates/sdk/src/shapes.rs` `torch_state`: the flame about (0.24, 0.8, 0.5) for a wall to the
   west). Needs the facing (2-3 bits) in the light word, or a per-state flame offset from the model.

Bit layout of a light, as it travels:
- `Mesh::lights` (u64, `client/mesher.rs` `emitter`): bits 0-3 x, 4-7 y, 8-11 z in the cube; 12-15
  r, 16-19 g, 20-23 b level; **24 small flame** (`light_small`, and `world_render.rs`
  `set_body_lights` for entity and body lights); 25-28 strength in quarters; living-fire: **29
  flame** (the FLAME tag, its flicker); high 32 bits the texture plus 1.
- Listed lamp word (u32, `client/world_render/rt.rs` `light_words`): 0-5, 6-11, 12-17 place from
  the cube's corner plus 16; 18-29 the levels (r, g, b); **30 small** (from bit 24); 31 in a field.
  The second word: 0-3 strength in quarters, then (living-fire) bit 4 flame, the texture from bit 8.
- Reservoir (`pt_res`, `pathtrace.wgsl`): x the place (6 bits an axis, plus 32) and the word's bits
  18-31; y strength 0-3, draws 4-11, texture 12-30 (living-fire: 19 bits) and bit 31 flame.

Where a small lamp's light goes (`pathtrace.wgsl`, `pt_block_direct`): with
`base:look_pt_lamp_sphere` > 0 (0.09 as made) a sphere of that radius, drawn by solid angle
(`pt_sphere_draw`), its radiance matched to the lightmap `at_d` blocks off; no plateau, no
`pt_nee_cap`, no `pt_near`; the shadow ray stops at the lamp's own block. Its checks: the T, W, L, S
rooms of `gen_s8.py` and `analyze_s8.py` (`~/Coding/chiacraft-archive/tester-tools/rt-accuracy`),
each r^3/h about 1 from half a block out.

### The soul torch's look (s10/s11, 12-03, exe 382152d75, not lighting)

`mc_set.rs` gives the soul torch `item_texture("soul_torch")` with no `textures/item/soul_torch.png`:
the log said "missing texture base:item/soul_torch" and a floor soul torch drew a magenta-black
checker. 382152d75 adds that file (a copy of the block's two-teal placeholder): the warning and the
checker are gone (s11, `.../2026-12-03/s11`), and a wall soul torch draws as a teal stick. But a
floor soul torch now draws as a flat, block-sized teal square standing upright, beside base's torch
drawn as a stick and flame. So the floor soul torch seems to draw its item picture, not
`torch_state`'s stick. Open: why its floor state differs from base's torch (same `torch_state`), and
real art for both pictures (the `game-art` skill) in place of the placeholders.
