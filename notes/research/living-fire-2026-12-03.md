# Living fire: flames that move, light that flickers (research, 12-03)

Ronald, 12-03: "Torches and flames should look like real fire and actually flicker." Branch
`claude/living-fire-088d78`, cut from local dev 3977e8eb4.

## What the references do

- **RTX Remix: no light flicker.** dxvk-remix has no parameter that animates a light's power or
  position; its Logic graph "cannot yet modify individual light or material properties at runtime"
  (toolkit-remix `docs/howto/learning-logic.md`), and `SphereLightOverride` sets only a radius.
  Its flames animate only as materials: AperturePBR's `sprite_sheet_rows/cols/fps` scroll every
  map, the emissive one included, so in the path tracer an animated emissive flame does make the
  light it casts change, but every copy runs the same loop in step. Particles can play a sheet once
  per life ("flickering flames" in `learning-particles.md`). Remix is no bar to match here: we go
  past it, as Ronald asked ("not sure if Remix already supports it").
- **Minecraft Java (26.3 jar):** one world-wide random walk, `flicker += (r1-r2)*r3*r4*0.1;
  flicker *= 0.9` at 20 Hz, fed in as `blockFactor = flicker + 1.4`: about 2 % of block light,
  every torch in step, stepped 20 times a second. Torch, soul torch and candle textures are still
  pictures; their motion is flame and smoke particles. `campfire_fire` changes frame every 2 ticks,
  `fire_0` 32 frames one a tick, `lantern` every 8 ticks: loops, the same everywhere.
- **Complementary Reimagined:** `BLOCKLIGHT_FLICKERING` (off as made, 2-10): a noise texture read
  at a point moving with time, one value for the whole screen, mixed in by (level/10)^2.
- **Bliss:** no block-light flicker (method read only; all rights reserved, no code copied).
- **Quake's light styles:** fire is style 1, `mmnmmommommnonmmonqnmmo`, a 2.3 s loop up to a third
  brighter: the visibly repeating kind to avoid. Dagor Engine's flickering lights draw random
  attack/on/release/off times per cycle with fine noise (17 Hz) on top.
- **Ours before this:** `look.wgsl` `block_light` multiplies by two sines of time over 2-block cells
  (4.5 % and 3 %), so pools flicker in bands across the world, not per torch; the Bliss path
  (`bliss_block_light`, on by default) has none. The path tracer's lamps are still.

## How real fire flickers

- Size sets the beat: puffing frequency f ~ 1.5 / sqrt(D), D the fire's width in metres (Cetegen
  and Ahmed 1993, 1.5-1.68 in later work). A torch head of 4 cm: about 7.5 Hz; a campfire of
  0.5 m: about 2 Hz; a bonfire of 1 m: 1.5 Hz.
- A candle alone in still air is steady: about 5 % slow drift over seconds, normal-distributed,
  no pattern (photodiode, cpldcpu 2016); a draught starts a damped ~5 Hz oscillation dying out in
  about 3 s, brighter while it lasts. Bundles of 3+ candles oscillate at 10-12 Hz (Kitahata et al.,
  PMC6344522; PMC5080605).
- Spectrum: flat at low frequencies, then falling at about 1/f^1.4 to 1/f^2.5 (Fujiwara et al.).
- Not found: a measured percentage for a torch's or campfire's light. We take the candle's 5 %
  drift plus a torch's faster puffing, about 8-12 % peak to peak at strength 1, and judge in clips.

## What Weft already has

- Animated textures (frames on the global game clock, `scene.light.z`): every copy in step.
- Ambient particles near the player (`core:flame`, `core:smoke` over torches; campfire smoke).
- Block shader snippets (`shaders/block/<name>.wgsl`, `fn shade(p: BlockPixel)`): per texture,
  with uv, pos and time: a flame can be drawn procedurally per block, each with its own phase.
- Block light is the lightmap baked into the mesh: no per-frame light updates, no per-torch
  identity at a pixel. The path tracer has a per-cube lamp table (binding 37, `RtLights`), made
  every 15 frames; the raster passes have none.

