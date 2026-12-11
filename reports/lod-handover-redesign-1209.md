# One handover: far tiles to cubes (redesign, 12-09)

Architect: LOD handover redesign. Branch `claude/lod-redesign-ed1abe`, cut from lodall 480f3a234.
Read first: `reports/dh-voxy-smoothness.md`, `reports/lod-bottleneck-1209.md`, `notes/crew/glitches.md`,
`notes/crew/lodall.md`, Near LOD smooth's `handover-plan-2026-12-09.md` (side notes), Run 4 (R4C, R4W).
Code traced at 480f3a234. Everything here is pack off.

## The short answer

Today's glitches come from three causes, not twelve:

1. **The handover happens where the data lands, not where nobody looks.** A column switches from far tile to
   cubes the frame its cube mesh is uploaded, anywhere from 0 to 248 blocks (view 16), in one frame. At 20x
   the cubes arrive in bursts from region reads, so whole buildings and hillsides switch at 150-250 blocks,
   the distance where you see them best.
2. **The far mesher builds faces from a height grid, not from blocks.** The colour function is shared
   (`shade()`), but its inputs aren't: far AO reads the ground grid only, far building faces get full sky,
   far grass walls get their own brighter shade, far glass has no room behind it. So every switch is also a
   brightness step.
3. **Five fade and hide mechanisms that don't know about each other.** Tile fades, first fades, the hide
   disc, the horizon cull and the cube band each decide on their own, and some paths skip the fade.

DH solves 1 with a distance band that moves with the camera and shrinks with speed. Voxy solves 1 and 2 by
cutting LOD only where cubes are drawn and making both sides the same faces. We take DH's band (our tiles
can't be pixel-identical yet) on top of what we already have (the per-column mask, Voxy's gate).

## Causes, family by family

| Family | Frames (Run 3/4) | Source cause | Cause # |
|---|---|---|---|
| (a) Cold cubes late, Run 4 cold regression | rose window f138 vs f116-122 | **Not new code.** Nothing in `server/` or `saves.rs` changed since Run 3. R4C's storage was slow before the flight (1407 vs 218 µs a cube), far readers sat at the 2048 cap, queue waits 100-355 ms, and 462-540 in-view cubes at 192-256 b weren't sent. The same build's two n1sp arms split the same way (f126 vs f132-141). What makes it *visible* is cause 1: the late cubes are released together and switch in one frame at ~200 b. | 1 (+ I/O spread) |
| (b) Colour/darkness step at each switch: badlands f320-345, grass f246-280, stone f455-480, cathedral f126-141 | GR, N6 | Far inputs differ from cube inputs. In order of size: grass-band walls `shade = mix(SHADE,1,0.65)` and AO forced off (`world.wgsl` `lod_vertex`); building/overhang spans lit at sky 15 (span light carries block light only); span AO reads the ground grid, not the blocks beside (`lod.rs` `add_structures`); light is one 3-bit sky per face (sky 14 reads as 1.0, 13 as 0.8), not smooth per corner; far glass is texel × mix(0.3,1,α), lit at sky 15, no room behind. | 2 |
| (c) First-fade pops and ghosts, missing dither | G1, D1, E1 | `fs_lod_open` (every tile outside the mask, and in-mask tiles past the cube reach) ignores the tile fade, so parent and children both draw whole during a level change and a new tile's ground appears whole while its trees dither. The horizon cull uses every tile as a solid occluder, fading or not, so a half-dithered tile hides what's behind it (sky through the dither). `lod_draw` isn't rebuilt while only first fades run, so a first fade can freeze part-way. `hide` cuts a tile mid-fade. | 3 |
| (d) Floating builds as pillars in far columns | N1a, M1, D1 garden | `lod_tops.rs` `imported_ground`: a column's ground is its highest shown block, so a floating cap/lantern/flower head becomes the ground and the column fills solid to it. Fix built by Near LOD smooth (claude/far-float 90871c5da, `core:lod_import_float`), not merged. | own |
| (e) Far content that differs from the cubes: crowns over sand, structure to forest, stone to green | N2, N4, warm swaps | Not traced to the end in this pass. Near LOD smooth's d1c2 stills ruled out opaque far leaves. Under cause 1 these switch at 100-250 b; under the ring they switch inside it. Left as the next clean step (see below). | 1 makes it visible; source open |
| (f) Near build-up: trees close to the camera (well inside 87 b) half built for a few frames, crowns with holes, leaves and flowers floating, filling in | Run 4 and Run 5 (HOAac) cathedral ~f136 (Manager 12-09) | A column's 16³ sections are made, uploaded and drawn **one at a time**, and nothing groups them. (1) A section meshes only when its 26 neighbours are in, or after `core:cube_hold_ms` (250 ms, `terrain.rs` `release_held`) without them; at 20x about 900-1600 sections wait this way every fast second (`held` in `lod ahead`). (2) Finished meshes past 2 sections from the camera wait in one upload queue drained under a 2-5 ms budget a frame, sorted per section (`client/mod.rs` upload loop; `URGENT`=2 in `world.rs`), so a tree's ground, trunk and crown sections land in different frames. (3) Arrival is per section too, ground band first (`terrain.rs` `request`). The far tile can't hide the gap: the handover is per section (`core:lod_cube_handover`), and a cube mesh draws the frame it is uploaded. Plants are in the same mesh as their section, not a later pass. | own (not the ring) |
| N5 nave windows grey then open, N6 sections | f1020-1055, f120-141 | Glass look (cause 2) plus sections arriving at different times (cause 1). | 1 + 2 |
| One-frame switches with no fade at all | all near families | `core:lod_cube_fade_in` is off, so only the tile thins out; a cube added to a shown column, a window rebuild and a range shift set mask bits with no fade. | 1 |

The cold I/O work (region headers ahead, region LRU, tile cache pack) is the bottleneck report's and is
already in lodall. Run-to-run storage spread on the 5090 stays a test-noise source: judge cold by pairs.

## The design: three parts, each behind its own key

### Part R: the handover ring (`core:ho_ring`, cause 1)

One radius `R` per frame decides where cubes are drawn; inside it cubes, outside it far tiles, with the
existing 32-block dithered band (`core:cube_fade_band`) at `R`. Today `R` is fixed at `view*16-8`
(`render.lod_fade`). The ring makes it move with speed, like DH's `getNearClipPlaneInBlocks`:

- Target: full reach at ≤ 10 b/s, shrinking linearly to `core:ho_ring` × reach at ≥ 100 b/s (default 0.35:
  about 87 blocks at view 16; DH goes to 0.2). Speed is the existing smoothed velocity (`ahead::speed`).
- `R` follows the target at a limited rate (`core:ho_ring_in` 160 b/s, `core:ho_ring_out` 60 b/s), so the
  band sweeps; nothing switches in one frame. After a stop the cubes come back as an outward-moving band.
- Everything that reads `lod_fade` follows: the GPU cube cull (`occlusion.wgsl`), the translucent cull, the
  tiles' `cubes_have` complement, the far ground cull. The hide disc is capped at `R - band`, so tiles are
  kept wherever cubes are not drawn.
- Why this fixes (a): at 20x the cubes only need to be there within about 90 blocks, which they are in
  every run (the late ones are at 192-256 b). Late cubes past `R` stay loaded but undrawn; they appear
  through the band when `R` reaches them.
- Off: `core:ho_ring=1` (R = reach, as today).

### Part F: one fade rule (`core:ho_fades`, cause 3)

Every far path obeys the same fade, and nothing hides or occludes a tile that is mid-fade:
- `fs_lod_open` applies the tile fade dither like `fs_lod`.
- The horizon cull takes only whole tiles (fade done) as occluders.
- `lod_draw` is rebuilt while first fades run, so they finish.
- Off: `core:ho_fades=0`.
- The first fade is 150 ms by default (`core:lod_first_fade_ms`, was 500; Ronald 12-09).

### Part L: far faces lit like cubes (`core:ho_look`, cause 2 and (d))

The four finished fixes that each remove one input difference, taken together as one part, plus the floating
ground fix:
- `core:lod_import_float` (far-float 90871c5da, Near LOD smooth): no pillars.
- `core:far_span_ao` (far-relief ea5038d79, Near LOD smooth): building corners shaded by their own blocks.
- `core:lod_canopy_level` (farwalls 610e42505 + farwalls-grass d536c5a1e, Horizon gap / Far tree cover):
  far grass risers drawn as cubes draw them, terracotta and stone keep the band.
- far-glass-cut 101af07bf (Near LOD smooth): far glass dark also on cut-out cells.
- `core:ho_look` is a master switch: 0 turns all of them off at once for the "L off" arm, without touching
  their own keys.

