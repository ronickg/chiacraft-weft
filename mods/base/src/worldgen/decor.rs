//! The decoration after the terrain and trees: plants, flowers, the floor's layers, clay, ponds
//! and the sea bed's plants.

use super::*;
// Ours, not `crate::blocks::MUSHROOMS` (upstream's mushroom list).
use super::statics::MUSHROOMS;

/// chiacraft (finish pool F5, 12-02): whether decorate times its parts in one cube in 16 and logs
/// them (`decorate lap`) every 4096 timed cubes; `base:decor_lap`, on the Developer page, off. Only
/// a measure: the same blocks either way.
pub static DECOR_LAP: Config<bool> = Config::named("decor_lap");

/// Decorate's time by part (`DECOR_LAP`): each `enter` closes the part before it, so a column that
/// leaves its loop early leaves its time with the part it left from.
mod lap {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Instant;

    pub const START: usize = 0;
    pub const WATER: usize = 1;
    pub const ROLL: usize = 2;
    pub const NEAR: usize = 3;
    pub const LOOSE: usize = 4;
    pub const POND: usize = 5;
    pub const WILD: usize = 6;
    pub const PLANTS: usize = 7;
    pub const CLAY: usize = 8;
    pub const MOSS: usize = 9;
    const N: usize = 10;
    const NAMES: [&str; N] =
        ["start", "water", "land roll", "below+near", "loose+steep", "pond+shore", "floor+wild", "flowers+grass", "clay", "moss"];
    static NS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
    static HITS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
    static SEEN: AtomicU64 = AtomicU64::new(0);
    static TIMED: AtomicU64 = AtomicU64::new(0);

    pub struct Lap {
        at: Option<Instant>,
        cur: usize,
        ns: [u64; N],
        hits: [u64; N],
    }

    impl Lap {
        pub fn new(on: bool) -> Self {
            let at = (on && SEEN.fetch_add(1, Relaxed).is_multiple_of(16)).then(Instant::now);
            Lap { at, cur: START, ns: [0; N], hits: [0; N] }
        }
        #[inline]
        pub fn enter(&mut self, part: usize) {
            if let Some(t) = self.at {
                let now = Instant::now();
                self.ns[self.cur] += (now - t).as_nanos() as u64;
                self.hits[part] += 1;
                self.cur = part;
                self.at = Some(now);
            }
        }
    }

    impl Drop for Lap {
        fn drop(&mut self) {
            if self.at.is_none() {
                return;
            }
            self.enter(START);
            for i in 0..N {
                NS[i].fetch_add(self.ns[i], Relaxed);
                HITS[i].fetch_add(self.hits[i], Relaxed);
            }
            let n = TIMED.fetch_add(1, Relaxed) + 1;
            if n.is_multiple_of(4096) {
                let total: u64 = NS.iter().map(|a| a.load(Relaxed)).sum();
                let parts: Vec<String> = (0..N)
                    .map(|i| {
                        let ns = NS[i].load(Relaxed);
                        format!(
                            "{} {:.1} us ({:.0} %, {:.1} a cube)",
                            NAMES[i],
                            ns as f64 / n as f64 / 1000.0,
                            100.0 * ns as f64 / total.max(1) as f64,
                            HITS[i].load(Relaxed) as f64 / n as f64
                        )
                    })
                    .collect();
                weft_sdk::info!("decorate lap: {n} timed cubes, {:.1} us a cube: {}", total as f64 / n as f64 / 1000.0, parts.join(", "));
            }
        }
    }
}

/// The share of a column that grows a flower and grass (`decorate`'s plant roll): a meadow noise
/// (0 to 1, patches some 14 blocks across) thickens the grass where it's high and thins it where
/// it's low, the biome's cover on average; flowers come in patches of one kind where it's highest.
fn plant_chances(seed: u64, wx: i32, wz: i32, b: u32) -> (f64, f64) {
    let meadow = ((fixed::perlin2(fixed::seed32(seed, 0x3EAD), wx * 16, wz * 16, 14 * 16) + 4096) as f64 / 8192.0).clamp(0.0, 1.0);
    let grass_chance = (GRASS_COVER
        .on_biome(b)
        .unwrap_or(vitals::forage::GRASS_COVER_ELSE) as f64
        * (0.35 + 1.3 * meadow))
        .min(0.9);
    let rich = FLOWER_RICH.on_biome(b).unwrap_or(0.0) as f64;
    let flower_chance = if meadow > FLOWER_MEADOW - 0.1 * rich { 0.06 * (1.0 + rich) } else { 0.004 * (1.0 + rich) };
    (flower_chance, grass_chance)
}

