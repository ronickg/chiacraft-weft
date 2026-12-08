# lodall: every LOD / far-land / flight change in one branch (12-07)

Owner: "LOD all-in (builder)". Ronald, 12-07: "get in all the code changes and test with all of them, then fix and
improve what's not working, instead of one feature at a time." Branch `lodall`, cut from dev `daf3c17b5`.
Each feature has its own setting, so ONE exe switches any piece off at launch with `--config` (bisect: halves first,
then single). Most are read live; the pool ones (`lod_start_pool`, `lod_far_priority`, `lod_mesh_pool`,
`load_pool`) and `mesh_lead_order` are read once, so set them at launch, never by `set_config` mid-run.

## Merge order (first-parent commits on lodall)

| # | branch | head merged | lodall commit | owner (session id) |
|---|---|---|---|---|
| 1 | claude/lod-coarsen (on lodstack 34b5709ac, which holds farpath 577a3c039, fardist, farevict, view-all) | 9b80bde3d | 7fab9271b | Near/far handover (local_7fdd66f8) for coarsen; Far land cost (local_8148fd76) for lodstack |
| 2 | lodturn | 77404d9e1 | db381861d | Far land cost |
| 3 | lodpress (farpress), **reverted** in 31767ac61: lod-backpressure replaces it (Manager, 12-07) | cd5a8c4de | df620ac96 | Far land cost |
| 4 | farstart (holds lod-flight's 0aaeefb5a) | 7d9144ffa | cea8103c8 | Far land cost |
| 5 | claude/horizon-cull | 33d1e2446 | 3c40a9372 | Phone speed (local_66c127a8) |
| 6 | claude/lod-handover | e13bf6fa8 | 74864b4ae | Near/far handover |
| 7 | claude/saved-guess | 1f04fb66a | 3c1a1d66f | Near/far handover |
| 8 | claude/turnback-eye | 2a6d80d67 | 620d88912 | Turn-back + eye (local_cb6c3eaa) |
| 9 | claude/far-tree-cover | 79cff21ff | d63c2f378 | Far tree cover (local_75b98e22) |
| 10 | claude/far-ground-draw (prepass_cubes) | c3fe54ad6 | 02f1621eb | Far ground draw (local_aa9d0ebc) |
| 11 | claude/near-threads | 7bb1ba913 | 9e35dfa0d | Mesh once (local_decfb9aa) |
| 12 | claude/mesh-once (not proven yet) | 6971b9f5c | 7ad6010f7 | Mesh once |
| 13 | claude/lod-flight (holds lod-flight-19 ee2035356) | 78137d320 | f9b48adea | Far uploads (local_b6bda661) |
| 14 | (revert of #3, farpress out) | - | 31767ac61 | Manager's call |
| 15 | claude/lod-backpressure (LOD study #3) | 46033e2de | ca1f60816 | Far uploads |
| 16 | (fix) lod-flight's `settling` renamed `batch_settling` | - | 63958b8a0 | lodall |
| 17 | claude/lod-morph (on lodstack; LOD study #5a/#5b) | c14686581 | bdda838e1 | Far height morph / Noise speed (local_4c6f53c0) |
| 18 | claude/turnback-eye again (`lod mask:` probe) | a76abe412 | 62935cb39 | Turn-back + eye |
| 19 | claude/lod-handover again (per-cube mask early exit, under core:mask_short) | d03280134 | 28dc634f8 | Near/far handover |
| 20 | farwater-beds (far water depth + imported lake beds; Manager: in between rounds, near-smooth = la2) | bef5a6814 | e6272e23d | Far land cost |
| 21 | claude/forest-floor (fast-forward; far forest floor, SDK surface_cover_floor, ABI: every mod rebuilt) | e9871baa8 | e9871baa8 | Near/far handover |
| 22 | claude/headers-async (region headers off the storage lock) | c367dc46f | d9d51f713 | Mesh once |
| 23 | claude/mem-diag (memory and upload-memory lines at `--log alloc=debug`; live-byte count always on) | 5c15d92e3 | 92e04ea7f | Far uploads |
| 24 | claude/turnback-eye again (mask_budget 679c53636, range remap with cube handover 22af98df2, land_cache 829436de0; te4: worst update_mask 447.8 → 28.3 ms) | 829436de0 | c614ff901 | Turn-back + eye |
| 25 | recspans (fast-forward; record-per-frame spans at `--log frame=debug`, diagnostics only) | 23936f8d5 | 23936f8d5 | Far land cost |
| 26 | claude/turnback-eye again (core:land_cache and its probe dropped: te5a, 0 terrain asks in 98 slow mask frames) | bf9925ca4 | b7fa41e03 | Turn-back + eye |
| 27 | farrec (far draw records built in parallel on a 2-4 thread pool, bucketed, no global sort; spans renamed world/far records, far sort, far write) | 33495bcb5 | 6d71ce685 | Far draw records |
| 28 | farrec2 (fast-forward; far tiles' cover test kept per tile, re-run only over changed mask columns; span world/far cover) | de2044d11 | de2044d11 | Far draw records |
| 29 | (fix) far mask layers word read without lod-handover's PER_CUBE bit (turnback range remap, column_held; laptop panic on 8927d24ef) | - | 196b539b8 | lodall |
| 30 | claude/far-slab (GPU far tiles L5+ in 32-slot pages, frustum-culled by read-back height range; CPU offload #4) | 3bd140d65 | a2fdf2c0d | Far uploads |
| 31 | (fix) far tree cover's kept shares worked out in the background with the forest shapes (`Shapes` `Kept`), not on the frame thread at the far tiles' start (laptop lap_la2 pack off: the Medium preset's one 5.0 s frame, riverside trees' share callback ~15 ms a site) | - | 771d26ed0 | lodall |
| 32 | claude/saved-guess eff19d9df (core:saved_keep_near 3: a wrong saved guess near the view stays drawn till the server's cube; the laptop gate's 1-of-49 near hole, Near/far handover) | eff19d9df | 9956769df | Near/far handover |
| 33 | claude/gate-cache-probe (core:compile_cache_probe 1: a warm asks the driver's cache alone first, a hit skips the memory gate; la2's 8.4 s Medium warm of cache hits) | 5d4c0db3a | 445556b6e | Join shader wait |
| 34 | claude/gate-cache-probe e79b3d3a6 (core:prepass_warm 1: the rastered cube depth prepass pipelines warmed behind (a reload's batch; after a world opens), never made on the main thread; la1's 11.5 s and 49 s frames) | e79b3d3a6 | 2f7ef3fc0 | Join shader wait |
| 35 | farkept (far draw records kept per tile while their inputs hold, camera offset at push; Manager's option A) | 59d9f86c3 | 899099a0e | Far draw records |
| 36 | claude/host-alloc (core:alloc_purge: mimalloc purge delay 0 on Windows, off; core:vk_host_alloc diagnostic, off) | 16a03a9f5 | e16042da2 | Far uploads |
| 37 | claude/frame-passes (core:shadow_list_share 1: tint shadow pass reuses the near cascade's list, review 21; core:sort_far_step 4: translucent past 24 blocks re-sorted after 4 blocks of eye travel, review 22; rec: parts spans) | 3b744dfa9 | d6f8079cb | Frame passes |

Already in dev, so not merged: claude/server-load 499f1b452, snow-at-once 9cd264b0a, claude/prepass-cost (rtx-parity's).
Not taken: farwater-bedcolor 6e2f93caa (not gated).

Conflicts resolved (both sides kept): every `notes/ENGINE_CHANGES.md` row (union); `client/lod.rs` (coarsen's `cut`
probe, handover's `solid_fade`, saved-guess's `check_dropped_cover`, new fields side by side); `world_render.rs`
`upload_far_lod` (far-tree-cover's `cpu_trees` signature, farevict's `lod_face_bytes()` cap); `client/world.rs`
(near-order's lead sort runs over the order without mesh-once's `held` cubes; both structs' fields).

## Settings: the off switch for each piece (default in brackets)

| piece (branch) | off with | default |
|---|---|---|
| view-all (lodstack) | `core:lod_all_around=0` | 1 |
| farpath (lodstack) | `core:lod_path_ms=0` | 3000 |
| fardist (lodstack) | `core:lod_by_distance=0` (bands: `core:lod_unit`, `core:lod_base`, 0 = by reach) | 1 |
| farevict (lodstack) | `core:lod_keep_spares=0`; `core:lod_face_mb=192` = dev's fixed cap | 1; 0 (GPU/16) |
| coarsen fade (lod-coarsen) | `core:lod_coarsen_fade=0`, `core:lod_fade_min_frames=0` | 1; 15 |
| turn-free (lodturn) | `core:lod_turn_free=0` | 1 |
| farstart | `core:lod_start_pool=0`, `core:lod_far_priority=0` (read at start) | 1; 1 |
| flight loading 0aaeefb5a (farstart / lod-flight) | `core:lod_upload_floor_ms=0`, `core:lod_mesh_pool=0`, `core:eye_marks_few=0`, `core:occlusion_move=0`, `core:tints_cleared=0` | 1.0; 1; 1; 32; 1 |
| frame target (lod-flight-19) | `core:frame_target_auto=0` | 1 |
| end-batch budget (lod-flight) | already off: `core:end_batch_budget` | 0 |
| back-pressure (lod-backpressure) | `core:lod_fine_throttle=0`, `core:lod_cover_first=0`, `core:lod_cull_moving=0`; speed rule `core:lod_fine_speed` (0 from Medium up and in scripted runs; 40 at Low/Phone via base video::apply; pass 40 to test it) | 1; 1; 20; 0 |
| height morph (lod-morph) | `core:lod_morph=0` (live), `core:lod_prefilter=0` (tiles made after: set at launch, clear the far cache) | 1; 1 |
| horizon cull | `core:lod_horizon=0` (2 = draw all, count hides) | 1 |
| per-cube handover (lod-handover) | `core:lod_cube_handover=0` | 1 |
| first fade from fog (lod-handover) | `core:lod_first_fade_ms=0` | 500 |
| saved-guess | `core:saved_ahead=0`, `core:drop_saved_guesses=0` | 2; 1 |
| turn-back keep (turnback-eye) | `core:hide_keep=0`, `core:pit_once=0` | 1; 1 |
| per-cube mask early exit (lod-handover d03280134) | `core:mask_short=0` (splits the early exit from the per-cube handover, `core:lod_cube_handover=0`); turnback-eye a76abe412 is only the `lod mask:` probe | 1 |
| far tree cover | `core:far_tree_layer=0` (new tiles), `core:far_grove_wait=0`, `core:far_tree_cover=0` (also the layer) | 1; 1; 1 |
| prepass cubes (far-ground-draw) | `core:prepass_cubes=0` (2 = old path); on/off only shows with `rt_shadows=0 rt_reflections=0` | 1 desktop, 0 Apple/Android |
| near-threads | `core:finish_ready_first=0`, `core:mesh_lead_order=0` (read once); `finish_threads`/`warm_threads` stay 0 | 1; 1 |
| mesh-once | `core:remesh_settle_ms=0` | 200 |
| mask budget (turnback-eye) | `core:mask_budget=0` (all columns each frame, as before) | 1 ms |
| farrec | `core:far_records_parallel=0` (records back on the frame thread) | 1 |
| far-slab | `core:far_slab=0` (a buffer per tile, no cull, as before) | 1 |
| saved-guess near keep | `core:saved_keep_near=0` (drop everywhere, as 1f04fb66a); `core:drop_saved_guesses=0` (no drop at all) | 3 |
| gate cache probe | `core:compile_cache_probe=0` (every warm through the memory gate, as before) | 1 |
| prepass warm | `core:prepass_warm=0` at launch only (`--config`; read at world open and reloads): prepass pipelines made on the main thread, as before | 1 |
| farkept | `core:far_records_kept` is off by default (1 = kept); `core:far_giveup_probe=0` makes the Hi-Z give-up counts only with gpu_probes | 0; 1 |
| frame-passes | `core:shadow_list_share=0` (walk every region again), `core:sort_far_step=0` (sort every frame; first switch if la2 shows water/glass sorted wrong far out) | 1; 4 |
| host-alloc | both off by default: `core:alloc_purge=1` (read at start) and `core:vk_host_alloc=1` (diagnostic) turn them on | 0; 0 |
| farrec2 | `core:far_cover_cache=0` (old cover test every frame); debug `core:far_cover_check=1` runs both and logs wrong ones | 1; 0 |
| headers-async | `core:headers_async=0` (read once at launch; headers read under the storage lock, as before) | 1 |
| forest-floor | `core:far_forest_floor=0` (every far tile made again) | 1 |
| farwater-beds | `core:far_water_depth=0` (flat far water, the job palette word's top bit), `core:far_water_beds=0` (imported lakes not over their saved bed); set at launch and clear run\cache\lod | 1; 1 |
| (dev) snow-at-once, server-load | `base:snow_at_once=0`; `core:save_unshare=0`, `core:load_pool=0` | on |

Not switchable: far-tree-cover's grove slots on patch corners (dcfed6056, a rule change in lod/forest.rs); probes and logs
(`lod cut:` with `core:hole_log=1`, `lod hide:`, `lod mask`, `saved guesses ...`, `far trees: ...`).

Bisect halves: A = far pick (view-all, fardist, farpath, farevict, turn-free, coarsen, handover, first fade, horizon,
turn-back keep, mask budget, tree cover, farwater-beds, forest floor); B = loading (farstart pools, flight loading, frame target, saved-guess, near-threads,
mesh-once, prepass cubes, headers-async, farrec, farrec2, far-slab).

## Checks (Mac)

- 63958b8a0: `cargo check --workspace --all-targets` and clippy (maccheck.sh): no errors. Merge fix found by the check: lod-flight's end-batch `settling` set and mesh-once's `settling` map collided in `ClientWorld`; lod-flight's is now `batch_settling`.
- e6272e23d (after farwater-beds): all-targets check clean; shader check 32 ok, 0 FAIL. farwater-beds conflicts: the far job's level word (bit 8 = CPU groves) and palette word (top bit = flat water) are separate words, both kept; the water face uses far-tree-cover's `far_water()` with the depth; `fs_lod_surface` keeps handover's `first_fade` on both its depth and plain returns.
- e9871baa8 (forest-floor): all-targets check clean; shader check 32 ok, 0 FAIL.
- c614ff901 (mem-diag, turnback 829436de0): all-targets check and clippy clean (no shader change).
- 6d71ce685 (farrec): all-targets check and clippy clean. Proof round la6 (A X X A, X = far_records_parallel=0, WARM tf_ours, alone, pack off) runs after la5's all_around set; then la7 (X = far_cover_cache=0) and one la7chk arm (far_cover_check=1). de2044d11 (farrec2): check and clippy clean. a2fdf2c0d (far-slab): check, clippy, shader check 32 ok; far-slab's cull sits in far_lod::draw/draw_trees, which farrec does not touch. Then la8 (X = far_slab=0) and la8probe (A + gpu_probes=1).
- Rounds: la1 runs on 1b138b6df (built before forest-floor came); la2 redeploys tree all at the head first, so la2..la5 run with forest floor. dev moved to 2523f2637 (near-grass glow, no LOD code): alldev stays daf3c17b5 for the rounds; dev is merged into lodall only before the final merge-back.
- 445556b6e (saved-guess eff19d9df + gate-cache-probe 5d4c0db3a): `cargo check --workspace --all-targets` and clippy (weft_engine, weft_vulkan) clean. ENGINE_CHANGES: saved-guess's row replaced by its extended one (keep-near), gate-cache-probe's row added.
- 2f7ef3fc0 (prepass warm): all-targets check clean, clippy no new warning. Tree allx (laptop pairs) redeployed at it.
- 899099a0e (farkept): all-targets check clean, clippy no error. la5 gets la9 (A X X A, X = far_records_kept=1 + far_giveup_probe=0) and la9g (one arm, far_giveup_probe=0) after la8probe.
- e16042da2 (host-alloc): all-targets check and clippy clean (ENGINE_CHANGES union). la5 gets la10purge (one arm, alloc_purge=1) after la9g.
- d6f8079cb (frame-passes): clean auto-merge; owner's maccheck clean at e8d1878b8; all-targets check and clippy clean here. Owner's proof c52 (5090 Max+pack ABBA) and a 20x water/glass sort check still to come; laptop A1 put sort, near cull and groups each under 0.01 ms.
- Rounds from 14:20 (Manager: arms waited up to 45 min each for a take): `rounds2.sh`; each chain holds the 5090 alone across arms (`chainlib.sh` `hold_arm`: a GL_BENCH take stating the next arm's need; held across arms while the next arm ends before the window's hard stop and within 7200 s of the take, else given back and taken again; `weft_run.sh` with GL_OUTER neither takes nor drops). 15:16: the first version stated 7200 s, which never fits a window (the noise repeat is always its first bench), restarted with its first wait kept (LA_BENCH_START); la1 runs its cold arms first. la1 resumes at wB2. wA1, wB1 and cA1's `clr` printed nothing: cmd's `if exist X a & b` puts b inside the if, so with no cache dir it said nothing (no cache = cold, as wanted); fixed in `chainlib.sh` with parentheses, an empty answer retried and else said `cache-unknown`. 15:30 la1 took the hold (cold arms first); 15:28's take had dropped at once (an EXIT trap set inside `hold_arm` fires at its return; traps now at the chain's top level).
- Shader check `tester-tools/shadercheck-lodall` (pack shaders as composed, engine world.wgsl plain + traced, terrain.wgsl erode on/off via naga): 32 ok, 0 FAIL.

- First-load regression (laptop gate, 12-07), read from lap_la1/la2/dv1/dv2: the world opens on time (lodall 8.09 s cold, 2.35 s second run; dev 1.95 / 2.12 s). The slow `loaded` lines (153 s, 25 s) are the *second* load, after `/videopreset medium`: a scripted run waits for the switched world shader on purpose (`reload_shaders_behind`: `config::automated` waits unless `WEFT_COMPILE_BEHIND`), players get it compiled behind. la1 was a true cold driver compile (65 pack pipelines, 399 s of compiling; vs_face/fs_translucent 47 s); la2 was not warm for lodall: the pair shared one run dir (`C:\settings\nslap\rd`, one pipeline cache) and ran la1, dv1, dv2, la2, so dev's two runs filled it between. Pipeline count is the same (65 pack, 39 engine, 31 Medium, 36 calm) on both branches: no new pipelines. One real stall: far tree cover's `Forest::cover` ran on the frame thread when far GPU tiles first started (5.0 s frame, pack off, both pairs: loaded 14.3 s vs dev 9.9 s): fixed in row 31. Fair re-check: each branch its own run dir, cold then warm, pack on.

## Results

- OPEN: grey stone steps on cold 20x (hv7imp, pack off), Near/far handover's gs1 on 09ae182f4: saved guesses dropped 64375 with defaults vs 1951 with `core:finish_ready_first=0,core:mesh_lead_order=0,core:frame_target_auto=0`, steps at frames 360-440 only with defaults (faster near loading draws a guess before the server's notice comes). Owner: Near/far handover (splitting the three switches; fix in saved-guess: a guess undrawn until the server could have told). la1's cA arms are the cross-check. la1 cA1 (cold, 1b138b6df7): one-frame grey steps at 263/370/519, none in warm wA1; +213 guesses dropped over drawn tiles and +6 holes during the leg. gh1X: a 300 ms hold is not enough (region headers took 1-4.5 s on the 5090). gh3 FAILED (aba2, cold 20x): hold 3000 gave 221 swaps / largest 65 / 16 not aligned against hold off's 167 / 32 / 1, popdetect 69 near pops vs 9 (the hold trades overlap for holes and late one-step fills: 620 uncovered drops vs 64). Not merged. At hold 0 the Told filter is off too (gh3A = lodall + an unused Told), so 167 vs 193 is likely run spread (gh3A2 measures it). Owner rethinks (guess budget apart from frame_target_auto; no guessing past the near ring in saved worlds); a head only once it beats lodall cold on aba2 + popdetect, A X A. Was: claude/sghold-test c1776def3 (ToClient::Told: the server sends its told view and the regions still waiting on headers after each Saved; a client cube goes in only where told; core:saved_hold_ms now a cap, 3000, 0 = off; near ring never waits). Not 3a379594b or 1938f66e6. gs2: core:frame_target_auto=0 alone removes the peak; the other two switches alone don't.
- PENDING far-scratch (Far uploads, review 26): claude/far-scratch d4df422ab from ddacda969, core:far_scratch (on; off = old path). Far spans on 5090: records 0.13, sort 0.10-0.12, write 0.04 ms p50. Merge only after its A X X A (tf_short, Max + pack, shared slot) shows a measurable cut; else leave out.

- headers-async (Frame passes' c49, cold A B B A on sa1 = lodall d9d51f713, A = `core:headers_async=0`; logs images/act-cost/2026-12-07/ha*): kept on. Welcome after entry B +1.0/+1.2 s vs A +5.8/+5.1 s; saved_in lock held B 0.2 s vs A 6.3/14.1 s; region-open lock waits B 0.1 s vs A 97/179 s; far view complete a wash (B 28.7/27.9 s vs A 33.1/18.9 s: a single cold region header read still takes 5-12 s, now off the lock, and the cubes beside it wait for it).

(filled in as the 5090 runs land)
- la1 done 18:17 (8 arms, 5090 alone, pack off). Frame time: lodall about 2x dev on every leg in both orders. Warm fly median A 1.69/1.69 ms vs B 0.89/0.91; look 1.57/1.58 vs 0.85/0.88; x20 1.83/1.86 vs 0.98/1.27; max 1.96/1.95 vs 0.94/0.97; cold x20 1.72/1.69 vs 1.01/1.01; nothing over 50 ms. At the end of look, lodall draws 10130 cubes and 4943k distant quads (CPU record 1.42 ms, GPU world 0.81) vs dev's 4266 and 1229k (0.56 / 0.33); terrain records are equal (35092). OPEN: which feature draws the extra far land (la5 lod_all_around=0, la6); Manager asked whether ≥ dev means equal draw. Cold leg drops: cA1 +213 over a drawn tile / +6 holes, cA2 +766 / +113. rounds2's ok() read the hold-drop line after "la1 done": now matches " done$" in the last 3 lines; restarted from la2 with SKIP_LA1=1.
- Manager (provisional, 12-07): judge lodall at equal draw; gate = record cost per thing drawn ≤ dev, laptop Medium 60 fps at 1080p. la1, CPU record µs per 1M distant quads (lodall/dev): fly 304/485, look 307/506, max 352/520, x20 495/738; GPU world per 1M dq 171-191 vs 254-298. Record µs per drawn cube: equal over the whole run (0.139/0.138), higher on x20 (0.273/0.183) and max (0.140/0.113). Loaded cubes are equal (29403) and faces drawn are close (251k/259k): the log's "world drawn: N cubes" counts every draw (world_render.rs:4709 opaque + lods + translucent + gpu_draws, same in dev): the extra ~5900 are far-tile draws (lodall draws = 2040 + 1.39 per k distant quads + 2.53 per k faces, corr 0.80; dev's per-face slope is the same 2.53), not cubes; nothing to cull. dev's far land is unfinished at the end (asked 10160, made 4283, ready 2102) against lodall's 8798/8798/8798. Tool: tester-tools/lodall/reccost.py.
- Ronald (via Manager, 12-07): "Yes, equal draw": lodall judged at equal draw; more far land may cost frame time if each thing drawn costs no more than dev and the laptop holds 60 fps at Medium. No cull change (the extra draws are far land). Next: x20 record per draw from la6, la9 and far-scratch.
- PENDING far-tree-cover 03c312b2b (Far tree cover): slow far grove tiles were each patch's surface_block working out a whole cube column (520-1028 ms a tile); the riverside hook is 0-2 ms (ftc17 bb34a50bb). A grove now asks its ground block after biome/water/height/thinning pass, alone (server::terrain::one_column). Merge after ftc20's ms a tile.
- la1 warm aba (lodall wA1 vs dev wB1; flagged / colour flicks / steps / handover swaps): fly 0/0/0/0 both; max 304/25/13/3 vs 308/55/14/10; x20 966/247/121/51 vs 1058/358/272/261; look 772/177/313/287 vs 785/188/327/358. lodall at or below dev on every count.
- la1 wA1 look, top 10 handover swaps by size (sheet images/lodall/2026-12-07/lodall_la1_wA1/swaps/look_top10.png, tool tester-tools/lodall/swapsheet.py): none is a handover. All ten are the turning camera sliding a solid patch past the fixed box (clouds 914/3947/982/983, water and tree edges 3943/3890/910, badlands 2731, jungle into ruin wall 937, castle roof into grass 931); t-1 and t show the same scene shifted. aba's swap and step counts on look (and likely x20) count motion; they need a motion-compensated check before they can gate.
- frame-passes c52 fxA1 (5090 Max + pack, both cuts off; ms a frame standing/5x/20x): shadow near list 0.18/0.18/0.23, shadow tint list 0.13/0.12/0.14 (what shadow_list_share saves at most), shadow far list ≈0/0.06/0.10, mid ≈0/0.03/0.05, translucent sort 0.000/0.001/0.008 (what sort_far_step saves at most), near cull and groups ≈0, whole world draw 0.39/0.59/0.80. fxB1 hit its 2 h limit waiting for a window. c53 (water/glass sort A/B shots) running; c54 B arm in shared slots. sort_far_step default goes to 0 if c53 shows an artefact.
- aba2.py (tester-tools/lodall, .venv with opencv): motion-compensated swap/flick finder, the gate for 'none visible' (Manager 12-07). Farneback flow both ways warps t-1 onto t (parallax included); leaves out occluded/disagreeing flow, sky and clouds joined to the top, and pixels moving > 18 px a frame at 640 wide (the ground under the camera at 20x; judges ~73% of each x20 frame); a hot 8x8 cell needs 60% of pixels over 24 or a mean tint shift >= 12; a cell whose patch is found in t-1 within 24 px of the flow's point is motion. Validation (aba2_valid/x20_inj.mp4, lodall wA1 x20 with 5 injected swaps: +60 G, +28 R, -30 all, +40 B one frame each and a +40 R step that stays): all 5 caught and classified (4 FLICK, 1 STEP), ranked top 4 of the clip (20-26 cells against the clean clip's largest 15). Clean wA1 x20: 131 events in 82 frames (aba: 966 flagged frames). Rescan of look and x20 for lodall wA1, dev wB1 and DH tfmc running.
- aba2 gate on la1 (full table: side-session-notes lodall-aba2-gate-1207.md): warm look lodall 13 swaps / dev 13 / DH 17, all small; warm x20 lodall 139 (largest 37 cells) / dev 1336 (159) / DH 328 (33); cold x20 lodall 193 and 192 / dev 1403 and 1337 / DH 91. Not judged: the look leg's straight-up sky stretch (lodall 1160-1324) and the turn frame. By eye: lodall warm top = motion; dev warm has real one-frame holes (276, 1158, 1215, 1123); lodall COLD has real ones in saved-guess's area: 396 sky hole under the camera (fills in ~10 frames) and 264 grey wall that stays (grey steps), both checked over 20 frames; 376 and 369/371 were a near snowy peak flying out of frame (motion, not a dropped guess; corrected 12-07 after handover's note) -> waits on handover's next grey-steps head. Validation clip: aba2_valid.
- Ronald sheet (aba2_gate/ronald_x20_top3.png, tester-tools/lodall/ronald_sheet.py): warm/cold x20, top 3 each, lodall | dev | DH, labelled. DH's own: warm 2001 plants and flowers pop in by a river, 324 a water colour band, 2091 shimmer; cold 336-343 small coast shifts, unclear; no holes. dev: one-frame garbage holes warm and cold. lodall: warm motion only; cold saved-guess artefacts. Next: re-gate cold on sghold-test after gh3.
- Far detail back in the distance rule (Manager from Far height morph, 12-07; commit "Far detail drives the distance rule"): since fardist c3719fcfe the far-tile level came from distance alone and core:lod_detail did nothing (phones' 2, Low 2, Medium 3). `dist_rule(reach, detail)` now scales the auto unit by detail/4: 4 (PC default, High, Max) unchanged, 2 half the unit (about one level coarser everywhere), a hand-set core:lod_unit kept as is. A detail change re-picks (it is in `tiles_per_screen`, which `same_place` compares). Proof queued: la11 (tester-tools/lodall/la11_chain.sh, lddet.txt, lddet.py) after rounds2: redeploys all, one alone run, presets L M H X X H M L then Max at detail 4 2 3 1 1 3 2 4, ms and distant quads per arm. The menu's far_detail cost (video_costs.rs, 3: 0.03/0.11, 4: 0.07/0.20 ms) was measured under the old screen-area rule: refresh it from la11's d2/d3/d4. la2's Medium arms run the old exe (detail 3 = 4 there), a consistent pair.
- Near band clamp (Manager 12-07, "Far detail: only far tiles coarsen"): the detail-4 unit's first band (192 to 2048 of reach, 256 past) stays level 0 at every detail, so next to the cubes (Low 96, Medium 128 blocks) the handover is L0 at any detail; only tiles past it coarsen. la11 grew the near-smooth gate at Low and Medium on the new exe: ns3_g_low_off (new, from medium's) and ns3_g_medium_off, lodall vs dev, A B B A each, --record 1, then aba2 per clip and popdetect per arm.
- far-scratch d4df422ab: left out (12-07). Its shared-slot A X X A (tf_short, Max + pack) swung with contention, not the setting (far spans 0.36-20 ms p50 across arms); the builder puts the most it could save at a fraction of ~0.1 ms. An alone A X X A would cost about an hour of the 5090's bench window for a gain under its noise, so it isn't merged. It can be revisited if far allocation ever shows up in a profile.
- Handover's gh3 is finished (12-07): c1776def3 stays out. Grey steps happen with the hold off too (gh3A2), so they are not dropped saved guesses:
  - 1164: two big untextured grey walls flash for one frame (103 and 95 cells).
  - 343/347: grey cliff walls with black holes appear and stay under far islands, the same kind as lodall cA2 264.
  - Handover suspects far-tile island skirts or side walls drawn without texture. fz1 is running; its fix comes to the cold re-gate.
- Frontier stall (handover's fz1, 12-07): `update lod frontier` took 93-137 ms in about 12 frames while an imported world's far index came in (sghold-test, cold 20x). Cause: each frontier change rebuilt `morph_grid` (1156 cells, a hash lookup each) for every running fade. Fixed in "Far fades keep their morph grids": a fade over the same tiles reuses its grids. Baseline: lodall la1 cA1 and cA2 (old exe) each had 6 frames with record > 80 ms at 32-33 s. la11 gained one cold arm on the same route (lodall_la11_cA) that prints the count and the largest frontier span. fz1's other stall (sounds/update 134 ms, `beds()` opening an ambience stream on the main thread) is not LOD: sent to the Manager.
- Frontier fix bar (Manager 12-07): la11's cold arm needs zero record frames over 80 ms (la1 had 6 per arm); also report the count over 33 ms, the stricter bar from the first ask. Join costs from fz1, noted for later, lower priority: 1322 ms first frame, "textures: load" 44-55 ms twice on main, "prepare uploads" 23-32 ms. Sound stall: Frame passes will hand over a branch.
- frame-passes c53/c54 sort check (12-07): sort_far_step stays at 4.
  - Shots (moSA2 at 0 vs moSB2 at 4, Max + pack) of red and green glass and a water tank 30-53 blocks ahead, after side steps of 0 to 3.9 blocks and from above, match within TAA noise (about 2/255).
  - On a fast approach, step 4 settled sooner.
  - Pass costs on shared slots: tint shadow list saves 0.17-0.18 ms, near shadow list costs +0.06 to +0.11, net about -0.1 ms. Sort, cull and groups are 0.01 ms or less. The leg frame times swing with the shared slots, so they count for nothing.
  - Both settings stay on. Next from Frame passes: claude/sound-beds 475579639 (the ambience bed opens off the main thread), once its proof passes.
- Loaded-ahead metric (Manager 12-07, Ronald's goal: DH look, 20x flight, everything loads), commit "lod ahead: loaded-ahead distance once a second, windowed server generation time". Debug only, `--log load=debug`:
  - `lod ahead:` once a second: `ahead` = how far along the flight (smoothed velocity, the look when under 2 b/s) the ground is loaded at final detail, checked every 8 blocks: inside the ring (view*16-8) the column's cubes show its ground (the far mask's ground bit), past it a far tile shown at the wanted level or finer. The first failing point names its kind: `cube`, `coarse` (shown tile coarser than wanted) or `hole` (nothing shown). `cone_nearest`/`cone_kind`: the nearest failing place in the horizontal view cone; `cone128_*`: how many within 128 blocks. Near queues on the client: settle, to_mesh, held, meshing, batched.
  - The server's load line adds `generation since the last line:` cubes, us each on a worker, cores busy. With its existing `generating, waiting to insert, wanted, unsent` line that is the server side of the near pipeline.
  - tester-tools/lodall/ahead.py <run dir>: summary over fast seconds (> 50 b/s) and a per-second SVG (ahead.svg in the run dir). PASS: ahead >= ring + 64 every fast second and no waiting spot in the cone within 128.
  - la11 runs it on its cold arm (lodall_la11_cA) and each lodall near-gate arm (the dev arms have no lines); la11 redeploys tree all at this head. Handover's gw1 finished at 22:40 on its own exe before this, so it has no lines: a re-run needs this commit in E:\lod\gh.
- Merged claude/sound-beds 475579639 (Frame passes, 12-07): a new ambience bed's track opens on the sound files' thread behind core:sound_off_thread (on; 0 as before), span sounds/beds. Fixes fz1's 134 ms sounds/update freeze. Proof sbX1 (5090 alone, fz1's cold 20x leg): bed opened in 1.28 ms on the sound thread, no slow main frame or long frame in the leg. ENGINE_CHANGES row kept; clippy adds no warning (the two in audio.rs are on lines lodall had). la11 redeploys at the head and carries it.
- sbX1's slow frames (Manager 12-07; Frame passes' run, images/handover/2026-12-07/sbX1, exe 475579639 cut from abb7862f0, which is before the frontier fix 4f7273ee4). The cold 20x leg (539.9-563.3 s) had three slow frames, three causes:
  - 545.2 s, record 32.1 ms: `world/far records` 26.6 ms (0.1-0.5 ms a frame otherwise; far sort 0.33). Building the far draw records, ~4600 tiles on the 2-4-thread far-records pool, with the kept cache off. One frame only, and the log can't tell a heavy tile from a stalled pool thread. 4f7273ee4 does not touch it. Probe added ("Far records slow probe"): with frame debug, a far-records pass over 8 ms logs each late chunk's start, length and slowest tile.
  - 548.7 s, record 38.1 ms: `terrain gpu` 30.1 ms, not world draw. It is the GPU terrain step before the world: its compute start-up check, the cube dispatch, and the far tiles' readback and dispatch. Spans split ("Terrain gpu span in parts": ready, cubes, tiles) so the next cold run names the part. The only frame of the three over 33 ms.
  - 549.0 s, record 27.8 ms: `update lod frontier` 23.5 ms. This is the frontier stall that 4f7273ee4 fixes (sbX1's exe lacks it).
  - Bar for la11's cold arm (lodall_la11_cA): no record frame over 33 ms inside the x20 leg (`leg x20 start` to `stop`). tester-tools/lodall/legslow.sh <stdout.log> [ms] [leg] counts them and lists each slow record line and far-records probe line. It also lists frames over 20 ms as near misses. On sbX1 it gives 1 (the terrain gpu frame).
- Bench waiter fix (Manager 23:44, 12-07): E:\gpu.bwait.lodall waiting since 21:45 was mine, la2's next arm in rounds2. Each arm asked for a 3000 s hold but takes ~5 min (la2's arms ran 265-306 s), so it never fitted before a window's hard stop, and later benches went first. Also E:\gpu.prio.lodall was gone (la2 set it again after act-cost's import, but it wasn't there at 23:44). Fix: the holds now fit the windows, and no prio mark was set.
  - rounds3.sh replaces rounds2 and keeps the 21:45 first wait (LA_BENCH_START). la2b_chain.sh runs la2's last three arms (mdA2, fA1, fB1) at a 1200 s hold each, on the same exe as la2's first arms (no redeploy), then la3..la5.
  - la3's fc5 limit 5400 -> 3600 (game 4800 -> 3300): 5400 s is past any window's 75-min hard stop, so it could never start.
  - la11's holds were also cut: det 3900 -> 2400, cold 2100 -> 1500, near-gate arms 3000 -> 1200. la11 now waits on rounds3.
  - la2b took all four slots at 23:46, on its first try.
- Tree all redeployed at 4c2d0ff514 (12-08 00:30, deploy-6.log) for DH scorecard's hv8c/d/e (Manager: the DH comparison shows tonight's fixes). la3 was stopped before it launched and restarted with la4-la5 as rounds4.sh, on the new exe. la11 waits on rounds4. alldev is not rebuilt (dev daf3c17b5 baseline). Tree all is not rebuilt again until DH scorecard's paired arms are done.

### 12-08 02:3x: DH scorecard's ahead on tree all (4c2d0ff514): FAIL both arms
- hv8full, pack off, view 16, lod 256: warm tfall8 34/100 fast s below ring+64 (min 0 cube at 120 b/s); cold tfallcold8 18/18 below, median 80.
- Not generation (server 0.06 cores, wanted/gen ~0). Near meshing: to_mesh median 634 (max 1059) and **held equals to_mesh** while meshing median is 0:
  the cubes sit in `held`, not in the mesher. Next: find what holds them (neighbour/light wait) while flying; files in images/act-cost/2026-12-08/tfall8, tfallcold8.
- DH scorecard's paired arms done; its never-visited arm tfallnw8 (hv8e) still runs on tree all: tell DH scorecard before any rebuild. No dh_done yet (no code past 4c2d0ff514, so la11 won't rebuild).
- 02:4x, read of tfall8 (correction to the line above): `held` is only already-drawn cubes marked again (`bump` puts a cube in `settling` only when `shown`),
  waiting the remesh_settle window (200 ms, cap 800). to_mesh == held means **no new cube waits to mesh**: near meshing is not the bottleneck.
  - 86 b/s seconds: ahead stops at 248 = the ring's last sample (columns at the load edge, under far tiles): a metric artefact, not a gap.
  - 218 b/s seconds: real near gaps (ahead 0-150, up to 81 missing columns in the cone within 128) while client settle/to_mesh-new/meshing and the
    server's wanted/gen/insert/unsent are all ~0: the missing cubes are in **no queue the line counts**. Candidates: the server's view/announce
    cadence (`unload_unused` and announce every 10 ticks), storage reads of the imported world (headers async), the GPU terrain thread's hand-over.
  - Next (needs a tree all rebuild, so after DH scorecard's tfallnw8): ahead line split "cube" into covered-by-far-tile vs bare, and count cubes
    the client view holds but never received (server told vs sent vs arrived), to name the stage.

### 12-08 04:xx: the 20x gap is the server's far send cap (imported worlds)
- In an imported world the client cannot generate near cubes; they come only through `server::load::send_far`, 256 storage
  reads a tick (`FAR_PER_TICK`, 5120/s). The fast view cut (`note_pace`: view NEAR=2 above 40 b/s) leaves saved cubes to it.
- tfall8 fast leg 531-577 s: far send loads 3900-4470/s every second (the cap at ~16.5 ticks with loads), the lock held
  only 15-60 ms/s (~4 us a read); tfallcold8: 31 of 38 s at the cap, 100 ms/s held (~25 us). Needed at 218 b/s, view 16:
  ~450 new columns/s x ~24 cubes = ~10k cubes/s; at 86 b/s ~4.3k, right at the cap: matches where ahead fails.
- 61b5784d8: `core:far_send_ms` (8 ms a tick, at most 4096; 0 = 256 as before), the `far send:` probe line once a second
  (read, sent, ms, ticks stopped with cubes left, told-not-sent in view by 64-b band, nearest), `lod ahead:` far/bare split
  (+ bare_none: bare columns with no cube here), far-covered columns in the ring's last 64 b no longer fail.
- ahd_chain.sh: tree E:\lod\ahd (clone of all + its target copied), DH's tfall8 route; aA far_send 8 / aB 0 in A B B A, sA seed 1.
  rounds4 stopped after la4 (la5 and la11 wait: Manager put this first).

### 12-08: design, far send off the tick (Manager: ready when ahd's aA lands)
Today `send_far` (server tick) pops `to_send_far` nearest-first and, per cube not loaded, takes the storage lock and runs
`Storage::load` = `load_raw` (region read) + `RawCube::decode` (decompress, ids) all under the lock, then
`restore_cave_biomes`, `catch_up_edits`, `send_terrain_cube`. Cold that is ~25 us a cube on the tick.
Plan (`core:far_send_async`, default on; 0 = today's path with `core:far_send_ms`):
1. **Order**: the tick keeps one `FarQueue` per player: told cubes in view not sent, scored by the client's own finish
   score (`terrain_gpu::cube_score` against the stretch camera -> lead point, the lead from `note_pace`'s smoothed
   velocity, ~1.5 s ahead) + height off the player's, re-scored when the player moved a cube or the lead moved 16 b.
   Cubes behind and out of view drop out (as `to_send_far` does).
2. **Readers**: a pool of 3 threads like `read_header_later`'s (crossbeam channel, weak `Storage`). The tick hands them
   the best N not yet asked, keeping at most `IN_FLIGHT` (~2048) asked per player. A reader takes the lock only for
   `load_raw` (one region read, µs), lets go, then decodes and `restore_cave_biomes` off the lock (content + seed are
   static), and sends `(player, dim, pos, epoch, Cube, entities)` back. A job whose column left the view (an atomic
   view centre/radius per player, like the client's `left_behind`) is dropped before reading.
3. **Tick**: drains the done channel each tick (no time budget needed: send is a serialize + queue), skips cubes sent or
   unloaded meanwhile, takes `dim.snapshot` instead when the cube got loaded in the meantime, runs `catch_up_edits`
   (edits since the read are on the tick, so nothing races), `send_terrain_cube`, marks `sent` / `provisional` as now.
   `loaded(dim, pos, cells, hash)` (unknown content, write-skip hash) goes back under the lock on the tick in one batch.
4. **Epoch**: a dimension change or teleport bumps the player's epoch; stale results are dropped.
5. **Probe**: `far send:` gains asked, in flight, read µs per cube on the readers, queue wait, and the told-not-sent bands
   stay. Pass: at 218 b/s cold, told-not-sent within 128 b stays 0 and `lod ahead:` has no bare column in the cone.
Risks: storage lock contention with the server's own cube loads (readers hold it only for the raw read; `cube load`
waited 254 ms in tfall8's whole run), memory of in-flight cubes (2048 x ~20 KB = 40 MB worst), and the client's intake
of ~10k cubes/s (watch `lod ahead:` bare_none vs far, and client settle/light). Seed worlds barely use this path (only
modified cubes), so the sA arm tells whether anything else holds a 20x flight there.
- 12-08: Near/far handover's cg1 runs on lodall acbb6880f + claude/cube-ground 4ec0c50f7 (d0f5410e1 `core:lod_cube_ground`:
  per-cube layer bits only once the column's ground shows; 4ec0c50f7 `core:import_guesses` 0: no client guesses in an import),
  tree E:\lod\gh. To merge into lodall when their A X A + G arms pass (they send the numbers).

- Far tree cover merged to 3b18c23e2 (12-08, merge 4340d3076): 03c312b2b grove ground only after the cheap tests (ftc21 on the 5090: 32 ms a tile on average, worst 358 ms; was ~820 ms median), 4982bd1b2 a tile shown at the 10 s cap keeps its canopy colour till its groves come, 3b18c23e2 grove jobs tracked per tile and resent if lost. Conflicts with far-slab resolved in far_lod.rs: build entries carry (key, Slot, heights, flags), the level word is level | bits 8-9 (CPU groves, groves waiting) | range record << 16, palette keeps farwater's flat bit; forest.rs takes the lazy ground check. Clippy and shadercheck clean. 87de1393e (nearest/in-view grove queue) and 5ab960395 (bare-time log) wait for ftc24. Not in the ahd exe (built at acbb6880f).

- Far GPU table merged (12-08, Manager; claude/far-gpu-table 82a4298ca, `core:far_gpu_table` off by default): la1 record ms 1.06 -> 0.69 fly, 1.50 -> 1.12 at 20x; no new holes frame by frame; check mode 0 GPU-less buckets over 4389 lines. One conflict in world_render.rs's far records: lodall's slow-frame probe (`far records slow:`) kept, now run over `walk` (the tiles the table doesn't hold, or all of lod_draw with the table off), then the table's check block. Clippy and shadercheck clean. Not in the ahd exe.
- core:debug_no_draw_count merged (12-08, far-gpu-table 196f17788, off): forces the no-draw-count caps on a GPU that has counts and logs "capped draws missed"; nothing changes with it off. Clean merge, clippy clean. Proof run fgt_cap_chain.sh on Far uploads' lflight tree.
- cube-ground merged (12-08, Near/far handover; d0f5410e1 core:lod_cube_ground on, 4ec0c50f7 core:import_guesses 0, ec306ce93 loaded fires without guesses): cg2 A X A + G passed; G/G2 no walls or voids frame by frame, popdetect 8/22 vs A2 258; ahead bare_none G 0, G2 7 (A 23, X 24); far-waiting spot-seconds in the cone rise with guesses off (~400-480 vs 4-24), which the faster far send (ahd) should cut. Runs images/handover/2026-12-08/cg2G*.
- Queued: cube-ground 4fc60a0b7 (core:import_wait_ms 2000: no guesses till LodFar after a join or dimension change); merge on Near/far handover's READY after cg3 (G / W0 / G2 with the join).
- DH scorecard 12-08: tfallnw8 landed 07:15; E:\lod\all is free to rebuild (next: the timing-round build at lodall head, with la11).
- tfallnw8 (DH, lodall 4c2d0ff514, before cube-ground) at x20cold: snowy taiga with a frozen river at the far stop 9.0-11.6 s (guesses: "saved guesses 12505..48060 cubes"), black voids ~f120 and f336-360, white fog behind for ~0.3 s at the 180 turn (f702-720), a black box on the water f726-744 (images/act-cost/2026-12-08/tfallnw8/rev/t11_3.png). Guesses and voids: cube-ground (5c1023e91). Fog behind: open, mine (far tiles behind not drawn on a fast turn). Box: re-check on the timing build. DH reruns tfallnw8 on it.
- ahd aA1 (12-08 07:35, async 1, ms 8, hv8full tfall8 route, far cache cleared): FAIL narrowly. Ahead median 4096; 1 fast s below ring+64 (min 104 b cube at t 22 s, 289 b/s); cone128 waiting 3 s (cube 4, far 8 spot-s); bare_none 0 (tfall8: bare 0-150 b the whole leg). Far send 3960/s median, max 13312 (tfall8 pinned at 5120); told-not-sent within 128 max 0; readers 7 us a read, in flight max 1366. Server tick 0.89 ms avg; spikes to 374 ms every 30 s even at rest are the autosave (cube save lock max 89.9 ms), not the far send.
- base:snow_cover=0 (Far tree cover 12-08, claude/snow-cover 36415eedf, cut from dev, not in lodall): turns seasonal snow and far dusting off for comparisons; ignored with a warning on builds without it. Not added to ahd mid-chain (A/B arms must match); new lodall chains add it inside their one --config list once lodall carries it.

## Bar from 12-08 (Ronald via Manager)
Cold 20x must look like DH with every LOD already loaded (full distance, trees, everything), and warm perfect too. DH scorecard films a fully loaded DH reference after tfallnw9 and scores our cold and warm arms against it; done = cold matches that reference frame by frame, not only beats dev.
- far-tree-cover 5ab960395 merged (12-08; 87de1393e grove queue nearest/in view first, one job per tile; 5ab960395 bare-time log): ftc24 stills 21.6 ms a tile, worst 80 ms (ftc21 32/358, 4 cap hits), 0 tiles shown without groves, one lost job resent. Its fly film did not run (bench window); Far tree cover films it after ftc25.
- far-gpu-table 16c4da45b merged (12-08; 5162c4a28 FarTable::growth, 16c4da45b CubeTable::growth): room in no-draw-count caps for places made drawable since the slot count; only the capped path (phones, core:debug_no_draw_count). Forced cap on the 5090: capped draws missed 0 (was up to 1834 far, 441 cubes), check GPU-below-CPU 0, aba2 capped fly 0 swaps (8 flicks at f854 before).
- far-table BA set (Far uploads, 12-08 09:27): E:\lod\lflight at lodall 3b642fdb803 (weft.exe 09:27:15), arms wT2 wF2 cF2 cT2 alone, timing CFG + core:far_gpu_table=0/1; fgt_ba_chain.sh.
- 5090 order (Manager 12-08 ~09:30): la4 A2, ahd, E:\lod\all deploy + tfallnw9, then DH loaded reference and our cold/warm arms; Far uploads pauses its BA set after wT2. E:\gpu.prio.lodall SET by me: delete it (del E:\gpu.prio.lodall) once ahd and the all deploy are done, and tell Far uploads to resume only after DH scorecard says tfallnw9 landed (FU holds wF2 cF2 cT2 till then).

## Testing fast (Ronald 12-08, session-crew SKILL.md)
lodall is the LOD round's branch: proven-safe and off-by-default changes merge here; one timing set per round on this build; bisect only when it measures worse; AB+BA alone pairs only for a change that moves timing by itself, final candidate only. Picture checks move to DH scorecard's ~2 min standard route (shared slots) once it exists; alone only for frame times, loading (ahd, join) and benches. ahd (loading) stays alone; la5/la11 get folded into the round's one timing set instead of running as their own chains.
- farbook 6d6d1c46b merged (12-08, Far bookkeeping; merge c9b588e96): 7 settings default on (quad_src_set, inbox_sort_once, room_batch, level_sums, cut_log_set, first_shown_set, morph_hoist), new diag parts lod trim/request/frontier (release, cover, change, fades, first shown, morph). fb2: no measurable frame change; fb4: "lod frontier: morph" max 160-180 ms at world open = morph_grid N^2 x 1156. Timed in this round only: read "lod frontier: morph" max (expect ~0) and the 170-190 ms frontier-change frame ~32-35 s in.
- Whole-tree pops in fb2 (x5 569, 701, 969...): imported far tiles draw none of the import's own trees, then cubes bring them in one frame. Far tree cover takes option (a) after ftc25/ftc27: imported far tiles draw the saved trees' canopy from chunk data like DH. Touches the far tile build: agree the seam with them when they come.
- cube-ground 4fc60a0b7 merged (12-08): core:import_wait_ms 2000, no guesses till LodFar after a join or dimension change. cg3: all arms "told true, imported true; cubes asked before it 0", LodFar 13-24 ms after reset; no wrong cubes. Pop scores G 1256 (spawn city after a 3.7 s join frame) and W0 1613 (far tiles turning real at 20x steps) are not guesses: watch both in the round.
- Handover list item (Manager 12-08): cg3G x20cold f997->998 (16.63 s), images/handover/2026-12-08/pd_cg3G/ (also f109, f921, f72, f858). Seen full size: the whole lower half swaps far->near in one frame. The far version has a smooth cliff skirt and flat opaque shallow water; the cubes show translucent water with the seabed ledges under it, and the shorelines of the front islands shift. Two parts: (1) a large region handed over in one frame at a 20x step (no fade); (2) far water/seabed does not match near water (far water depth/colour vs the cubes' see-through water). Score on std_route once it exists; candidate fixes: lod_stand_in (Far tree cover's A/B), a handover fade, far water depth matching the near water.
- f998 owners (Manager 12-08): (2) far water depth/colour vs near water -> Near/far handover (agrees the seam, hands back for the round); (1) handover fade -> me, with the round.
- far-water-match (Near/far handover): f1361904b core:far_water_behind, world.wgsl only (fs_lod_surface, fs_lod_far_water, far_bed_behind); flag in scene.behind.w bit 16 (1,2,4,8 taken); water writes alpha 1 after mixing, the fade need not read it. Comes back after their proof, merged over lodall head.
- E:\lod\all round build (12-08 10:33): lodall a7ccd0046 (BUILD OK, weft.exe 10:33:58): cube-ground + import_wait, async far send, far-tree-cover queue, farbook, far-gpu-table (off), cap growth. DH told for tfallnw9. la4 landed 09:44 (A2 pass=2).

## ahd result (12-08 11:25, E:\lod\ahd acbb6880f, hv8full, tfall8 route, far cache cleared, pack off, view 16)
| arm | send | told-not-sent within 128 b (fast s with any) | 64-128 max | 128-256 max | ticks stopped with cubes left | far send /s med (max) | server tick avg (max tick) | cone128 waiting s | below ring+64 s |
|---|---|---|---|---|---|---|---|---|---|
| aO1 | 256 a tick | 16 | 276 | 5601 | 1450/1960 | 4198 (5120 cap) | 3.65 ms (462 ms) | 7 | 2 |
| aO2 | 256 a tick | 16 | 258 | 6346 | 1450/1940 | 4198 (5120 cap) | 3.38 ms (454 ms) | 8 | 2 |
| aS1 | on tick, 8 ms | 1 | 118 | 4433 | 57/1960 | 3960 (15915) | 2.81 ms (226 ms) | 0 | 2 |
| aA1 | async readers | 0 | 0 | 928 | 15/1960 | 3960 (13312) | 0.89 ms (72 ms) | 3 | 1 |
| aA2 | async readers | 1 | 429 | 7008 | 20/1940 | 3960 (11088) | 1.14 ms (311 ms) | 2 | 1 |
| sA1 | seed 1, async | 0 | 0 | 0 | 0 | 0 (client generates) | 0.28 ms (6.5 ms) | 0 | 1 (far, at 572 b/s) |
Async keeps the told backlog near zero and the tick under ~1 ms; the old cap leaves 16 fast seconds with unsent columns 64-128 b ahead. aA2's one bad second (ahead 0, 429 unsent within 128) is t 13.9 at 1097 b/s, the route's opening /tp arrival, not the flight; aA1's is 104 b at 289 b/s. The remaining 1-3 s of cone waiting is the client (cube kind) after arrival. Max-tick spikes every 30 s, also at rest, are the autosave (cube save lock up to 90 ms), not the far send. Default stays core:far_send_async 1 (already in lodall).
- Handover list item (Far tree cover ftc27, 12-08, fl_medium x20, far-tree-cover e2af8da4d = lodall + nothing new): f946->947 (15.78 s), images/act-cost/2026-12-08/pd27far_fl/ftc27fla_x20_top1_f947_15.78s.png. Seen full size: the whole view goes in one frame from flat-shaded, untextured triangle land (coarse, palette colours, faceted) to textured cubes/near land with sand, snow, stone. Not trees. Same family as cg3G f998 (a big region handed over in one frame at a 20x step) but worse: the far version here has no textures at all at that range. To check: which far level/path draws flat-coloured facets this close at Medium (detail 3 dist_rule?), and why it covers the cube range at a 20x step. Mine, with the handover fade.
- 12-08 12:36 tfallnw9 landed on E:\lod\all a7ccd0046 (DH scorecard: exit 0, x20cold.mp4); Far uploads told to resume its BA set on lflight. DH scoring it frame by frame against tfmcnw8 (turn fog, black box on the water).
- 12-08 tfallnw9 review (DH scorecard): black box on the water, snowy-taiga guess, voids at ~120 and ~336-360 GONE (cube-ground + import_wait). aba2 118 events (9 flicks) vs tfallnw8 176 (22), DH tfmcnw8 154 (15). ahead.py still FAIL: median ahead fast 2032 (was 88), min 0, 8 s below ring+margin (6 far, 2 coarse; was 16 s, 14 cube); told-not-sent median 0, max 14351. Sheets: images/act-cost/2026-12-08/tfallnw9/rev/.
  - Turn fog still there (frames 701-729, 0.47 s, lower-half 82->122->82, same as tfallnw8). Cause: the pick after the 180-degree turn is a "cut" (forward dot < 0), which cleared the frontier, so every far tile counted as first shown and faded from the fog colour for core:lod_first_fade_ms (500). Fix: core:lod_cut_keep (on): all around, a cut keeps the shown tiles; facing only, a cut shows at once. The darker stepped water rectangle in the near disk at 706-724 is the near water against the fogged far water: should go with it. Needs a tfall run to confirm.
- 12-08 12:44 E:\lod\all deployed at 47cf38b499 (cut_keep). DH scorecard's hv8i A/B queued: tfallnw10 (defaults, cut_keep on) vs tfallnw10off (core:lod_cut_keep=0), cold, alone; checks lower-half luma 690-760, water rectangle 700-730, aba2, ahead.py.
- 12-08 far-water-match merged (ff to 9acfd91ad, core:far_water_behind on): far water drawn over the far ground behind it with depth falloff, so shallow bands/ledges show like the cubes (fw1_bay_crop.png: on matches cubes). hv7imp cold 20x on/off: popdetect 11/11, aba2 141/140. Clippy + shadercheck clean. Left: far water 5-13 levels darker than cube water, no wave texture (one-line lift if the round shows it); straight-edged grey-blue/teal seam at frames 720-760 in both arms = biome water tint, not this. NOT on E:\lod\all yet (hv8i runs 47cf38b49; deploy after it so the A/B stays one build).
- 12-08 far-water-match round 2 merged (ff to a0b601a9d): core:far_water_behind 2 default (CPU tiles' wet ground not darkened twice), core:far_water_debug (checks only). fw2 mean diff vs cubes: bay 1.9 (1: 8.5, 0: 6.1), 720 spot 3.5 (1: 7.5, 0: 7.7). Seam at 720-760: far-data depth boundary (lake 1-3 blocks deep where cubes stop even at view 32), not shader/tint. Also removed the dead duplicate `mask_short()` read (the merged mask reads core:mask_short by name itself). Deploy after hv8i.
- 12-08 clear-air + snow-cover cherry-picked (not merged: both branches sit on a newer dev with mouth-speed, tall-grass art and land.rs changes, kept out of the round's build): d7c178021 = 36415eedf (base:snow_cover), 93febda33 = 6860e8387 (core:test_clouds, core:test_fog, pack slot 190). All default on = no change unless a run sets them. Clippy (engine + base) and shadercheck clean. Chain configs can now add base:snow_cover=0. Deploy to E:\lod\all after hv8i, with far_water_behind 2.
- 12-08 lod-grounds-trim e200d9a32 merged (Manager via Far height morph): morph grounds kept only for frontier + 2 levels of ancestors/descendants + running fades (Ultra mm_legs b t t b: 26-28 MB -> 15.5-16 MB; flaps within noise). Grounds feed only the morph (morph_grid / FineIndex), so cube-ground and far water are untouched. To check in the round's film: popdetect + ridge stills (a dropped ground fades in without the slide).
- 12-08 15:04 tfallnw10 (47cf38b499, lod_cut_keep on, cold): turn fog GONE. Lower-half luma 690-760: 81->83 at 701, then flat 82-79 (tfallnw9: 82->122, fading to ~729). Frames 700-747 by eye (checked full size): no white, no stepped water rectangle. 2 fps strip: no voids, taiga or black box. Off arm tfallnw10off running; aba2/ahead.py at hv8i's end. Deploy E:\lod\all (far_water 2, clear-air, snow-cover, grounds-trim) once DH says hv8i done.
- 12-08 tfallnw10 x20cold.mp4 breakdown for Ronald (Manager ask): one hitch = 263 ms main-thread stall in sounds/queued at 544.26-544.52 (clip frames ~430-446, camera jumps ~57 b; capture "15 repeated"), every other second max <= 15 ms. Probe 2e: sounds queued log + sounds/pick, sounds/file spans (to name it in the round). Late loads: outbound ahead=0 (far tiles within 128 b the whole leg), steps at 120-400 b frames 100-205 (shorelines reshape far->cube), 447 (water texture + forest at ~200 b); return leg frames 1050-1163 castle towers popping at 120-180 b (cubes dropped behind on the way out, to_mesh 1485, server tick max 77 ms). Flicks: 109, 177-202 (6), 1081, 1097, 1160.
- 12-08 ~15:30 Manager's four items:
  1. Sound stall fix: claude/sound-start e85bd2b2c, merged fc92f62f9 (core:sound_start_ms 4, core:sound_starts_per_frame 32; new files stat-ed on the reader thread, Done::Stream). Round deploy restarted at fc92f62f9.
  2. Handover fade: far dithers out per column already (cubes_have, lod_fade_ms); cubes never dither in, and later cubes in a shown column (towers) get no fade. Design: cubes dither in as the complement, per-cube "new" layer bits; brief in side-session-notes/cube-fade-in-brief.md; card "Cube fade-in" proposed (peer turn can't start sessions); Manager to pick the builder.
  3a. Keep passed cubes: advised against for tfall (mask covers view+3 only; 20x turn-back trail ~2 km, ~5x the ring's cubes; the return was mesh-queue bound). Offered a timed-keep setting if still wanted.
  3b. Structure tops plan: side-session-notes/structure-tops-plan.md, sent to Far tree cover (don't start).
- DH hv8i: cut_keep A/B confirms (turn luma on 81-83 flat, off 82->122); aba2 on 111 (10 flicks), off 123 (14). ahead median on 144 vs off 1920 = outbound cube-arrival variance (on: ahead 0 for 8 fast s, off 4), not kept tiles.
