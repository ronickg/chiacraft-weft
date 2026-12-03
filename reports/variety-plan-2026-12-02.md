# Variety and redwood plan (terrain-wins step 5 and 6, 12-02): for Ronald to approve

Ronald: "we might need more assets or biomes if that's required… plants… things is not allowed to
look boring… I really like redwood trees… a massive redwood biome… different tree colors."

This is a plan only; nothing here is built. Pick by number (for example "yes 1, 2, 4, 6a; not 9").
The source survey with file and line references is in the shared notes
(`terrain-wins-variety-material.md`); the shots that show the gaps are listed under each point.

## Where it looks boring today

From the biome survey and the shots (terrain-wins tw1/tw2 on the 5090, far and near, seed 1):

1. **One green per biome.** In 10 of our 12 land biomes oak, spruce, birch and acacia leaves get
   the very same tint colour, so a mixed wood is one flat green from spawn to the horizon until
   autumn. Only the old-growth forest and the sequoia grove differ. Nothing varies per tree.
2. **One tree per biome.** Taiga is spruce only, birch forest birch only, mountains spruce only,
   plains a few generic oaks. Real Fairbanks has aspen and paper birch among the spruce; Davos
   has larch and arolla pine at its treeline.
3. **Placeholder shrubs.** Plains' thickets, the forest's hornbeam and hazel, the birch forest's
   rowan and raspberry, swamp shrubs and the tundra's dwarf willow are all oak, birch or willow
   leaves standing in.
4. **Blocks we have but never place:** upstream Weft's short grass, bluegrass, tall tall grass,
   inula, mullein and lavender; hollow logs. Free variety.
5. **Few big set pieces.** The giant sequoia grove is the one "wow" biome, and it is 0.7% of the
   land in 260-block patches: most players never see one.