/// The flower on soil (0 for none): the biome's own (`vitals::wild::FLOWERS`), else its `FLOWERS`
/// (another mod's biome), else dandelions and roses.
fn soil_flower(seed: u64, wx: i32, wz: i32, b: u32, h: u64) -> u32 {
    let kind = flower_kind(seed, wx, wz, h);
    crate::wild::flower(name_of(abi::entry_kind::BIOME, b), wild::Ground::Soil, kind).unwrap_or_else(|| {
        FLOWERS
            .on_biome(b)
            .map_or_else(|| [DANDELION.id(), ROSE.id()][kind as usize % 2], |l| l.pick(kind).unwrap_or(0))
    })
}

/// The grass on soil, and its upper half: part of it two blocks tall where the biome grows it
/// (`TALL_GRASS_SHARE`) and there is `room`, a few herbs among it (`HERB_SHARE`); each kind in
/// patches of one some 5 blocks across (`GRASS_KINDS`, `TALL_GRASS_KINDS`, `HERB_KINDS`: variety B1).
fn soil_grass(seed: u64, wx: i32, wz: i32, b: u32, room: bool) -> (u32, Option<u32>) {
    let double = TALL_GRASS_SHARE.on_biome(b).unwrap_or(0.0) as f64;
    let patch = grass_patch(seed, wx, wz);
    let herb = HERB_SHARE.on_biome(b).unwrap_or(0.0) as f64;
    let tuft = unit(hash(seed ^ 0x2A55, wx as i64, 0, wz as i64));
    let herb = (room && tuft >= 1.0 - herb)
        .then(|| HERB_KINDS.on_biome(b).and_then(|l| l.pick(patch)))
        .flatten();
    if let Some(herb) = herb {
        // Upstream's herbs are one block drawn two cells tall.
        (herb, None)
    } else if room && tuft < double {
        let tall = TALL_GRASS_KINDS
            .on_biome(b)
            .and_then(|l| l.pick(patch))
            .unwrap_or(TALL_GRASS_DOUBLE.id());
        // Two blocks (the tall grass's halves), or one drawn two cells tall.
        match (state_with(tall, "half", "lower"), state_with(tall, "half", "upper")) {
            (Some(lower), Some(upper)) => (lower, Some(upper)),
            _ => (tall, None),
        }
    } else {
        let grass = GRASS_KINDS.on_biome(b).and_then(|l| l.pick(patch));
        (grass.unwrap_or(TALL_GRASS.id()), None)
    }
}

/// The loose thing lying on the column (`first.rs`), if any: on open soil, sand and gravel,
/// thicker on `steep` ground and gravel, under a `crown` and round the `spawn` (`vitals::first`).
fn loose_thing(seed: u64, wx: i32, wz: i32, b: u32, below: u32, steep: bool, crown: bool, spawn: [i32; 3]) -> Option<u32> {
    let ground_u = unit(hash(seed ^ 0x6A0D, wx as i64, 0, wz as i64)) as f32;
    let bony = ground_u < vitals::first::MOST && vitals::first::BONE_LANDS.contains(&name_of(abi::entry_kind::BIOME, b));
    if !(ground_u < vitals::first::MOST
        && (bony || !FROZEN.on_biome(b))
        && (PLANT_SOIL.on_block(below) || SAND_TAG.on_block(below) || GRAVEL.is(below)))
    {
        return None;
    }
    let stony = steep || GRAVEL.is(below);
    let from_spawn = (((wx - spawn[0]) as f32).powi(2) + ((wz - spawn[2]) as f32).powi(2)).sqrt();
    let coppery = COPPER_LANDS.iter().any(|t| t.on_biome(b));
    let antlered = vitals::first::ANTLER_LANDS.contains(&name_of(abi::entry_kind::BIOME, b));
    vitals::first::ground_at(ground_u, stony, crown, bony, coppery, antlered, from_spawn).map(crate::first::ground_block)
}

/// chiacraft (far-cover, 12-04): the plant `decorate` grows on the column at `pos` (its ground's
/// top block), as distant terrain's level 0 draws it (`surface_cover`): a wild plant, a flower,
/// grass or a fern, a loose thing, from the same rolls, without generating the cube. Not the
/// slopes' gravel, coarse dirt and scree, ponds or floor patches, nor anything a trunk or crown
/// beside it decides (its neighbours' heights and the trees aren't known here; hv59: 8.6 % of
/// level-0 cells differed before the loose things and the cube's top row came in).
pub(super) fn far_plant(seed: u64, pos: BlockPos, b: u32, ground: u32) -> u32 {
    let (wx, wz) = (pos.x, pos.z);
    if pos.y < SEA {
        return 0;
    }
    if let Some(thing) = loose_thing(seed, wx, wz, b, ground, false, false, crate::fair_spawn(seed)) {
        return thing;
    }
    if FROZEN.on_biome(b) || !PLANT_SOIL.on_block(ground) {
        return 0;
    }
    if let Some(s) = wild_at(seed, wx, wz, b, wild::Ground::Soil) {
        return s;
    }
    let h = hash(seed ^ 0xF10, wx as i64, 0, wz as i64);
    let roll = unit(h);
    let (flower_chance, grass_chance) = plant_chances(seed, wx, wz, b);
    if roll < flower_chance {
        soil_flower(seed, wx, wz, b, h)
    } else if roll < flower_chance + grass_chance {
        // As `decorate`: no two-tall plant from a cube's top row (its upper half has no room there).
        soil_grass(seed, wx, wz, b, (pos.y + 1).rem_euclid(16) < 15).0
    } else {
        let near = unit(hash(seed ^ 0xFE4, wx as i64, 0, wz as i64));
        let ferns = FERNS.on_biome(b).unwrap_or(0.0) as f64;
        if near < ferns {
            FERN_KINDS
                .on_biome(b)
                .and_then(|l| l.pick(h >> 20))
                .unwrap_or(FERN.id())
        } else {
            0
        }
    }
}