## Design

One flicker signal per flame, `flame_flicker(seed, t)`: brightness and a small offset, from smooth
value noise in three bands (about 0.6, 2.3 and 7.5 Hz for a torch; slower for big fires), each
with its own incommensurate rate and the flame's own phase from its block, so no loop shows and no
two torches move together. The same function drives:

1. **The flame** (`base:flame` block snippet): a procedural pixel flame (texel-quantized, our 32
   px grid) on two crossed planes over the torch's head; noise scrolled upward and masked to a
   teardrop eats its edges and tips (licking), its colour ramps white-yellow core to orange to red,
   and its overall brightness follows `flame_flicker`. Campfires and fires keep their art, with the
   same flicker on their brightness. Embers: a few rising sparks as particles.
2. **The light in raster and the traced-shadow paths:** the engine sends the pack the flames near
   the camera (up to 32, `Scene`), each with its place and level; at a lamp-lit pixel the pack
   finds which flames its lightmap level came from (their unoccluded level matches the pixel's)
   and scales the level by those flames' flicker, moving each flame by its offset so the pool's
   edge wavers. No remesh, no lightmap rebuild.
3. **Path tracing:** the lamp table gets a flame bit; the sphere light (RT accuracy's arm D,
   radius 0.09) moves by the offset and its power follows the flicker (after RT accuracy's torch D
   lands in dev).

A setting `base:look_fire_flicker` (0..2, 1 as made: on by default, strength only).

## First results (f1, 5090, 12-03)

A torch-lit stone room at midnight, clips with fire on and off (`base:fx_fire`), raster and path
traced. Mean luma of a floor patch beside the floor torch, over 12 s:

| path | fire on: range (sd) | fire off |
|---|---|---|
| raster | 2.7 of 87 (0.8) | 0.13 |
| path traced | 0.43 of 110 (0.13) | 0.13 |

- The design's +-10 % came out about +-1.5 % on screen in raster (several torches and the ambient
  share each pixel; the tone curve squeezes the rest): there, but nobody would call it flicker.
  Now +-25 % (`0.22` in `flame_flicker`); the drawn flame's height follows it a third as much.
- Path traced it was all but gone: our denoiser (SVGF, `denoise.wgsl`) blends a new frame in at
  5 %, ~20 frames of history, which keeps about 20 % of a 2.3 Hz flicker at 60 fps and 6 % of a
  7.4 Hz one. So under the denoiser the lamps' power stays steady in the tracer, and the pack's
  `fs_pt_finish` scales the denoised light by the flicker of this frame instead: the tracer works
  out each pixel's factor as the raster pass does (`fire_lit` on the hit's lightmap, on the lamps'
  share of its light) and hands it on in the kind's alpha beside the sky share. No engine change.
  Without a denoiser (or under DLSS's own) the tracer's lamps still flicker themselves.
- The floor torch's drawn flame reads well (licking tongues, white-yellow core, red rim). Wall
  torches showed no flame in either path: f2 shoots them from the side to see where it goes.

## f2 (5090, 12-03, ebc17e6c7)

The same floor patch, fire on (range, sd) against off:

| path | f1 | f2 | off |
|---|---|---|---|
| raster | 2.7 (0.8) | 8.9 of 87 (2.0) | 0.22 |
| path traced | 0.43 (0.13) | 7.8 of 110 (2.1) | 0.25 |

Both paths now flicker alike and visibly; the traced room shows no banding from the packed share.
Clips: `chiacraft-archive/images/living-fire/2026-12-03/f2{,pt}/captures` (fire_on / fire_off,
floor_close, campfire). Open: wall torches draw no flame (seen from the front, both sides and
below: none at all, nor inside the wall); the lantern draws as a flat yellow block, fire on or off
(its own art). Cost: no alone run yet (shared slots: raster 98 against 80 ms, traced 67 against
58 ms on and off, other games on the GPU).
