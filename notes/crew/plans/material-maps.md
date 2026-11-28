# Material maps: normals, roughness, metals and parallax (11-27)

Ronald, 11-27: bumps and roughness "would be great to match the demo as well, but ofc just for testing,
but i will want support for that as it allows for cooler 3d blocks, parallax effect etc". The demo is
NVIDIA's RTX Remix Minecraft scene; its ice shows bubbles and cracks in relief where ours is flat
(`chiacraft-archive/images/rtx-parity/2026-11-27/d47_ice.jpg`).

## Where we started

Most of the reading was already there (rtx-showcase-blocks, 11-06, 584e6cc5f):
- the engine loads `_s.png` and `_n.png` beside a texture as linear images per frame (`assets::MatMaps`),
  keeps a `mat_map` table (two words per bindless colour index) and gives world shaders `mat_at`/`mat_normal`;
- our pack's world shader shades with them: normal-tilted light, the map's AO, a GGX sun highlight, the sky
  mirrored by Fresnel, metals losing half their diffuse, mirror alpha for screen reflections;
- the path tracer's G-buffer (`gbuffer` in `world.wgsl`) writes the normal-mapped normal, roughness and F0
  (a metal's colour), and `pathtrace.wgsl` uses them for the specular, the bounce (mirrored over the face's
  own normal where a bumpy normal sent it in) and the denoisers' albedo split.

What was missing: the maps had one level (read at full size everywhere: far mapped blocks sparkled and their
normals aliased), nothing used the height, and no setting or cost row covered any of it.

## What this branch adds