/// chiacraft (forest-floor, 12-07): the floor patch `decorate` lays over the column at `pos` (its
/// ground's top block `ground`) for distant terrain: the block (`FLOOR`) and the share of a cell
/// `span` blocks wide it covers. The same noise and rolls, without the shore test; the trees aren't
/// known here, so the crown term (2x under crowns, 0.5x in the open) is weighed by `crowns`, the
/// biome's share of ground under crowns (the far forest's tree cover, from above): a dense forest's
/// floor is mostly the under-crown roll's, as its real chunks show. At `span` 1 the column's yes
/// or no at that mean chance; wider, the patch noise eased into a share (its patches are some 6
/// blocks across), so a coarse cell is the mean of its patchwork.
pub(super) fn far_floor(seed: u64, pos: BlockPos, b: u32, ground: u32, span: u32, crowns: f32) -> (u32, f32) {
    let (wx, wz) = (pos.x, pos.z);
    let Some(floor) = FLOOR.on_biome(b) else { return (0, 0.0) };
    if pos.y < SEA || !(PLANT_SOIL.on_block(ground) || SAND_TAG.on_block(ground)) {
        return (0, 0.0);
    }
    // `decorate`'s roll: under 2x the cover, the cover 2x under crowns and 0.5x in the open.
    let cover = FLOOR_COVER.on_biome(b).unwrap_or(0.0) as f64;
    let t = crowns.clamp(0.0, 1.0) as f64;
    let chance = t * (4.0 * cover).min(1.0) + (1.0 - t) * cover.min(1.0);
    let fh = hash(seed ^ 0xF1C, wx as i64, 0, wz as i64);
    let Some(f) = floor.pick(fh >> 32).filter(|&f| f != ground) else { return (0, 0.0) };
    let v = fixed::perlin2(fixed::seed32(seed, 0xF1C0), wx * 16, wz * 16, 6 * 16);
    if span <= 1 {
        return if v > 0 && unit(fh) < chance { (f, 1.0) } else { (0, 0.0) };
    }
    // The patch noise's -4096..4096 over a ramp as wide as the cell is against the patches.
    let width = span as f64 / 6.0;
    let patch = (0.5 + v as f64 / 4096.0 / (2.0 * width)).clamp(0.0, 1.0);
    let share = (patch * chance) as f32;
    if share > 0.0 { (f, share) } else { (0, 0.0) }
}

