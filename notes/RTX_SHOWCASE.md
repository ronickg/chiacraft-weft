# RTX showcase blocks

Blocks made to show off the ray-traced ultra mode (PC, RTX 5090): glass, polished and glazed
tiles, metals and lamps, plus a scene script for a glass-and-tile hall. Ronald, 11-06: "I will
need to add some like cool glass or tile things ... because that's sort of where the RTX stuff
really shine." Worker: rtx-showcase-blocks, branch `claude/rtx-showcase-blocks-272636`.
Background: `reports/NVIDIA RTX mod study.md` (branch `claude/rtx-mod-study-5939fb`).

## What NVIDIA's showcase leans on (study only, nothing copied)

From NVIDIA's Remix 1.6 article, the mod's own docs on GitHub, and the CurseForge pages of the
*RTX Remix Showcase World* (BlockWorks) and *RTX Remix Materials*, all read online on 11-06.
- **Scenes:** the world's published shots are a cherry tree, a jungle cathedral and its inside,
  a storeroom and an ice tunnel. Nothing more about its layout is published.
- **Effects:** NVIDIA's article highlights these:
  - reflections on water, including things off screen
  - refraction and caustics under water
  - subsurface light through ice and leaves
  - bounce light that takes the colour of stained glass and painted walls
  - light shafts through windows
  - many lights that cast shadows

  The *Copper Beacon*, a brass lamp with an aimable beam that lights walls and mist, is the lamp they show off.
- **Materials pack:** 64x textures, almost all with LabPBR `_n`/`_s` maps, plus 245 subsurface maps
  of their own (`_sss`: leaves, flowers, wool, coral, ice).
- **How the mod reads the maps:**
  - Metal is on or off: a `_s` green of 230 or more makes full metal, tinted by the albedo, and the metal ids are ignored.
  - Porosity is ignored.
  - A texture with no map is matte: roughness about 0.71.
  - Glass refracts at a fixed IOR of 1.52, water at 1.33. Stained glass takes its colour from the albedo.
  - A block's glow map doesn't light anything: lamps need a real light as well.
- **Not found in any public source:** frosted or tinted glass, polished marble, glazed tiles, copper
  weathering, mirrors, wet surfaces. Those are ours to design.

What follows from this for our blocks:
- Metals: full metal, with the colour in the albedo.
- Tiles: smoothness about 200-215 of 255, with bevelled grout in the normal map and a little height.
- Clear glass: keeps a few opaque frame or streak pixels, so it reads as glass.
- Stained glass: a saturated albedo.
- Every lamp: a real light as well as its glow.

## LabPBR 1.3 (the format our blocks carry)

`<texture>_s.png` and `<texture>_n.png` sit beside the colour texture. They have the same size and frames, and are linear (not sRGB).

| map | R | G | B | A |
|---|---|---|---|---|
| `_s` | perceptual smoothness; roughness = (1 - R/255)² | 0-229 linear F0 (glass and stone 10, so 0.04); 230-237 metals (iron, gold, aluminium, chrome, copper, lead, platinum, silver); 255 metal with albedo as F0 | 0-64 porosity (wet darkening); 65-255 subsurface | emission 0-254, 255 none (already read today) |
| `_n` | normal X (0 left, 255 right) | normal Y, DirectX (0 up, 255 down); Z = sqrt(1-x²-y²) | AO (255 none) | height (255 surface, 0 a quarter block deep; at least 1) |

## What our engine has, and what's missing for reflective blocks

Has:
- Emission only, from `_s` alpha or our `_e`, through `glow_map` (`client/textures.rs`, one word per bindless colour index).
- Water reflections, which are screen-space only: `mods/base/assets/shaders/post/reflect.wgsl`, masked by the alpha that `look.wgsl` writes for water.
- Ray-traced sun shadows (`core:rt_shadows`, branch `claude/rt-sun-shadows-da86bb`), coloured through stained glass.

Missing:
1. **Material maps**: `_s` R/G/B and `_n` aren't loaded at all. There's no table on the GPU and no helper in the prelude.
2. **Raster shading with them**: a sun specular (GGX), sky reflections on smooth surfaces, normal maps in the lighting, and porosity in the rain's wet look.
3. **Screen reflections on anything smooth**: the reflections' mask is water only.
4. **Traced reflections** (RT step 2): a hit needs its texel and material. Today only see-through records are copied for texel lookups, so opaque records need copying too.
5. **Glass refraction**: none. Glass and water blend flat.