Found after the design (Near LOD smooth's fgc stills, 12-09): the far rose window is pale because it is
**missing**, not because its glass is bright. The far tile shows no tracery: a light disc (the cathedral's
inside wall lit at sky 15) with only the solid coloured blocks. `lod_tops.rs` `drawn()` keeps only
`BlockModel::Boxes` blocks and liquids, so pane-model blocks (stained glass panes, likely bars and similar thin
models too) never reach the far data. far-glass-cut changes the rose by under 1 luma (83.2 vs 83.9; cubes 67-69),
span AO took it 83 to 76. So the rose needs two inputs the far data lacks: thin models as faces, and sky light
from the spans in front of a face.

Not in this round (named so nobody thinks they are done): sky light per corner for far faces under lips and
in window reveals (needs 4 corner lights in the far record, a format change), riser texture per row below
the top block. They're the remaining step towards Voxy's "same faces", and need the ring's result first: if
the step is invisible inside an 87-block band at speed, they drop in priority.

Part G, a column shown whole (`core:ho_column`, built 12-09 on the Manager's go, off by default until measured; see Built). A column's first-time meshes wait
until every non-air section of it in view, and those of its side neighbours that a crown crosses into, has meshed;
then they upload in one frame past the budget (as `URGENT` already does), and its mask bits set together. Where:
`ClientWorld::take_meshes` (`client/world.rs`) and the upload loop in `client/mod.rs`. Cost to judge: one frame's upload
spike per column, and cubes later by the slowest section (bounded by `cube_hold_ms`).

## What it replaces

- Replaces the idea of fixing each switch where it happens (cube_hold_ms, saved_hold, more speed for region
  reads as a look fix). Those stay as loading work, judged by the ahead metric, not by the film.
- `core:lod_cube_fade_in` stays off; the ring band does that job where it matters.
- `hide`/`hide_keep` keep working, capped by the ring.

## Risks

- **Far tiles closer to the camera at speed.** Between ~87 and 248 blocks at 20x the player sees L0 far
  tiles, not cubes. That is what DH does, but our L0 tiles still lack plants detail and per-corner light. The
  arms judge it. The floor is a setting.
- **Holes while the ring shrinks**, if a tile inside the old hide disc hasn't been built yet. The ring
  shrinks at a limited rate and the hide disc only shrinks to `R - band`; the glitch scan looks for sky holes.
- **Slowing down shows a band moving outward** for about 3 s. DH has the same; it should read as cubes
  growing out of the far land, not as pops.
- Part L's two cache-keyed fixes (`lod_import_float`, `far_span_ao`) change the far tile cache key: warm
  arms need their own warm pass.

## The test (one batch, 5090, pack off, Run 4's 20x route)

Arms: A = all parts on; R0 = ring off; F0 = fades off; L0 = look off; B = today's lodall (allr4b 4304c318a).
Each cold and warm, A-B-B-A order per pair. Verdicts per family from Glitch finder (fixed / same / worse),
plus far mesh time and cube arrival frames at the rose window, badlands and grass hill boxes.

## Built

- Branch `claude/lod-redesign-ed1abe` at b88a0a9af. Part L merges far-float 90871c5da (and its log 51f9859ce),
  far-glass-cut 101af07bf, farwalls-grass d536c5a1e, far-relief ea5038d79. Parts R/F/L in a6f8a9e97, and the f32
  fix in b88a0a9af.
- Checks (Mac): `cargo check --workspace --all-targets` clean; clippy on weft_engine adds no warning on this
  branch's lines; shadercheck (tester-tools/shadercheck-redesign) 32 ok, 0 FAIL.
- 5090: tree E:\lod\hored, weft.exe 2026-12-09T18:35:46.
- The batch: `tester-tools/act-cost/dhfilm/ho1_chain.sh` (20 runs, A B B A then R0 F0 L0 L0 F0 R0, cold then warm
  each, `core:lod_first_fade_ms=150` in every arm, Manager 12-09). The stills: `ho1s_chain.sh` with
  `tester-tools/ho/ho_still.txt` (cathedral f121, grass hill f260, badlands f330 at ~150 b; view 16 against view 8
  with `ho_look` 1 and 0).
- After ho1's build: far-float e3e4e916a (natural ground never floats; 51f9859ce alone turned real overhangs into
  floating slabs) merged as 029532eee, all-targets check clean. Not in the ho1 exe: ho1's (d) verdict covers the old
  rule only; Near LOD smooth's garden + overhang proof covers the new one.
- Part G (12-09, after ho1's build, not in hored): `core:ho_column` (off), `core:ho_column_ms` 250, `core:ho_column_cap` 0.
  Counts each column's cubes not drawn yet (`Column::unshown`); first meshes wait by column and upload whole past the budget.
  Logs `ho column:` once a second (columns whole / by time, wait avg and max = the cube delay it adds, past-budget
  upload ms and the worst frame's). Tested A vs A+G on its own 5090 tree, not hored.
- The ring logs `ho ring: R blocks (target, reach, speed)` under `--log load=debug`.

## Stills: do L0 far tiles pass for cubes at ~150 b? (ho1s, 12-09)

Same spot, ticks frozen, noon, pack off. hos_v16 = cubes out to 248 b (the reference); hos_v8L1 and hos_v8L0 = view 8,
so everything past ~120 b is far tiles, with `core:ho_look` 1 and 0. Shots in
`chiacraft-archive/images/act-cost/2026-12-09/hos_*`. Numbers are against hos_v16, below the horizon (rows 260-1080):
luma difference (tile minus cube) by row band, and mean absolute pixel difference.

| Spot | v8 L1: luma step | v8 L1: mad | v8 L0: luma step | v8 L0: mad |
|---|---|---|---|---|
| Cathedral (f121) | -0.1 to +0.6 | 2.2 | +0.3 to +1.9 | 3.0 |
| Grass hill (f260) | -1.0 to -0.1 | 1.7 | +1.3 to +3.7 | 3.4 |
| Badlands (f330) | 0.0 to +0.5 | 2.1 | +1.0 to +4.0 | 3.7 |

By eye (full size): with L on, the grass hill keeps its riser lines and the view-8 edge is hard to find; with L off
the hill is a paler flat sheet with a visible edge where the tiles start. Badlands L1 is near pixel-identical in
colour. The one thing L doesn't fix is the cathedral's rose window: both view-8 arms show a light orange disc where
the cubes show tracery (the missing pane models, above). So part L does its job: far tiles within 1 luma of cubes at
150 b, against 2-4 with it off. What's left of (b) at that range is the panes and fine plant detail.

## Results

### A vs B (5090, A B B A, cold and warm: 4 runs an arm; the table from the first pass, the final pass agrees)

Glitch finder (notes/crew/glitches.md; compare_HOBac_HOAac.tsv, compare_HOBaw_HOAaw.tsv), frame times lvsum.py, cone cone_ring.py.

| Family | B (lodall) cold / warm | A (all parts) cold / warm | Verdict |
|---|---|---|---|
| (b) grass handover steps GR/GRst/GRbd | 6/4/1 / 9/9/5 | 0 / 0 | **fixed** |
| (b) cube arrival luma step, rose / badlands | -13 to -19 / -4 to -8 | -3 / -1 (all 4) | **fixed** (barely shows) |
| (b)+(a) N6 rose window, N5/N7 cathedral sections | s32 / s44 | s3 / none | **better** |
| (c) D1 dither, G1, E1, F4 | D1 warm s98; E1, F4, G1 present | none; G1 weak or gone | **fixed** |
| (e) N2 jungle canopy swap, N4, M1 | present | present | same |
| F1 far towns above the right horizon (f273-285) | trace at f287 / clean | 13 frames / clean | **worse cold** (suspect: part F's horizon cull; F0 decides) |
| PIL caps and lantern strings as pillars | none | present / present | **new in A; two causes.** (1) N1b f88-102, in every hored arm: `shown_beside` forced false past the cube band (ungated), far column walls beside cube columns. Fixed a8a3fcd24: hog A clean there. (2) The garden f1118-1130, in A, F0, L0 and hog A but not R0 or B: the ring's 87 b handover at 20x shows the garden as far tiles, whose caps and hanging flowers are columns to the ground (far data: the merge vote on hanging sides, the stem span; worse with float off). Fix: Near LOD smooth's merge.rs mushroom-crown change, for the confirm batch |
| (f) near build-up (cathedral ~f136) | present | present | **not a load glitch**: A warm and B warm show the same crown holes and floating blossom at f134 and f140 as A cold, and G matches A frame for frame (hog): the canopy as built. Closed |
| View cone within 128 (as counted / ring-aware) | 0 s / 0 s | 0 s / 0 s | pass both |
| Frame time x20 leg p50 / p99 / max (ms) | 2.87 / 5.89 / 17.2, warm 2.98 / 5.34 / 29.3 | 2.88 / 5.17 / 18.4, warm 2.82 / 4.90 / 16.8 | same or better |
| Memory peak (GB), all 4 runs | 9.43-10.25 (avg 9.88) | 9.87-10.42 (avg 10.16) | about the same: +0.3 GB on average, the ranges overlap (the first pass's +0.5 was one pair) |

### Part-off arms (5090, one order, cold then warm)

| Arm | Run | View cone (ring-aware) | ahead min | Frames x20 p50 / p99 / max | Memory | Notes |
|---|---|---|---|---|---|---|
| R0 ring off | HOR0ac | 1 s by the numbers (late `far` column at 120 b, t 536), over open water so not seen (Glitch finder) | 120 | 3.00 / 5.85 / 18.9 | 10.47 | B's families come back weakly: GR 5, GRst 5, GRbd 1 (A 0, B 6-13); N5-N7 s11-18 (A 0-6, B 18-38); rose arrival -6 (A -3, B -13). F1 absent. PIL at N1b with the ring off (cause 1 in the PIL row); the garden clean, as in B (cause 2 needs the ring). |
| R0 ring off, warm | HOR0aw | 0 s | - | 3.02 / 5.39 / 22.1 | 9.60 | between A and B again: GR/GRst/GRbd 3/6/1 (A 0, B 9/9/5); N5-N7 s10-27 (A none, B s28-44); rose arrival -10 (A -3, B -14); badlands -1 as A. E1, G1, F4 stay gone; F1 absent. **Part R's share: about half the rose step and part of the grass and cliff steps; the badlands step is part L's.** |
| F0 fades off | HOF0ac | 0 s visible | - | 2.76 / 6.02 / 22.6 | 9.56 | G1 back as a one-frame pop at f773 (A: an 8-frame fade); E1 grey canopy slabs back at f445-450 (A clean, B has them); GR weakly back (5, s8) and one GRbd (s39, f886); rose arrival -3 and the cathedral families gone, as in A. **Part F's share: E1 and the G1 pop.** F1: not reported in this run (one cold run can't decide it). |
| F0 fades off, warm | HOF0aw | 0 s visible | - | 2.77 / 6.23 / 16.9 | 10.26 | confirms cold: E1 back at f445-450, G1 pops at f773 and G1b back, GR weak (4, s8), rose -4 as A, no cathedral families. |
| L0 look off | HOL0ac | 0 s visible (2 s below the fixed ring, `far` at 160 b) | 160 | 2.71 / 4.32 / 34.8 | - | no handover steps (Glitch finder). PIL stronger than A, with flower and leaf colours too: without float the caps sit higher, so the walls are taller. The 34.8 ms frame is at f1309 and goes to submit (33.8 ms); not seen. |
| L0 look off, warm | HOL0aw | 0 s visible, 1 hidden | 168 | 2.83 / 6.13 / 44.2 | - | reads like A warm: no handover steps, cathedral families only one N5 (s26), rose arrival -4. 3 repeated frames. A visible ~50 ms hitch at f425-428 (upload alloc and write), as HOAbw's at f945-948 (take terrain). |

Per part, all 10 hored runs against the 4 B runs (Glitch finder, 12-09):
- **R (the ring)** does most of the step fix. R0 brings the grass and cube-arrival steps back about halfway: GR/GRst/GRbd
  5/5/1 cold and 3/6/1 warm, rose -6 and -10 (A 0 events and -3, B 6-13 events and -13 to -19). The rest of the fix is
  in every hored arm, so it comes from something not behind a key (the 150 ms first fade, or hored's base past allr4b).
- **F (fades)** removes E1 and turns the G1 pop into an 8-frame fade. Nothing else.
- **L (the look)** is not needed for the step fix: L0 clears GR/GRst/GRbd with the rose at -4, as A does. Its share is the
  far faces' own look (the stills: luma steps 1 with L, 2-4 without), not the handover. The report's earlier "the badlands
  step is part L's" (from R0 warm alone) does not hold with L0 in.

All six part-off runs: slow p99 12.3-12.6 ms, memory peak 9.6-10.5 GB, recorder dropped 0 frames (DH scorecard). PIL at N1b in R0, F0
and L0 alike (f94 side by side with B, 12-09): the only ungated change from allr4b 4304c318a to hored da57ea52b that can
draw walls was the `shown_beside` band override (cause 1). The garden (f1124) is clean in R0 cold and warm: cause 2 comes
with the ring. The other ungated change, the first
fade at 150 ms, is timing only.

### Part G (hog: A vs A+G, hocol a8a3fcd24, 5090, A:a G:a G:b A:b, cold and warm)

| Run | Fast p50 / p99 / max (ms) | ahead min | Hitch (slow frame t 528-560) |
|---|---|---|---|
| A cold HGAac | 2.89 / 6.12 / 43.8 | 176 | 2 frames frozen (~50 ms) |
| A warm HGAaw | 2.79 / 5.88 / 17.0 | 176 | - |
| G cold HGGac | 2.87 / 5.09 / 17.7 | 2600 | - |
| G warm HGGaw | 2.88 / 5.30 / 15.9 | 160 | - |
| G cold HGGbc | 2.86 / 5.29 / 21.9 | 464 | - |
| G warm HGGbw | 2.76 / 5.80 / 36.0 | 152 | one repeated frame |
| A cold HGAbc | 2.75 / 5.16 / 75.1 | 512 | 3 frames frozen (~65 ms, `update tints` 63 ms) |
| A warm HGAbw | 2.77 / 4.71 / 16.9 | 512 | - |

- p99 averages A 5.47, G 5.37 ms: the same. Visible freezes: A 2 of 4, G 0 of 4 (one single repeat). Memory 8.7-10.6 GB
  both. All 8 pass the view cone (ring-aware, 0 s visible).
- G's cost: a column waits 89-153 ms on average for its last cube, 283 at most; its worst past-budget frame 4.3 ms.
- Glitch finder: G as clean as A on every family; no whole-column pops, no stutter. Family (f) is the canopy as built.
- **Decision: G on for the confirm batch** (`hoc_g` 1): the same look and frame times, a little less hitching, a small
  bounded cost. Not a visible fix of anything; it stays if hoc agrees.
- **The hitch** (one 35-75 ms main-thread stall, 7-16 s into the 20x leg, a different step blamed each time): redesign
  builds 6 in 15 runs, B 0 in 4 (ho1). No logged event explains it (B logs the same region-header batches and saved-LOD
  cycles). Suspect: the Vulkan backend's upload staging (`stage`), whose chunks double from 8 MB and are allocated in the
  middle of a frame's write when the frame passes the slot's peak (kept for good): it would land in whichever step writes
  (4 of the 5 blamed steps write GPU buffers). hoc logs `alloc=debug` (`upmem_520_565.txt`) to tie a chunk step to it.
- **Staging ruled out (HCCac, 12-10).** Upload memory reached 80 MB at t 11.9 s and never grew again; all 45 lines at
  t 520-565 are the same. The hitch (t 540.83, 41.9 ms) was all record: `world/draw` 40.77 ms with its named parts under
  0.2 ms. The only unnamed work in that range that can wait on another thread is the translucent sort
  (`par_sort_unstable`). Past 2000 records, rayon joins, and a join from the frame thread waits for a global-pool worker
  while loading holds them (the same wait `SERIAL_CULL`'s comment and `frame_par` fixed for the cull). **e9451c7fc**:
  the sort gets its own span (`world/trans sort`) and runs on the frame thread with `core:trans_sort_frame` (on).
  Not proven yet: earlier hitches blamed CPU-update steps, so this may be one of several waits on the global pool.
  The next build's span shows whether it was the sort.
- **Four hitches, four places (DH, `dhfilm/slowpair.sh`).** HCCac in `world/draw`. HGAbc t 534.5 in `terrain gpu/tiles`
  (26 ms). HGAbc t 544.7 in `tints` (63 ms of CPU update). HGGbw t 545.8 in `removed cubes` (31 ms). `tints` is one small
  GPU buffer write per column and `removed cubes` only frees CPU-side lists, and neither touches the shared pool. So a
  pool wait explains at most the first; the stall lands in whatever the frame thread is doing. That points to the thread
  going off its core (preempted, a page fault, a lock in the driver), not to one step. **Next build:** the slow-frame
  line gets `thread cpu X (kernel Y), page faults N` (Windows `GetThreadTimes` and `K32GetProcessMemoryInfo`, from one
  frame to the next). CPU near the frame's ms means busy in that step; CPU well under it means waiting; a jump in faults
  means paging. The sort fix stays: it is cheap and right either way.

### Garden pillar fix: what the confirm batch watches (`core:lod_natural_ground`, e2be04f0d + a8292b2d1)

Arm N0 (the fix off) against C, in far towns as well as the garden (Near LOD smooth's review, 12-09):
- **More spans in towns.** "Known" under a stack means saved, not air, and the ground list leaves out trunks and blocks
  that don't show: a thick build on a log foundation, a glass floor or leaves now floats as spans over the ground below,
  where it was one ground column. The shape stays; quads per far tile go up. N0 vs C frame times settle the cost.
- **Footing fill.** Over 8 spans, the lowest kept span reaches down across any air to where the dropped ones began: a
  tall hall's arch or window column fills solid in the kept block's colour, about as the old one ground column drew it.
  A filled arch in a far town is this, not a new hole family.

### Laptop (3060, Medium check, view 16; arms compared within the laptop only)

- A cold and warm: no real cube-arrival step at the rose, grass or badlands boxes (largest wobble +2.5 / -0.7 / +3.1 cold,
  -2.2 / -1.0 / +2.8 warm). R0 cold brings back a rose step (-10.2 at f136), as on the 5090; R0 warm (tlHOR0aw) a rose step (-7.6 at f123) and a
  grass step (-4.2 at f261), badlands +2.2 (none). The laptop agrees: the ring is what holds the arrival steps down.
  Laptop B cold (tlHOBac, allr4b): rose -12.4, grass -0.8, badlands +2.6. So on the laptop too, A removes the rose step
  (A +2.5 / -2.2), B has it, R0 brings most of it back (-10.2 / -7.6); badlands +2-3 in every arm is the scene.
- Frames x20: A cold p50 15.4 / p99 25.6 / max 58 ms (172 recorder repeats); A warm 10.5 / 21.1 / 48.5.
- The laptop falls behind at 20x and view 16 (tlHOAac: 9 fast s below ring+margin, 8 of them coarse; near meshing median
  150, max 745; the 5090: 0 s, median 0). So coarse tiles stand in mid-view at f386-410, f878-884, f959-962, f1025-1032.
  That is loading speed, not the handover. **But at f878-884 the stand-ins are wrong:** flat slabs with black undersides,
  floating, with a sky hole under them: **R0 only** (corrected 12-10 after the laptop B cold run, tlHOBac, and f872-888 of
  A and B side by side). A draws coarse strips there, as B does, and has one small white sky hole mid-view (f876-888); B
  has small dark patches mid-view instead (Near LOD smooth, `near-smooth/2026-12-09/lap_ho/f880_A_R0_B.png`). B falls
  behind as much as R0 (17 fast s below ring+margin, A 9) without the slabs, so they come from this build with the ring
  off, a test arm only: the ring is on in what ships. Parked; A's small hole is in the laptop's coarse stand-ins as B's are.
- R0 cold on the laptop is worse than A cold: 17 fast s behind (A 9), near meshing median 217 / max 1515 (A 150 / 745),
  20 frames dropped by the recorder (A 0), x20 p50 19.0 ms (A 15.4). At f880 (t 838) R0 draws far tiles 144-163 b out,
  inside its 248 ring, where the cubes are late, with 16 bare columns at 192 b: the black slabs and the sky hole. A at the
  same spot shows coarse tiles, no hole. So on a slower machine the ring does what DH's shrinking near clip does: it keeps
  the late-cube zone behind the band, and it lightens the near load.

A vs B complete (all 4 A, 4 B runs; DH scorecard): fast x20 p50 A 2.85 / B 2.94 ms avg, p99 A 5.14 / B 5.45, max A 16.8-42.9 /
B 15.5-29.3; slow p99 ~12.5 both; memory 9.4-10.4 GB both; ring-aware visible seconds A 0 in all four. The one high spike,
HOAbw's 42.9 ms at t 551.04, is the same event as Glitch finder's f945-948 freeze (capture started at t 535.24; f945 =
+15.75 s = t 550.99): a single frame in `end batch: ready` (37 ms,
`client/world.rs` `end_batch` meshing a large server batch's 26-around checks), code the redesign doesn't touch; no other
A or B run has a slow frame in the leg. Watched in hog's A runs, not counted against the parts.

Cold second pass (HOAbc vs HOBbc, Glitch finder compare_ho1_cold.tsv): agrees with the first. Grass/cliff/badlands
steps B 6/4/1 and 13/9/3, A 0 and 0; E1, F4, G1b gone; N5/N6/N7 B s25-38, A weak or none; rose arrival -3 (A) vs
-13/-14 (B); N2 and N4 (s28-30) the same. **F1 is intermittent: HOAac only, HOAbc clean** (1 of 2 cold A runs; B cold
has a trace at f287 too). PIL in both A runs. HOAbc's one second below ring+margin (`far` at 123-128 b, t 536) is behind
the ring (R 87): ring-aware pass.

(filled in when the batch lands)

Rule for the table (Manager 12-09): ho1's A, R0 and F0 arms carry far-float 51f9859ce (L on). A new hole or slab family seen
only in those arms, not in L0 or B, is counted as that rule's overhang bug (fixed by e3e4e916a), not as part L.
(Since the rebuild at da57ea52b, e3e4e916a is in every hored arm; the rule only matters for the void first try.)

Extra row (Manager 12-09): DH scorecard's "waiting spot in the view cone within 128 b" (ahead.py). It tests cube
*arrival* against the fixed reach (view*16-8), not where cubes are drawn, so for A it also counts late cubes the
ring hides by design. `tester-tools/ho/cone_ring.py` splits each failing second by R(t) from the `ho ring:` lines:
visible (nearer than R - band) or hidden (behind the band). All four LV arms (lodall) fail on the same 1-2 s: the
first second of each 20x leg (t 530-532 and 546-548), a `far` spot at 92-124 b; R4C passed it. A watch point for A:
the ring follows the smoothed speed and shrinks at 160 b/s, so in a leg's first second R may still be near 248.

First A run against R4C (Glitch finder, tfallHOAac cold on da57ea52b, 12-09 20:5x; A vs B waits for B:a, B:b, A:b):
- Fixed or weaker: the grass handover steps (GR, GRst, GRbd 0 events, R4C 19); cube arrival steps in the boxes tiny (rose -3,
  grass +1, badlands -1 luma; R4C -18, -6); N6 rose s3 (R4C s63). View cone within 128: 0 s on both scales.
- **PIL, new in A: mushroom caps as red pillars to the ground** (f88-102 at N1b, f1118-1130 in the garden). Likely cause: the
  ring, not a new far bug. At 20x R is 87 b, so the garden 150-250 b out (camera 130 b up) is far tile in A, where R4C
  drew cubes. The far tile's cap is a pillar there, the old (d) look that far-float should remove; the float rule does act
  on caps elsewhere in this run (`far float: ... over it mc:red_mushroom_block`), so either it misses these columns or the
  far mesher draws the moved cap with walls down to the ground. The ring's named risk ("far tiles closer at speed") showing
  far content. Check: L0 (float off) should show it too; B (no ring) not.
- **F1 back: far town shapes above the right horizon** (f273-285), clean in R4C. Suspect (Manager): part F's horizon cull,
  which no longer takes mid-fade tiles as occluders, so what stands behind them is drawn. Check: F0 (fades off). hog's arms
  carry `core:lod_flap_log=1` for Horizon gap (ho1's can't change mid-run).

How the batch runs (12-09 evening, Manager): two complete sets, never compared across machines.
- **5090** (ho1_chain.sh, DH scorecard's queue, after LVa2 ~20:20): hored da57ea52b (exe 19:48:57, far-float e3e4e916a
  in), A:a B:a B:b A:b then R0 F0 L0 once, each cold then warm (14 runs, ~23:15). The first try's HOAac/HOAaw are void
  (`_void`): my ho1s stills chain deleted HOAac's restored save at launch, so it flew a generated dimension 3.
- **Laptop 3060** (Near LOD smooth's chain, from ~20:40): the same exe (sha256 f472afe4…4916), view 16, A R0 F0 L0 |
  L0 F0 R0 A, cold then warm (16 runs, ~03:30), `tf_ours_full_cold_iw_lap.txt` = Run 4's script with `until near`
  after each /tp (the laptop's tp lands late). Runs tlHO<arm><a|b><c|w>; GPU ≤70 C before each.


### HCCac far-data result and fix (c2c4a6a17)

- N1b f88-102 is clean. The garden f1120-1128 is not: the tall red/pink pillars under the caps are unchanged from
  HGGac, and the flower-head columns are thinner and darker but still stand. A new fault is at the cathedral portal
  (f120-140): dark columns fill the open arch until the near data arrives at f146 (box luma 54.8 against ~78).
- Portal: the footing fill (the lowest kept span reaching down to where the dropped spans began) filled the arch to
  the floor. Replaced by `fit_spans`: a column over `MAX_SPANS` merges the neighbours with the smallest gap until it
  fits. A wall's touching pieces join first, an opening stays, and the footing is never dropped.
- Garden: the split only acted when the stack's top run wasn't natural. Now land is only what is natural from the
  stack's foot up, so a natural-named head (terracotta) on a non-trunk stem stands on the grass. A thin, all-natural
  stack directly on a trunk floats; over air it stays (ffl's overhang rule). Not yet known which of these the garden's
  pillars are. The far-float log now keeps 24 lines per 256-block square, so the next run names the garden's blocks.
- In the index key (`NATURAL_GROUND_RULES` 2). Builds after hoc's package is fetched.
- HCCaw (warm C) repeats both faults frame for frame (portal f120-140, luma 56 against ~78; garden pillars), so they
  are in the far data, not the load order. N1b is clean. Detector scores run higher than in the hog warm runs (N2 s118
  at f202, N4 s65 at f1071, M1 s69). Watch whether N0 (rule off) brings them back down: the extra spans the rule makes
  may be the cause. The probe run hox (1787c4f1a, probe at 90 -50 r 64) runs after hoc.

### The hitch: B has the mechanism, the redesign hits it more in flight (HCBaw, 12-10)

HCBaw (B warm, allr4b) had a 34.8 ms frame at t 557.3, all record: `world/draw` 33.79 ms with its named parts under
0.1 ms, the same shape as HCCac's. But it came after the capture had stopped (529.5 + 23.3 s = 552.8), while the
camera settled at the 450 stop. So the stall exists in B's code as well, but in flight B is still at 0 in 6 runs,
against 6 in 17 for the redesign. If the rates were equal, six clean B runs in a row would happen about 7% of the
time. Per the Manager's rule this is mine to fix inside the design, not to park:
- `world/draw` cases (HCCac, and B's settle): e9451c7fc moves the translucent sort onto the frame thread, with its own
  span.
- CPU-update cases (tints 63 ms, removed cubes 31 ms, terrain gpu/tiles 26 ms): no step there waits on another thread,
  so the frame thread was likely off its core or paging. The hox build adds thread CPU and page faults to the
  slow-frame line to tell which. The redesign's shorter ring at 20x turns more cubes over per second (removals,
  tints, uploads), which would explain a higher rate from the same cause.
- DH now counts only frames inside each run's capture window.
- Laptop F0 (tlHOF0ac/aw): rose +2.7 / -1.5, grass -0.6 / +1.1, badlands +2.7 / +1.4 (cold / warm). Like laptop A,
  no arrival step; only R0 (-10.2 / -7.6) and B (-12.4) have one. The same as on the 5090: R alone fixes the step,
  and F's share is the E1/G1 pops. Laptop L0 is next.

### Garden root and the thin-block rule (design, 12-10)

N0 (natural ground off) split the faults: the portal fill is natural ground's (fixed in c2c4a6a17); the garden pillars
are not. B, with real cubes there, shows glass panes, stained glass and dripstone where C shows pillars and rainbow
strips. How far tiles draw such blocks (code map):
- Server: `drawn()` (`lod_tops.rs`) makes a span of any `Boxes` block with a box of volume: panes, bars, fences,
  pointed dripstone. A span is `{bottom, top, block, light}`, with no shape flag.
- Level 0-1 tiles (`add_structures`) draw a span's real boxes (`model_boxes`, `lod_box`), so panes are thin there,
  except above `MAX_MODEL_BOXES` (6), where the boxes become one bounding box: a connected fence becomes a full block.
- Merged cells (level 2 up, `add_cells`) draw every span as a box a whole cell wide: a pane cell is solid.
- Every span face goes in the opaque part. Stained glass (Translucent) gets no colour gain and is darkened toward the
  room colour: the rose window's grey disc. The only blended far path is the sea surface (`SURFACE`,
  `fs_lod_surface`, `Blend::Alpha`).

The rule (Manager, 12-10): a thin or see-through block far away is thin or see-through cover in its own colour, never
a solid column and never nothing. Checked on the garden and the rose window together. Planned, client-only, behind
`core:far_thin`:
1. Per state: footprint share (xz union of non-flat boxes, next to `merge::fills`) and see-through (Cutout or
   Translucent with texel alpha).
2. Level 0-1: union of boxes in place of one bounding box past 6 (fences stay thin); see-through faces go to
   `SURFACE` in their own colour at the texture's alpha (a non-sea branch in `fs_lod_surface`), not darkened opaque.
3. Merged cells: a thin span becomes a cell-wide face at alpha = its footprint share in its own colour (the `merge`
   cover share passed into `add_cells`), drawn in `SURFACE`; a see-through span's alpha also times its texel alpha.
4. The mesher key changes, so far caches are rebuilt.
Waits for hox to name the garden's blocks and show which level draws the pillars (one block wide is level 0-1;
four or more is a merged cell).

### hoc result (10 runs, 12-10; C = hored a8292b2d1 with G, B = allr4b, N0 = C without natural ground)

- Arrival: no ring-aware visible second in any run. C's rose step stays -2.5 to -3.6 (B -13.9).
- In-flight hitches (30 ms or more inside the capture, camera moving): C 0 of 5, N0 0 of 1, B 0 of 4. HCCac's 41.9 ms
  frame came during the camera still between legs. Over hog and hoc, runs with G hitch 1 time in 10, runs without G
  5 in 11 (ho1 and hog A), and B 0 in 8. G looks like what brings the redesign down to B, though at these counts it isn't proven.
- Repeated frames: one each in HCCbw and HCN0ac, at G bursts of 8.9 and 7.4 ms. b13c0a975 caps G at 2 ms a frame.
- Frame cost: C fast p99 4.99-5.99, B 5.27-5.72, N0 5.99; natural ground costs nothing visible.
- Far data: N1b clean everywhere. Portal fill comes from natural ground's footing fill (N0 has the arch open, luma 79),
  fixed in c2c4a6a17. The garden pillars do not come from natural ground; see the thin-block rule above.
- Next: hox (b13c0a975, probe at the garden) names the garden's blocks and checks the portal fix, the G cap and the
  slow-frame thread fields. Then the thin-block rule.

### Laptop ho set (8 runs, Near LOD smooth, 12-10)

x20 leg ms p50 / p99 / max; slow p99; memory peak; seconds behind; start temperature:

| Arm | Fast | Slow p99 | Peak | Behind | Start |
|---|---|---|---|---|---|
| A cold | 15.35 / 25.55 / 58.4 | 17.87 | 9.84 GB | 9 s | 53 C |
| A warm | 10.53 / 21.07 / 48.5 | 14.86 | 9.60 GB | 4 s | 69 C |
| R0 cold | 19.01 / 24.19 / 49.5 | 18.23 | 9.60 GB | 17 s | 70 C |
| R0 warm | 11.98 / 19.77 / 102.5 | 15.32 | 8.95 GB | 6 s | 70 C |
| B cold | 17.98 / 26.54 / 52.2 | 18.54 | 8.32 GB | 17 s | 70 C |
| F0 cold | 17.61 / 26.15 / 81.6 | 19.36 | 10.33 GB | 9 s | 70 C |
| F0 warm | 6.78 / 14.75 / 39.8 | 15.26 | 9.91 GB | 1 s | 70 C |
| L0 cold | 16.71 / 25.16 / 46.1 | 17.86 | 8.39 GB | 11 s | 70 C |

- The ring halves the seconds behind on the laptop (A, F0 9 s, L0 11 s, against R0 and B 17 s), and the rose step is
  only in R0 and B. The same as the 5090.
- No clear fps difference between parts (cold p50 15-19 ms in every arm; one order only, A cold started cooler).
- Memory: L0 peaks about 1.4 GB under A (8.39 vs 9.84 GB), about where B is (8.32). Part L's far look (more spans
  from the float rule, span AO) looks like it costs memory on an imported world. Not proven with one run per arm;
  worth a pair before READY, and a reason to keep L's parts measured on their own.
- Arrival steps on the laptop (rose / grass / badlands; Glitch finder): A cold +2.5 / -0.7 / +3.1, warm -2.2 / -1.0 /
  +2.8; R0 cold -10.2 / -0.9 / +3.5, warm -7.6 / -4.2 / +2.2; F0 cold +2.7 / -0.6 / +2.7, warm -1.5 / +1.1 / +1.4;
  L0 cold +4.8 / +0.5 / +3.8; B cold -12.4 / -0.8 / +2.6. The rose step is only in R0 and B: R removes it on both
  machines, F and L don't bring it back. Badlands +2 to +4 in every arm is the scene, not the handover.

### hox probe: the garden proven (tfallHXCxc, b13c0a975, shared run, 12-10)

The probe logged 12853 garden columns (x 26-154, z -114 to 14), each with all its saved runs and its stored column.
- **The red/pink pillars are terracotta caps.** For example (28, -47): red, pink and white terracotta at 119-125
  over air, grass at 105. Terracotta is natural by name (`natural`, badlands), so the stack was ground, and the
  ffl overhang rule kept a natural stack over air as ground. The column stood at 125 and its sides ran down to the
  neighbours as a pillar in the cap's colour. Same at (32, -25) green terracotta 133 over grass at 107, and the brown
  and light-gray caps at (40, -88).
- **The pale columns are end rods** (119-127 under froglights and leaves): a thin `Boxes` block drawn as a span.
  That's the thin-block rule's job (design above).
- **My c2c4a6a17 "land from the foot up" rule was wrong:** 2310 of the 12853 columns are natural ground over a buried
  concrete build (stone and tuff 82-102 over concrete 63-81), and their ground fell 20+ blocks. Taken out in 4bee36ce8.
- **Fix (67800cf95, rules 5):** a thin all-natural stack with no liquid in it floats over a trunk or a gap of 8+
  blocks, taking natural runs just under it while it stays thin. Run offline over the probe's runs against the a8292
  rule, it moves 276 columns, about 260 of them terracotta caps; the rest are a few moss blocks, two end-stone bits
  and three trunk-in-stone cases. A lake over a cave (water 62 over a 9-block cave) never floats. A 4-block crust over
  a buried room with a 6-block gap stays. ffl's overhang (2-block gap) stays.
- Other hox results (contended, shared with 3 games): G's 2 ms budget holds (worst 2.94 ms, uploads by column max
  3.1 ms against 5.2-8.9 in hoc). Under contention the budgeted upload path ("uploads (budget)", "prepare uploads")
  still takes 22-40 ms frames; to look at in an alone run.

### Thin-block rule, stage 1 built (c5acc196f, `core:far_thin`, on; 12-10)

Mesher only, client side; the cache key and the mesh-form tuple carry the key, so a change remakes far tiles.
- **Merged cells (`add_cells`):** a span whose block is a thin `Boxes` model (its non-flat boxes cover under half its
  footprint from above: panes, bars, fences, end rods, chains, walls' posts) draws its own boxes scaled into the cell,
  each at least one unit wide (`thin_span`: a pane's 2/16 is one block of a 4-block cell, four units of a 32-unit one),
  over the span's height, with its own face textures and the Cutout gain. No longer a whole cell, never dropped.
- **Level 0-1 (`model_boxes`):** past 6 boxes the 6 largest stay, not one box around them all: a connected fence or
  pane stays thin.
- Changed from the design above: stage 1 draws thin boxes opaque in their own colour, not a cell-wide face at a cover
  alpha. Same rule (thin cover, never solid, never nothing), no new blended path; the blended path is stage 2.

**Stage 2, next (see-through):** glass, stained glass and panes' see-through texels go to `SURFACE` in their own colour
at the texture's alpha (a non-sea branch in `fs_lod_surface`) instead of `far_glass_dark` darkening them opaque: the
rose window's grey disc. Built after the stage 1 look, so each is judged alone.

**Check (garden and rose window together, one run):** the garden's end-rod columns thin rods, not pale pillars; the
rose window's panes a thin wall, not solid cells; nothing gone (`core:far_thin` 0 vs 1 shots at the same spots).

### N1b: the mushroom tower's rim box (Glitch finder, MT_tower_arms.jpg, 12-10)

A (HOAac) draws the tower's cap rim as solid red walls down to the ground round the stone trunk. Every G/C arm (HGGac,
HCN0ac, HCCaw, HXCxc) draws the same walls faded, which is far data seen through the handover fade. B has none: it
never shows that far tile there. Since N0 (natural ground off) has the box too, it isn't natural ground's split.
- Ruled out: an unknown cube under the rim (Near LOD smooth's theory). The importer saves every section lo..hi, air
  included (`chunk_cubes`), and the runs file writes them all.
- Ruled out: the crown fill. Mushroom blocks aren't leaves (`merge::kinds`).
- The cap is `mc:red_mushroom_block`, not natural. With split on, a non-natural stack floats over known air however
  thick, so the rim should float. Not proven: what the far data holds for the rim columns. The tower (site z 96-111)
  is outside the hox probe square, which held only thin small mushrooms.
- Next: the thin run (hocol c5acc196f) probes 110 104 r64. Its probe lines name the path per rim column; no change
  before that.

**Merge note:** claude/far-float's bbc84178a registers the same probe keys (`core:lod_float_probe_x/_z/_r`) and its
own `float_probe`/`FLOAT_PROBE`. If far-float is merged with this branch, keep this branch's probe and drop bbc84178a's,
or the keys are registered twice.

### `core:lod_cube_fade_in` and part F (12-10)

Glitch finder's CF AB pair: near-ring pop-ins about 3x fewer with no ghosting (ring events 182→57, pop-ins 36→8, bright
flashes 83→1). How it fits F: the same fade, not another one. Part F makes every far path obey the column's fade byte
(the far tile fading out). Cube fade-in is the other half: cubes new to a column dither in as that fade's exact
complement, each on its own. Without it a fading column's cubes fade only all together, and a cube joining a column
already shown (a tower's upper cubes, a shoreline) pops whole. The two don't stack on one surface: one fade value,
two sides of it.
Folded (be138327a): `cube_fade_in()` is on with `core:ho_fades`, so `ho_fades=0` turns both off and the
old key still turns it on alone. It goes in the build after the BA confirm pair, since it changes arm C.

### farahead (`core:lod_pick_ahead`, 305d5b4da): owned here since 12-10

What it is: the far pick by distance measures each tile's level distance to the stretch the camera flies over before a
tile asked now is shown (velocity x (ask-to-made time + fade), at most 512 b), not to the camera. Tiles ahead are asked
finer earlier; tiles beside and behind keep their level; standing still, nothing changes.
How it fits: alongside part R, not inside it. R moves where the cubes end (`ring_share`, `lod_fade`, `ho_ring_in/_out`),
which is the cube-far boundary. farahead changes only which level a far tile gets (`select_by_distance`'s `distance`),
not the hide test (`near <= reach && far >= view.hide`), so R's ring is untouched. Its own part: P (pick).
It applies to this branch with one conflict, the ENGINE_CHANGES row.
Decision rule for its AB+BA (DH, after hoy):
- joins if the coarse-in-view count (`lod ahead` cone_kind=coarse, cone_ring) drops in both orders, with no new holes
  or F1-F3 flaps, frame time p50/p99 and memory equal or better, and uploads not worse;
- dropped if the coarse count doesn't move;
- held for a second pair if the coarse count drops but load, memory or hitches get worse. Pick ahead asks more fine
  tiles earlier, and could feed the hitch.
FA cold pair (allfa 305d5b4da, shared, both together, 12-10): in flight (speed ≥150, 17 `lod ahead` lines each),
cone_kind coarse 2 (FA1c, pick ahead on) vs 4 (FA0c); hole 8 vs 8 (cold); cone128_coarse 0 in both. Repeated frames
0 vs 2; ahead min 120 vs 136 b. The right direction, but one shared cold pair is too few lines to decide. The warm AB
(FA1a2/FA0a2) and BA (FA0b/FA1b) on FA1c's cache decide.
CF (now owned here, folded into F): Glitch finder's AB (lodall-hpj, warm): 182→57 events, 36→8 pop-ins, 83→1 bright
flashes, no ghosting; the GR ring's terraces hold. BA (CF1b/CF0b) after hoy confirms; then be138327a ships in the next
build.

### hoy (tfallHYCyc, hored 67800cf95, alone, cold, 12-10)

- **Clean run:** exit 0, 1 repeated frame. Ring-aware pop-in PASS (R min 87). Fast p50 2.88 ms, p99 4.97 ms, the best
  C so far (hoc C 5.0-6.0). G budget holds: ho column worst 2.10 ms, uploads by column max 2.1 ms. Upload memory 80 MB flat.
- **Hitch field:** the one slow frame in the capture, 31.1 ms at t 546.1, is "ui 23.9". Thread CPU 0.0 (GetThreadTimes
  counts in 15.6 ms ticks), 2842 page faults. The main thread was off the CPU for at least about 15 ms of it, waiting or
  preempted inside the UI step, not in LOD. The tick is too coarse for frames under about 30 ms;
  QueryThreadCycleTime would be exact.
- **The red-and-white walls at f1118-1130, lower left, are not the garden square.** On the way back (heading -z) the
  camera is near z 168 at f1130. Those caps are the N1b mushroom site (z about 70-130), the same rim walls as N1b. The
  garden square's 206 mushroom columns, by its probe, all hold thin caps (1-2-block `red_mushroom_block` spans, ground
  under them): no wall in the far data there. An offline run of the merge's span limit (8 a cell, smallest gap closed)
  over those columns makes no mushroom wall either. hoz probes the site itself (110 104).
FA cold pair, Glitch finder's scan: no gain from pick ahead. Events outside the stills (count/score):
- FA0c: ring 194/1918, near 45/222, mid 34/208, far 13/60.
- FA1c: ring 225/1896, near 39/224, mid 34/230, far 19/94.
FA1c also has a GR cluster at f268 that FA0c lacks, and its ahead.txt shows one waiting spot within 128 in the cone.
The fewer coarse-ahead lines (2 vs 4) don't show as fewer events. Leaning drop. The warm AB+BA decides; a drop
needs only that the coarse count doesn't move there.
hoy, Glitch finder's scan: the cleanest run so far, 113 events (B HCBac 263, hox 253). No near families, no horizon
bands. Arrival: rose +1.5, grass +1.0, badlands -0.8, so no step. Portal PASS.
**Garden: the terracotta pillars are gone (67800cf95 proven).** The middle shows grey glass, as B does. Leftovers at
f1118-1120: a thin pale-pink column, far left (end rods, for hoz's thin rule), and a faint rainbow strip low in the
centre (stained glass, stage 2). N1b's box is still there, faded (hoz's probe). N4 at f1071 is the same in B, so not a
glitch.
Laptop side note (Glitch finder, landrate pair tlLR0ac/tlLR1ac on lodall, not this branch): rose arrival -19.0 and
-17.9 against laptop B -12.4 and this branch's ho A +2.5. Landrate doesn't touch the arrival step; part R does.

### hoz (tfallHZCzc, hocol c5acc196f thin rule on, shared, cold, 12-10)

- Ring-aware PASS (R min 87). Fast p50 2.87 ms. p99 5.94 ms against hoy's 4.97, but hoz ran shared and hoy alone, so
  that isn't a timing pair. 0 slow frames in t 528-560. G worst frame 2.04 ms. Memory peak 8.52 GB vs 8.44 GB.
- **N1b probe missed the tower.** From the camera at f92 (x 90, z about -33, pitch -25, cap about 75 b below) the tower
  stands at about x 32, z 128, west of the square (x 46-174). A shared probe run at 40 125 is asked of DH. The caps
  that are in the square (for example 104-108, 97-100: cap at 114 over ground at 85) are floated right: thin spans, no
  wall in the data.
- **Found on the way: 67800cf95 also floats thin roofs over caves.** At (107, 97) the surface (grass 105 on dirt,
  deepslate and tuff from 98, 8 thick) stands over a 12-block cave, so the ground is the cave floor at 84 and the
  surface is a span. In hoz's square that's 883 columns with the ground under a natural run: about 570 terracotta, the
  rest stone, moss, grass and tuff. Open ground under the gap doesn't separate them: half the garden's caps stand over
  andesite paths. Not changed: the surface span keeps the same top face, and hoy (with this rule) is the cleanest run so
  far. What to watch in the scans: dropped far plants, or holes over thin cave roofs at coarse levels. If one shows,
  the fix belongs in the merge (a floated natural span stands for the ground in merged cells), not in another per-column
  threshold.
**hoz scan (Glitch finder): the thin rule makes no visible difference at the three spots, and adds nothing bad**
(103 events vs hoy 113, no new family, rose +1.5). Rose window still solid coloured cells (B: thin panes), the
garden's pale end-rod column the same, N1b's box the same.
Why (my miss, the levels weren't checked before building): at view 4096 the distance rule is unit 256, base 2.2
(`dist_rule`, `dist_level`). Level 0 runs to about 563 b, level 1 to about 1239 b, and merged cells (level 2+) start
past 1239 b, which is where stage 1 acts. All three spots are within about 300 b, in level-0 tiles that already draw
each block's real boxes (`add_structures`, `model_boxes`); the many-box change matters only past 6 boxes. So:
- Stage 1 stays (on). It is the far end of the rule (no pane or fence becomes a 16-64-block solid cell past 1.2 km),
  costs nothing measurable, and adds no events. It isn't the fix for these three spots.
- The rose window's solid cells at level 0 are see-through blocks drawn opaque, darkened to the room colour
  (`far_glass_dark`). That is stage 2, the see-through path, which is the next build. If they are panes rather than
  stained glass blocks, level 0 would already draw them thin; a probe on the window settles which.
- The pale end-rod column is likely right in shape (end rods are two boxes, under 6), but drawn opaque and pale
  where B shows the lit rod. A look item, not a thin one.

### Where the leftovers are (rays through the stored columns, 12-10)

From the frame poses (leg 1: x 90, y 200, facing +z, pitch -25; leg 2 facing -z; vertical FOV about 79° from the
horizon's place on screen, with the speed FOV effect) the pixels were traced to world columns:
- N1b's tower (f92): about x 15-34, z 83-121, cap at about y 120-130.
- The red-and-white walled caps at the left of the "garden" frames (f1118-1130, pixels x 480-690, y 590-700):
  about x -18..36, z 83-117, the **same site as N1b**, not the garden square (x 26-154, z -114..14). In B these caps
  have nothing under them.
- The thin pink lines (f1120 pixels about 600, 540): about x -2..25, z 59-102, the same site.
- So hoy's and hoz's probe squares (garden 90 -50, then 110 104) both missed it. The tall thin spans in the garden
  square are end rods, at (38-45, -64..-61), y 134-146, which B also shows as pale columns.
The site gets a probe at 15 100 r64 (DH), to name per column the tile level and path (ground, span, or neither).
The rose window's place is traced the same way next.

## Laptop slabs and sky hole, tlHCCac f1104-1116 (12-10, traced, nothing changed)

- **Where.** The clip starts at log 825.1 s, so f1104 is about 843.5 s. That is 6.6 s into leg 2, at 218 b/s.
- **The ring.** Part R's ring is 87 b there ("ho ring: 87 blocks (target 87)" from 838 s). The cube dither band is therefore 55-87 b.
- **The frame.** f1098 is clean. f1106 shows the bottom third of the screen as a white dither, with the sky seen through it. Above that, past the band, a flat dark-grey far slab stands over the cathedral.
- **Which pixels.** From y 200 at pitch -25, the bottom of the screen meets ground about 45-90 b away, flat. That is exactly the band and the hide disc (R − band = 55).
- **Not a mismatch between cubes and tiles.** Both sides use the same flat distance:
  - cubes: the per-cube skip in `world_render` and `cube_faded`;
  - far tiles: `cubes_have`, through the same `cube_faded`.
  The cube dither and the far-tile complement match per pixel. So a white pixel there has no far tile under it: none was drawn, or only a coarse one with no ground there.
- **Why the laptop and not the 5090.**
  - The laptop's `lod ahead` shows a far tile coarser than wanted at 248 b in the cone every second of leg 2 (`cone_kind=coarse cone_nearest=248`, 841-845 s). The 5090 run of the same tree (tfallHCCac, 546-551 s) shows nothing failing (`cone_kind=none`).
  - The near queues are alike on both (held 1000-1550), so cube meshing is not the difference.
  - The laptop's far tiles lag behind the flight. With part R the band from 87 to the old 248 is theirs to draw, so their lag shows as slabs and sky.
  - Without part R, cubes drew out to 248, and B is clean there.
- **The metric was blind there.** `lod ahead` split near and far at the fixed `view * 16 - 8` = 248, not at part R's ring. So the 87-248 band was checked only as columns of cubes, and a missing tile there counted as fine.
  - 7b58f7832 makes it split at part R's ring. That is a log-only change, built into the next hocol build with the two-disc probe.
- **Next.** A laptop run of that build should show `hole` or `coarse` in the band at f1104 if this is right. If it does, the fix belongs to part R: pull the ring in only as far as level-0 tiles are shown, the way the hide disc already stops at `covered_reach`. Not built until the run shows it.

## hoz2 server probe at the N1b site (12-10, tfallHZ2Czc, x -20..35 z 60-120)

- The stored far data at the site has 3416 columns; 740 hold a span 5 or more blocks tall.
  - Nearly all of those are leaf stacks.
  - The rest are 10-17-block `mc:end_rod` spans: 168 probe lines, at -18 86 (113-122), 48 113 (105-121), -12 65 (101-113) and more. These are the garden's lamp poles.
- `mc:end_rod` is a two-box model (`mc_set.rs`: a 2x15x2 rod on a 4x1x4 base). Level 0 and 1 draw a span by `model_boxes`, so there it is a thin rod.
  - Past about 1.2 km, cells merged before `core:far_thin` drew it as whole cells: a full pale column.
- No stone or terracotta wall spans stand in the stored data at the site.
- Which tile, level and path draws the pale column and the walled caps on screen is still to name. The client tile probe (`far probe tile`, in a72a92f10) at 15 100 r64 answers it in the next run.

## N1b named (12-10, hoz2 server probe at 15 100)

- **Columns 32-35, 95-105, and the tower's other cap columns.** The server's stored ground is 134-135, `mc:red_terracotta`, with no spans. The saved runs, from the top:
  - the cap, 134 (terracotta: natural by name);
  - 7 blocks of air, then `red_mushroom_block` 126 (not natural);
  - stems 122 and 118 (trunk);
  - spruce planks 108 and 98;
  - stone 97, then light grey concrete 72-96;
  - moss 65-71.
  It is a concrete tower with a mushroom cap built on top.
- **Path.** `float_ground`, rule 5: a thin all-natural stack floats only over a trunk, or over `NATURAL_GAP` (8) blocks or more. Under the cap are 7 air blocks, then a block that is not natural and not a trunk. So the cap stays the ground.
- **What draws.** The far tile draws the column solid from the land to 134 in the cap's colour. That is Glitch finder's see-through red-brown box, as wide as the cap and running from the rim to the ground. It is see-through because it sits in the cubes' fade band at f84-100. B shows the grey tower.
- **Not a level or draw-path problem.** It is the stored ground.
- **The rule's gap of 8 was set for natural over natural.**
  - A smaller gap means an overhang: grass over dirt.
  - A crust over a buried room should also stay ground.
  - Here the run under the gap is a build.
- **Candidate (stage 2, own key, not built until agreed).** A thin natural stack over known air whose next run below is neither natural nor a liquid floats whatever the gap. The ground is then found under it: here stone 97 on the concrete. The buried-room crust from hox must still hold, so check whether that room's floor run is natural before choosing.

- **12-10, laptop warm (tlHCCaw, same build), M1 f1096-1116 clean.** The slabs and sky hole show only in the cold run, where far tiles are still loading. That fits the cause: part R's band has no far tile drawn yet. The ring-fix pair (`core:ho_ring_shown` 0/1, cold) is next on the laptop.

## Cube fade-in confirmed in both orders (12-10, CF1b2 vs CF0b, warm, Glitch finder's ring metric)

| | events | score | big | POP-IN | BRIGHT |
|---|---|---|---|---|---|
| CF0b (fade 0) | 169 | 1310 | 6 | 41 | 55 |
| CF1b2 (fade 1) | 57 | 366 | 0 | 7 | 0 |

- The AB order agreed: CF0a 182/1485/9 big against CF1a 57/590/2.
- Capture was clean: 0 and 12 repeated frames. No new event type, no ghosting.
- Cube fade-in (be138327a, folded into part F) stays on. It is in both current builds (hocol a72a92f10, hored 1e0a9ddbb).
- **Farahead:** the AB rerun cannot judge it (lost frames: FA1a2 286 repeated, FA0a2 122, both gappy). It waits on FA1b (clean) against FA0b3. Until then, the cold pair's "no gain from `core:lod_pick_ahead` 1" stands.

## Farahead dropped (12-10, FA1b vs FA0b3, warm, both run alone, 0 repeated frames)

| | events | ring events | ring score | big | BRIGHT |
|---|---|---|---|---|---|
| FA0b3 (`core:lod_pick_ahead` 0) | 215 | 98 | 578 | 2 | 26 |
| FA1b (`core:lod_pick_ahead` 1) | 283 | 149 | 908 | 1 | 56 |

- Arrival is the same in both: the rose step stands (-14.1 vs -15.3).
- With the cold pair (ring 225 vs 194), the far-band difference flips with the run order: noise. (Near the camera pick_ahead 1 read a little worse, 271 vs 163, but FA1b was warm and FA0b3 cold, so that part is confounded and dropped.)
- By the rule set before the runs (join only if it beats 0 in both orders), farahead (305d5b4da) is dropped. It was never merged into this branch, so nothing is removed.
- FA1a2 and FA0a2 lost frames and are left out.

## The two-disc probe names the rose and the end rods (12-10, tfallHQCqc, hocol a72a92f10, cold, shared)

Leg 1 starts at 532.16 s (capture 531.12), so the rose arrival at f120-146 is 533.1-533.6 s, with the camera about 217 b from the rose. The garden at f1118 is about 549.8 s, about 190 b out.

- **(a) A rose-window cell.**
  - The glass is stored as full stained-glass blocks: spans 152-167 at x 200-240, z 267-310, red, yellow, orange, magenta, blue, white (server probe column 203 267 and its neighbours).
  - Level-0 tiles 6 8, 6 9 and 7 9 hold these spans. They were made at 527.98-528.18 s, before the camera arrived; coarser tiles of the same place were made at 526.9-527.2 s.
  - So the arrival shows level 0, drawn by `add_structures`. That path has no see-through layer: a translucent block is drawn as opaque far faces in its texture's colour. B's cubes draw the same blocks as tinted glass over the dark inside.
  - Stage 2 belongs there: far translucent spans drawn through the surface path, not in the opaque record. Not a level or handover matter.
- **(b) The end rods (the garden's thin pink line).**
  - Level-0 tiles 0 1, -1 1, -1 2, 0 2, 1 2 and 2 2 hold `mc:end_rod` spans 5-17 tall (for example -16 62 104-117, -25 84 112-122). They were made at 527.1-527.2 s, long before the garden came into view.
  - Level 0 draws them by `model_boxes`: the rod's own 2x15x2 box and its base. That is a thin pole, as the cubes have.
  - So there is no full pale column at level 0. The line Glitch finder sees is the rods themselves. Whether it differs from B is their colour (the far face colour of the rod's laid-out texture) or the cubes' light. Not built until a crop against B shows a difference.
- **The ring check's "FAIL" in this run comes from the metric, not a regression.**
  - From 7b58f7832, `lod ahead` checks from part R's ring (87 b at speed), not 248. So hoq is the first run where the band from 87 to 248 b is checked at all.
  - It shows far tiles in that band coarser than wanted for 5 s at the ring's edge (87-104 b), on the 5090 too, cold. The median "ahead" of 480 (hoz2 3344) is the same change.
  - This is what `core:ho_ring_shown` targets; the laptop pair tests it.

## N1b, second look: the striped cap; rules 5 and 6 folded into one (12-10)

- **The first naming was wrong about the tower.** HK1c (`core:far_cap_float` 1, rule 6) lowered the concrete tower's cap at x 26-38: its ground went from 128-135 to 97. Glitch finder still sees the box at f84-92.
  - In HK1c f88 (camera facing +z, so right is -x), the box is the striped red, white and pink mushroom right of centre, columns -5..3 x 91-100.
  - Its stored ground stays 121-134. The cap is 11 blocks of terracotta with a one-block notch, on a stem (a trunk) ringed with terracotta, over moss and grass at 106-107.
  - Rule 5 does not float it: it is thicker than `FLOAT_MAX` and the stem's top is 2 blocks below. Rule 6 does not either: also too thick, and the run under it is natural (terracotta).
- **The Manager's question answered: one rule replaces 5 and 6.** Both were exceptions to "terracotta is natural by name".
  - Rule 7 (b27e00c7b, same key): only soil or rock (`natural` and not `named_natural`) makes a stack land. Terracotta, sandstone or an ore on its own floats over known air as a build does, at any thickness, the way builds already did.
  - Touching soil or rock (a badlands slope), terracotta is land as before. Its top stays the ground, since it is still `natural` for "a stack whose top isn't natural".
  - Soil-only stacks keep rule 5's overhang test, so a crust over a buried room stays.
- **Offline replay of the new rule over the probes' saved runs:**
  - It changes 261 columns in hox and 1106 in hoz2/HK1c. All of them move down, and all start at a terracotta (or froglight or wool) top over air.
  - The striped cap's columns go from 128-134 to 106-107.
  - A terracotta cap over a mushroom block at 41 -89 goes from 89 to the grass at 74.
  - Tests are added for the striped cap, a badlands slope and the buried room. They compile; not run.
- **Next.** Run 6 goes on hocol at b27e00c7b, and Glitch finder checks N1b in its frames. The ring pair stays on hored 1e0a9ddbb.
- **hoq on screen (Glitch finder).** The 5 s of coarse at 87-104 b (t 534-540, about f173-593) do not show. hoq has 28 events against hoz2's 33 in those frames, and the full-frame sheet matches frame for frame. The ring metric matches over the whole run: hoq 55/455/3 big, hoz2 56/462/2, hoy 57/575/3.
  - On the 5090, a far tile one level coarser in the band reads like the finer one. The laptop's slabs and sky came from tiles missing or much coarser.
  - The RS pair on the 5090 therefore weighs mainly what `ho_ring_shown` costs: a bigger ring and frame time.
- **hcap verdict (Glitch finder, HK1c rule 6 against HK0c, cold, shared).** Rule 6 makes nothing worse:
  - events 103 against 108; ring metric 53/519/2 big against 66/616/3; arrival the same, with no step.
  - It adds no event type. Its only change is the concrete tower's stored ground.
  - The N1b box is in both arms: it is the striped cap, which rule 7 (b27e00c7b) is for. Run 6 on hocol b27e00c7b is its first look on screen.

## Ring floor on the 5090 (12-10, RS0c vs RS1c, hored 1e0a9ddbb, cold, alone, Run 6's setup)

| | visible s | ahead min / median | fast p50 / p99 / max (ms) | slow-leg max | memory |
|---|---|---|---|---|---|
| RS0c `ho_ring_shown` 0 | 0 | 512 coarse / 4096 | 2.95 / 5.16 / 17.0 | 69.3 | 8.27 GB |
| RS1c `ho_ring_shown` 1 | 0 | none / 4096 | 2.91 / 5.52 / 16.7 | 56.5 | 9.12 GB |

- The ring moves the same in both: 87 b at speed. The floor acted once, as the camera slowed (151 at 528.5 s); otherwise it reads 0.
- On the 5090 the far tiles keep up, so the floor costs nothing measurable. The memory gap comes with the same ring, so I read it as spread.
- Run 6 takes `ho_ring_shown` 1, the guard for slower machines. The laptop pair (tlRF0ac/1ac) decides it for Medium.
- **Glitch finder on RS: the same picture.** Events 89 against 105; ring metric 43/367/1 big against 62/541/4; HK1c, the same setup without the key, 53/519/2. No step at arrival, no new artefact.
  - RS1c's extra ring swaps cannot come from the floor. Its only non-zero floor is at 528.5 s, before the capture starts (about 531 s). In the film both arms ran the same ring, so the difference is cold spread.
  - That includes the s110 cap swap at f144-147: the cap is drawn the same by f146.

## Laptop ring floor pair (12-10, tlRF0ac vs tlRF1ac, hocol a72a92f10, cold, laptop)

| | arm 0 (`ho_ring_shown` 0) | arm 1 (`ho_ring_shown` 1) | A (tlHOAac) |
|---|---|---|---|
| fast p50 / p99 / max | 17.25 / 25.95 / 53.2 | 20.12 / 26.25 / 52.0 | 15.35 / 25.55 / 58.4 |
| s below ring+margin | 3 (coarse) | 17 (coarse 13, far 4) | 9 |
| start temperature | 58 C | 69 C | |

- **Arm 0 confirms the cause.** At the slab moment (840-842 s), with the ring at 87, `lod ahead` shows the nearest failing point coarse right at the ring's edge (87 b), with no holes. Before 7b58f7832 this sat unseen.
- **Arm 1's ring never moved off 248.** The floor takes every wanted level-0 tile within reach not shown yet, in any direction, and on the laptop one is always missing. So arm 1 ran as part R off: cubes to 248, and the lag shows as cubes instead (far 4 s, coarse at 248). The "ho ring" line prints only on a move, hence the single line.
- Its p50 also ran hot (69 C against 58 C), worth 3-4 ms by the laptop rule. Not read as cost.
- **On the 5090 (RS pair)** the floor acted once, so there it costs nothing. On the laptop it turns part R off.
- **Glitch finder's M1 scan decides what comes next:** whether "off on slow hardware" is the right trade, or the floor should count only the band ahead, in view.

## Run 6 cold: N1b fixed (12-10, R6c, hocol b27e00c7b, `ho_column` 1 + `ho_ring_shown` 1, alone)

- **N1b f84-106:** grey stone trunk under the cap, as in B. No red-brown box in any frame. HK0c and HK1c both still had it at f84-92. Rule 7 (only soil or rock makes land) fixes N1b.
- **t 532,** the ring check's one coarse second (87 b): f176-236 match HK1c on screen, with no coarse cubes and no holes. Invisible, like hoq's 5 s.
- **Fast frames:** 2.79 / 5.87 / 24.2 ms, alone; 0 slow frames in the 20x leg; memory 8.79 GB.
- **Glitch finder's full scan (12-10): the cleanest cold run so far.** 105 events, no new family. Ring metric 62 / 527 / 2 big (HK1c 53/519/2, RS1c 62/541/4); near band 33/167, mid 4/16, far 2/8. Arrival rose/grass/badlands +1.3/+0.7/-0.8: no step, 0 repeated frames. N1b as B. The biggest are known families: D1 swap s95 f146 (RS1c's f144 cap), N2 swap s74 f201, the N4 fast pan f1070-1082. Table `images/glitch/2026-12-09/compare_R6.tsv`.
- **Run 6 warm (tfallR6w, alone, the same build and cache):** exit 0, 0 frames dropped. The ring check found 2 s at t 530-531, both coarse at 87-90 b, the ring's edge (R6c: 1 s at t 532). Ahead min 504 (coarse), median 4096. Fast frames 2.97 / 6.34 / 38.6 ms (R6c 2.79 / 5.87 / 24.2); the 38.6 ms max is one spike, to read in the scan. **Glitch finder's R6w scan: as clean as R6c or cleaner.** 106 events; ring metric 56 / 441 / 3 big (R6c 62/527/2); near band 43/268, mid 3/10, far none. Arrival +1.6 / -0.8 / -0.7, so no step; 2 repeated frames. t 530-532 (f155-275) matches R6c frame for frame, with no coarse tiles or holes on screen: I opened `images/glitch/2026-12-09/R6w_t530.jpg` full size and the rows match. Only a small N2 (s5) is left; R6c's D1 cap swap and M1 are gone warm. **Run 6 is done on the 5090: clean cold and warm.**
- **Ronald's jungle flag (R6 f504-522), not the handover:** the far jungle band's trunk stripes are the same in B (HCBac f512), where DH (pack off) draws closed flat green. It is far-tile canopy thinning, passed to Far tree cover (sheet `images/glitch/2026-12-10/R6_jungle_B_DH_crop.jpg`).

## Laptop pass lines at 10x (12-10, Ronald via the Manager: laptop flights 10x max, Medium judged at 10x)

- **Where the ring sits at 10x.** 20x flies at 218 b/s (log, f1104), so 10x is about 109 b/s. Part R's target is full reach at 10 b/s or less, down to 0.35 × reach at 100 b/s or more. 109 b/s is past 100, so the target stays **87 b**, the same as 20x. The ring sits wider only where the smoothed speed dips under 100 (at 90 b/s, 104 b), or where the narrowed floor holds it out for a level-0 tile ahead that is not shown yet. So the lines below keep 87 + band as the margin. The floor's widening is a line of its own, not a looser margin.
- **The narrowed-floor laptop pair (`ho_ring_shown` 0 / 1, 10x both arms, cold) passes when:**
  1. **Floor not pinning:** the ring is wider than 120 b for no more than 10% of the fast-leg seconds in arm 1. The ring is read from the `ho ring` lines, which now log every floor move. Arm 1 of tlRF pinned at 248 for 100%.
  2. **Keeping up:** at most 2 fast-leg seconds below ring+margin in either arm, none of them `hole` (`lod ahead`). The 20x arms had 3 / 17, and A had 9. At half the speed the laptop should keep up, and a miss is coarse at the band, as on the 5090.
  3. **No stand-in artefacts on screen:** no floating slab, black underside or sky hole at any frame, and no coarse pole field in mid-view (RF0's garden and jungle island, below). Glitch finder's M1, N5 and N1b scan on both arms against B. No arrival step above 5 luma at the rose, grass or badlands boxes.
  4. **Frames:** fast p50 at most 16.7 ms (60 fps, Medium's bar) and p99 at most 33 ms in both arms, each arm started at 70 C or cooler, with its start temperature logged.
  5. **Arm 1 against arm 0:** p50 within 1 ms, and arm 1 no worse on 2 and 3. Then the floor ships on. If arm 1 only adds ring width, the floor stays off on the laptop and the 87 b ring holds.

## Laptop ring-fix pair on screen (12-10, Glitch finder, tlRF0ac / tlRF1ac against B tlHOBac, cold 20x)

- **Arm 1 (floor all round, ring pinned at 248) is the same as B frame for frame at M1 (f1096-1124).** No ghost slabs, no sky hole, no white dither, no holes. Events in f1090-1135: 44 / 412 (tlHCCac 35 / 1613).
- **Arm 0 (ring 87) has no slabs or sky hole either. But the whole garden approach, f1096-1124, is a field of grey poles and coarse columns.** I opened `images/glitch/2026-12-10/lap_ho/lapRF_M1_zoom.jpg` full size: the mid-view is coarse merged cells, with tree trunks and no crowns, where B and arm 1 show the garden's real trees and mushrooms. It is the same at N5 (f1042-1063): the jungle island is one swap of s742. Events in f1090-1135: 64 / 685.
- **So on the laptop at 20x the ring at 87 is visible, not hidden at the band.** Its coarse stand-ins fill the view where the level-0 tiles are late. That is the case the floor is for. The narrowed floor (eff7d4e39) holds the ring out only for level-0 tiles not shown yet ahead, so it should keep arm 1's picture without pinning at 248 elsewhere. Pass line 3 now names the pole field.
- Whole run: arm 0 254 events / 5328, arm 1 252 / 3580. Arrival steps are under 5 luma in both. Both clips miss frames (193 / 256 repeats, the M1 window among them), so the counts are rough. The sheets are clear.

## Far cells over the sea: one root for two faults (12-10, for Horizon gap; 577f7cb9d, off until tested)

- **The faults.** (1) Far plants at seed 1's bay stand on L2 ground at y 67-84 where the finer tiles draw water (ftc60). (2) The laptop's flat coarse strips on the horizon, f860-900 cold: whether water is under them is still to check.
- **The root, in the code.** `core:lod_prefilter` (on, level 2 up, `terrain.wgsl` `lod`) takes a cell's ground as the highest of its middle column and four corners, with no regard for water. One dry corner at a shore lifts a cell whose middle is under the sea above sea level. So the `over` word puts no water there, and the cell's plants stand on that ground. The finer tiles sample the middle alone and draw water.
- **The fix, `core:lod_prefilter_wet`:** a wet middle keeps its own ground; dry cells still take the highest of five. It is in the far cache key.
- **The probe, `core:lod_wet_log`:** the sample's fourth word's top bit marks every cell a corner lifts to the sea or over, under either rule; soil depth is now 15 bits. Each tile made at level 2 or up logs "far wet L.. kx kz: n cells ... (kept wet | drawn dry)", and summed along a route that is the count of disagreements. In an imported world, saved columns override where they exist.
- **Checked:** maccheck ok. Horizon gap ran the existing naga checker on `terrain.wgsl` at 577f7cb9d: ok, erode on and off.
- **Tests (routed by the Manager):** the bay stills at near_d2 with the key 0/1, and a laptop cold 10x flight with the probe, to see whether the strips' cells are counted.

## Correction: the 5090's "warm" arms since 12-09 15:07 ran cold (12-10, DH scorecard)

On DH's runner, `weft_run.sh`'s per-arm clear deleted `<tree>\run\cache` because the chains did not set `KEEP_FAR_CACHE=1`. So HOAaw/bw, HOB*, HOF0, HOL0, HOR0, HGA, HGG, HCB, HCC and R6w ran on a cleared far cache. `far_cache.txt` says "cache-cleared" for each, and the hit rate was 5% (R6w 751 / 13999; PKw had 92% before the rule).

- **Where this report says "warm" for those 5090 arms, read "a second cold run".** Each A/B pair compared cold with cold, so the verdicts stand as cold verdicts. "Run 6 clean cold and warm" is two clean cold runs; a real warm R6w is with the Manager.
- **The arms in runB dirs did keep their copies and were warm:** CF0b, CF1a, FA0a2, FA1b, FW2w. So these pairs were warm against cold:
  - **CF (cube fade-in) stands, more strongly.** CF1b2 (fade 1, cold) beat CF0b (fade 0, warm): 57/366/0 big against 169/1310/6, though the cold arm had the harder start. The AB order (CF1a warm against CF0a cold) is the confounded one, so the BA order carries the verdict.
  - **FA (farahead) stays dropped, more strongly.** FA1b (pick_ahead 1, warm) was still worse than FA0b3 (0, cold): ring 149/908 against 98/578.
- **The laptop's warm arms were warm** (Near LOD smooth: `lap_run_ho.sh` clears only for cold runs). tlHOAaw, tlHOR0aw and tlHCCaw each kept 2509 cache files (about 563 MB), and served 93-94% of the far tiles shown in the 20x leg from the cache. The cold arms served 16-21%, filled during the wait before the flight. So "laptop warm M1 clean" (tlHCCaw) stands.

## Pack race: which verdicts hold (12-10, Far bookkeeping's table, notes `pack-race-1210-runs.md`)

In about half the 5090 runs mcvanilla loaded after the far terrain was described (LATE). That arm's far cover and forest colours stayed ours all run, while the cubes were MC, and its terrain signature differed, so a warm run of one exe could miss the other's cache. runB arms (NONE) had no MC pack at all, near or far. Block textures (the rose's glass, stone, terracotta) are not in the race; the far cover and canopy colours are.

| Verdict | Arms | Depends on far colour or cache key? | Holds? |
|---|---|---|---|
| hox: garden pillars are terracotta caps, end rods | HXCxc (LATE) | No: server probe lines, stored columns | Yes |
| hoy: pillars gone (67800cf95), arrival no step, timing | HYCyc (LATE) vs B | Geometry and block textures; frame times | Yes. Its "113 events against B's 263" had the LATE arm as the low one, so if anything it is understated |
| hoz: thin rule no change at 3 spots | HZCzc (early) | Geometry, explained by the level distances in the code | Yes |
| hoz2: N1b named, end rods' spans | HZ2Czc (LATE) | No: server probe | Yes |
| HK: N1b box persists with `ho_column` 1 | HK0c early / HK1c LATE | Geometry (the box's shape and place) | Yes. Using HK1c's ring metric as a baseline is colour-confounded: informative only |
| RS: the ring floor costs nothing on the 5090 | RS0c LATE / RS1c early | No: the `ho ring` lines show the floor acted once, before the capture; frame times | Yes. The ring-metric counts beside it are informative only |
| Run 6: N1b fixed, no arrival step, clean | R6c LATE / R6w early | N1b is geometry; arrival boxes are block textures | Yes. R6w was cold anyway (runner clear) |
| CF: cube fade-in on | CF1b2 LATE / CF0b NONE (BA); CF0a LATE / CF1a NONE (AB) | Pop-in and bright counts see colour | Yes, from BA: the fade-1 arm had the mismatched colours and the cold cache and still won 57/366/0 against 169/1310/6. AB is confounded (fade 1 had the matched colours) |
| FA: farahead dropped | FA1b NONE / FA0b3 LATE; cold FA1c early / FA0c NONE | Ring counts see colour | Yes: FA1b had the matched textures and the warm cache and was still worse. Never merged, so nothing to undo |
| glass stills | glass_* | All one signature | Unaffected |

**Reruns needed for verdicts: none.** The one open item is a real warm Run 6, which needs the pack race and the runner's cache clear both fixed. That is the Manager's R6c2/R6w2.

**The fix is taken:** `core:lod_pack_reload` (a35b10f10, LOD all-in's claude/packreload) is cherry-picked alone as 5af90effe. lodall's other commits are not taken, so the redesign arms stay comparable. Every build from now on has it on.
- **Wet pair (12-10, tree wet 577f7cb9d, seed 1 near_d2, DH):** the rule acts. w0 logs 1188 tiles with 55921 cells drawn dry, w1 logs 1302 with 60195 kept wet, and near_d2 differs by 0.29% of pixels, in the shallow bands' shade. **But the bay clump at (1302,-4124) is the same in both** (I opened `wetsheet/near_d2_clump_zoom.png` full size). So the clump is not a prefilter cell. It is about 444 b from near_d2, in the level-0 range, so its water is drawn by a fine tile, while its plant record is L2's. Next: the client tile probe at 1302 -4124 r8 names each level's ground there. The key stays off until the laptop strips' water check.

## Stage 2 glass stills: see-through changes nothing visible; the rose's far data is colour bars (12-10, tree glass 5eea953c0, DH)

- **Arms:** v16 s0 (cubes, teleport), v8 s0 and v8 s1 (fly-in, both at the same spots, 2.5-4 b short of v16's and 1.6-3.2 b lower). mcvanilla loaded before the terrain signature in all three, with the same signature 02e33b36.
- **far_glass_see 0 against 1:** 0.032% of pixels near and 0.030% far. In `glasssheet/rose_near_zoom.png`, opened full size, s1's fill behind the bars is a shade paler and greyer than s0's. That is all.
- **What the far tile draws is not a window.** v16 shows the round rose with its coloured panes and stone tracery. Both v8 arms show a dark arch filled with vertical bars of one colour each. The two-disc probe had already shown it (tfallHQCqc): the rose's columns hold "spans 152-167", each a single stained-glass colour.
- **Why, from the code (`lod_tops.rs`).** A cube column keeps its highest `MAX_RUNS` (6) runs of one block, and a stored column is cut to `MAX_SPANS` (8) by `fit_spans`. That joins the neighbours with the smallest gap and keeps the taller one's block. A column through the rose crosses the cathedral's roof, walls and the window's alternating panes and tracery: more than 8 runs, all touching. So the window's runs join first, gap 0, into one span in the commonest colour: a bar. Stage 2 draws that bar see-through over the dark inside, which reads almost the same as `far_glass_dark` drawing it opaque and dimmed.
- **So stage 2 is not the fix for the rose.** It stays off; the film pair (glass_film0/1, alone, cold) is the last word. The rose needs its pattern kept in the far data. Options, each behind its own key and measured for memory:
  1. `fit_spans` joins same-block neighbours first and keeps a run of another block apart, joining across a different-block boundary only when nothing else is left. The panes and tracery still won't all fit in 8.
  2. A larger span budget at level 0 only (16 or 24 spans a column). Level 0 is the ring near the camera, about 563 b wide, so the cost is bounded; measure the far index and tile memory.
  3. A window as a far face: a vertical run of see-through blocks wider than one column, stored as one face with its own small texture. That is new far data, the biggest step.
  Option 2 is the cheapest real test: one constant, the probe shows whether the rose's columns fit, and a still pair shows the picture.

## The rose span budget: batch set up (12-10, e4c9feae2, branch lodred-span; Manager: stage 2 dropped, the glass film cancelled)

- **Keys** (`lod_tops.rs`; all as before by default):
  - `core:far_max_spans` (8-32): the spans a stored column keeps. It is in the far index key, so the index is rebuilt.
  - `core:far_span_join_same`: `fit_spans` joins neighbours of one block first.
  - `core:far_max_runs` (6-32): the runs a cube column keeps. They are written with the world's cubes at import or save, so the key is set at import and kept for that world. `known` reads a cube column holding exactly this many runs as cut.
- **Not level 0 only.** Spans are stored per column for every level; level 2 and up merge to their own 8 a cell anyway. So the budget's cost is in the stored index and in level-0/1 drawing of dense columns. The batch measures both.
- **Arms** (DH, one batch, n6_see_fly at view 8, probe discs at the rose 210 285 r32 and the garden 90 -50 r24):
  - sp8: 8 spans (today)
  - sp16 and sp24: 16 and 24 spans
  - sp8s and sp16s: 8 and 16 spans, joining one block's neighbours first
- **Each arm reports:** the probe's span count at the rose and the garden, rose stills, index build time and size, peak and tile memory, and far mesh µs a tile.
- **Pick rule (Manager):** the smallest budget that draws the rose round, if its memory and time cost is within a few percent. Otherwise the trade-off goes to the Manager.
- **If the rose's cube runs already stop at 6 in the probe,** no span budget can bring the panes back. Then a re-import arm with `far_max_runs` 16 follows.

## prefilter_wet against real chunks, and the shore variants (12-10, Horizon gap; 4d41a2635, branch lodred-wet3)

- **Against real chunks** (Horizon gap, w0 | w1 | v24 real, `wetsheet/shore_*_w0_w1_v24.png`):
  - The left bay's islands and spits: w1 is slimmer and closer to the real chunks.
  - The right channel: equal.
  - The far shore: w1 draws an inland stream the real chunks have too.
- **One regression in w1:** at about (1102..1135, -4527..-4504), L2 tiles 8 -36 and 8 -35, the beach strip is gone. The kept-wet cells drop to their deep middle, and the dry cell behind shows its wall down to the water in its filler, which is stone on a bare shore: grey squares with a dark foot. The real beach is thinner than one L2 cell.
- **`core:lod_wet_shore`** (with `prefilter_wet`, in the far cache key):
  - 1: a kept-wet cell that a shore corner reaches lies a block under the sea, not at its middle's depth. That gives a shallow bed with the rule's beach top (`terrain.wgsl`, job bit 2).
  - 2: a dry cell's wall down to a wet neighbour is drawn in its top block, not its filler (`mesh`, L2+).
  - naga check ok (erode true/false); maccheck ok.
- **Batch (DH, pack off, one batch):** w0, w1, w1 + shore 1, w1 + shore 2, and a v32 real-chunk reference, at the left bay edge and the far shore. The probe discs at the clump (1302 -4124 r8) and the far shore (1119 -4515 r24) are on every arm. **Pick (Manager):** the arm closest to the reference at both spots; if none beats w0 everywhere, `prefilter_wet` stays off.
- **The clump:** it is L2 far-plant records (ftc57/58). The per-level probe lines in this batch name its ground.
- **Laptop strips:** Horizon gap's level log puts L6-L7 stand-ins beyond 2048 b where the rule wants L2-L3, so not a wet case; to confirm.

## Run 6 rerun, real warm (12-10, tfallR6c2 / tfallR6w2, hocol b27e00c7b, alone, DH)

- **Valid pair.** Neither run hit the pack race (the same signature, a144c965), and the warm run took 93% of its far tiles from the cache. So the fallback on 00bbe7d84 did not run. Ronald's two Run 6 clips are recut from this pair.
- **Cold:** 0 s visible, ahead min 512 at t 539. Fast frames 2.86 / 5.19 / 20.0 ms.
- **Warm:** 1 s visible, one coarse spot at 87 b, the ring's edge, at t 528 and 218 b/s, in the leg's first second. The server sent everything it was asked for, and no reader dropped any. Fast frames 2.85 / 4.09 / 21.2 ms. The spot is like R6c's t 532 and R6w's t 530-531, which were the same on screen as the clean frames. Glitch finder's scan of t 528 decides whether it shows.
- **Glitch finder's scan: warm ≈ cold, both clean, the reference pair from now on.**
  - Ring metric: R6c2 50/534/3, R6w2 60/506/3 (R6c 62/527/2).
  - Near band: 25/168 and 36/161. Far band: 1/2 and none.
  - Arrival: +1.3/-0.8/-0.7 and +1.6/+0.7/-0.8, so no step; 0 repeats.
  - Families: only N2's swap at f189 and a small M1; nothing new.
  - **t 528 (f470) is not on screen.** I opened `R6w2_t528.jpg` full size: the cold and warm rows at f60-530 are the same land, with no coarse tiles.
  - N1b as B (`R62_N1b.jpg`).
  - **Run 6 is done on the 5090, cold and warm.**

## The rose span batch (12-10, lodred-span e4c9feae2 on tree glass, shared, cold, pack off, view 8, DH)

- **Picture** (`spansheet/rose_n_a.png`, opened full size, sp8 | sp16 | sp24 | sp8s | sp16s):
  - sp8 (today): the rose has few panes and dark gaps.
  - **sp16: a round rose of coloured panes in its arch, as the cubes.**
  - sp24: the same as sp16.
  - **sp8s: dark vertical streaks** down the rose and arch, and dark-green column walls in the trees far off (`rose_f_a`).
  - sp16s: like sp16.
- **Why same-block-first streaks.** It joins the two nearest runs of one block, however far apart they are, so it swallows everything between them: a stone run 20 blocks under another stone run becomes one stone wall through the window and the trees. It is dropped. Joining by gap alone, which only closes touching or near runs, is right.
- **Probe fit at the rose disc** (3209 L0 columns, the whole cathedral front):
  - sp8: 1659 columns at the cap of 8.
  - sp16: 409 at its cap.
  - sp24: 56 at its cap.
  - At 16 a window column keeps each pane: 153-159 as orange, pink, red, pink, light blue and blue, one run each. At 8 the same column held one orange span 153-159.
  - The cube runs (6 a cube) do not cut the panes: 44 L0 lines show the glass at sp16 and at sp24 alike. One block at a cube's foot (y 160) drops in busy cubes, which is not seen. **No re-import is needed.**
- **Cost:**
  - **Save:** the lod dir is 5281 MB at 8 and 5292 at 16 and 24 (+0.2%).
  - **Held spans:** 16.23 M (about 454 MB) at 16, 16.22 M at 24. sp8 logged no memory line before it ended, so 8 against 16 is still missing.
  - **Rebuild and mesh time:** taken on a shared 5090 that got quieter as the batch went (rebuild 514 → 177 s, mesh 3929 / 6209 / 3970 / 3054 / 2970 µs a tile), so they read as noise and decide nothing.
- **Pick by the Manager's rule: `core:far_max_spans` 16**, if a quiet pair confirms its cost is within a few percent. That pair is sp8 against sp16, alone, AB and BA, reading the `lod memory` line and `far mesh time`. Until then the default stays 8.

## The s1_450 olive hill: a look win for `ho_column` + `ho_ring_shown` (12-10, LOD all-in's sheet)

**Correction (12-10, LOD all-in's R7 stills):** not `ho_ring_shown`. The hill is crisp in every redesign build, R7c1n (`ring_shown` 0) included: crop RMSE against BWcube 0.031-0.032, against plain lodall PR1's 0.038. The piece is in what all redesign builds share. The OB split (DH, hored, s1_450_n: OB0 control, OBc `ho_column=0`, OBr `ho_ring=1`, OBl `ho_look=0`, OBf `ho_fades=0`) names it.

Sheet: `images/act-cost/2026-12-10/prssheet/olive_refs_bowl.png` (tfall s1_450_n, six runs).
- **Plain lodall runs** (HCBac, IKb2, FWG0, FWG2, PR1): the hill above and left of the forest is a muted, blurred olive patch with a round edge. These runs agree with each other within 0.004 bowl RMSE.
- **R6w** (hocol b27e00c7b, `ho_column` 1 + `ho_ring_shown` 1): the same hill is crisp, terraced and bright green, about 0.016 from the others.
- **Not from:** farwalls-grass (FWG0 = FWG2) or packreload (PR1).
- **My read:** the round edge is the coarse ring that the narrowed floor stops drawing. Without `ho_ring_shown`, a coarse tile stands in over the hill until the finer level arrives, and at s1 it is still standing.
- **Still open:** DH's BWd late shot will show whether lodall's patch sharpens with time (a wait) or stays (the ring is kept). Either way, the two keys are where it is fixed.

## TK cone failures, warm: the server's column readers, not the cache (12-10, tfallTKb4 against tfallTKb04, LOD all-in's builds)

- **Why the cache can't help:** a far tile's cache key includes the hash of its imported columns (`lod.rs` tile job, `cache.rs` `Entry::new`). A tile is only looked up once the server's far send brings those columns. The 93% hit rate counts only those lookups.
- **The `early` stand-in** (the last run's tile while columns come) applies only before the first columns are seen or while an import region is pending, never in flight.
- **What waited (tfallTKb4, out leg, t 544-551, 216-219 b/s):**
  - The far readers were at their cap: 2048 in flight, 2040 queued.
  - Queue wait per job was 154-1864 ms (1977 ms max), with region open waits of up to 32 ms each and 1.5 s at most.
  - "Told not sent in view" held 294-818 columns at 0-64 b and 2000-3000 at 64-128 b; the near cone showed `far` waits (cone128_far 55-82).
  - At 219 b/s the camera crosses the 248 b ring in about 1.1 s.
- **The return leg** read about 11000 columns a second at 54-270 us each, with nothing waiting.
- **tfallTKb04** (same build and warm cache, `core:lod_cache_code_rules=0`, 29 min later) passed the cone check: 0 s waiting within 128 b. Its reader open waits were about 0 and its queue waits 140-200 ms.
- **Verdict:** the difference is the server's region opens and queue depth. A cold OS file cache on the first run is likely but not proved.
- **Not a handover part.** It goes to Far job priority / LOD all-in, three ways in:
  1. Key the cache lookup on something the client has without waiting for the columns, such as a per-region hash sent first.
  2. Let the early stand-in apply in flight too.
  3. Have the readers read nearest-first under the cap.

## Shore batch result (12-10, lodred-wet3 4d41a2635, DH; sheets `images/act-cost/2026-12-10/wet3sheet/`)

**AE against the view-64 real-chunk ref** (3% fuzz):

| Arm | Far shore | Bay |
|---|---|---|
| w0 | 3.17% | 4.54% |
| w1 | 2.99% | 4.51% |
| w1b | 3.04% | 4.52% |
| w1w | 2.99% | 4.51% |

**Far wet lines:** w0 1299 lines / 60085 cells (drawn dry); w1 1189 / 56070 (kept wet); w1b 1190 / 56175; w1w 1336 / 61550; the ref 1599 / 72419.

**What the sheets show:**
- **Bay:** the creek down the right valley is blue in w1, w1b and w1w, as in the ref. w0 draws it dry green. This is a real gain for prefilter_wet. The bay AE (~4.5% for every arm) mostly measures LOD against real chunks: trees, the terracotta strip, the dunes.
- **Far shore:** w1, w1b and w1w keep the water line blue where w0 shows a cyan band. But all three add a few black or dark-teal blocks at the water line under the dirt bank, which w0 does not have.
- Shore 1 (bed) and shore 2 (top-block walls) neither remove the dark blocks nor change the numbers. w1b is slightly worse.

**Verdict:**
- **By the numbers,** w1 (shore 0) beats w0 at both spots, tied with w1w. Shore 1 and 2 add nothing, so shore stays 0.
- **But** the prefilter arms add a new artefact (dark blocks at the water line), so they don't beat w0 as a picture. `core:lod_prefilter_wet` stays off until those blocks are traced.
- **My guess, not yet proved:** a kept-wet cell at sea level exposes a neighbour's wall below the water surface, drawn dark through the water. The shore-2 walls use the top block, so the dark faces are not those walls; they may be the wet cell's own sides or the ground under the water.
- **Next:** a probe line (`core:lod_tile_probe`) at the dark blocks' columns in w1. It should show which face is dark: a wall under the water, or a sea-level water top over a cell whose ground stands higher.

### The beach, checked by eye (12-10, `wet3sheet/shore_block_zoom_5arms.png`)

Zoom rows from the top: w0, w1, w1b, w1w, the view-64 ref.
- **The ref:** a thin, unbroken sand line at the foot of the bank along the whole stretch, from left to the snow.
- **w0:** a sand line along the same stretch.
- **w1, w1b, w1w:** the sand is lost along the middle third, the part under the steepest bank. There the dirt walls go straight into the water, and the two grey (stone) faces with a black foot stand in that gap. Left of the middle, sand remains.
- **So** the beach loss is real, not within the ref. The dark foot sits exactly where the beach went missing, which makes one cause more likely: the beach columns are drawn at bank height with the bank's surface, and their foot meets the kept-wet cells.
- The cyan band on the snowy beach (right) is in every arm, w1 included. The ref draws white snow down to the water there. That band is a separate fault, outside this follow-up.
- **The probe** (DH: disc 2 at 1118,-4460 r40, Horizon gap's recomputed spot) will confirm which faces these are.

### Correction: the TK cone waits are cubes, not far tiles (12-10, LOD all-in)

My "TK cone failures, warm" section above got the waiting thing wrong.
- **What a `far` spot means.** In the cone metric, a `far` spot is a far tile drawn where saved cubes haven't come yet. So the far tiles were there, and the cubes were late.
- **The tile cache was serving.** Over the leg it ran 99% and 85% from the cache, and there was no import hold (all 368 regions were in by 27 s). So the columns-in-the-key path I described did not hold anything up in this run. It is still true in the code, but it isn't this failure.
- **What the queue held.** The server readers I quoted (2048 in flight, 1-2 s queue waits, slow region opens) were reading cubes, through far_async. That queue is first-in, first-out, so at 20x the cubes nearest the camera wait behind 1-2 s of cold, contended reads.
- **Every run reads cold.** The out leg reads 20-60x slower than the return leg in every run, so "TKb04 ran warm" was not the difference. The second-long stalls in TKa4 and TKb4 overlapped the span chain's saved-LOD rebuilds on the same E: disk.
- **TKb04 isn't a clean pass.** It had 0 s waiting within 128 b, but 7 s below ring+margin (min 144).
- **The fix** is LOD all-in's, OK'd by the Manager: `core:far_read_nearest` (nearest-first reads) plus `core:far_read_budget_ms` (a time-budgeted in-flight cap), in server `load.rs`. Notes: `tk-cone-wait-design.md`.
- Of my three ways in, (c) was the right one. (a) and (b) do not apply to this failure.

## Span cost pair: 16 spans costs what 8 does, now the default (12-10, DH: tree glass e4c9feae26, 5090 alone, cold, AB+BA 8a 16a 16b 8b)

| Arm | Peak commit | Index rebuild | Mesh per tile (5632 tiles) | Saved spans | Fast p50/p99 ms |
|---|---|---|---|---|---|
| spc8a | 11.89 GB | 172.5 s | 2946.9 us | 92,590,986 | 0.67/0.77 |
| spc16a | 11.81 GB | 170.8 s | 2954.6 us | 95,491,585 | 0.68/0.80 |
| spc16b | 11.81 GB | 172.0 s | 2947.1 us | 95,491,585 | 0.68/0.74 |
| spc8b | 11.87 GB | 170.1 s | 2878.6 us | 92,590,986 | 0.67/0.78 |

- Peak commit, rebuild and mesh time are the same within noise (mesh +1% averaged over the pair), and frames are the same.
- 16 keeps 3% more saved spans, about 4 MB more on disk (~667 against ~671 MB).
- Held tile memory (434-508 MB) and the process lines spread across both values.
- spc8b's last `lod memory` line came at t 251 s (the 60 s period); the commit peak covers it.
- Everything is within the Manager's 5%, so `core:far_max_spans` is 16 by default.
- The saved far index's key changes, so each world's index is made again once on its first load (~170 s on the 5090 for the demo world).
- `core:far_max_runs` stays 6: the rose's panes survive 6 runs per cube, so no re-import is needed.

## own1: the shallow rule and own height (12-10, lodred-own ba08c4c62, DH, shared, cold, view 8, against view 64 alone)

AE against the ref (3% fuzz), w0 / w1 / w1s (prefilter_wet 1, `core:lod_wet_shallow` 3) / w1so (w1s plus `core:lod_surface_own_height`):

| Spot | w0 | w1 | w1s | w1so |
|---|---|---|---|---|
| Shore | 3.20 | 3.02 | 3.06 | 3.09 |
| Bay | 4.55 | 4.52 | 4.52 | 4.52 |
| Creek | 6.41 | 6.28 | 6.28 | 6.29 |
| Peaks | 6.75 | 6.76 | 6.75 | 6.75 |
| Valley | 6.04 | 5.90 | 5.95 | 5.97 |

- **The far shore** (`own1sheet/s1zoom`, opened full size): w1s brings the sand line back on the left half, but the middle stretch under the steep bank keeps the dark blocks with black feet. A white sliver (the flush cell's snowy-beach top) shows under them. There the cell middles land 3 or more blocks deep, so the depth rule keeps them wet. wet4's "all depth 1" held only at its probe columns.
- **A larger D can't fix both:** a D big enough for that stretch (~5-6) would also dry the creek's 3-5 deep cells.
- **The creek:** every prefilter_wet arm draws it at about the ref's width. w0 draws none.
- **Own height:** no change at the peaks or the valley. A quarter of the peak columns are drawn at L1, where it doesn't act. So it's to be removed as a dead key.
- **Verdict:** prefilter_wet stays off. Next candidate (asked of the Manager): keep a wet middle wet only when all four corners are dry, i.e. a channel narrower than the cell. Any wet corner means an open shore, which keeps w0's lift.

## `core:ho_cells_past_ring`: what it fixes and costs (12-10, d0df5d87c; ship build 160c0fdaf)

**The key:** far tiles are made in merged cells past the ring's least radius (reach × `ho_ring` + the fade band, about 110 b at view 16), not past the cubes' load reach (248 b). Level 1 goes into cells there too. Off by default, until RH.

**What it fixes:**
- **The laptop's pole field.** On the FB default-budget arms, an L1 one-column tile about 1200 b out failed its upload (7.7k and 19.3k quads). That raised floor 2, and coarse one-column stand-ins showed as poles at f864 and f1560. With default keys, L1 is one-column at every distance (`wants_cells`), so that rule is the trigger. face_mb 768 hid it at +5.5 ms p50. RH (tlRH0ac/tlRHcac) and the MS pair (memsoft) are the direct tests.
- **The far jungle trunk stripes.** Run 6 f504-522: ftc63b R0 shows the stripes, R1 closed canopy. Far tree cover's `lod_cells_l1=1` gives the same result, so no other key is needed.

**The 5090 (R7c0, R7c1, R7c1n, shared, cold):**
- No picture fault. R7c1n (`ring_shown` 0, past_ring 1) is the cleanest: ring metric 65/540/3 against c0's 65/680/4 and R6c2's 50/534/3.
- Both past_ring 1 arms had a server send stall (c1 8 s, c1n 4 s), on a crowded 5090.
- The far-tile work was lower with the key: c1n about 52 s in all against c0's 80 s. The stall more likely came from the crowding than from the key.
- The alone AB+BA pair (r7b) decides it.

**Trade-off (ftc62sheet/R0_R1_1505.jpg, the island at bottom centre):** with the key on, the jungle palms on the near island about 450 b out lose their trunks. Merged cells drop trunks under crowns, and that rule now applies from L1. DH draws trunks there. If Ronald notices: a trunk-keeping rule for tall, thin crowns in merged cells.

**Verdict (12-10):** on for the ship ladder (lad.cfg, 160c0fdaf). `core:ho_ring_shown` was removed from the code (every passing run had it at 0).
- **5090, alone AB+BA (R7Ac0/Ac1n/Bc1n/Bc0):** 0 stall seconds in all four arms. Merged 2.8-2.9 ms a column against 3.8, and mesh -8% a tile. Peak memory and p50 the same. Glitch finder found no picture difference beyond run order (ring score means 594 against 645).
- **Laptop RH (tlRHcac against tlRH0ac):**
  - p50 11.98 against 13.14 ms, and peak 7.76 against 8.83 GB.
  - One-column tiles 5179 against 10038; the ring at 87 on the way out.
  - Below-ring seconds 3 against 1, all coarse, all in floor windows, no hole.
  - At floor 0 (f864, f1700), RHc draws real terrain where RH0 has the dense pole field.
- **Not fixed: the floor collapse.** Both arms fail uploads at about 24.5M quads in ready tiles, and 5 of the 7 failures were cells tiles. RHc's L4 failure set floor 5, and the view fell to 35-68 tiles for 10 s. Thin poles past 110 b on its L4/L5 tiles show only under that floor. memsoft (`core:lod_memory_soft`, in the ladder) is that fix, and the MS pair tests it.


## Part L memory pair: no memory cost, about 0.4 ms (12-10, laptop, ship 160c0fdaf, ladder keys, cold 10x, AB+BA, Near LOD smooth)

| Arm | `ho_look` | Fast p50 / p99 (ms) | Peak after 450 s | Whole-run peak |
|---|---|---|---|---|
| tlLK1ac | 1 | 14.76 / 19.04 | 6.86 GB | 7.59 GB |
| tlLK0ac | 0 | 14.39 / 19.54 | 6.78 GB | 9.28 GB |
| tlLK0bc | 0 | 14.29 / 21.14 | 6.90 GB | 10.62 GB |
| tlLK1bc | 1 | 14.71 / 21.69 | 7.24 GB | 9.86 GB |

- **Memory:** no cost. In play the four arms peak at 6.8-7.2 GB.
- **The whole-run peak** is the far-index rebuild spike at the corner (337-377 s), which swings 7.6-10.6 GB from run to run whatever `ho_look` is set to. The tlL0 8.39 against 9.84 GB that raised the question was that spike.
- **Speed:** `ho_look` costs about 0.4 ms of fast p50 in both orders (+3%). p99 follows the order: the second pair started at 70 C and ran hotter.
- **Kept on.** Each second-order arm had one L2 cells failure past 2000 b, at floor 0 (memsoft), so no collapse.
