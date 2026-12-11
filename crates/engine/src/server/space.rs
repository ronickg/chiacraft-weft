//! Blocks and their local simulation, for terrain regions and moving bodies alike.

use crate::world::placement::{CellLayout, Part};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::sync::{Arc, OnceLock};

use glam::IVec3;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::content::{AIR, Content};
use crate::physics::{Aabb, Solid, block_solids};
use crate::world::light::{self, Lighter, Sky};
use crate::world::{Cube, cube_of, local_index};

use super::dim::Cubes;

/// A timer on a block (`Host::timer`): when, where, the event and its value.
pub type BlockTimer = (u64, [i32; 3], u32, Box<[u8]>);

#[derive(Default)]
pub struct Space {
    pub(super) finite: bool,
    pub(super) mass: std::sync::OnceLock<f64>,
    pub cubes: FxHashMap<IVec3, Arc<Cube>>,
    pub(super) scheduled: BinaryHeap<Reverse<BlockTimer>>,
    /// Next growth step of every growing block (the source of truth) and the queue ordering
    /// them (entries that no longer match the map are stale).
    pub(super) growth: FxHashMap<IVec3, u64>,
    pub(super) growth_queue: BinaryHeap<Reverse<(u64, i32, i32, i32)>>,
    /// Time of the growth step being run, so blocks it places time from it rather than now.
    pub(super) growing_at: Option<u64>,
    /// Blocks along the edge of area edits waiting for their neighbor update, a share per tick
    /// (a crater's rim is millions).
    pub(super) edge_updates: VecDeque<IVec3>,
    pub(super) neighbor_queue: VecDeque<(IVec3, IVec3)>,
    /// Block changes this tick, sent as deltas.
    pub changes: Vec<(IVec3, u32)>,
    /// The part of a cell whose callback is running, what the mod's `get` and `set` mean there.
    pub(super) acting: Option<(IVec3, crate::world::placement::Part)>,
    /// Cells whose other blocks changed this tick, with what they have now.
    pub extra_changes: Vec<(IVec3, CellLayout)>,
    /// Coverage from generated or older saved owners at a cube boundary, until its neighbor loads.
    pub(super) pending_covers: FxHashMap<IVec3, Vec<(IVec3, Part)>>,
    /// Cubes whose light changed this tick, sent whole.
    pub resend: Vec<(IVec3, Arc<Cube>)>,
    pub(super) light_dirty: FxHashSet<IVec3>,
    /// chiacraft (NU1, 12-11, `core:load_light_quiet`): cubes whose light only a cube loading next to
    /// them changed this tick (`DimSet::insert`'s relight), not an edit.
    pub(super) load_lit: FxHashSet<IVec3>,
    /// Of this tick's whole cubes, those that only a load relit: sent as not an edit, so a client
    /// doesn't hold the loading round they arrive in to show it whole (`sync::send_space_changes`).
    pub resend_load: Vec<(IVec3, Arc<Cube>)>,
    /// chiacraft (light-load): cubes not loaded that light taken back would have reached
    /// (`Lighter::missed`): lit afresh when they load (`Storage::light_stale`).
    pub(super) light_missed: FxHashSet<IVec3>,
    /// chiacraft (light-load): cubes whose light an edit changed (`relight_at`), with the cells it
    /// changed (repeats of a tick merged): sent as only those cells' light, unless also in
    /// `light_dirty` (sent whole) or past `LIGHT_CELLS_MAX`.
    pub(super) light_cells: FxHashMap<IVec3, FxHashSet<u16>>,
    /// chiacraft (light-load): cubes an edit's relight changed, for the server to mark those not
    /// saved again with it stale on disk (`Server::mark_light_stale`): their saved light is old.
    pub(super) light_touched: FxHashSet<IVec3>,
    /// This tick's of those: (cube, [(cell, its light)]), sent with `changes`.
    pub light_sent: Vec<(IVec3, Vec<(u16, u32)>)>,
    /// `changes` were relit here and their light is all in `resend` and `light_sent`: clients
    /// take it and relight nothing.
    pub lit: bool,
    /// Cubes changed since the last save. Untouched cubes are never written (regenerating is cheaper).
    pub modified: FxHashSet<IVec3>,
    /// chiacraft (fast-flight-server): the blocks of cubes generated here, as they joined with no
    /// edit made on them (`DimSet::insert`): one still the same is the one a client generates, and
    /// is not sent (`sync::send_cubes`).
    pub(super) generated_as: FxHashMap<IVec3, crate::world::cube::BlockCopy>,
    /// Cubes with block changes since players' sight was last brought up to date (lines of
    /// sight may have opened or closed).
    pub edited: FxHashSet<IVec3>,
    /// Face connectivity of loaded cubes (see `Cube::connectivity`); missing = recompute.
    pub conn: FxHashMap<IVec3, u16>,
    pub grid: super::energy::Grid,
    pub signals: super::signal::Signals,
    /// Event values waiting for delivery, by event id (ordered, so delivery is deterministic).
    pub event_queue: std::collections::BTreeMap<u32, Vec<u8>>,
    /// Bodies transferring into this space, through display and late-input retirement.
    pub(super) landings: Vec<super::structure::Landing>,
    /// Where the cells that transferred out of this display-only body were committed.
    pub(super) transfer: Option<Box<super::structure::Transfer>>,
    /// Cells of those landings, what clients are left seeing there until then, and whose they are.
    pub(super) not_shown: FxHashMap<IVec3, (u32, CellLayout, u64)>,
    /// Light from bodies going through here: the cells they light from, each body's and in all.
    pub(super) body_lights: FxHashMap<u64, Vec<(IVec3, [u8; 3])>>,
    pub(super) body_light: FxHashMap<IVec3, [u8; 3]>,
    /// Cells of that which changed, for clients.
    pub(super) body_light_changes: Vec<(IVec3, [u8; 3])>,
    /// The world's light where a body's blocks are, by its cubes, and whether that is news.
    pub world_light: FxHashMap<IVec3, u32>,
    pub(super) world_light_changed: bool,
    /// A block giving light changed on this body.
    pub(super) emitters_changed: bool,
    /// A moving structure's place among the world's cells: what counts as next to what.
    pub cell: Option<IVec3>,
    pub(super) projected_pose: Option<crate::physics::Transform>,
    pub(super) junction_pose: Option<(crate::physics::Transform, bool)>,
    pub(super) live_helm: Option<IVec3>,
    /// Keeps the occupied cells of a mount in order for its per-tick sweep.
    mounted_blocks: Option<Vec<(IVec3, u32)>>,
    colliders: OnceLock<BodyColliders>,
    pub(super) geometry_version: u64,
    pub(super) dry_boxes: Vec<(IVec3, IVec3)>,
    pub(super) dry_changed: bool,
    /// Its circuits and the world's have heard of each other.
    pub in_touch: bool,
    pub(super) floater_path: Option<FloaterPath>,
    /// A finite space's block bounds (inclusive).
    pub bounds: Option<(IVec3, IVec3)>,
    /// How a moving structure leans (chiacraft, `World::body_turn`): its pivot (its own
    /// coordinates) and rotation (x, y, z, w); `None` upright. While it leans it is only drawn.
    pub lean: Option<([f32; 3], [f32; 4])>,
    /// It was told to lean this tick, reaching it in this many ticks (sent to watchers).
    pub lean_moved: Option<u32>,
}