Proposed (sent to the RT session on 11-06, waiting on its answer):
- `textures.rs` loads `_s` and `_n` as their own bindless images, as it does the glow masks.
- `mat_map: array<u32>` holds two words per colour index (spec, normal; `u32::MAX` none), next to `glow_map` in the world, entity and RT preludes.
- `mat_at(layer, uv, albedo) -> Mat` decodes LabPBR. With no maps it returns rough 1, F0 0.04 and a flat normal, so today's blocks look the same.

## The proposal (waiting on Ronald)

Sheet: `~/Coding/chiacraft-archive/images/rtx-showcase-blocks/2026-11-06/proposal_sheet.png`.
Its mockups are rough placeholders, not the art.

| block | made from | age | material |
|---|---|---|---|
| Frosted glass | glass + sand | Bronze | smooth 0.45, F0 0.04: soft reflections, milky light |
| Smoked glass | glass + coal; dims light | Bronze | smooth 1.0: dark, mirror-like windows |
| Leaded glass | 4 stained glass + tin ingot → 4 | Bronze | glass smooth 1.0, tin cames as rough metal; coloured light per texel |
| Polished limestone | 4 limestone + sand → 4 | Bronze | smooth 0.85: marble-like |
| Limestone tiles | 4 polished limestone → 4 | Bronze | tiles 0.85, porous grout 0.1, bevelled edges |
| Polished obsidian | obsidian + sand | Iron | smooth 0.95: black mirror floor |
| Slate tiles | 4 slate → 4 | Stone | 0.3 dry, porosity 50: glossy in rain |
| Checker tiles | 2 polished limestone + 2 slate tiles → 4 | Bronze | the hall floor |
| Glazed tiles ×3 (blue, green, red) | 4 bricks + dye → 4 | Bronze | glaze 0.92, each tile's normal tilted a little (sparkle) |
| Copper block | 9 copper ingots (and back) | Bronze | copper metal, 0.75 |
| Verdigris copper | copper block weathers in rain (~3 days), or + water bucket | Bronze | patina rough non-metal, bare copper flecks |
| Bronze plate | 4 bronze ingots → 4 | Bronze | albedo metal, 0.6, rivets and seams in the normal map |
| Steel plate | 4 steel ingots → 4 | Iron | iron metal, 0.7, brushed |
| Bronze lantern block | 4 bronze ingots + frosted glass + glowstone | Bronze | light 15 warm; glowing glass in a metal frame |

Existing blocks that get maps too:
- `glass`: smooth 1.0, plus connected edges
- the red, green and blue stained glass
- `iron_block` (230), `gold_block` (231)
- `copper_lamp`: copper 234, and the recipe it has waited for, now that copper exists
- the three coloured lamps

Thin glass panes are left out: the engine has no connecting-shape block model yet.

## The showcase scene (to build after the OK)

A testkit script builds a glass-and-tile hall on open ground:
- floor: checker tiles
- walls: limestone tiles, with leaded and frosted glass windows
- a pool in blue glazed tiles, with water
- bronze and copper trims, and lanterns on the walls

It's shot by day, at sunset and at night, with shadow maps and with `core:rt_shadows` on, through the PC queue.

## NVIDIA's showcase world, one to one (11-06)

Ronald, 11-06: "compare images one to one". NVIDIA's showcase world (BlockWorks, CC BY 4.0) is imported
with `--import-mc`. A local-only data package `mc` holds 216 of its full-cube blocks, with the RTX Remix
Materials pack's textures and LabPBR maps (`tester-tools/rtx-demo/build_package.py`). The importer takes
`mc:<name>` first when that package is loaded. None of NVIDIA's files are in this repository.

The cameras of NVIDIA's 5 gallery shots were found from block counts and scouting runs (`tester-tools/rtx-demo`,
`rtxd_final.txt`):
- the cherry tree, south-east of it
- the jungle cathedral, from the north at 07:00
- the cathedral's nave floor, facing east at 17:48
- the storeroom, in the frozen ship's hold
- an ice cave north of the ice field; NVIDIA's own ice tunnel isn't found yet

