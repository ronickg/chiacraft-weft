# RTX parity (branch `claude/rtx-parity-1126`)

Ronald, 11-26: prove our plain world looks 1:1 with vanilla Minecraft (stage A), then reach feature parity
with NVIDIA's RTX Remix for Minecraft (stage B), then optimise (stage C). Runs on the 5090 in Windows.
Sheets: `~/Coding/chiacraft-archive/images/rtx-parity/<date>/`. Scripts: `~/Coding/chiacraft-archive/tester-tools/rtx-parity/`.

## Stage A: plain 1:1 with vanilla 1.21.1

Test switches (all off by default): `--mc-days`, `--mc-moon`, `/rule base:mc_leaf_colours on`, `--mc-121`
(1.21.1's terrain fog: cylinder distance, start at range less a tenth clamped 4..64, smoothstep; no rain mist).
Textures: a local-only pack of Minecraft's own textures (`tools/mcimport/vanilla_pack.py`, never committed).

Status and the gap table: filled in as the sheets land.

Stage A proof of light (11-27): the cave, crown and giant tree match Minecraft's stored light in 100% of cells
(a14, tb2, m1w). What is still open, and stage B's feature-by-feature table against Remix: `remix-gap.md`.

Brightness (11-27, Ronald: "Fix brightness, then B"): every pose stood +1 to +8 luma over vanilla with the light
values equal. By vanilla's luma the land was +9 in shade and +1 in full sun, the sky even (`lumacurve.py`).
- de376d47d: under `--mc-121` 1.21.1's own lightmap, read half a texel low as its `light.glsl` reads it (our 26.x
  lightmap added a 0.04 floor and read texel L whole). a16: shade +9 to +6, full sun even, ice cave +5.5 to +2.0.
- Leaves' dark mips (`core:mc_leaves`) were never on in a run: the script set it after the textures loaded. Runs
  now pass `--config core:mc_leaves=1` at launch. a17: forest poses +5.5 to +2.8, leaves no longer 16-19% light.
- What stays: the nave (+4): Minecraft's stored sky light there is stale (x 215 z 308 y 151 stored 14 under open
  sky 15; its own rule gives 15). Vanilla draws the stored value, our server relights it. Accepted (Ronald, 11-27, on
  the recommendation: "let's do what's recommended"): we keep relighting by the rule, not copying the stale stored
  value, so the nave stays +4 against vanilla there; not a gap to close. Rain's sky and fog stay
  greyer than vanilla's blue (7-cherry_rain +5). Canopy's camera offset. Stand-ins: jungle and dark oak leaves in
  their own olive where vanilla tints them green (2-cathedral_dawn), missing small props.
- Sheet: `images/rtx-parity/2026-11-27/stageA_final/stageA_final.jpg` (vanilla, a14, a17).

Controls in every stage A shot (both sides): clouds off, distant terrain off (`lod_distance 0`), no
shader pack, no RT, gamma 0.5, fov 70, 16 chunks, `/air 0 0`, decimal `/tp` (vanilla centres whole numbers).
Rain: `--mc-121` brings the sky and the rain in over vanilla's 5 s (the game keeps 90 s + 25 s, Ronald
11-06), so rain poses wait 20 s. The ice cave is also shot as the first pose of its own run (see below).

Found and fixed (11-26):
- Shaders off was hazy: rain veil, rain mist, froxel mist, 26.x fog without distant terrain (8e1275bac).
- Rain: vanilla's streaks in the plain look, the whole picture across each strip at vanilla's speed (491bfa1eb, f2ad170f0).
- Horizon band 9 levels bright: vanilla's fog colour is drawn toward the sky by the render distance (89b558b0b).
- Ice let sky light straight down (ice cave far too bright): package `light_opacity` (d87de5f4f).
- Leaves drew solid: `core:mc_leaves` on for the comparison (vanilla's fancy leaves).
- Grass wore our muted seasonal tint: `base:mc_leaf_colours` gives Minecraft's grass colour too (2566bc10a).
- Jungle trees (our cacao) and vines (our liana) wore our textures: the local pack paints them as the originals (97068226c).
- Vines, glow lichen, sculk veins: one package block per set of faces, flat as vanilla's (import by true
  properties, 40ac26dd2, 3e6a3b94f; `tester-tools/rtx-demo/multiface.py`).