/// Plants and Clay after the terrain and trees filled the cube.
pub(super) fn decorate(g: &mut Gen) {
    let mut lap = lap::Lap::new(DECOR_LAP.get());
    let Some(&cols) = g.columns() else { return };
    let mut cols = cols;
    let seed = g.seed();
    let BlockPos { x: ox, y: oy, z: oz } = g.origin();
    // Ice only on water: a frozen biome's ground one block under the sea has its sea cell iced
    // with nothing under it (`dry_ice`); that ground rises to the sea's level instead.
    if (oy..oy + 16).contains(&SEA) {
        for (i, col) in cols.iter_mut().enumerate() {
            if col.height == SEA - 1 && dry_ice(g, i % 16, i / 16, (SEA - oy) as usize) {
                col.height = SEA;
            }
        }
    }
    let max_h = cols.iter().map(|c| c.height).max().unwrap_or(0);
    let min_h = cols.iter().map(|c| c.height).min().unwrap_or(0);

    // Surface decoration only near the surface, which under the sea is its water's (kelp).
    let top = if min_h < SEA { max_h.max(SEA) } else { max_h };
    if oy > top + 16 || oy + 15 < min_h - 1 {
        return;
    }
    // The world's first place, for the loose things thicker round it (`first.rs`).
    let spawn = crate::fair_spawn(seed);
    // Plant decorations
    for z in 0..16usize {
        for x in 0..16usize {
            lap.enter(lap::ROLL);
            let col = &cols[z * 16 + x];
            let (wx, wz) = (ox + x as i32, oz + z as i32);
            // Floating plants on still, shallow water (`wild.rs`); frozen water is ice. Clay lies in
            // patches under shallow inland water, most in swamps, as real clay settles in still
            // water; the sea's floor is sand.
            if col.height < SEA {
                lap.enter(lap::WATER);
                let shore = shore_biome(g, wx, wz, col.biome);
                let floor = col.height - oy;
                // One bed under inland water, mud in the swamps, their line broken into patches.
                if (0..16).contains(&floor) {
                    let here = g.get(x, floor as usize, z);
                    if SAND.is(here) || DIRT.is(here) {
                        if let Some(mud) = mud_bed(g, seed, wx, wz, col.biome) {
                            g.set(x, floor as usize, z, if mud { DIRT.id() } else { SAND.id() });
                        }
                    }
                }
                if col.height >= SEA - CLAY_DEPTH && (0..16).contains(&floor) && clay(seed, wx, wz, shore) {
                    g.set(x, floor as usize, z, CLAY.id());
                }
                // Under it, plants of the bed standing in the water (eelgrass, kelp).
                bed(g, seed, [x, z], [wx, wz], col.height, col.biome);
                if col.height >= SEA - WILD_WATER_DEPTH {
                    for top in [SEA, SEA - 1] {
                        let y = top + 1 - oy;
                        if !(0..16).contains(&y) || g.get(x, y as usize, z) != 0 {
                            continue;
                        }
                        // The water it floats on: in this cube, or, on the cube's floor, the sea's
                        // surface (y 63 tops a cube, so a plant on it is always the next cube's),
                        // water unless the biome freezes it.
                        let water = if y >= 1 { WATER.is(g.get(x, y as usize - 1, z)) } else { top == SEA && !FROZEN.on_biome(col.biome) };
                        if water {
                            if let Some(s) = wild_at(seed, wx, wz, shore, wild::Ground::Water) {
                                g.set(x, y as usize, z, s);
                            }
                            break;
                        }
                    }
                }
                continue;
            }
            let y = col.height + 1 - oy;
            if !(0..16).contains(&y) {
                continue;
            }
            let y = y as usize;
            if g.get(x, y, z) != 0 {
                continue;
            }
            let h = hash(seed ^ 0xF10, wx as i64, 0, wz as i64);
            let roll = unit(h);
            // Plants go where they could be planted (soil tags); the biome decides how many.
            let b = col.biome;
            // Grass and flowers in patches, not spread evenly: a meadow noise (0 to 1, patches some
            // 14 blocks across) thickens the grass where it's high and thins it where it's low, the
            // biome's cover on average; flowers come in patches of one kind where it's highest.
            let (flower_chance, grass_chance) = plant_chances(seed, wx, wz, b);
            // Loose rocks, flint and fallen branches (`first.rs`), on their own roll.
            let ground_u = unit(hash(seed ^ 0x6A0D, wx as i64, 0, wz as i64)) as f32;
            // What is under the lowest layer takes a look at the terrain: only if anything would grow.
            if y == 0 && roll >= (flower_chance + grass_chance) && wild_roll(seed, wx, wz) >= wild::MOST && ground_u >= vitals::first::MOST
            {
                continue;
            }
            lap.enter(lap::NEAR);
            let below = if y == 0 { crate::land::surface_block(g, wx, wz) } else { g.get(x, y - 1, z) };
            // Ponds in swamps and floodplains (`vitals::wild::POND_LANDS`): still water a block deep
            // where the ground is level, its floating plants on it.
            let near = [(1, 0), (-1, 0), (0, 1), (0, -1)].map(|(dx, dz)| (wx + dx, wz + dz, g.column(wx + dx, wz + dz)));
            // Steep ground goes bare: gravel where it falls three blocks to a neighbour (sand and the
            // frozen north keep their own ground); from four, the terrain's rock faces have made it
            // stone already (`land.rs`), and it isn't plant soil here.
            let fall = near
                .iter()
                .map(|(_, _, c)| col.height - c.height)
                .max()
                .unwrap_or(0);
            // The loose things lie on open soil, sand and gravel, thicker on steep ground and gravel
            // and round the spawn; fallen branches under the crowns; old bones instead of rocks
            // and flint in the bone lands, the frozen north among them; native copper in the copper
            // lands, shed antlers in the deer lands (`vitals::first`).
            lap.enter(lap::LOOSE);
            if let Some(thing) = loose_thing(seed, wx, wz, b, below, fall >= 2, under_crown(g, x, y, z), spawn) {
                if y >= 1 && fall >= 3 && PLANT_SOIL.on_block(below) {
                    g.set(x, y - 1, z, GRAVEL.id());
                }
                g.set(x, y, z, thing);
                continue;
            }
            if y >= 1 && fall >= 3 && PLANT_SOIL.on_block(below) && !FROZEN.on_biome(b) {
                g.set(x, y - 1, z, GRAVEL.id());
                continue;
            }
            // Slopes keep less soil (`vitals::wild::COARSE_SLOPE`, `SCREE`): coarse dirt where the
            // ground falls two to a neighbour, a loose stone at the foot of a rise.
            let sh = unit(hash(seed ^ 0x5C0E, wx as i64, 0, wz as i64)) as f32;
            if y >= 1 && fall == 2 && (GRASS.is(below) || DIRT.is(below)) && sh < wild::COARSE_SLOPE && !FROZEN.on_biome(b) {
                g.set(x, y - 1, z, COARSE_DIRT.id());
                continue;
            }
            let rise = near
                .iter()
                .map(|(_, _, c)| c.height - col.height)
                .max()
                .unwrap_or(0);
            if rise >= wild::SCREE_RISE && PLANT_SOIL.on_block(below) && sh < wild::SCREE && !FROZEN.on_biome(b) {
                let mossy = WET.on_biome(b) || WOODS.on_biome(b);
                g.set(x, y, z, if mossy && sh < wild::SCREE / 2.0 { MOSSY_COBBLESTONE.id() } else { COBBLESTONE.id() });
                continue;
            }
            lap.enter(lap::POND);
            if y >= 1
                && pond(seed, wx, wz, col.height, b)
                && PLANT_SOIL.on_block(below)
                && near.iter().all(|(_, _, c)| c.height >= col.height)
            {
                g.set(x, y - 1, z, WATER.id());
                if y >= 2 && clay(seed, wx, wz, b) {
                    g.set(x, y - 2, z, CLAY.id());
                }
                if let Some(s) = wild_at(seed, wx, wz, b, wild::Ground::Water) {
                    g.set(x, y, z, s);
                }
                continue;
            }
            // The wild plants first, on their own roll (`wild.rs`), in the frozen north too; a shore
            // is the sea's edge or a pond's (a pond's neighbour at its own height).
            let shore = (col.height == SEA && near.iter().any(|(_, _, c)| c.height < SEA))
                || near
                    .iter()
                    .any(|&(nx, nz, c)| c.height == col.height && pond(seed, nx, nz, c.height, c.biome));
            // Floor patches (`FLOOR`): a forest's leaf litter and bare dirt, the dry lands' gravel,
            // in clumps (a noise some 6 blocks across holds them, with holes), twice as thick under
            // the crowns and half in the open.
            lap.enter(lap::WILD);
            let below = match FLOOR.on_biome(b) {
                Some(floor) if y >= 1 && !shore && (PLANT_SOIL.on_block(below) || SAND_TAG.on_block(below)) => {
                    let cover = FLOOR_COVER.on_biome(b).unwrap_or(0.0) as f64 * if under_crown(g, x, y, z) { 2.0 } else { 0.5 };
                    let patch = fixed::perlin2(fixed::seed32(seed, 0xF1C0), wx * 16, wz * 16, 6 * 16) > 0;
                    let fh = hash(seed ^ 0xF1C, wx as i64, 0, wz as i64);
                    match floor.pick(fh >> 32) {
                        Some(f) if patch && unit(fh) < 2.0 * cover && f != below => {
                            g.set(x, y - 1, z, f);
                            f
                        }
                        _ => below,
                    }
                }
                _ => below,
            };
            let ground = if PLANT_SOIL.on_block(below) {
                Some(if shore { wild::Ground::Shore } else { wild::Ground::Soil })
            } else if SAND_TAG.on_block(below) {
                Some(wild::Ground::Sand)
            } else {
                None
            };
            // A sandy lake or river shore grows the shore's reeds too, else its sand's own plants
            // (a beach's washed-up kelp).
            let sandy_shore = shore && ground == Some(wild::Ground::Sand);
            let pick = if sandy_shore { wild_at(seed, wx, wz, b, wild::Ground::Shore) } else { None };
            if let Some(s) = pick.or_else(|| ground.and_then(|gr| wild_at(seed, wx, wz, b, gr))) {
                g.set(x, y, z, s);
                // A mound's crown on it, in one place in two (`wild::upper_of`).
                // Into air only (`spares_trees`, finish pool S5b): a low crown or branch over it stays.
                if let Some(u) = crate::wild::upper_of(s, unit(hash(seed ^ 0x7E3, wx as i64, 1, wz as i64)) as f32)
                    && y + 1 < 16
                    && g.get(x, y + 1, z) == 0
                {
                    g.set(x, y + 1, z, u);
                }
                continue;
            }
            lap.enter(lap::PLANTS);
            if FROZEN.on_biome(b) {
                continue;
            }
            if PLANT_SOIL.on_block(below) {
                if roll < flower_chance {
                    // The biome's own flowers (`vitals::wild::FLOWERS`), else its `FLOWERS` (another
                    // mod's biome), else dandelions and roses.
                    let flower = soil_flower(seed, wx, wz, b, h);
                    if flower != 0 {
                        g.set(x, y, z, flower);
                    }
                } else if roll < flower_chance + grass_chance {
                    // Part of it two blocks tall where the biome grows it (`TALL_GRASS_SHARE`), a few
                    // herbs among it (`HERB_SHARE`); each kind in patches of one some 5 blocks across
                    // (`GRASS_KINDS`, `TALL_GRASS_KINDS`, `HERB_KINDS`: variety B1).
                    let room = y + 1 < 16 && g.get(x, y + 1, z) == 0;
                    let (lower, upper) = soil_grass(seed, wx, wz, b, room);
                    g.set(x, y, z, lower);
                    if let Some(upper) = upper {
                        g.set(x, y + 1, z, upper);
                    }
                } else {
                    // The bare soil: mushrooms at the foot of a trunk (`MUSHROOMS`), then ferns
                    // (`FERNS`), three times as thick round a trunk.
                    let trunk = beside_log(g, x, y, z);
                    let near = unit(hash(seed ^ 0xFE4, wx as i64, 0, wz as i64));
                    let mushroom = MUSHROOM_COVER.on_biome(b).filter(|_| trunk).unwrap_or(0.0) as f64;
                    let ferns = FERNS.on_biome(b).unwrap_or(0.0) as f64 * if trunk { 3.0 } else { 1.0 };
                    if near < mushroom {
                        if let Some(m) = MUSHROOMS.on_biome(b).and_then(|l| l.pick(h >> 20)) {
                            g.set(x, y, z, m);
                        }
                    } else if near < mushroom + ferns {
                        let fern = FERN_KINDS
                            .on_biome(b)
                            .and_then(|l| l.pick(h >> 20))
                            .unwrap_or(FERN.id());
                        g.set(x, y, z, fern);
                    } else if near < mushroom + ferns + BIG_LEAVES.on_biome(b).unwrap_or(0.0) as f64
                        && y + 1 < 16
                        && g.get(x, y + 1, z) == 0
                        && let Some(big) = BIG_LEAF_KINDS.on_biome(b).and_then(|l| l.pick(h >> 20))
                    {
                        // A big-leaved plant two blocks tall (`BIG_LEAVES`).
                        g.set(x, y, z, state_with(big, "half", "lower").unwrap_or(big));
                        g.set(x, y + 1, z, state_with(big, "half", "upper").unwrap_or(big));
                    }
                }
            } else if SAND_TAG.on_block(below)
                && roll < flower_chance
                && let Some(flower) =
                    crate::wild::flower(name_of(abi::entry_kind::BIOME, b), wild::Ground::Sand, flower_kind(seed, wx, wz, h))
            {
                // The desert's and the beach's flowers, on their sand.
                g.set(x, y, z, flower);
            } else if CACTUS_SOIL.on_block(below) && DRY.on_biome(b) && roll < 0.006 && y + 2 < 16 {
                // Up to what stands over it (`spares_trees`, finish pool S5b: never into a tree).
                let n = 1 + (h >> 40) % 3;
                for k in 0..n as usize {
                    if k > 0 && g.get(x, y + k, z) != 0 {
                        break;
                    }
                    g.set(x, y + k, z, CACTUS.id());
                }
            } else if CACTUS_SOIL.on_block(below) && DRY.on_biome(b) && roll < 0.02 {
                // Dead bushes: the desert's few sticks.
                g.set(x, y, z, DEAD_BUSH.id());
            } else if SUGAR_CANE_SOIL.on_block(below)
                && col.height == SEA
                && roll < 0.08
                && y + 2 < 16
                && [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .iter()
                    .any(|&(dx, dz)| g.column(wx + dx, wz + dz).height < SEA)
            {
                let n = 1 + (h >> 40) % 3;
                for k in 0..n as usize {
                    if k > 0 && g.get(x, y + k, z) != 0 {
                        break;
                    }
                    g.set(x, y + k, z, SUGAR_CANE.id());
                }
            }
        }
    }
    // Clay patches in shallow water (rivers, lakes, ocean shores), replacing the top blocks in
    // bodies of water
    lap.enter(lap::CLAY);
    for z in 0..16usize {
        for x in 0..16usize {
            let col = &cols[z * 16 + x];
            // Make sure we only generate clay patches in shallower waters
            if col.height >= SEA || col.height < SEA - 6 {
                continue;
            }
            let y = col.height - oy;
            if !(0..16).contains(&y) {
                continue;
            }
            let y = y as usize;
            let (wx, wz) = (ox + x as i32, oz + z as i32);
            // Clay patch size based on noise scale
            let clay = fixed::fbm(fixed::seed32(seed, 0xC1A7), wx * 16, wz * 16, 18 * 16, 3);
            // Threshold for clay generation
            if clay > fixed::ONE / 4 {
                let surface = g.get(x, y, z);
                if SAND.is(surface) || GRAVEL.is(surface) {
                    g.set(x, y, z, CLAY.id());
                }
            }
        }
    }
    lap.enter(lap::MOSS);
    moss(g, seed, &cols, [ox, oy, oz]);
}

/// Moss on the rock and wood over the ground in the woods and the wet (`vitals::wild::MOSS_NORTH`):
/// on boulders, fallen trunks, the foot of logs and scree, most on their shaded north faces, then
/// their tops.
/// Within the cube only (a face on the cube's edge looks no further).
fn moss(g: &mut Gen, seed: u64, cols: &[Column; 256], [ox, oy, oz]: [i32; 3]) {
    let rock = |b: u32| STONE.is(b) || COBBLESTONE.is(b) || MOSSY_COBBLESTONE.is(b);
    for z in 0..16usize {
        for x in 0..16usize {
            let col = &cols[z * 16 + x];
            if col.height < SEA || !(WET.on_biome(col.biome) || WOODS.on_biome(col.biome)) {
                continue;
            }
            let (wx, wz) = (ox + x as i32, oz + z as i32);
            for wy in col.height + 1..=col.height + wild::MOSS_REACH {
                let y = wy - oy;
                if !(0..16).contains(&y) {
                    continue;
                }
                let y = y as usize;
                if g.get(x, y, z) != 0 {
                    continue;
                }
                let roll = unit(hash(seed ^ 0x3055, wx as i64, wy as i64, wz as i64)) as f32;
                // Wood holds it near the ground only (a fallen trunk, a standing one's foot).
                let low = wy <= col.height + wild::MOSS_TRUNK;
                let holds = |b: u32| rock(b) || (low && LOGS.on_block(b));
                // The face it lies on: the north face of what is south of it first, then the top of
                // what is under it (not the ground's), then the east and west faces.
                let side = if z < 15 && holds(g.get(x, y, z + 1)) && roll < wild::MOSS_NORTH {
                    Dir::South
                } else if y >= 1 && wy - 1 > col.height && holds(g.get(x, y - 1, z)) && roll < wild::MOSS_TOP {
                    Dir::Down
                } else if x < 15 && holds(g.get(x + 1, y, z)) && roll < wild::MOSS_SIDE {
                    Dir::East
                } else if x > 0 && holds(g.get(x - 1, y, z)) && roll < wild::MOSS_SIDE {
                    Dir::West
                } else {
                    continue;
                };
                let state = Dir::ALL
                    .into_iter()
                    .try_fold(MOSS.id(), |s, d| state_with(s, d.name(), if d == side { "true" } else { "false" }));
                if let Some(state) = state {
                    g.set(x, y, z, state);
                }
            }
        }
    }
}

/// The plant of the bed (eelgrass, kelp; `vitals::wild::Ground::Bed`) on a column whose floor is
/// at `floor` under the sea, in this cube's part of it: in the water just over the floor, kelp on
/// up to its height, a block below the surface at most.
pub(super) fn bed(g: &mut Gen, seed: u64, [x, z]: [usize; 2], [wx, wz]: [i32; 2], floor: i32, biome: u32) {
    let roll = wild_roll(seed, wx, wz);
    if roll >= wild::MOST {
        return;
    }
    let Some(i) = wild::pick(name_of(abi::entry_kind::BIOME, biome), wild::Ground::Bed, roll) else { return };
    let plant = &wild::WILD[i];
    let depth = SEA - floor;
    if !wild::depths(plant.block).contains(&depth) {
        return;
    }
    let s = crate::wild::state(i);
    if s == u32::MAX {
        return;
    }
    let tall =
        if plant.form == wild::Form::Column { 1 + (hash(seed ^ 0xCE1, wx as i64, 0, wz as i64) % (depth - 1) as u64) as i32 } else { 1 };
    let oy = g.origin().y;
    for y in floor + 1..=floor + tall {
        let ly = y - oy;
        if (0..16).contains(&ly) && WATER.is(g.get(x, ly as usize, z)) {
            // A kelp column's top shows its tip (`wild.rs`, `top`); the blocks under it the stalk.
            let here = if plant.form == wild::Form::Column && y < floor + tall { state_with(s, "top", "false").unwrap_or(s) } else { s };
            g.set(x, ly as usize, z, here);
        }
    }
}

/// Whether leaves hang over this spot of the cube (a tree's crown, a shrub), looking up to the
/// cube's top.
pub(super) fn under_crown(g: &mut Gen, x: usize, y: usize, z: usize) -> bool {
    (y + 1..16).any(|k| LEAVES.on_block(g.get(x, k, z)))
}

/// Whether a trunk stands beside this spot of the cube (the four sides and the corners).
pub(super) fn beside_log(g: &mut Gen, x: usize, y: usize, z: usize) -> bool {
    (-1..=1i32).any(|dz| {
        (-1..=1i32).any(|dx| {
            let (nx, nz) = (x as i32 + dx, z as i32 + dz);
            (0..16).contains(&nx) && (0..16).contains(&nz) && LOGS.on_block(g.get(nx as usize, y, nz as usize))
        })
    })
}

/// Whether the bed under inland water at this column (of `own`) is the swamps' mud
/// (`base_api::land::MUD_BEDS`) or the others' sand, the column's 4 x 4 patch taking the biome
/// up to `BED_EDGE` blocks off (river bed slice, 12-04: the line between them ran straight down a
/// river); `None` for the sea's and the coasts' beds, and away from the swamps' edges.
fn mud_bed(g: &Gen, seed: u64, wx: i32, wz: i32, own: u32) -> Option<bool> {
    let name = |b: u32| name_of(abi::entry_kind::BIOME, b);
    let coast = |n: &str| matches!(n, "base:ocean" | "base:beach" | "base:lagoon" | "base:coral_reef");
    if coast(name(own)) {
        return None;
    }
    let step = |salt: u64| {
        let u = unit(hash(seed ^ salt, (wx >> 2) as i64, 0, (wz >> 2) as i64));
        (u * (2 * land::BED_EDGE + 1) as f64) as i32 - land::BED_EDGE
    };
    let there = name(g.column(wx + step(0xBED1), wz + step(0xBED2)).biome);
    if coast(there) {
        return None;
    }
    Some(land::MUD_BEDS.contains(&there))
}

/// Whether clay lies under still water at this column of `biome`'s: in 4 x 4 patches, half the
/// swamp's floor, a fifth of other inland water's, none under the sea (sand there).
pub(super) fn clay(seed: u64, wx: i32, wz: i32, biome: u32) -> bool {
    let share = match name_of(abi::entry_kind::BIOME, biome) {
        "base:swamp" | "base:zz_cypress_swamp" => 0.5,
        "base:ocean" | "base:beach" => 0.0,
        _ => 0.2,
    };
    unit(hash(seed ^ 0xC1A, (wx >> 2) as i64, 0, (wz >> 2) as i64)) < share
}

/// The biome water at a column belongs to for its plants: the land's beside it. Water deeper
/// than a block is the ocean to the world (`BiomeRule`), but a swamp's pond or a floodplain's
/// river is theirs; open water far from land stays its own.
pub(super) fn shore_biome(g: &Gen, wx: i32, wz: i32, own: u32) -> u32 {
    [(3, 0), (-3, 0), (0, 3), (0, -3), (6, 0), (-6, 0), (0, 6), (0, -6)]
        .iter()
        .map(|&(dx, dz)| g.column(wx + dx, wz + dz))
        .find(|c| c.height >= SEA)
        .map_or(own, |c| c.biome)
}

/// Whether the column at `wx`, `wz` (ground at `height`, in `biome`) is a pond's: round ponds of
/// radius 2 to 4, one in the share of 8 x 8 cells `vitals::wild::POND_LANDS` gives its biome, on
/// ground above the sea (the swamps' own low land; where it isn't level, the caller leaves it dry).
pub(super) fn pond(seed: u64, wx: i32, wz: i32, height: i32, biome: u32) -> bool {
    if height < SEA {
        return false;
    }
    let name = name_of(abi::entry_kind::BIOME, biome);
    let Some(&(_, share)) = wild::POND_LANDS.iter().find(|(b, _)| *b == name) else { return false };
    let (cx, cz) = (wx.div_euclid(8), wz.div_euclid(8));
    (-1..=1).any(|i| {
        (-1..=1).any(|k| {
            let (ox, oz) = (cx + i, cz + k);
            let h = hash(seed ^ 0x90D, ox as i64, 0, oz as i64);
            if unit(h) >= share as f64 {
                return false;
            }
            let (px, pz) = (ox * 8 + 2 + ((h >> 20) % 4) as i32, oz * 8 + 2 + ((h >> 28) % 4) as i32);
            let r = 2 + ((h >> 36) % 3) as i32;
            (wx - px).pow(2) + (wz - pz).pow(2) <= r * r
        })
    })
}

/// The sea cell of column (`x`, `z`) (`sea`, in the cube) when its ground is one block under the
/// sea: the engine's fill gives a frozen biome's sea cell its ice (`.frozen("ice")`) whatever is
/// under it, so ground at `SEA - 1` came out as a sheet of ice lying on the grass (11-27, seed 1
/// near 2940 3050, the distant-terrain probe). With no water under it, the column's top block
/// moves up into that cell and its filler under it, as land at the sea's level; whether it did.
/// Ice over water stays.
pub(super) fn dry_ice(g: &mut Gen, x: usize, z: usize, sea: usize) -> bool {
    if sea < 2 || !ICE.is(g.get(x, sea, z)) || WATER.is(g.get(x, sea - 1, z)) {
        return false;
    }
    let ground = g.get(x, sea - 1, z);
    if ground == 0 {
        g.set(x, sea, z, 0);
        return false;
    }
    g.set(x, sea, z, ground);
    let filler = g.get(x, sea - 2, z);
    if filler != 0 {
        g.set(x, sea - 1, z, filler);
    }
    true
}
