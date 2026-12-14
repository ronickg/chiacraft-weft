# Resource packs guide

A resource pack changes how the game looks without touching any code, and it can do that for the base game or for any single mod.\
It is just a folder of files, laid out like a mod's assets.

## Note
A pack replaces files by their path, so what goes where is the same as in a mod's `assets` folder, with one extra level in front for the mod's id. Players turn packs on in **Settings > Resource Packs**, which also has an **Open Folder** button.\
This guide is about making a pack. How a mod lays out its own files is in the [cheat sheet](modding.md#names-and-paths).

## Making a pack
A pack is a folder in `resourcepacks/` next to the game, and the folder's name is its id.

```
resourcepacks/
    my_pack/
        pack.cfg
        base/
            textures/block/stone.png
            lang/en_us.lang
        examplemod/
            textures/item/example_item.png
```
Every mod gets its own folder inside the pack, named by the mod's id and laid out exactly like that mod's `assets`. A file at the same path as the mod's own replaces it and everything else stays as the mod made it. A folder for a mod that isn't loaded is simply ignored, so one pack can cover as many mods as you like.

`pack.cfg` is optional and only names the pack in the list, with two `key = value` lines (`name` and `description`). Without it the folder's name is shown.\
While you work, **F3+T** reloads the files, so there's no need to restart.

## What can be replaced
Anything a mod keeps in `assets`, at the same path:

| files | what they change |
|---|---|
| `textures/block/`, `item/`, `entity/` | blocks, items and mob skins. `_e` glow masks and `.anim` files go along, see the [textures guide](textures.md) |
| `textures/gui/` | windows, buttons and bars, with `.gui` files for how they stretch ([UI guide](ui.md#gui-textures)) |
| `textures/entity/armor/`, `textures/particle/` | worn armor and particles |
| `lang/en_us.lang` | all text, [tooltips](localization.md) included, and the named colors (`color.button = {#ffffff}`, [UI guide](ui.md#looks)) |
| `models/`, `animations/` | block and item shapes (`models/block/`, `models/item/`, Java models) and mob models and keyframes ([models guide](models.md)); a block's new shape is only drawn, its collision stays |
| `shaders/` (`fx`, `gui`, `entity`, `block`, `sky`, `particle`, `post`) | the shader snippets ([shaders guide](shaders.md)) |
| `sounds/` | sounds and music, `.ogg` or `.wav` |
| `<texture>/<texture>.ctm` | connected textures, tiles beside it ([CTM guide](ctm.md)) |

Two things catch people out. First, files are replaced whole. Translations are the exception: a pack's `base/lang/en_us.lang` goes on top of base's, so it needs only the lines it changes (colors included). Second, the extra files that belong to a texture (`.anim`, `_e`) are taken from the same pack or mod as the picture itself. A texture with connected tiles is a folder (`glass/glass.ctm`, `glass/0.png`..): a pack replacing a tile keeps the mod's rules, a pack's plain `glass.png` turns them off.

A pack can't add blocks, items or mobs, since those are code and so need a mod. What it can add is looks for things that already exist: connected tiles for a texture that had none (in the folder of the mod that owns it, like `my_pack/base/textures/block/glass/glass.ctm`, which a mod can't do for someone else's texture), or `_e` and `.anim` files for existing textures. Which pictures a block's face lays over each other is the mod's code; a pack replaces the pictures. Models too: any block can be redrawn, or [varied by a `.ctm`](ctm.md#models-as-tiles).

## Order of packs
Several packs can be on at once, and they stack. Drag a pack by its handle: over to the other list to turn it on or off, or up and down to change its place. The list reads **Selected (top wins)**: where two packs have the same file, the one higher up is used. A pack only needs the files it changes, so a small pack of textures can sit on top of a big one without copying anything.

Packs are folders only, zip files aren't read.

## Material overlays

To add LabPBR maps to a specific block texture pack without copying its artwork, add
`material_overlay = mcvanilla` to the overlay's `pack.cfg`. Use the folder name of
the target pack. Put the overlay above that pack in **Selected**. For example,
`native16/base/textures/block/planks_oak_n.png` then adds normals, occlusion and
height to `mcvanilla/base/textures/block/planks_oak.png`.

Each of `_n.png`, `_s.png` and `_sss.png` uses the highest matching overlay
that provides it, falling back to the colour's own pack. An unrelated pack
replacing the colour also stops the overlay applying. Dedicated `_e.png` masks
stay with the colour and take precedence over specular alpha.

For a local comparison, use a fresh import of Minecraft 1.21.1 named `mcvanilla`.
If an older vanilla import only has `stonebrick.png`, copy that file beside itself
as `stonebrick_top.png`, `stonebrick_bottom.png` and `stonebrick_side_1.png` through
`stonebrick_side_4.png` for any missing faces. The importer now fills these automatically.
Use an empty destination for a fresh import because the importer replaces its output directory.

Run `python3 tools/materials/native16.py <run-dir>/resourcepacks` with Pillow installed.
Keep the same shader, parallax setting, camera and time across the three captures.

- **Flat** — disable the overlay and add `auto_relief = false` to the colour pack's
  `pack.cfg`. This leaves any authored maps intact.
- **Automatic** — remove that line to restore the colour-based fallback.
- **Authored** — enable `native16` above `mcvanilla`. Only the tiles with maps change.

Reload packs with F3+T after editing files. Keep the original Minecraft art local.

## Shader packs
A shader pack is a different thing: it replaces the engine's own shaders (blocks, mobs, particles, the interface) rather than assets. It lives in `shaderpacks/`, is picked in **Settings > Shader Packs** and only one can be on at a time. Everything about it is in the [shaders guide](shaders.md#shader-packs).

### Native 16 in ChiaCraft

Select the ChiaCraft shader pack and High or Ultra parallax. Keep material normals
and specular enabled. The sun and nearby lamps use the eye ray's height hit to
shade recesses. Local lights require lamp shadows. The bevel is a shading effect
on exposed full blocks and does not alter collision or the block silhouette.

For the standard rain look, leave Remix rain and the alternate rain darkening
off. Height in normal alpha controls where water pools. Porosity in specular blue
controls darkening and how long surfaces look damp. Native 16 adds specular-only
maps for soil and grass, so the dirt colours don't become pits. A slope sheds
standing water and sky light estimates shelter. This is a local approximation
using the weather system's moisture and puddle history, without per-block fluid
simulation. Near detail blends back to the ordinary rain appearance by 24 blocks.

References for the technique include [Tatarchuk on filtered parallax visibility](https://www.realtimerendering.com/advances/s2006/Tatarchuk-POM.pdf),
[Lagarde on wet materials](https://seblagarde.wordpress.com/2013/04/14/water-drop-3b-physically-based-wet-surfaces/)
and the [LabPBR channel definitions](https://shaderlabs.org/wiki/LabPBR_Material_Standard).