- Package: smooth quartz (the nave's white checker tiles), smooth sandstones, sculk; vanilla's campfire (flames).
- Glass panes (plain and the 16 stained) imported as air, so the nave's windows were open holes letting daylight onto
  the wall behind: one package block per set of arms (`tester-tools/rtx-demo/panes.py`), in from a7.

Open:
- Ice cave light depends on load order (engine): first pose of a run matches vanilla (|diff| 7); after the
  storeroom pose some sections are lit 1.5-2x (a4 the left wall, a5 the floor). Every other pose repeats
  within 3.5 mean between runs. Not every time: a6 (same order) shot it at 9. The order-free client light
  (52a75587e) matches the sky light Minecraft itself stored in the demo world in 100% of 10,463 cave cells
  (p2, p1d; `tester-tools/rtx-parity/mclightcmp.py`), but on the 12-pose route a8, a9 and a9s still show the
  near-left wall lit (+31 luma on that third; full shapes on or off alike): c1 dumps the light there.
- Shade under tree crowns lighter than vanilla (Ronald, a9s 1-cherry_noon): the ground, lower leaves and the
  big tree's trunk under the cherries; ours also shows pink petals and purple flowers vanilla barely shows.
  Leads, one at a time: sky light through leaves (vanilla opacity 1; ours and the package's leaves are 1 too:
  c1's crown dump against Minecraft's stored light tells), then the plain path's corner AO (world.wgsl
  0.42/0.62/0.8/1.0 against vanilla's 0.4/0.6/0.8/1.0; the 1/0.82/0.64/0.45 row in Bliss's gap table is the
  shader pack's). Pose 13-canopy (405 124 36, MC yaw 90 pitch 10) added from c1.
- Through the ice cave's opening the frozen lake shows more detail than vanilla's dark water.
- Still stand-ins: pointed dripstone, leaf litter, rails, ladders, candles, beds (air); fences and walls (full
  blocks); sculk sensors (stone). Added for a8 (`tester-tools/rtx-demo/extras.py`): cracked and chiseled
  deepslate and copper grates and bulbs (were stone), mushroom blocks, cobweb, moss carpet, iron bars (were air),
  dirt path (was coarse dirt).

## Missing blocks become real blocks (Ronald, 11-26: "we can add missing blocks no promblem")

The list: `rtx-parity-blocks.md` beside this file, generated by `tools/mcimport/missing_blocks.py` from an
import report. From d1 (the demo world without the test package): 442 blocks, 4.7 million placed. By batch,
in the order they change the picture: 119 full cubes (light grey concrete 853k, tuff bricks 779k, sculk
384k, amethyst 256k, lapis ores 416k, copper, wool, stained glass, prismarine, deepslate kinds), 81 with a
model (vines flat 283k, sculk veins 128k, leaf litter 107k, glow lichen 62k, pointed dripstone 56k, panes,
cobweb, carpets, corals, lanterns, candles, campfire), 97 shapes (stairs, slabs, walls, fences of each
material: our `#has_shapes` plus a state mapping), 128 working blocks (chests, doors, trapdoors, beds,
rails, redstone: ours where base has one), 17 woods (jungle, dark oak, mangrove, azalea leaves and logs:
our species stand in by design; Ronald to say if Minecraft's trees come in).
Not yet counted: blocks the mapping takes as a near block of ours on purpose (tuff, deepslate, andesite,
diorite and calcite as stone, terracottas as banded clay, packed ice as glacier ice ...). The import report
lists those since b6a778025; the next import without the package fills them in.
Batch 1 done (4fbedab6f): 157 full cubes in `mods/base/src/mc_set.rs` (the whole dye sets, not only the
colours the demo world uses), the import takes any base block by its Minecraft name. Not yet seen in a run.
Batch 2 (shaped blocks, 87): mushroom blocks, panes (glass + 16 stained, joining by `#pane_joins`), iron bars,
vine/glow lichen/sculk vein with a face per side (the import passes `east=..` etc. through), cobweb, pointed
dripstone, amethyst buds, lanterns, chain, end rod, candles (17), carpets (17, wool's picture), dirt path.
Leaf litter and corals wait (name clash, water). Not yet seen in a run.
Woods (Ronald 11-26, "Yes, own blocks"): jungle, dark oak, mangrove (log, stripped log, planks, leaves;
planks in `#has_shapes` and `fences::WOODS`) and azalea/flowering azalea leaves, placeholders. Stairs and slabs
of any `#has_shapes` material now import as base's shape in the same state (`base:oak_planks_stairs[..]`).
Not yet: `*_wood` bark blocks (import as the log), mangrove roots.
Batch 3 (shapes): 25 more materials in `#has_shapes` (`mc_set::SHAPE_MATERIALS`: tuff, deepslate kinds, cut copper by age,
blackstone, quartz, prismarine, smooth stone and sandstone, mossy stone bricks ...), walls (`<material>_wall`, 20 materials,
joining like fences), six cubes they needed (mossy/cracked stone bricks, smooth stone, cobbled deepslate, smooth sandstone,
quartz block). The import: stairs, slabs and walls in their state, a material we lack as the shape of what it imports
as (andesite stairs: stone stairs), gates with facing and open. Not yet: nether brick and bamboo fences.
Batch 4 (working blocks, as plain blocks): copper bulbs by age (lit, light 15/12/8/4), trapdoors (7 woods, copper by
age; half, open, facing), sculk catalyst/sensor/shrieker, barrel, spawner, vault, trial spawner, decorated and flower
pots; beds as base's bed (foot only, facing turned). The import now keeps every Minecraft property our block of the
same name has (`mc_import.rs`: a chest's or door's facing, a bulb's lit). Leaf litter: `base:fallen_leaves`.
Rails (18,699): base:rail with Minecraft's `shape` (flat straight and curved pieces, 45-degree slopes), powered, detector and activator rails as plain ones; placeholder pictures. No carts.
Batch 5 (sea and lush caves): corals of five kinds (plant, fan, wall fan, sharing the cell with water), sea pickles (light 6-15 by count), big dripleaf and its stem, small dripleaf, cocoa (`facing` toward its log, as Minecraft's). Trapdoors fixed: `.facing` turns the model, so the open box is written once, facing north (the hand-turned boxes were turned twice).
Batch 6 (the import only): redstone wire as base's redstone dust (584 came in as stone blocks), tripwire and hooks left out (79 stone blocks), every door as base's oak door on the lower half (the upper empty, facing turned: base's faces the side its leaf is on), every button as base's stone button on its face, potted plants as the flower pot, muddy mangrove roots as dirt.
Batch 7 (the last decorations): signs of the eight woods base has planks for, standing (`rotation`), on a wall, hanging and hanging from a wall (other woods' as oak's); banners of the 16 dyes, standing and on a wall, in their wool; hoppers (`facing` the spout); skeleton skulls (every head and skull as one); cauldrons, empty and with water (`level`; lava and snow ones empty); composters; note blocks, mangrove roots, hanging roots, cartography and smithing tables, nether bricks and their fence (`fences::fence_of`). Text, patterns and contents not drawn.
Doors of their own kind (`doors::MC_DOORS`): the seven woods base has planks for besides oak and copper by age, working as the oak door; other woods' (bamboo, crimson, warped, iron) stay oak's.
Batch 8 (from the p1 import report, what the `mc` package lacks): cave vines and their stems with glowing berries (light 14; 6,752 were unlit liana), bamboo (girth and leaves; 83,407 were sugar cane), Minecraft's coral blocks and dead ones, azalea bushes, pink petals, spore blossoms, soul fire (light 10), chiseled sandstone, beehives.
Batch 9 (Bliss parity's list, 11-26): repeaters and comparators as base's own, laid flat and facing out of Minecraft's `facing`'s far side; redstone torches (`attach`, `power`), wall and soul torches on their face; NVIDIA's copper beacon (the lighthouse lamp) as base's lantern; command blocks and targets as cubes. Coloured candles and redstone wire were already ours on this branch (batches 2 and 6).
The far grid from the world's own chunks when there is no `dh0.bin` (`mc_import::far_square`).
Batch 10: pressure plates of Minecraft's twelve kinds in their material, the tall flowers (sunflower, lilac, rose bush, peony; two blocks, as Minecraft's), bee nests, lodestones, calibrated sculk sensors.
Not yet: dead coral plants and fans, buttons of other woods, bells, lecterns, anvils, brewing stands, the nether woods (crimson, warped).
Each new block: base block with a placeholder texture (Minecraft's only in the local pack), the importer's
exact mapping, translation keys (en, ru), its progression tag, a part in `pieces.json` and a check.

## The matched scene (Ronald, 11-27: "make sure that we have the same blocks, textures, and items")

"If we need extra items, blocks, etc., we can just add them into our game ... flag them to be removed later
on if needed." What every Remix camera sees (rays over each of the six poses' views through the local
region copy, `tester-tools/rtx-parity/scene/scene_blocks.py`, `light_states.py`, `scene_entities.py`;
classed by a run's import report, `classify.py`), against what our runs drew, d1-d36:
- **Shapes**: every run passed `--import-mc-full-shapes 1` (weft_run.sh's default, from before base had
  shapes), so stairs, slabs, walls and fences came in as their material's full block: the nave's stone
  brick slabs, stairs and walls (about 6,600 seen), tuff, deepslate, sandstone and blackstone ones, the
  storeroom's spruce slabs and stairs, the lighthouse's deepslate tile ones. Base has all of them (batch 3).
  Matched runs: no full shapes (`FULL_SHAPES=`).
- **Textures**: the runs drew the `mc` test package's blocks in vanilla's textures; Remix draws its own
  materials pack (NVIDIA's RTX Remix Materials, LabPBR: the storeroom's gold, iron, copper and netherite
  blocks are full metal there, dark in a dark room, and flat yellow or grey in ours). Matched runs: no test
  package (`packages-none`), our blocks painted by `mcremix`, a local-only pack of vanilla's textures under
  Remix's materials with their `_n`/`_s` maps (`vanilla_pack.py --pbr`; 431 textures, 197 with maps).
- **Blocks the game lacked** (added, the comparison set, may be removed later: `mc_set::COMPARISON_SET`):
  the storeroom's brewing stand and dragon egg (both air; Minecraft's light 1), its soul torch (a warm
  torch of 14; ours now blue-green, 10).
- **Second batch** (d37's import without the test package showed what the package had hidden; added to
  the comparison set): smooth basalt (nave, 252 seen), andesite, calcite, diorite and polished diorite
  (lighthouse), dripstone block (all stone), rooted dirt and mud (dirt), packed and blue ice (the ice
  cave, 7,900 seen, our glacier ice), andesite walls. Minecraft's `*_wood` (bark on every face: the
  storeroom's table top and beams, stripped oak, spruce and dark oak wood, 3,300 seen) came in as our
  logs showing their end rings: now our log in its `bark` axis.
- **Third batch** (11-28, "same content, proven": d124's first shot beside Remix's showed other pictures).
  The local test pack `mcremix` is now Remix's own RTX-Remix-Materials 0.61.0 (the capture's
  resource pack) over vanilla: `tester-tools/rtx-parity/mcremix_full.py`, checked file by file
  (`mcremix_full_check.py`, 0 mismatches); the first mcremix had 208 of its 545 block pictures (oak and
  jungle leaves, grass, fern, glow lichen were vanilla 16 px). Added to the comparison set: plain
  terracotta (6,423,481 blocks, our banded clay) and polished andesite (4,017, stone), and andesite,
  polished andesite, diorite and polished diorite in base's shapes (1,038 stairs and slabs) and diorite
  walls. Still other blocks in d124's import (map.rs): netherrack and magma (red sandstone), deepslate
  ores (plain ores), raw iron block, crying obsidian, cut sandstone, polished granite, packed mud,
  large fern (tall grass), kelp plant, tall seagrass; bedrock (stone, under the world) stays.
- **States**: the storeroom's fifteen candle blocks are all unlit (`lit=false`, 1-4 candles); the package's
  candle and ours glowed at 3 regardless. Base's candles now take `candles` and `lit` (3 a lit candle).
- **Left as they are** (by design or by Minecraft): grass block, short grass, kelp, snow block as base's
  near ones (`map.rs` on purpose); suspicious sand as sand; barriers as air (unseen in Minecraft too);
  birch buttons as base's stone button (2 seen, nave).
- **Not a block**: NVIDIA's copper beacon (the lighthouse lamp) comes in as base's lantern: Remix's is a
  spot lamp with an aimable beam that lights the mist; ours has no spot light yet (a gap row, not a block).
- **Items**: no entity (item frame, armour stand, display, mob) stands in any of the six views; the
  nearest is 46 blocks off.
- **d38 (ed3bac7e2)**: the matched scene's import is our own blocks by name for 106 kinds, and the
  near ones above for 34 (our slab, stair and wall shapes, logs in their bark axis); nothing is left as a
  stand-in except the two birch buttons. The ice cave is now Remix's blue. Still different in the views:
  the cherry crown is grey-green where Remix's is pink, for two reasons that aren't the import. Our
  blooming leaves shut on their own grow step out of their season, and the scripts run in summer (day
  24's moon). And our leaves take the biome's foliage tint, where Minecraft's cherry leaves are
  untinted. The fix is open: keep placed cherry leaves in bloom, or give the comparison set an untinted
  cherry. Also open: the metals (gold, copper, iron blocks) are bright, where Remix's are dark (a
  material gap, LabPBR metal).

## PC setup (5090, Windows 11)

Reach: `ssh -o HostKeyAlias=pc5090-windows -o UserKnownHostsFile=~/.ssh/known_hosts_pc5090win ronal@192.168.1.13`
(cmd shell; pipe a ps1 into `powershell -NoProfile -Command -` to avoid quoting). Ronald OK'd the setup 11-26.

| what | where | notes |
|---|---|---|
| VS 2022 Build Tools, C++ workload (MSVC, Windows SDK) | `E:\BuildTools` | `vs_BuildTools.exe --quiet --installPath E:\BuildTools --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended`; the installer and SDK keep a few GB on C: |
| rustup, stable MSVC toolchain | `E:\rust` (`RUSTUP_HOME=E:\rust\rustup`, `CARGO_HOME=E:\rust\cargo`, user env vars) | `E:\rust\cargo\bin\cargo.exe` |
| build env for `aws-lc-sys` | `AWS_LC_SYS_PREBUILT_NASM=1`, `CMAKE=E:\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe` | no NASM or CMake on PATH; without these the build halts with "Missing dependency: cmake" |
| LLVM (libclang for bindgen) | `E:\LLVM` (`LIBCLANG_PATH=E:\LLVM\bin`) | `winget install LLVM.LLVM --location E:\LLVM`; without it a bindgen crate halts with "Unable to find libclang" |
| downloads | `E:\tools\dl` | installers |
| Weft checkout and target dir | `E:\chiacraft` | from a git bundle of the branch (`deploy.sh`) |
| older run tree (laptop-built a4e7c307b) | `C:\chiacraft` | to retire once E: builds |
| git | `C:\Program Files\Git` | was already there |
| vanilla 1.21.1 | Prism instance `1.21.1` | no mods; `desk/van_setup.ps1` sets options.txt (clouds off, fov 70, render 16, gamma 0.5, 1920x1080) |
| stage A data | `E:\stageA` | `demo_world` (the RTX demo world copy), `packages\mc`, `mcvanilla` pack |
| desktop runner | `C:\chiacraft-desk\desk.ps1` | runs a ps1 in Ronald's desktop session through a one-off scheduled task; games always quit cleanly, never taskkill |

One game at a time (11-26, shared with the Bliss parity session): a game takes `E:\gpu.game.lock` (the
session's name and the time), waits while another session holds it, and deletes it when the game quits
(`tester-tools/rtx-parity/gpulock.sh`, used by `weft_run.sh` and `van_run.sh`). `E:\gpu.lock` is the
GPU-compute lock: while Ronald's Pixel Art Renderer holds it ("pixel-rf", CUDA) screenshot runs share the
GPU, but no benches or frame times; it is never taken or deleted by us. Builds may overlap at low priority.

Not done here: no account, firewall or security changes; the Remix consent box is Ronald's alone.

## PARKED (12-03, 22:5x; Ronald: "focus more on the Bliss look first ... pause the RTX stuff for now")

No RTX runs queued; nothing of ours is running or locked on the 5090. A fresh session starts here, then
`remix-gap.md`'s "Parked 12-03" section for the open rows.

- **Branch** `claude/rtx-parity-1203-1b69fa` (worktree `.claude/worktrees/rtx-parity-1203-1b69fa`), head
  e118d29a1. Dev 9554ad522 is merged in (59c6e2164); niced `cargo check --workspace --all-targets`
  clean, naga 27 ok. **Merged into dev by the Manager on 12-03 (e118d29a1; the over-3x count above S0 accepted: C1 looks like S0 full size).** Already in dev: exact alpha
  (152) and the real sun disc (153, 4.65 as made), merged as 533a1810c.
- **In that merge:**
  - 4c47de7ae, the leaf speckle fix. The engine prelude's `RT_CUTOUT_AT` (ENGINE_CHANGES line) under
    `base:look_pt_cutout_drawn` (157, on as made): the tracer's test of a drawn surface decides
    cutouts by where the raster drew them. d159 results:
    - untraced leaf pixels 6.3 % to the panes behind them only;
    - dots over 40 above the 5x5 median 47 to 4-5 (subsurface off 2);
    - over 3x 147 to 40-54 (subsurface off 21: just above the Manager's 0-21 bar on that count; flagged in READY);
    - cherry and cathedral leaves lose a pale speckle; no new edge artefacts.
  - 62d9e357a: `look_pt_sss_walk` (155, 0 as made). It did nothing (d155). **Open: remove it** (slot
    and code path), as 157's first try was reverted (f765baf04).
  - The speckle write-up: `notes/RTX_SHOWCASE.md`, "The nave's leaf speckle".
- **Next step when RTX resumes:** merge current dev, then a nave/cherry/cathedral look of the merged
  dev, then remix-gap's open rows by its order. The shade's +4.3 at the nave is the sky's own
  brightness, not the tracing (rt-accuracy s2: the traced sky = the quadrature within 1 %): rows 27
  and 39.
- **Tools** (`~/Coding/chiacraft-archive/tester-tools/rtx-parity`):
  - `chain_dNNN.sh` + `dNNN_ours.txt`: deploy3.sh of the branch head into `E:\chiacraft`, then
    weft_run11.sh. d155-d159 are the latest models. Copy chain_d157b/d158 for a no-deploy shot run
    on the deployed exe; chain_d159 deploys and books a shot.
  - `ptprobe_read.py`: reads `core:pt_probe` files (raw linear pt_out: diffuse, specular, the air and
    its kind; kind < 0.5 = untraced).
  - `leafdots.py`: the leaf-mass dot count (crop 1600-1690 x 250-500).
  - `shadercheck5/`: naga with the traced variants, pointed at this worktree (pass the repo path).
- **Sheets:** `~/Coding/chiacraft-archive/images/rtx-parity/2026-12-03/d139..d159/`. Remix references:
  `~/Coding/chiacraft-archive/references/remix_showcase2/`.
- **Pack option slots** (RTX 117-119, 140-159): 155 walk (to remove), 156 lamp sphere (rt-accuracy),
  157 cutout drawn. 158-159 free.
