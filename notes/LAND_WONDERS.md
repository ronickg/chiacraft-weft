# Land wonders: volcanoes, glaciers, geysers (plan, 12-15)

Ronald, 12-15: the world should look amazing from the air; add volcanoes with spraying lava,
glaciers, geysers and other real features, without losing much speed, above all in the far view.
Branch `claude/volcanoes` (from dev 1acbf31c7). Each feature behind its own setting, each with a
worldgen check tied to the climate fields, each shown on the 5090 from the air before and after.

## How the land is made, and what that means for new features

- **Height**: the engine sums `Landform`s. Expressions (`Expr`) run on the CPU and the GPU with
  the same integers; base's own features (rivers, lakes, craters, tarns, karst, reefs, erosion)
  are one Rust callback, `land::customs`, with a WGSL twin (`land/gpu.wgsl`) fed a table of the
  sites near a job (`land/gpu.rs`). **Far tiles get both** (CPU `customs_batch`, or the GPU with
  `core:gpu_land_tiles`), so a height feature drawn this way is in the far view for free.
- **Surface**: biome rules pick a column's top blocks from fields (`Expr`s). The far view colours
  its ground from those blocks and from `faces` (steep faces' rock). **Decorations do not show
  far** (glacier ice, tarn water today: OVERVIEW "Far view gets the post-terrain steps", open).
  So anything to be seen from the air must be height + rule surface, not a decoration.
- **Sites**: `Expr::sites(salt, spacing, chance, radius)` (engine `fixed::site`) scatters points
  one per cell. Rust can find exactly the same points (same hash), so a Rust height feature and
  an `Expr` surface field can agree column for column. That is the trick every feature here uses.
- **Effects**: particles live on the GPU (262k ring), are spawned from the client
  (`client_frame`, as `fireflies.rs`), collide only within 3 cubes and have no distance cut, so a
  plume reads from far away. The client gets the seed from `ley::seed_here` and finds the sites
  itself: no server traffic.

## Research (short)

- Stratovolcano profiles: concave; the lower half fits a log curve, the upper half a line or a
  parabola (Karátson et al. 2010, "The regular shape of stratovolcanoes", JVGR 193). Upper
  flanks 30-35 deg, mean 20-25 deg, crater about 0.1-0.2 of the base width, summit truncation
  ratio as a shape knob (Grosse et al.). Shields: broad, 2-10 deg, a summit pit crater.
- Placement: volcanoes stand in lines and fields (arcs over subducting plates, rifts, hotspots).
  Games without plates use a low-frequency "volcanic province" noise and scatter cones inside it
  (Terralith's volcanic peaks and craters are biomes over large shapes, its flows are surface
  rules down the slopes). A province noise is our stand-in for plate edges.
- Lava fountains: Kilauea 2018 fissure 8, 40-70 m (USGS); Etna's paroxysms several hundred m.
  In blocks: 30-60 high near, bursts to 80. Fountains come in episodes (Etna: hours on, days
  off); a game compresses this to minutes on, minutes off.
- Geysers: Old Faithful 54-118 min apart (median ~100), erupts 1.5-5 min, 30-55 m (NPS). Game:
  a few minutes apart, 20-40 s, 20-40 blocks.
- Glaciers: research (Argudo/Paris 2020, "Simulation, modeling and authoring of glaciers")
  flows ice down valleys from an accumulation zone, then adds crevasses where speed changes
  (steps, bends), moraines along sides and at the snout, seracs and ogives. Cheap form for us:
  ice thickness from the valley's depth under the snow line (we already find valley floors),
  crevasse stripes across the flow on steep ice, lateral and end moraines as gravel ridges.

## Features, where, shape, blocks, effects, far view, cost

### 1. Volcanoes (step 1, building now)

- **Where**: a volcanic province, `VOLCANO_AREA` (its own noise, 2400 blocks; about a tenth of
  the world, land and shallow sea). Sites one per 512-block cell kept with `VOLCANO_CHANCE`;
  the province is read at the site's middle, so a cone is whole or not there. Not in deep ocean;
  in shallow sea a cone rises as an island. Volcanoes may stand on the ranges (the Andes,
  Cascades): their summits take the snow line's snow like any peak.
- **Shape** (`land/volcanoes.rs`, part of the base ground, so rivers, lakes and craters see it
  and run off it): foot radius RB 85-254 blocks (the site's radius, 0.5-1.5x). Two kinds:
  stratovolcano (70%) height 0.42 RB (36-107 blocks), concave flank `(1-s)^2`, a crater 0.15 RB
  with a flat floor and a lava lake; shield (30%) height 0.16 RB, convex flank `1-s^2`, a small
  pit crater. Radial ribs and gullies down the flanks (two angular waves, `cos(k theta)` from a
  complex power of the direction: integers only, no trig), deepest mid-flank.
- **Blocks**: crater floor magma block under a still lava lake (a decoration lays it, only on
  the level floor); upper flank ash (tuff for now); mid flank basalt (smooth basalt); lava
  channels (a ridge noise's lines on the flank) glowing magma near the top, obsidian below; the
  lower flank keeps the land's biome (forest grows up the foot). All existing blocks (`mc_set`);
  our own scoria, volcanic ash and basalt textures come next through `block-textures`.
  The biome stays the land's (rules of `mountains` with their own surface), so climate,
  animals and food need no new biome.
- **Effects** (client, `volcano_fx.rs`): each volcano within 1500 blocks erupts in episodes
  (on 2-4 min, off 4-8 min, phase from its site): lava bombs (fullbright orange, gravity,
  25-45 blocks/s up, bounce and die into dark smoke near; far they just fall) and a plume of
  big soft grey puffs (8-20 blocks) rising and drifting, always on, thicker in episodes.
  The lava lake and magma light the crater at night (lava's own light).
- **Far view**: the cone and crater are height (customs, CPU and GPU twin), the colours are rule
  surface (field `base:volcano` = the same sites as an `Expr`), so far tiles show the dark cone,
  grey ash top and orange crater with no new far code. The plume particles have no distance cut.
- **Settings**: world shape `base:volcanoes` (on; off removes the cones, the flat old flows stay
  as lava plains), effects `base:fx_volcano` (0 off, 1 calm, 2 full; the Fantasy page).
- **Cost budget**: height: one site lookup per column (3x3 cells, a hash each) plus, near a
  cone, ~40 integer ops; < 3% of `customs` (0.5 ms a cube column). GPU twin: one table loop.
  Surface: one `Expr::sites` field per column (as the craters preset). Effects: at most 3 active
  volcanoes, ~150 bombs/s and 4 puffs/s each, under 2,500 live particles: < 0.1 ms on the 5090.
  Far view: no new draw calls. Check: 20x flight p50 within noise of dev.

### 2. Geysers, hot springs, fumaroles, sinter terraces (step 2)

**Built (12-15, code only, not run):** basins in the band just outside the province (its noise
0.16-0.28, on land), one per 384-block cell kept 60%, 30-90 blocks across, white sinter (calcite
for now); vents on their own 20-block sites inside the sinter: geysers 25% (sinter cone, water
throat), hot pools 45% (cyan bed, orange then yellow mat rings), fumaroles 15% (yellow crust,
open hole), mud pots 15%. No height change (vents are a few blocks), so no GPU twin: the far
view gets the rings from the rule surface. Steam within 160 blocks (nearest 24 vents), geysers
within 600 on their timers. Settings `base:geothermal` (world), `fx_geysers`, `fx_geyser_erupt`.
Still to do: the terraces down slopes, own textures, warmth by hot water, game runs.

- **Where**: geothermal basins at the volcanic province's edges (province 0.3-0.5) and on old
  calderas, one basin per ~1.5 km cell; 4-10 vents in a basin.
- **Shape**: low sinter mounds (2-4 blocks) and cones around vents, terraced travertine/sinter
  steps down a slope from hot springs (stepped pools: the `modulo` terraces of a ramp), pools
  1-3 blocks deep with blue-to-orange rings (thermophile mats).
- **Blocks**: sinter (new, pale), mats (orange, yellow, green rings), hot water (water with a
  steam look). New art through `game-art` / `block-textures`.
- **Effects**: geyser on a timer from its site hash (every 3-8 game minutes, 20-40 s, 20-40
  blocks, water spray particles + steam), steady steam over pools and fumaroles (a few puffs a
  second each, only within 600 blocks). Sounds later.
- **Far view**: pools and mats are rule surface (orange/blue rings read from the air like Grand
  Prismatic), steam plumes are particles.
- **Cost**: height a few ops near a basin; effects < 1,000 particles.

### 3. Glaciers that flow (step 3)

**Built (12-15, code only, not run):** not from the river flow (no drained area pointwise on the
GPU) but from the ranges' own ridge noise: in a valley (ridge under 0.35) the ice's top is the
ridge part plus a dome, `A (1 - r^2/F^2)` (24 blocks at the middle), less the hills and the
erosion, so the top is smooth; whole where the valley's own ground is 18 blocks under the snow
line or higher, thinning to its snout 30 under. Crevasses 5 deep on a noise's zero lines where
the ice is 8+ thick; moraines 4 high along the sides and across the valley 10 blocks past the
snout. In `base_ground` (rivers and lakes see it) and `customs`, twin `bl_glacier`. Snow lies on
it over the snow line; under it the bare glacier-ice tongue. Setting `base:glaciers` (world).
Still to do: runs and `core:terrain_check`, a lake at the snout, ice reaching down from the
cirques by flow.

- **Where**: what we have (valley floors over the snow line less `GLACIER_BELOW`), extended down
  the valley as a tongue below the snow line where the ice is thick enough (ice thickness grows
  with the drained area above, from the river network's flow).
- **Shape**: ice as height (not a decoration) so it shows far: a convex tongue filling the
  valley, crevasse bands across it on steeps, lateral and terminal moraines (gravel ridges), a
  meltwater stream and a proglacial lake at the snout (reuse lakes).
- **Blocks**: glacier ice (exists), blue ice in crevasses, gravel/moraine, snow on top above
  the line.
- **Effects**: none needed; maybe mist at the snout.
- **Far view**: height + rule surface (ice blue on the far tiles). This also closes "Far view
  gets the post-terrain steps" for glaciers.
- **Cost**: height a few ops in glacier cells; river flow is already worked out.

### 4. More from the air (later, after Ronald picks)

**Built (12-15, code only, not run):** calderas and cinder cones, in `volcanoes` as kinds 2 and
3 on sites of their own (`base:caldera`, `base:cinders`), in the same GPU table. Calderas: one
per 512-block cell kept 15%, 110-340 blocks to the foot, a low shield-shaped rise round a crater
0.6 of the foot, its floor at least 2 over the sea, a lake filling 0.6 of the drop (decoration,
so the far view shows its clay bed, not water, as the tarns), a cinder island 8 out of it.
Cinder cones: one per 80-block cell kept 30%, 10-30 blocks to the foot, straight 33 deg flanks,
a summit crater; red scoria round it, black cinders down them. Where a cone stands on a
volcano's flank the higher wins (no parasitic cones yet).

**Lava fields and tubes (12-15, code only, not run):** patches of young flows over the province
(their own 500-block noise, a sharp front), 3 blocks thick with a rough top (+-1.5, a 5-block
noise): an Expr landform, so the engine and the GPU make it with no customs work (`base_under`
copies it). Black `aa` where the roughness is up, grey pahoehoe where down. Tubes along a 140-block
noise's zero lines, about 3 wide and 4 high under a 3-block roof, carved by decoration; where a
30-block noise is high their roofs fell in: trenches and skylights down to the tube's floor, as
height (seen far), open into the tube. They stay when `base:volcanoes` is off.

- Calderas: a volcano kind with a wide collapsed crater holding a lake (Crater Lake), a cinder
  cone island in it.
- Cinder cone fields: many small steep cones (30-60 RB) with dark scoria, in the province.
- Lava fields and tubes: black basalt plains with collapsed tube trenches; skylights.
- Black sand beaches round volcanic islands (a beach rule by the field).
- Fjords, tepuis, salt flats, columnar basalt sea cliffs: each a cheap height + rule pair.

### 5. Fjords (built 12-15, code only, not run)

Where the ranges' band (their own noise, so they reach the shore) meets a cold coast: inlets
along a 700-block noise's zero lines, a flat floor where the noise is under 0.05 and walls up to
the land by 0.09 (a smooth step: steep where the land is high). The floor 22 under the sea at the
coast, rising inland to 10 over it, where the fjord ends as a valley. Cut after the glaciers, so
a glacier coming down a fjord's valley ends at its water. In `base_ground`, `customs` and the
GPU twin `bl_fjord`; the ocean's floor under their water; setting `base:fjords`.

### 6. Tepuis (built 12-15, code only, not run)

Table mountains standing alone over the tropical lowlands (hot, not dry, inland, in provinces
of their own): a 280-block noise outlines them, so they come ragged, with spurs, notches and
gaps between neighbours. Over its top value a flat, rough top; sheer walls (a 0.02 step of the
noise, a few blocks across) 55 to 95 blocks high by a slow noise, each tepui its own height; a
talus skirt a fifth of that at the foot. Walls the striped strata rock, tops savanna on podzol.
Waterfalls off the rims, as the sea cliffs' (one 128-block cell in 1/0.6, a spring two under
the rim falling to the foot). In `base_ground`, `customs` and the GPU twin `bl_tepui`; setting
`base:tepuis`.

### 7. Salt flats (built 12-15, code only, not run)

Dry lake beds in the hot, dry inland deserts, as Uyuni and Bonneville: a 1400-block noise over
0.2 picks them, its ramp to 0.32 their shore (smoothed), where the land is drawn down (or filled
up) toward one level 8 over the sea; inside, the ground is that level exactly, a white calcite
crust over sand. Low ridges a block high run along two 9-block noises' zero lines: from the air a
net of polygons. In `base_ground`, `customs` and the GPU twin `bl_salt_flat`; setting
`base:salt_flats`. Later: a sheet of water in the rains (the mirror), a salt block of our own.

### 8. Columnar basalt coasts (built 12-15, code only, not run)

The volcanic province's shores (its noise over 0.2, wider than the volcanoes' 0.28), from the
shallows to a little inland: a cliff 16 high where the land begins (the coast cliffs' step), the
shallows before it filled to a shelf 2 under the sea, and over both the columns' tops: two blocks
across in rows set off by one, each up to 3 blocks over its neighbours by a hash. Steps out of
the sea as at the Giant's Causeway, a broken black skyline on the cliff as at Staffa. Faces basalt
(`RockSet::Basalt`), the causeway's tops smooth basalt. In `base_ground`, `customs` and the GPU
twin `bl_basalt`; setting `base:basalt_coasts`. Later: black sand beaches, sea stacks.

### 9. Black sand beaches (built 12-15, code only, not run)

The volcanic province's beaches and the shallows before them, over a wider band of its noise
(0.14) than the basalt coasts, are black sand, as Reynisfjara and Punaluu: a new block
(`black_sand`, falling, tagged sand; its tiles sand's recoloured, the grain kept, a few olivine
and glass glints), the coasts' rules `black_sand_beach` and `black_sand_shallows` (before the
snowy coast, so Iceland's cold beaches are black too), the map's colour. A surface only, no
setting. The basalt causeway's rule moved to the coasts' rules with them: after the beaches it
never matched under SEA+2.

### 10. Sea stacks (built 12-15, code only, not run)

Rock pillars standing alone in the shallows off the cliffy coasts (the coast cliffs' noise, a
little wider, continent -0.08 to -0.005), as the Twelve Apostles and the Old Man of Hoy: one per
48-block cell kept at 0.4 by its hash, 3 to 7 blocks to its foot, its top 12 to 38 over the sea and
rounded 3 down to its edge, sheer from the sea floor (the steep faces' rock), grass on top. No
table: a stack's middle never crosses its cell, so a column asks its own cell's hash. In
`base_ground`, `customs` and the GPU twin `bl_sea_stack`; setting `base:sea_stacks`. Later:
arches through them (a decoration, as the landmarks' arches), seabirds.

### 11. Hoodoos (built 12-15, code only, not run)

Fields of thin spires in the dry, warm badlands (the mesas' climate, their own 700-block noise
over 0.12), as Bryce Canyon's: one per 11-block cell kept at 0.55 by its hash (no table, as the
sea stacks), its shaft 1 or 2 blocks in radius with a talus skirt a block wider and a third as
high, 6 to 20 blocks over the ground under it, lower toward the field's edge. Their faces the
steep faces' striped strata. In `base_ground`, `customs` and the GPU twin `bl_hoodoo`; setting
`base:hoodoos`. Later: caps of a harder rock, the amphitheatres they stand in.

### 12. Atolls (built 12-15, code only, not run)

Rings of low coral islands round a shallow lagoon in the warm deep sea (the reefs' warmth, past
the shallows), as the Maldives' and the Tuamotus': one per 640-block cell kept at 0.3 by its
hash (no table, its whole reach in its cell), the ring's outer edge 50 to 130 blocks out, 12 wide,
a block over the sea (the beach rule), cut to 3 under the sea where a 40-block noise is high (the
passes), the lagoon's floor 4 under (the reefs' lagoon rule: turquoise), a reef slope 40 blocks
out down to the deep floor. Distances are compared squared, so no square root on either side.
In `base_ground`, `customs` and the GPU twin `bl_atoll`; setting `base:atolls`. Later: palms on
the islets, patch reefs in the lagoon.

### 13. Inselbergs (built 12-15, code only, not run)

Lone domes of bare rock over the warm, dry interior plains (continent over 0.2), as Uluru: one
per 1100-block cell kept at 0.35 by its hash (no table), an oval 90 to 240 blocks to its long end
and 0.4 to 0.8 of that across, lying along x, z or a diagonal, 60 to 120 blocks high. Its height
falls with the oval's distance to the sixth power: a rounded top and steep sides, fluted by
gullies 3 deep along a small noise's zero lines. Faces the striped strata. In `base_ground`,
`customs` and the GPU twin `bl_inselberg`; setting `base:inselbergs`. Later: clusters of
smaller domes (Kata Tjuta), waterholes at their foot.

### 14. Drumlins and eskers (built 12-15, code only, not run)

The old ice sheets' marks on the cool lowlands (the taiga's band and a little warmer, inland, in
patches of a 1500-block noise). Drumlins in swarms: one per 140-block cell kept at 0.8 by its
hash (no table), smooth ovals 5 to 12 high, blunt where the ice came from and tapering twice as
far where it went, all lying one of four ways over each 3000-block square. Eskers: ridges 5 high
winding along a 400-block noise's zero lines, rounded across. The land's own ground on both (a
gravel rule on the eskers could not know the setting). In `base_ground`, `customs` and the GPU
twin `bl_drumlins`; setting `base:drumlins`. Later: kettle lakes between them, erratic boulders.

### 15. Escarpments (built 12-15, code only, not run)

Long cliff lines where the land steps up to a plateau, as the Drakensberg's and the Niagara
Escarpment: in provinces inland (a 3200-block noise over 0.1, its edge wide so the plateaus sink
back to the land there), the ground on a 2200-block noise's high side stands 18 to 40 blocks up
(a slow noise picks where between), the step a smooth but steep wall across 0.006 of the noise to
either side of its zero line, ragged by the noise's own fine octaves. The lines wind for
kilometres and close round tablelands here and there. In `base_ground`, `customs` and the GPU
twin `bl_escarpment`; setting `base:escarpments`. Later: waterfalls where rivers fall over them.

### 16. Rift valleys (built 12-15, code only, not run)

Long sunken valleys between two fault walls deep inland, as East Africa's: in provinces of a
4500-block noise (continent over 0.15), along a 3000-block noise's zero lines. The floor within
0.02 of the line, 8 under the sea's level up to 8 over it by a 900-block noise, so the low
stretches hold long lakes (the engine fills any ground under the sea's level) and the high ones
lie dry; smoothstepped walls out to 0.03; shoulders raised 10 blocks out to 0.07, highest at the
walls' tops. In `base_ground`, `customs` and the GPU twin `bl_rift`; setting `base:rifts`.
Later: volcanoes on the shoulders, soda lakes' colours.

### 17. Star dunes (built 12-15, code only, not run)

The sand seas' great pyramid dunes, as the Sahara's ergs and the Namib's: in patches of a
2400-block noise over the hot, dry dune land a little deeper in, one per 900-block cell kept at
0.6 by its hash (no table). A peak 0.22 to 0.28 of its 90-170 block foot high (20 to 48 blocks),
its slopes concave, and four sharp-crested arms 1.25 to 1.8 foot radii long along x and z or the
diagonals, narrowing to their tips. Distances by the octagon (no square root); every slope under
0.62 rise over run, so the steep-face rock never takes their sand. In `base_ground`, `customs` and
the GPU twin `bl_star_dune`; setting `base:star_dunes`. Later: wind ripples on their flanks, three-
and five-armed ones.

## Order and checks

1. Volcano height + surface + crater lava + fountain/plume, settings; check
   `volcanoes_follow_the_province` (sites only where the province holds at their middle, cone
   heights and crater floors as given, rivers don't cut them). 5090: before/after air shots
   (dev vs branch, same spots, 4K Ultra), a 20x flight for cost.
2. Geysers and hot springs.
3. Flowing glaciers.
4. The rest, as Ronald picks.

Sources: Karátson et al. 2010 (https://ui.adsabs.harvard.edu/abs/2010JVGR..193..171K);
USGS fissure 8 (https://www.usgs.gov/media/images/k-lauea-volcano-fissure-8-lava-fountain);
NPS Old Faithful (https://www.nps.gov/yell/planyourvisit/exploreoldfaithful.htm);
Argudo, Paris et al. 2020 glaciers (https://perso.liris.cnrs.fr/egalin/Articles/2020-glaciers.pdf);
Terralith terrain notes (https://mc-wiki.pages.dev/worldgen/terralith/terrain/).