#[derive(Clone, Copy)]
pub(super) struct FloaterPath {
    pub cell: IVec3,
    pub direction: IVec3,
    pub geometry: u64,
    pub breaks: bool,
    pub blocked: Option<IVec3>,
}

pub(super) struct BodyColliders {
    pub bounds: Option<Aabb>,
    pub groups: Vec<ColliderGroup>,
    pub grip_radius: f64,
}

pub(super) struct ColliderGroup {
    pub area: Aabb,
    pub shapes: Vec<Solid>,
}

impl crate::physics::Blocks for Space {
    fn block(&self, p: IVec3) -> u32 {
        self.get(p).unwrap_or(AIR)
    }
    fn bounds(&self) -> Option<(IVec3, IVec3)> {
        self.bounds
    }
    fn layout(&self, p: IVec3) -> &CellLayout {
        self.layout(p)
    }
}

/// The cubes of a world as physics reads them, on any thread while they stay put.
#[derive(Clone, Copy)]
pub struct CubeCells<'a>(pub &'a FxHashMap<IVec3, Arc<Cube>>);

impl CubeCells<'_> {
    pub(super) fn may_collide(&self, c: &Content, area: crate::physics::Aabb) -> bool {
        let lo = cube_of(area.min.floor().as_ivec3() - IVec3::Y);
        let hi = cube_of(area.max.floor().as_ivec3());
        let solid = |s: u32| !c.states[s as usize].collision.is_empty();
        for z in lo.z..=hi.z {
            for y in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    let Some(cube) = self.0.get(&IVec3::new(x, y, z)) else { return true };
                    if cube.uniform_state().map_or_else(
                        || {
                            cube.palette().iter().copied().any(solid)
                                || cube
                                    .layouts()
                                    .any(|(_, l)| l.covers.iter().any(|p| solid(p.state)))
                                || cube
                                    .all_extras()
                                    .flat_map(|(_, s)| s.iter().copied())
                                    .any(solid)
                        },
                        solid,
                    ) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

impl crate::physics::Cells for CubeCells<'_> {
    fn main(&self, p: IVec3) -> Option<u32> {
        self.0.get(&cube_of(p)).map(|cube| cube.get(local_index(p)))
    }
    fn layout(&self, p: IVec3) -> &CellLayout {
        self.0
            .get(&cube_of(p))
            .map_or(&crate::world::placement::EMPTY_LAYOUT, |cube| cube.layout(local_index(p)))
    }
    #[inline]
    fn cell(&self, p: IVec3) -> Option<(u32, &CellLayout)> {
        let (cube, i) = (self.0.get(&cube_of(p))?, local_index(p));
        Some((cube.get(i), cube.layout(i)))
    }
}

impl crate::physics::Cells for Space {
    fn main(&self, p: IVec3) -> Option<u32> {
        self.get(p)
    }
    fn layout(&self, p: IVec3) -> &CellLayout {
        Space::layout(self, p)
    }
    fn cell(&self, p: IVec3) -> Option<(u32, &CellLayout)> {
        let Some(cube) = self.cubes.get(&cube_of(p)) else {
            return self
                .finite
                .then_some((AIR, &crate::world::placement::EMPTY_LAYOUT));
        };
        let index = local_index(p);
        Some((cube.get(index), cube.layout(index)))
    }
}

impl Space {
    pub fn finite() -> Self {
        Self { finite: true, ..Self::default() }
    }

    pub fn restore_timers(&mut self, timers: Vec<BlockTimer>) {
        self.scheduled.extend(timers.into_iter().map(Reverse));
    }

    /// The blocks of a moving structure.
    pub fn with_blocks(c: &Content, blocks: &[(IVec3, u32)]) -> Space {
        let mut s = Self::finite();
        s.build(c, blocks.iter().map(|&(p, state)| (p, Part::aligned(state))));
        s
    }

    pub fn from_saved(c: &Content, blocks: Vec<(IVec3, Part)>) -> Space {
        let mut body = Self::finite();
        body.build(c, blocks);
        body
    }

    /// Build the same resident and coverage index as a world edit, before starting lighting and circuits.
    pub fn build(&mut self, c: &Content, blocks: impl IntoIterator<Item = (IVec3, Part)>) {
        for (p, part) in blocks.into_iter().filter(|(_, part)| part.state != AIR) {
            for cell in std::iter::once(IVec3::ZERO).chain(part.footprint(c).iter().copied()) {
                let pos = p + cell;
                let cube = self
                    .cubes
                    .entry(cube_of(pos))
                    .or_insert_with(|| Arc::new(Cube::uniform(AIR, 0)));
                let cube = Arc::make_mut(cube);
                let i = local_index(pos);
                let mut layout = cube.layout(i).clone();
                if cell == IVec3::ZERO {
                    let mut residents: Vec<_> = layout.residents(cube.get(i)).collect();
                    residents.push(part);
                    cube.set(i, layout.set_residents(&residents));
                } else {
                    layout.covers.push(part.in_cell(cell));
                }
                cube.set_layout(i, layout);
                self.grow_bounds(pos, part.state);
            }
        }
        self.light_structure(c);
        self.light_dirty.clear();
        self.load_lit.clear();
        self.light_cells.clear();
        for (&pos, cube) in &self.cubes {
            self.grid.cube_loaded(c, pos, cube);
            self.signals.cube_loaded(c, pos, cube);
        }
    }

    /// All its blocks but air.
    pub fn all_blocks(&self) -> Vec<(IVec3, u32)> {
        self.block_snapshot().into_owned()
    }

    pub(super) fn track_mounted_blocks(&mut self) {
        self.mounted_blocks = Some(self.all_blocks());
    }

    pub(super) fn colliders(&self, c: &Content) -> &BodyColliders {
        self.colliders.get_or_init(|| {
            let mut groups = std::collections::BTreeMap::new();
            let mut grip_radius = 0.0_f64;
            for &(p, state) in self.block_snapshot().iter() {
                for part in self.layout(p).residents(state) {
                    let info = &c.states[part.state as usize];
                    if info.liquid.is_some() {
                        continue;
                    }
                    for shape in block_solids(p.as_dvec3() + part.shift(), info) {
                        if let Solid::Cylinder(wheel) = shape
                            && wheel.grip > 0.0
                        {
                            grip_radius = grip_radius.max(wheel.radius);
                        }
                        let bounds = shape.bounds();
                        let group = groups
                            .entry((p >> 2_i32).to_array())
                            .or_insert_with(|| ColliderGroup { area: bounds, shapes: Vec::new() });
                        group.area.min = group.area.min.min(bounds.min);
                        group.area.max = group.area.max.max(bounds.max);
                        group.shapes.push(shape);
                    }
                }
            }
            let groups: Vec<_> = groups.into_values().collect();
            let bounds = groups
                .iter()
                .map(|g| g.area)
                .reduce(|a, b| Aabb { min: a.min.min(b.min), max: a.max.max(b.max) });
            BodyColliders { bounds, groups, grip_radius }
        })
    }

    pub(super) fn coaxial_tire(&self, c: &Content, axis: glam::DVec3) -> bool {
        matches!(self.colliders(c).groups.as_slice(), [g] if matches!(g.shapes.as_slice(), [Solid::Cylinder(tire)]
            if tire.axis.dot(axis).abs() > 1.0 - 1e-8 && (tire.center - glam::DVec3::splat(0.5)).cross(axis).length_squared() < 1e-12))
    }

    pub(super) fn block_snapshot(&self) -> std::borrow::Cow<'_, [(IVec3, u32)]> {
        if let Some(cells) = &self.mounted_blocks {
            return std::borrow::Cow::Borrowed(cells);
        }
        let mut out = Vec::new();
        for (&cp, cube) in &self.cubes {
            if cube.uniform_state() == Some(AIR) {
                continue;
            }
            for i in 0..crate::world::cube::VOLUME {
                let s = cube.get(i);
                if s != AIR {
                    out.push((cp * 16 + crate::world::cube::offset(i), s));
                }
            }
        }
        out.sort_unstable_by_key(|b| b.0.to_array());
        std::borrow::Cow::Owned(out)
    }

    pub fn get(&self, p: IVec3) -> Option<u32> {
        self.cubes
            .get(&cube_of(p))
            .map(|cube| cube.get(local_index(p)))
            .or(self.finite.then_some(AIR))
    }

    /// What else is in the cell at `p`.
    pub fn extras(&self, p: IVec3) -> &[u32] {
        &self.layout(p).extras
    }

    pub fn layout(&self, p: IVec3) -> &CellLayout {
        self.cubes
            .get(&cube_of(p))
            .map_or(&crate::world::placement::EMPTY_LAYOUT, |cube| cube.layout(local_index(p)))
    }

    /// Allocates the air cube addressed by a write in a finite space.
    pub fn structure_cube(&mut self, c: &Content, cp: IVec3) {
        if !self.cubes.contains_key(&cp) {
            self.cubes.insert(cp, Arc::new(Cube::uniform(AIR, 0)));
            if self.cubes.contains_key(&(cp + IVec3::Y)) && self.cubes.contains_key(&(cp - IVec3::Y)) {
                // Filling a gap closes a previous sky boundary.
                self.light_structure(c);
            } else {
                let mut cubes = Cubes(&mut self.cubes);
                let mut light = Lighter::new(&mut cubes, c, true);
                light.light_new(cp, true);
                self.light_dirty.extend(light.finish().0);
            }
        }
    }

    pub(super) fn geometry_changed(&mut self) {
        self.geometry_version = self.geometry_version.wrapping_add(1);
        self.colliders.take();
        self.mass.take();
    }

    pub fn grow_bounds(&mut self, p: IVec3, state: u32) {
        self.geometry_changed();
        if let Some(cells) = &mut self.mounted_blocks {
            match cells.binary_search_by_key(&p.to_array(), |(at, _)| at.to_array()) {
                Ok(i) if state == AIR => {
                    cells.remove(i);
                }
                Ok(i) => cells[i].1 = state,
                Err(i) if state != AIR => cells.insert(i, (p, state)),
                Err(_) => {}
            }
        }
        self.cover_bounds(p, state != AIR || !self.layout(p).covers.is_empty());
    }

    pub(super) fn cover_bounds(&mut self, p: IVec3, occupied: bool) {
        if !occupied {
            // Shrinking needs a look over everything (only when the edge itself went).
            if self
                .bounds
                .is_some_and(|(lo, hi)| p.cmpeq(lo).any() || p.cmpeq(hi).any())
            {
                self.bounds = self.scan_bounds();
            }
        } else {
            self.bounds = Some(
                self.bounds
                    .map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))),
            );
        }
    }

    fn scan_bounds(&self) -> Option<(IVec3, IVec3)> {
        crate::world::block_bounds(self.cubes.iter().map(|(p, c)| (p, &**c)))
    }

    fn light_structure(&mut self, c: &Content) {
        let mut columns: Vec<_> = self.cubes.keys().copied().collect();
        columns.sort_unstable_by_key(|pos| std::cmp::Reverse(pos.y));
        for cube in self.cubes.values_mut() {
            Arc::make_mut(cube).fill_light(0);
        }
        let mut cubes = Cubes(&mut self.cubes);
        let mut light = Lighter::new(&mut cubes, c, true);
        for pos in columns {
            light.light_new(pos, true);
        }
        self.light_dirty.extend(light.finish().0);
    }

    pub(super) fn relight_at(&mut self, c: &Content, sky_light: bool, pos: IVec3, old: Option<u32>) {
        let sky = Sky::local(self.finite, sky_light);
        let delta = light_delta_on();
        let t = std::time::Instant::now();
        let copies = light::COPIES.load(std::sync::atomic::Ordering::Relaxed);
        let relit = light::relight_tracked(&mut Cubes(&mut self.cubes), c, sky, &self.body_light, pos, old, delta);
        if !relit.changed.is_empty() {
            log::debug!(
                target: "light",
                "server relit an edit at {pos}: {} us, {} cubes, {} copied (held elsewhere)",
                t.elapsed().as_micros(),
                relit.changed.len(),
                light::COPIES.load(std::sync::atomic::Ordering::Relaxed) - copies
            );
        }
        // A body's space is never saved by cube, nor read back: nothing to mark there.
        if !self.finite {
            self.light_missed.extend(relit.missed);
            self.light_touched.extend(relit.changed.iter().copied());
        }
        if !delta {
            self.light_dirty.extend(relit.changed);
            return;
        }
        for p in relit.cells {
            self.light_cells
                .entry(cube_of(p))
                .or_default()
                .insert(local_index(p) as u16);
        }
    }

    /// Cubes whose light changed this tick, whole or cell by cell.
    pub(super) fn light_changed(&self) -> impl Iterator<Item = &IVec3> {
        self.light_dirty.iter().chain(self.light_cells.keys())
    }

    pub(super) fn queue_cell(&mut self, pos: IVec3) {
        self.neighbor_queue.push_back((pos, pos));
        self.neighbor_queue
            .extend(crate::world::DIRS.map(|offset| (pos + offset, pos)));
    }

    pub(super) fn publish(&mut self) {
        // chiacraft (NU1): a load's relight goes whole as before, but apart, unless an edit relit the
        // cube too this tick (then it is the edit's, whole).
        let mut quiet = Vec::new();
        for cp in std::mem::take(&mut self.load_lit) {
            if self.light_cells.contains_key(&cp) {
                self.light_dirty.insert(cp);
            } else if !self.light_dirty.contains(&cp) {
                quiet.push(cp);
            }
        }
        // chiacraft (light-load): an edit's light goes out cell by cell where it touched few cells.
        let cells = std::mem::take(&mut self.light_cells);
        self.lit = light_delta_on();
        for (cp, set) in cells {
            if self.light_dirty.contains(&cp) {
                continue;
            }
            let Some(cube) = self.cubes.get(&cp) else { continue };
            if set.len() > Self::LIGHT_CELLS_MAX {
                self.light_dirty.insert(cp);
                continue;
            }
            let mut list: Vec<(u16, u32)> = set
                .into_iter()
                .map(|i| (i, cube.light(i as usize)))
                .collect();
            list.sort_unstable_by_key(|&(i, _)| i);
            self.light_sent.push((cp, list));
        }
        self.changes
            .retain(|(pos, _)| !self.light_dirty.contains(&cube_of(*pos)));
        self.extra_changes
            .retain(|(pos, _)| !self.not_shown.contains_key(pos) && !self.light_dirty.contains(&cube_of(*pos)));
        for cp in quiet {
            if !self.light_dirty.contains(&cp)
                && let Some(cube) = self.cubes.get(&cp)
            {
                self.resend_load
                    .push((cp, Self::mask_cube(&self.not_shown, cp, cube.clone())));
            }
        }
        for cp in self.light_dirty.drain() {
            if let Some(cube) = self.cubes.get(&cp) {
                self.resend
                    .push((cp, Self::mask_cube(&self.not_shown, cp, cube.clone())));
            }
        }
    }

    /// chiacraft (light-load): a cube's changed cells sent past this many go whole (a cell's
    /// light is 6 bytes against ~16 KB for a whole cube's light and blocks).
    pub(super) const LIGHT_CELLS_MAX: usize = 1500;

    pub(super) fn visible_cube(&self, pos: IVec3, cube: Arc<Cube>) -> Arc<Cube> {
        Self::mask_cube(&self.not_shown, pos, cube)
    }

    fn mask_cube(hidden: &FxHashMap<IVec3, (u32, CellLayout, u64)>, cp: IVec3, mut cube: Arc<Cube>) -> Arc<Cube> {
        for (&pos, (state, parts, _)) in hidden.iter().filter(|(pos, _)| cube_of(**pos) == cp) {
            let cube = Arc::make_mut(&mut cube);
            cube.set(local_index(pos), *state);
            cube.set_layout(local_index(pos), parts.clone());
        }
        cube
    }

    pub fn placed_blocks(&self) -> Vec<(IVec3, Part)> {
        self.block_snapshot()
            .iter()
            .flat_map(|&(p, state)| self.layout(p).residents(state).map(move |part| (p, part)))
            .collect()
    }
}

/// chiacraft (light-load): an edit's light is sent cell by cell (`Space::light_sent`), the client
/// relighting nothing; `WEFT_LIGHT_DELTA=0`: whole cubes, as before, the client relighting each
/// block change itself.
pub fn light_delta_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("WEFT_LIGHT_DELTA").map_or(true, |v| v != "0"))
}
