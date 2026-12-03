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
- Debug views 27/28 (`pathtrace.wgsl`) give each pixel's world position and normal, so a probe's
  pixel maps to an exact point of the scene. Other views read the parts of the light: 19 the lamps'
  traced light, 14 the lightmap's block light, 18 the sun (plus block and floor light) at a quarter,
  1 the albedo, 0 the whole diffuse light.
- Scenes are built with `/tk fill` in the flatlands, with ticks frozen, in RTX mode
  (`core:path_traced=1`, `rt_shadows=2`, `rt_reflections=1`, `hdr_world=1`, Max). Scripts and
  analysis: `~/Coding/chiacraft-archive/tester-tools/rt-accuracy/` (`s1.txt`, `probe.py`,
  `analyze_s1.py`); runs: `~/Coding/chiacraft-archive/images/rt-accuracy/<date>/<run>`.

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

## Measured

(filled in from the runs below)