### Engine (small, `notes/ENGINE_CHANGES.md` row "Material maps: mips and parallax")
- **Mips for the maps** (`assets::mat_mips`, uploaded in `client/textures.rs`):
  - normals: the mean of the full-size unit normals under each texel, stored renormalised (the shader rebuilds
    z from xy, LabPBR's way), so the filtered normal never shrinks;
  - roughness from the normals' spread (Toksvig's idea, in Karis's vMF form): r = |mean normal|,
    kappa = r(3 - r²)/(1 - r²), alpha'² = mean(alpha²) + 2/kappa, written back as LabPBR smoothness
    (alpha = (1 - s)²). The same idea as Unreal's composite texture (normal variance into the roughness mips);
  - AO and height averaged;
  - F0/metal ids (230-237, 255), porosity/subsurface and emission: by majority of the four texels, never
    averaged (iron 230 and stone 10 average to a bright dielectric that isn't there).
- **The relief bit**: a normal map with any height under 250 sets bit 31 of its `mat_map` word, so the pack
  skips parallax on flat textures without a texture read.
- **Prelude** (`gpu_layout.rs` `MAT_AT`): `mat_at_lod(layer, uv, lod, albedo)` (the specular map at the nearest
  mip, its ids intact; the normal map filtered), `mat_lod(size, du, dv)`, `mat_relief(layer)`,
  `mat_height(ni, uv, lod)`. `mat_at` is `mat_at_lod` at 0, so other callers draw as before.

Weft's own `world.wgsl` stays as it is (stay close to Weft): our pack is on for every install (Look on by
default), and it is where the shading lives.

### Our pack (`mods/base/shaderpack/world.wgsl`)
- Every entry that samples a block's albedo places the material there too (`mat_place`: the sharpened texel
  and the albedo's mip), so the maps are read at the right mip.
- `shade_mat` honours the two settings: normals off (flat, no map AO), shine off (rough stone, as a texture
  without maps).
- **Parallax occlusion** (`pom_uv`), opaque block faces only, on the world pass and the path tracer's G-buffer
  alike (so the traced picture gets the shifted texel, its normal and roughness):
  - the face's frame from the screen's derivatives (cotangent frame: blocks per unit of u and v), the view ray
    in it, depth = LabPBR's quarter block x `base:mat_pom_depth`, the offset capped at grazing (cos 0.2);
  - steps: 16 (low), 32 (high), 64 (ultra), halved when looking straight on (Tatarchuk 2006: more steps where
    the ray is long), heights read at the albedo's mip with `textureSampleLevel` (derivatives of the original
    uv, as Complementary uses `textureGrad`, so the mip never jumps at the wrap);
  - the hit refined between the last two steps from High (Tatarchuk's piecewise-linear intersection);
  - **the tile**: our textures are separate bindless images on clamped samplers, so there is no atlas
    neighbour to bleed into; the ray wraps round inside its own texture (`pom_wrap`, Complementary's
    `fract(localCoord)` within the tile). A row of the same block continues seamlessly; an exposed edge shows
    the other side's relief (see "missing");
  - **self-shadow** from High: from the hit toward the sun, 4 (high) or 8 (ultra) steps, each blocker
    `1 - 4 x (its height over the ray)` (Complementary's soft rule; Tatarchuk's soft shadows weigh near
    blockers more), into `POM_SUN`, which `sun_shadow` multiplies in (so the highlight shades too);
  - fades to flat between 60 % and 100 % of its reach: 16 (low), 24 (high), 32 (ultra) blocks
    (Complementary: (dist/32)², Shrimple 48 blocks).
- Not under path traced plain (`scene.rt.x` 3: vanilla has no materials).

### Settings (base, `look.rs` → the pack's `options`, rows in `video.rs`, costs in `video_costs.rs`)
| setting | values | default | row |
|---|---|---|---|
| `base:mat_normals` | 0 off, 1 on | 1 | Developer: Normal maps |
| `base:mat_specular` | 0 off, 1 on | 1 | Developer: Shine |
| `base:mat_pom` | 0 off, 1 low, 2 high, 3 ultra | 2 | Developer: Parallax depth |
| `base:mat_pom_depth` | 0.25 to 2 | 1 | Developer page (tuning) |
| `base:mat_sss` | 0 off, 1 on | 1 (off at Low) | Developer: Light through |
| `base:mat_pt_maps` | 0 off, 1 on | 1 | Extra (traced): Bumps in bounces |

The player's row is the feature **Materials** (`material_quality`) on the Video screen: normals and shine on
at every step, parallax off at Low and Medium, low at High, high at Max, ultra at Ultra. Every row shows its
cost (`video_costs` table, `≈` until measured): normals 0.03 ms, shine 0.05, parallax 0.15 / 0.35 / 0.8 ms
(estimates on the 5090 at 1080p with mapped blocks filling the screen; nothing where no texture has maps).
They are measured by the Extra tab's sweep (`Measure costs`) like the other rows; the PC sweep replaces the
estimates.

### Test texture (ours, removable)
`pom_test` (Building tab): `mods/base/source/blocks/pom_test/make.py` draws a seamless height (round pits like
bubbles, a branching crack), makes the normals from its slopes, AO from depth, smoothness lower in the
hollows. Remove: the folder, `pom_test*.png`, its block in `showcase.rs` and two lang lines. `slate_tiles_n`
(showcase art) also has height (alpha 1-154), so slate tiles show parallax too.

## Missing (next rounds)
- **Silhouettes at exposed edges**: the ray wraps instead of leaving the face. Shrimple's cut-out discards
  where the ray leaves the tile on sides with no neighbour (a per-vertex wrap mask); we'd need a face's open
  sides in the vertex data (an engine change) or a `solid_at` lookup per edge. Also no depth write (neither
  Complementary nor Shrimple write terrain depth).
- ~~Slope normals~~ (round 4, 11-27): `base:mat_pom_sharp` (on as made, every level): the ray walks the
  height's texel grid at its mip (Amanatides-Woo), each texel a flat-topped column; a hit on a column's side
  takes that side's normal (`POM_WALL`, read by `shade_mat`). Even steps had stacked slices on the pits' and
  cracks' walls (mm3). Off: the even march as before.
- ~~Translucent blocks~~ (round 2, 11-27): `translucent_albedo` calls `pom_uv` too (not water), so ice and glass
  with height sink in, with the same settings and fade. Ice got procedural maps
  (`mods/base/source/blocks/ice_maps/make.py`: shallow bubble hollows, two cracks, smoothness 235, F0 1.8 %),
  removable once the art task draws its own. The see-through colour behind ice isn't shifted by the parallax
  (only the face's own texel is).
- ~~Path tracer secondary hits~~ (round 3, RTX parity's ask, 11-27): `RtHit` carries the texture's bindless
  index, uv and the face's u/v frame (engine, `rt_surf`), and `pt_lit` lights bounce and reflection hits with
  their normal map and AO (`pt_hit_mat`, setting `base:mat_pt_maps`; Remix's `enableIndirectHit` is off by
  default, ours on). Round 4: their `_s` shine too (the sun's GGX highlight, metals in their colour, diffuse
  halved for metals), roughness floored at 0.3 on diffuse bounces (path regularisation); what they mirror
  is not traced.
- ~~Subsurface~~ (round 3, 11-27): `_s` blue 65-255 (`Mat.sss`) behind `base:mat_sss`: the raster pack's
  `mat_through` (the day's scattered light, as before) and the leaf lobe `leaf_sss` at the map's strength even
  with the leaf light setting off; the path tracer adds both, its sun from behind along one ray through the
  block (leaves' holes let it by). Ice's procedural `_s` now says 140 (0.39).
- **The path tracer**: its sun at the primary hit doesn't take `POM_SUN` (the G-buffer has no channel
  for it); no Schüssler-style microfacet normal mapping (we mirror the bounce over the face, and Remix bends
  the normal so the reflection stays above the face: `getBentNormal`).
- ~~Geometric specular AA~~ (round 4): `MAT_NVAR` from the mapped normal's screen derivatives, added to the sun
  highlight's alpha² (`mat_shine`); the iron's bevels sparkled at 2-6 blocks.
- **Streaks over the sky above the iron** (mm6/mm7, 6 blocks off): soft horizontal streaks in the sky just above
  the iron block's top edge. Gone with `base:mat_specular` 0 and with `base:fx_bloom` 0; capping the sun
  highlight at 16 did not change them (tried, reverted), so not the highlight's size: likely the iron's mirror
  (screen reflections, `mirror_alpha`) feeding the bloom over sky pixels. Open.
- **Sharp parallax on smooth heights**: the iron's lower bevel still shows horizontal terraces at Ultra; heights
  drawn as smooth gradients suit sharp=0 or need more texels.
- **Entities and items** (11-28): (1) done: `entity.wgsl` has `mat_map` and `mat_at`, so items drawn
  from block textures (`BOX_MODE_FACES`/`TEXEL`: dropped, held and falling blocks, block items) can read their
  maps. (2) done (da10682ff): the pack's `entity.wgsl` passes the face normal (box face index, `NORMAL`) and shades those
  modes with `mat_normal`, the sun's GGX shine (`mat_shine` as the world's) and metals in their colour; its light
  is baked per vertex today (`in.color`), so the sun term goes on top as the world's highlight does. (3) skins
  (`BOX_MODE_SKIN`) and creatures (`model.wgsl`), (3) done: load `_n`/`_s` beside entity textures (`Assets::beside`) and
  register them in `mat_map` by their bindless index; `model.wgsl` gets the binding as (1). Settings: the same
  `base:mat_normals`/`mat_specular`, costs measured on a scene of items.
- **Our own art's maps**: a later art task (game-art).
- **The demo's maps for the RTX comparison** go in the matched test pack (RTX parity owns it and `mc_set.rs`),
  as test-only data, never in git: a pack's `_n`/`_s` beside its textures are read as ours are.

## Sources
- LabPBR 1.3: https://shaderlabs.org/wiki/LabPBR_Material_Standard (channels; height 255 the face to 0 a quarter
  block, use 1 as the minimum; roughness = (1 - smoothness)²; F0 0-229 linear, metals 230-237, 255 albedo).
- Complementary Reimagined POM (method): https://github.com/ComplementaryDevelopment/ComplementaryReimagined
  `shaders/lib/materials/materialMethods/pomEffects.glsl` (steps 128 default, depth 0.8, 32 blocks,
  `fract` within the tile, `textureGrad` with the original derivatives, 4-step soft shadow
  `1 - 4 x rise`, slope normals).
- Shrimple (Null-MC) parallax: https://github.com/Null-MC/Shrimple `shaders/lib/material/parallax.glsl` (32
  samples, quadratic steps, smooth/sharp modes, the cut-out at open tile edges).
- Tatarchuk 2006, Practical parallax occlusion mapping:
  https://www.advances.realtimerendering.com/s2006/Tatarchuk-POM.pdf (steps by view angle, linear refinement,
  soft shadows, LOD fade).
