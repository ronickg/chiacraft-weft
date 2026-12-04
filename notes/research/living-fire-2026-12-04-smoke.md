# Campfire smoke lit like the room (12-04)

The plain campfire arm (cf_on, 12-03) showed the smoke as glowing white puffs, sRGB 238 212 156,
over a floor of 194 101 1; with `base:look_auto_exposure=0` (cf_dark) the same smoke was brown,
132 69 11. Particles took a lamp's light in full (`particle_light`: `block_light` of the cell's level,
no slant): smoke starts in the fire's own cell, level 15, the light's yellow-white, as if it were a
surface facing the fire. A dark room's exposure lift (up to 2x) then pushed the light grey past the
curve's shoulder to white, and the bloom spread it.

Change (`particle.wgsl`): the lamp's light on a particle as the room's surfaces take it (`fire_lit`,
`FIRE_GAIN`, so smoke flickers with its fire), at half (a sprite faces the camera, not the lamp; smoke
scatters all round). Sky and sun unchanged, so smoke by day is the same. Before/after: cf_on of the
12-03 build against cf_on of this branch (images/living-fire/2026-12-04/smoke_on).
