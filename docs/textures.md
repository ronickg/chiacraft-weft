# Textures guide

Everything a texture can do beyond being a picture.\
Made with files next to the texture, works from both mods and resource packs and requires no code.
Connected and varied textures have their own guide: [CTM](ctm.md).

## Note
The extra files are found by the texture's name:\
for `furnace_front_lit.png` they are`furnace_front_lit.anim`, `furnace_front_lit_e.png` etc. in the same folder.\
They come from the same mod as the texture itself, so a pack that replaces the picture should have its own `_e` and `.anim` too.\
Examples to copy from are in `mods/base/assets/textures/block/`:\
`water_still.anim`,`furnace_front_lit_e.png`, `grass_side_overlay.png`.

## Quick links
[animation](#animation) | [emission](#emission) | [materials](#materials) | [overlays](#overlays) | [debugging](#debugging)

## Animation
A texture is animated when its picture is a vertical strip of square frames: a 16x16 texture with
8 frames is a 16x128 image, the frames go from top to bottom. Without a `.anim` file the frames play in order,
one tick each (20 texture frames per second).

`<texture>.anim` is used to set those properties. It is `key = value` lines.

### frametime
How many ticks one frame is shown. Default is `1`.

example: `frametime = 2`

---

### interpolate
Blends smoothly towards the next frame instead of switching. Default `false`.

values: `true`, `false`

---

### frames
The order of the frames, counting from 0. `N*M` shows frame N for M ticks, instead of `frametime`.
Frames that don't exist are skipped. Without this line animation shows all frames in default order.

example: `frames = 0 1 2 3*5 2 1`

### Example
Eight frames, slowly blended, the fourth one stays longer:
```
frametime = 4
interpolate = true
frames = 0 1 2 3*10 4 5 6 7
```

A texture that is not square or not a whole number of frames tall shows as the "missing texture"
pattern, and the log says `not square or a vertical strip`.

## Emission
Parts of a texture can glow, they keep their color and don't get dark at night or in caves.
It's only how the texture looks, it doesn't light up its surroundings (for that use the block's own light
settings).

Put the glowing parts in a second image next to the texture, with the same size and the same number of frames:

### `<texture>_e.png`
Our own format. The red channel multiplied by alpha is how much a pixel glows: black or transparent
is no glow, full red is full glow.\
That's how the lit furnace works: `furnace_front_lit.png` is the front, `furnace_front_lit_e.png`
has the fire pixels white and the rest black, so the fire shines in the dark and the stone doesn't.

### `<texture>_s.png`
The specular map of LabPBR packs, so shader packs' textures work as they are. Only emission is read from it:
uses alpha channel, `0` - `254` is glow strength, `255` means no emission at all
(it's the empty value of the format).

If both files exist, `_e` overrides `_s`.\
Glow works for blocks and for entity skins (`_e` next to the skin png).

## Materials
How shiny, metallic and bumpy a block's texels are (chiacraft), in LabPBR 1.3's two maps, so packs' maps work as
they are. Both sit beside the texture, the same size or any square size (scaled to the texture's), the same number
of frames, and are read as linear values (not sRGB):

### `<texture>_s.png`
- red: smoothness, 0 rough to 255 a mirror (roughness = (1 - red/255)²)
- green: 0-229 the reflectance looking straight at it, /255 (stone and glass about 10, so 4%); 230-237 a metal
  (iron, gold, aluminium, chrome, copper, lead, platinum, silver); 255 a metal of the texture's own colour
- blue: 0-64 porosity (how much rain darkens it), 65-255 subsurface light
- alpha: emission, as above (255 none)

### `<texture>_n.png`
- red, green: the normal's x and y (DirectX's y: 0 up the picture, 255 down; 128 128 is flat)
- blue: ambient occlusion (255 none)
- alpha: height (255 the surface)

A texture with either map has both (the missing one is neutral: rough, 4%, flat). Shaders read them through
`mat_at` (see the [shaders guide](shaders.md)); the engine's own shaders don't, so they change the look only with a
shader pack that uses them (chiacraft's does: highlights, the sky and the screen mirrored on smooth blocks, normal
maps and their AO, the path tracer's normals, roughness and metals, also at its bounces and reflections,
parallax depth from the height, and light through subsurface texels: leaves and ice glow lit from behind).

The maps get their own mips when the game loads them, so draw only the full size:
- normals are averaged and renormalised, and where they disagree (a bumpy patch seen from afar) the smoothness
  drops to match, so distant bumps turn matte instead of sparkling;
- AO and height are averaged;
- the specular map's green, blue and alpha (F0 or a metal, porosity or subsurface, emission) take the value most
  of the texels under them have.

### Height and parallax
The height in `_n`'s alpha gives a face real depth with the pack's **Parallax depth** setting (Video, Materials):
255 is the face, 0 a quarter block in (use 1, not 0, as LabPBR advises). The view sinks into cracks, pits and
grooves and from High they shade themselves from the sun. Only a texture with some texel under 250 is marched,
on block faces, opaque and see-through (ice, glass; never water), within 16 to 32 blocks. A face's ray wraps round inside its own texture, so a
texture meant for parallax should tile seamlessly. An example is `pom_test` (`mods/base/source/blocks/pom_test/`,
a test block, removable) and ice (`mods/base/source/blocks/ice_maps/`, procedural bubbles and cracks until
ice gets drawn maps): each script draws the height first and makes the normals from its slopes, which keeps
the light and the depth in step.

## Overlays
A block's face is layers, pictures one over the other, set in code:
`.sides("dirt").layer("grass_side_overlay").tint_kind(&tints::GRASS)`.\
That's how grass sides are done: the dirt stays brown, the grass fringe gets the biome's color.\
Each layer is drawn by itself over the one under it, with its own animation, `.ctm` and tint.\
A fixed tint (`.tint(0x303038)`) makes a tinted copy of the picture when the game loads, every
frame and connected tile too, so one picture is many blocks. A pack changes them by replacing
the pictures, like any other.\
Different looks for different block states (a lit furnace) are different textures, not overlays.

Each layer's `_e` glows where that layer shows.

## Debugging
A broken picture never stops the game: a texture that is missing or has a wrong size shows the missing
texture pattern, and the log says which file caused it.\
`F3+T` reloads the textures, so a `.anim` or an `_e` file can be changed while the game is running.

`BlockModel::Cube` and `Cross` are registration presets expanded into model boxes when content is loaded. All block geometry uses the same box renderer; a single full cube with standard UVs uses packed faces automatically. `block.item_sprite(Dir::West)` selects a face as a flat item icon independently of the model. The `comps::block::ITEM_FACE` value 255 draws the model instead.