Sheet: `images/rtx-showcase-blocks/2026-11-06/nvidia_vs_ours_v1.jpg` (NVIDIA | our shadow maps | our traced shadows).

What it shows, biggest gap first:
1. **Interiors.** NVIDIA's storeroom and nave are lit by bounce light and many small lights that cast
   shadows (lanterns, fires, amethyst). Ours are lit flat, with no light bouncing off walls. This is RT
   steps 5 and 6 (bounce light, ReSTIR-style many lights).
2. **Light through blue ice.** Their tunnel glows deep blue (transmission and subsurface; the pack ships
   `_sss` maps). Ours is grey-blue. This needs see-through ice and an SSS term, the `_s` blue channel above 64.
3. **Lanterns and amethyst are missing** in our storeroom: they aren't full cubes, so the package leaves
   them to our nearest blocks. Model blocks are a follow-up.
4. **Exteriors at a distance** (the cherry tree, the cathedral) are already close. Here our traced sun
   shadows differ little from the shadow maps; their reflections and soft sky light show more.

v2, the same day (`nvidia_vs_ours_v2.jpg`; HUD hidden, NVIDIA-like times):
- The `mc` package now has model blocks with their light: lanterns, fires, campfires, amethyst, torches,
  end rods, candles, chains.
- In our storeroom at night the lanterns flood the room with even orange light. NVIDIA's make pools of
  light with shadow between, which is the many shadowed lights of RT step 6.
- The pack's light through subsurface materials (`mat_through`) makes blue ice glow deep blue.
- Our summer 19:00 is still full day, so the nave needs a later hour to match NVIDIA's dusk.
- NVIDIA's ice tunnel is still not found. The water-under-ice spots by the ship were under the sea ice,
  not a tunnel.
- Ice tunnel row dropped (11-06). Searches of the whole ice field (x 256-640, z -128..384) found no
  water-floored tunnel under ice, only shafts and small pockets, and the eastern strip has no ice at all.
  NVIDIA's shot may be from another build of the world.
- Next: the nave at dusk with Shader's `--mc-days` (Minecraft's sun clock); then this sheet again at
  each path tracing milestone (the RT session's M0 first).

## The nave's leaf speckle (RT parity, 12-03)

White single-pixel dots on the leaf mass by the nave's window bay (crop 1600-1690 x 250-500 at
1920x1080), none in Remix. Only `base:mat_sss` 0 removes them (the traced subsurface sun through
the leaf, `cs_trace`). Tried and ruled out, each with a nave shot run:
- The back-ray over the sun's disc (rt-accuracy's b47644be2): 77 to 53 dots, kept (it is correct).
  The dots stopped being stable (6 of 53 pixels shared between two shots): fireflies, not holes.
- The back-ray's start walked inside the leaf block (`look_pt_sss_walk`, option 155, 0 as made,
  d155): 50 against 50. Kept off.
- Remix's Lambert lobe instead of Bliss's forward lobe (`look_pt_sss_remix`, d154): 75. Not the lobe.
- The specular fallback read before the subsurface term (option 157, d157): 187 against 169 (shots
  vary 154-187), no side effects and no effect; reverted. Its premise, that the denoised diffuse
  was clean (d156), came from the denoiser's debug views, which are x/(1+x) then graded and
  auto-exposed: spikes squeezed, so not proof.
- The carrier, measured in linear values (`core:pt_probe`, d158): the traced light is the same with
  `mat_sss` on and off; 6 % of the leaf pixels flickered out of the trace each frame (the ray's texel
  against the raster's alpha test at texel edges, moving with the jitter) and kept the world's own
  leaf light, undenoised. Fixed by `RT_CUTOUT_AT` under `base:look_pt_cutout_drawn` (157, on as
  made, 4c47de7ae; ENGINE_CHANGES): the tracer's test of a drawn surface decides a cutout by where
  the raster drew it. d159: untraced leaf pixels 6.3 % to the window pane behind them only (the
  frame's untraced share is the sky and the panes); dots over 40 above their 5x5 median 47 to 4-5
  (subsurface off 2), over 3x 147 to 40-54 (subsurface off 21). The cherry tree's and the
  cathedral's leaves lose a pale salt speckle of the same kind; no new edge artefacts.
