# far-cover: PAUSED (12-04)

Ronald's ask: where the grass tufts must stop, darken the far ground by its plant cover.

On this branch:
- 4258b50ea (pack, world.wgsl `vs_lod`): a far plant record past the tufts' reach becomes a
  hash-jittered dark square on its cell (`FAR_COVER_*`), left out of the shadow pass.
- da85bd5a9 (engine, lod.rs): level-0 tiles run the far plant pass with no surface cover hook.
- 060855e17 (engine, lod/detail.rs): cross plants (tilted planes) make one far plant record.

Why paused: no far plant face was drawn in any run (hv1202 r40 imported world, r42 and r43 our
own world seed 1; face classes show no yellow).
- Imported worlds have none by design: saved LOD columns drop plants (`lod_tops::drawn`).
- Our own world still had none after 060855e17: an unknown third cause, in what the pass reads
  (the height it samples, or the columns check skipping the cell).

Next step, not another fix: one build that logs the plant records per level-0 tile, then one
own-world run (hv1202 ours43.txt, chain43.sh). Only once it draws: the top plant in saved columns
for imported worlds (Manager 12-04), with its ENGINE_CHANGES line. Not ready; not merged.
