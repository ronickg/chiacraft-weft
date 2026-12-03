# HDR lime crowns and the far veil (branch hdr-veil, 12-02)

From the Mac look test (`notes/crew/mac-look-test-1202.md`): close crowns and grass a flat lime with the HDR world on;
`core:bloom 0` moved the exposure; a pale veil on far spruces at ft0 that the fog and air pins did not move.

## What changed

- **Exposure metered with the bloom off** (engine, `post.rs`, ENGINE_CHANGES row): the bloom pyramid is also the
  exposure meter, so `core:bloom 0` left the exposure at its fixed default. The pyramid's down passes now always run to
  `METER_LEVELS` (6); the bloom's up passes only when the bloom is on. With bloom 0 the frame is still darker: that
  is the bloom's own light (Bliss's: mixed in by the bloomy fog and added, `chain_light`), not the exposure.
- **The HDR sun 0.4 toward grey** (`look.wgsl` `sun_white`, in `land_sun` and the palette's HDR sun), its brightness
  kept. `base:look_sun_white` sets it (0 as made, 0.0001 Bliss's whole 4300 K through the air, 1 white). Taking out
  only the air's reddening (round 3, aa34490db) left view A lime (124 132 88), so the whole colour it is.
- Sweep knobs, as made by default (left in for later tuning): `look_hejl_white`, `look_exposure_lift`, `look_hue_keep` (`look_chain_sat` dropped at the merge: dev's `look_saturation` does it)
  (none chosen: exposure, the white point and hue keeping only made the lime darker or lighter).

## Why (PC 5090 sweeps, `~/Coding/chiacraft-archive/tester-tools/hv1202/`, sheets in
`~/Coding/chiacraft-archive/images/hv1202/2026-12-02/sheets/`)

- Demo world vs Bliss (Ronald's settings, DH), same poses: at noon ours as made matches Bliss (F2 whole frame
  114 140 173 vs 112 141 175; canopy luma 91 vs 95, snow 164 vs 170). At 08:00 (F1) our near land was yellow, 90 96 77
  against Bliss's 71 83 89; the sun 30-45 degrees up came out too orange (the air's colour along its path).
- View A (the Mac test's spot, 15:00, our spring foliage): 128 132 82 as made, the lime. Exposure 0.8, white 5 and
  hue keep leave the hue; the sun's colour toward grey turns the crowns green with dark sides (`r2_viewA.jpg`).
- Round 1's resets set `look_exposure 0`, clamped to 0.5: every shot after its exposure step ran at half exposure
  (gen.py fixed; round 2 is clean).

## The far veil (ft0): Bliss's air, not a stray term

- It is the air term of the one fog (Rayleigh + Mie x `BLISS_AIR` 30 = Bliss's 24 x Haze_amount 1.25 with DH), checked
  against Bliss's source (`overworld_fog.glsl` 257-267): the same coefficients (sky Rayleigh, fog Mie 3e-6), the same
  floor, the doubled sun phase, the sky light (`averageSkyCol_Clouds / 30`) and the grey dimming.
- The pins do reach the shader live: `look_air_haze 0.0001` removes the veil completely (F1, F2, ft0). The tester's
  pins were 0, which `look_opt` reads as "as made" (pin 0.0001 for none). `look_debug 3` is drawn through the tone
  curve, so its 0.54 / 0.74 are not opacities.
- At tick 2000 Bliss's fog hour weights are all noon: no fog, only the air (`look_fog_amt 0.0001` changes nothing).
- Against Bliss at F1/F2 our far land is no more veiled (F2 far dark10 30 62 129 vs Bliss's 46 73 138; F1 Bliss's
  is hazier). The morning veil's lilac-grey is the warm sun's Rayleigh light; with the sun 0.4 toward grey it turns
  bluer, toward Bliss's.
- Nothing changed in the air: lighter far haze is `base:look_air_haze` (0.5 halves it), a look choice for Ronald.

## Proof (round 4, 1d92cfb3d on the 5090; sheets `proof_*.jpg` / `.txt` in the folder above)

| shot | before (Bliss's whole sun) | after (0.4) | Bliss / HDR off |
|---|---|---|---|
| view A (15:00, the lime) | 128 132 82 | 120 133 96, green crowns, dark sides | HDR off 86 100 65 |
| F1 demo 08:00, whole frame | 146 149 151 | 137 150 169 | Bliss 141 149 163 |
| F1 near land | 90 95 77 | 80 96 98 | Bliss 71 83 89 |
| F2 demo noon | 114 140 173 | 107 140 181 | Bliss 112 141 175 |
| canopy demo noon | 88 92 89 | 83 92 97 | Bliss 82 98 99 |
| Bliss spot 08:00 (seed 1) | 113 141 168 | 105 142 177 | HDR off 111 133 141 |

Left: the sun's glow in the morning haze is now white-blue where Bliss's is cream (the air takes the same sun);
noon and snow a little bluer than Bliss (within 8 of 255). The exposure is Bliss's (it matches Bliss's luma on its
scenes within 1-6), so our own world stays brighter than HDR off (view A luma 127 vs 95). View A/B with HDR off at
launch did not run: `until warmed` never passes with the HDR world off (the Mac test's own HDR-off shots stand in).

## Bliss's sun (12-02, branch f2-forest)

Ronald: "Yes, Bliss's sun". `look_sun_white` as made is now 0 (Bliss's whole 4300 K through the air); 0.4 cast the demo
world's crowns blue-grey against Bliss's (hv1202 round 6, F2 near leaves 51 78 28; Bliss's sun 56 77 19; Bliss 68 92 19).
The veil and the rest unchanged. Before/after in round 7 (`sheets/r7_*`).