- Toksvig and its variants: https://blog.selfshadow.com/2011/07/22/specular-showdown/ ; Karis, normal map
  filtering using vMF: https://graphicrants.blogspot.com/2018/05/normal-map-filtering-using-vmf-part-3.html ;
  Unreal's composite texture: https://docs.unrealengine.com/4.26/en-US/RenderingAndGraphics/Textures/Composite
- Geometric specular AA: Tokuyoshi & Kaplanyan, JCGT 2021, https://www.jcgt.org/published/0010/02/02/
- RTX Remix (method): https://github.com/NVIDIAGameWorks/dxvk-remix (`RtxOptions.md` `rtx.displacement.*`:
  raymarch or quadtree POM per hit, 64 iterations, more at grazing, a visibility march to the light, indirect
  hits off by default; `getBentNormal` keeps reflections above the face).
- Quake 2 RTX (Toksvig on roughness by the mip): https://github.com/NVIDIA/Q2RTX
  `src/refresh/vkpt/shader/path_tracer_rgen.h`.
- Schüssler et al. 2017, microfacet-based normal mapping:
  https://cg.ivd.kit.edu/publications/2017/normalmaps/normalmap.pdf ; Chiang et al. 2019, Taming the shadow
  terminator: https://media.disneyanimation.com/technology/publications/2019/TamingtheShadowTerminator.pdf
- Minecraft RTX texture sets (MER, heightmap or normal): https://bedrock.dev/docs/stable/Texture%20Sets

## Proposed PC test (not queued yet)
A testkit script, `mm1_pom.txt`: spectator, open ground, ticks frozen, a wall of `pom_test`, `slate_tiles` and
`iron_block`, looked at from 2, 6 and 20 blocks, square and at a grazing angle, with `base:mat_pom` 0-3 by
`compare on` lines; then normals and shine off. Shots full size: check the relief and its shadow move with
the view, no swimming at the wrap, no sparkle at 20 blocks; frame times per level for the cost table.
Then the same wall path traced (`core:path_traced`), and the RTX parity ice/metal close-ups once the test pack
has maps.