6. **Far forests read as separate pale spikes** past about 1 km where Distant Horizons shows a
   solid dark canopy (gpu-land's comparison; the crowns' brightness is mc-look's). Density part:
   checked in terrain-wins step 3 (far trees take the same thinning as the near ones).

## The plan

### A. Tree colour (no art, cheap, near and far agree)

- **A1. Each leaf its own green per biome** (data only): spruce a darker blue-green, birch a
  lighter yellow-green, oak in between, as the old-growth forest already does. Near blocks, far
  tiles and far tree impostors all follow. Cost: about 30 colour values, an hour.
- **A2. Hue per stand** (mod only): leaf blocks get a `hue` state (cool, mid, warm), each its own
  tint kind; a tree takes its hue from a stand noise (8-24 blocks), so neighbours share it and a
  far impostor never flips colour at the hand-over. Woods become patchy with lighter and darker
  stands, like real ones. Cost: a block property, 6 tint kinds, colours per biome; no art, no
  engine change.
- **A3. Species with their own colours**, each its own leaf block: red maple (scarlet autumn: a
  new `Turn::Red`), golden aspen and golden larch (yellow autumn), blue-green spruce (Colorado
  blue spruce, in the mountains), near-black fir (the redwoods and sequoias' mixed conifers).
  Art: one leaf texture each (game-art / block-textures skills).

### B. New plants for the biomes we have (mostly data, small art)

| # | plant | where | look | art | code |
|---|---|---|---|---|---|
| B1 | place what we have: short grass, bluegrass, tall tall grass, inula, mullein, lavender | plains, savanna, alpine, forest edges | grass of three heights, yellow daisies and spikes | 0 | data |
| B2 | rowan | birch forest (replaces the birch-leaf stand-in), old growth, heath | feathery leaves, red berry clusters in autumn | 2 | data |
| B3 | hornbeam and hazel leaves | forest, old growth (replaces oak/birch shrubs) | small toothed leaves | 1 | data |
| B4 | sumac | plains thickets (replaces oak leaves) | goes scarlet in autumn | 1 (+ Turn::Red) | data |
| B5 | dwarf willow and dwarf birch mats | snowy plains (replaces willow leaves) | knee-high russet-green | 2 | data |
| B6 | alder | taiga edges, by water in forests | dark glossy leaves | 1-3 | data |
| B7 | wood sorrel carpet | forests, sequoias, redwoods | clover mat with white flowers | 1 | data |
| B8 | more fungi: fly agaric drifts, puffballs, oyster and coloured bracket fungus | forests | colour on dead wood | 2-3 | data |
| B9 | palo verde | desert washes | green bark, yellow bloom | 4 | data |
| B10 | autumn leaf litter | deciduous forests | the floor turns orange-brown in autumn | 0 | small code (season tint on the litter top) |
| B11 | saguaro | desert | tall ribbed cactus columns | 2-3 | a new column scatter |

### C. New biomes (each needs a climate row, layers, flowers, forage and animals living in it)

| # | biome | real place | fits where (climate fields) | look | art | code |
|---|---|---|---|---|---|---|
| C1 | **Coast redwood fog forest** (section D) | Prairie Creek, Redwood National Park, CA | temperate, wet, near the coast, big patches | red columns 80-110 tall rising out of ferns into sea fog | 5-8 | data + a recipe |
| C2 | Autumn hardwood forest | Hubbard Brook NH / Vermont | cool, wet edge of forest and taiga | summer like the forest; autumn scarlet, orange and gold side by side | 7 | data + Turn::Red |
| C3 | Aspen parkland | Edmonton aspen parkland / Colorado groves | between plains and taiga | white-trunk groves in grass, all gold in autumn | 3-4 | data |
| C4 | Golden larch slopes (in the mountains, no new biome) | Engadin, Davos | the mountains' trees: spruce 3, larch 2 | green in summer, gold in autumn | 3 (+3 arolla pine) | data |
| C5 | Heath and moor | Lüneburger Heide / Dartmoor | cool, damp hills and coasts | purple heather in late summer, gorse yellow, Scots pines | 8-10 | data + a 1-high mat |
| C6 | Alpine meadow (the alpine band, fuller) | Swiss Alps above the treeline | the band we made in step 2 | dense flowering turf: arnica, martagon lily, forget-me-not | 4-5 | data |
| C7 | Cypress swamp | Okefenokee GA | the cooler swamps | buttressed cypresses in black water, Spanish moss, russet autumn | 3-5 (cypress exists in animals) | data + hanging moss |
| C8 | Lavender hills / garrigue | Provence, Valensole | warm and dry, plains to desert | silver scrub, purple drifts, umbrella pines, holm oaks | 6-8 | data |
| C9 | Steppe | Orenburg | cool and dry plains | silver feather grass waving, spring tulips | 3-4 | data |
| C10 | Bamboo grove | Arashiyama / Sichuan | warm wet, forest to tropical | dense green stalks 8-16 tall | 2-3 | a new column scatter |

New biome names must sort after the existing ones (ids go by name, and a shifted id re-rolls that
biome's weather in every saved test spot).

### D. The massive redwood biome (C1 in full)

**The real place.** Prairie Creek and Redwood National Park, Orick, California: about 11-12 °C,
1,700-2,000 mm of rain, dry summers with sea fog every morning. Coast redwoods are the tallest
trees on Earth (up to 116 m); in old growth the stems stand 3-6 m thick, straight and branchless
for the first third, red-brown fibrous bark, crowns narrow and dark high above. Under them: a
carpet of sword fern and redwood sorrel, rhododendron and huckleberry, giant fallen trunks covered
in moss with young trees growing out of them, the light green and soft through the fog.

**Ours.**
- **Trees:** a new coast redwood recipe, 80-110 blocks tall (the giant sequoia is about 49-71),
  trunk 3-5 wide, slimmer and straighter than the sequoia, little flare, a narrow conifer crown
  from about half height. Its own giant scatter at about twice the sequoia grove's rate, so the
  columns stand close. Douglas fir and Sitka spruce between them (spruce stand-in first), tanoak
  and bigleaf maple small.
- **Fallen giants:** 40-80 blocks long, mossy, with saplings on top; their own scatter (not the
  impostor one) so far trees keep their height.
- **Floor:** duff (podzol and litter), sword fern (we have it), redwood sorrel (new, B7),
  trillium (new flower), salal and Pacific rhododendron shrubs (new leaves, pink bloom),
  evergreen huckleberry (we have it).
- **Fog:** the climate's sea fog all day, thicker in the morning; a darker, greener light under
  the canopy.
- **Size:** big patches near wet coasts (the old-growth forest's 3000-block patch scale), so it
  fills the view from a hill, not 260-block islands.
- **Art:** redwood bark (side, top), redwood leaves, sorrel, trillium, salal, rhododendron and its
  bloom: 5-8 textures (or reuse the sequoia's bark and leaves for a first look).

**Engine.** Checked on dev (12-02): the 11-04 limits are gone. Each scatter sets its own reach
(`.reach_y`), so a 110-tall tree only needs `.reach_y(120, 16)` and a crown-wide sideways reach;
there is no block cap per tree any more. Far trees: each impostor scatter samples 4 shapes per
biome with their own heights, in a bake grid 64 voxels a side, so a 110-tall redwood draws coarse
but whole far away (a finer bake grid is an engine change, only if it looks bad). No engine change
is needed to start.

**Cheaper first step (data only):** grow the existing giant sequoia grove (patches about 1000
across instead of 260, a lower threshold) and swap its spruce and oak stand-ins for white fir and
incense cedar (4 textures).

**Cost.** Data: a recipe, an area, a rule, the climate, layers, flowers and forage rows, animal
habitats (the food web wants plants, grazers, hunters and a scavenger in every biome: deer, black
bear, Roosevelt elk, banana slugs, marbled murrelet, cougar). Art 5-8. Shots: far from a hill, near
under the canopy in fog, on the 5090.

## Suggested order

1. A1 (one hour), B1 (free blocks), A2 (stand hue): the whole world gets less flat at once.
2. D, the redwood biome, with its plants (B7 and the shrubs).
3. C4 larch and C3 aspen, with A3's colours: gold autumn in two climates.
4. C2 autumn hardwood (needs Turn::Red, also gives sumac B4).
5. B2-B6 the placeholder shrubs replaced (art batch).
6. The others as Ronald picks: heath, alpine meadow, cypress swamp, lavender hills, steppe,
   bamboo, saguaro.
