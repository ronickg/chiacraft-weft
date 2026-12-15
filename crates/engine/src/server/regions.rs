//! A dimension split into independently simulated regions, like Folia. A region is a connected
//! set of loaded sections (4x4x4 cubes, 26-neighborhood). Players far apart end up in different
//! regions that tick in parallel; when they approach each other the regions merge, when they part
//! the region splits. Anything built from loaded blocks (multiblocks, cables) lies in adjacent
//! sections and therefore always inside one region, so cross-region access never happens.

use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use glam::{DVec3, IVec3};
use rustc_hash::{FxHashMap, FxHashSet};
use weft_abi as abi;

use super::dim::{Dim, section_of, section_of_cube};
use crate::content::Content;
use crate::host;
use crate::world::{Cube, cube_of};

pub struct DimSet {
    pub id: u32,
    pub regions: Vec<Dim>,
    pub generating: FxHashSet<IVec3>,
    /// chiacraft (light-load): cubes light taken back missed lately (`mark_light_stale`), with
    /// the tick: one already being read when it was missed must not keep its saved light.
    pub light_missed: FxHashMap<IVec3, u64>,
    pub time: u64,
    pub day_offset: i64,
    /// How fast the time of day runs against ticks (`set_day_rate`), and the part of a tick it
    /// is ahead or behind by so far.
    pub day_rate: f64,
    day_rest: f64,
    /// `/time` moved the sky: players hear at once, not at the next second.
    pub day_moved: bool,
    /// A forced weather, or the moving weather field.
    pub weather: Option<u16>,
    /// When a timed override ends.
    pub weather_until: u64,
    /// A seasonal storm holds its bearing even as the surface wind veers.
    front: Option<crate::weather::FrontTrack>,
    /// A temporary front requested by an operator.
    pub(super) preview_front: Option<crate::weather::FrontTrack>,
    /// Biomes eligible for precipitation while a seasonal front passes.
    pub rain_in: Option<Arc<Vec<u32>>>,
    /// The weather the mod set with `rain_in`.
    pub mod_weather: u16,
    /// Until when a `/weather` command rains (or doesn't) everywhere, over the mod's.
    pub manual_until: u64,
    /// Changed: players hear at once.
    pub weather_moved: bool,
    /// The air a mod says its biomes have (`set_air`): (biome, fog 0..1, wind m/s, snow lying 0..1,
    /// `air_flags`) sorted by biome, and where the wind blows to, in degrees clockwise from north.
    pub air: Arc<(Vec<(u32, f32, f32, f32, u32)>, f32)>,
    /// Changed: players hear at once.
    pub air_moved: bool,
    /// What happens in its sky (`weft_abi::sky_event`) and how strongly (chiacraft), and whether
    /// players have yet to hear of it.
    pub sky_event: (u32, f32),
    pub sky_event_moved: bool,
    /// What lands this tick, to send to its players: where, and in how many seconds.
    pub landings: Vec<(glam::DVec3, f32)>,
    /// Every biome's tint colors as a mod set them (`set_biome_tints`), empty for the content's.
    pub tints: Arc<Vec<u32>>,
    /// Changed: players hear at once.
    pub tints_moved: bool,
    seed: u64,
    next_id: Arc<AtomicU64>,
    identities: super::PlayerIdentities,
    owner: FxHashMap<IVec3, usize>,
    pub dirty: bool,
    /// Area edits made in this dimension, in order (`server::area`); saved with the world.
    /// Shared with the workers that make cubes, which apply them (`dim::prepare`).
    pub edits: Arc<Vec<super::area::AreaFill>>,
    pub timers: Vec<super::dim::DimTimer>,
}

impl DimSet {
    pub fn seed(&self) -> u64 {
        self.seed
    }

    pub fn new(id: u32, seed: u64, next_id: Arc<AtomicU64>, identities: super::PlayerIdentities) -> DimSet {
        DimSet {
            id,
            regions: Vec::new(),
            generating: FxHashSet::default(),
            light_missed: FxHashMap::default(),
            time: 1000,
            day_offset: 0,
            day_rate: 1.0,
            day_rest: 0.0,
            day_moved: false,
            weather: None,
            weather_until: 0,
            front: None,
            preview_front: None,
            rain_in: None,
            mod_weather: 0,
            manual_until: 0,
            weather_moved: false,
            air: Arc::default(),
            air_moved: false,
            sky_event: (0, 0.0),
            sky_event_moved: false,
            landings: Vec::new(),
            tints: Arc::default(),
            tints_moved: false,
            seed,
            next_id,
            identities,
            owner: FxHashMap::default(),
            dirty: false,
            edits: Arc::default(),
            timers: Vec::new(),
        }
    }

    fn new_region(&mut self, section: IVec3) -> usize {
        let mut d = Dim::new(self.id, self.seed, self.next_id.clone(), self.identities.clone());
        d.set_rng(weft_noise::hash(self.seed ^ self.time, section.x as i64, section.y as i64, section.z as i64));
        d.time = self.time;
        d.day_offset = self.day_offset;
        d.weather = self.weather_field(crate::content::content(), self.time);
        d.rain_in = self.rain_here();
        d.air = self.air.clone();
        self.regions.push(d);
        self.regions.len() - 1
    }

    /// Region owning `section`, or the neighboring one, or a new region. Touching several regions
    /// merges them on the spot: data that is about to connect must already share a region, so
    /// lighting and anything else reading neighbors never meets a border. Splits can wait.
    fn region_for(&mut self, c: &Content, section: IVec3) -> usize {
        if let Some(&r) = self.owner.get(&section) {
            return r;
        }
        let mut near: Vec<usize> = Vec::new();
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if let Some(&r) = self.owner.get(&(section + IVec3::new(dx, dy, dz))) {
                        near.push(r);
                    }
                }
            }
        }
        near.sort_unstable();
        near.dedup();
        let r = match near.len() {
            0 => self.new_region(section),
            1 => near[0],
            _ => self.merge(c, &near),
        };
        self.owner.insert(section, r);
        r
    }

    /// Folds regions into the largest of them; returns its index afterwards.
    fn merge(&mut self, c: &Content, list: &[usize]) -> usize {
        let original = *list
            .iter()
            .max_by_key(|&&i| self.regions[i].space.cubes.len())
            .unwrap();
        let mut target = original;
        for &i in list.iter().rev() {
            if i != original {
                let parcel = self.regions[i].take_sections(|_| true);
                self.regions[target].absorb(c, parcel);
                self.regions.remove(i);
                if i < target {
                    target -= 1;
                }
            }
        }
        // Area edits can reserve a section before it has any cubes to rebuild ownership from.
        for region in self.owner.values_mut() {
            *region = if list.binary_search(region).is_ok() {
                target
            } else {
                *region - (list.partition_point(|&i| i < *region) - usize::from(original < *region))
            };
        }
        log::debug!("dimension {}: {} regions merged", self.id, list.len());
        target
    }

    pub fn region_index(&self, pos: IVec3) -> Option<usize> {
        self.owner.get(&section_of_cube(cube_of(pos))).copied()
    }

    pub fn region_at(&mut self, pos: IVec3) -> Option<&mut Dim> {
        let r = self.region_index(pos)?;
        self.regions.get_mut(r)
    }

    /// Region for a position, created if needed (teleports, spawning players).
    pub fn ensure_region(&mut self, c: &Content, pos: DVec3) -> &mut Dim {
        let r = self.region_for(c, section_of(pos));
        &mut self.regions[r]
    }

    pub fn entity_region(&mut self, id: u64) -> Option<&mut Dim> {
        self.regions
            .iter_mut()
            .find(|r| r.entities.get(id).is_some())
    }

    pub fn entity_region_ref(&self, id: u64) -> Option<&Dim> {
        self.regions.iter().find(|r| r.entities.get(id).is_some())
    }

    pub fn entity(&self, id: u64) -> Option<&super::entity::Entity> {
        self.entity_region_ref(id).and_then(|r| r.entities.get(id))
    }

    pub fn has(&self, pos: IVec3) -> bool {
        self.owner
            .get(&section_of_cube(pos))
            .is_some_and(|&r| self.regions[r].has(pos))
    }

    /// Cubes settled since the last call.
    pub fn take_settled(&mut self) -> Vec<IVec3> {
        self.regions
            .iter_mut()
            .flat_map(|r| r.newly_settled.drain(..))
            .collect()
    }

    /// Cubes with block changes since the last call.
    pub fn take_edited(&mut self) -> Vec<IVec3> {
        let mut out: Vec<IVec3> = self
            .regions
            .iter_mut()
            .flat_map(|r| r.space.edited.drain())
            .collect();
        out.sort_unstable_by_key(|p| (p.x, p.y, p.z));
        out
    }

    /// Changes whenever a cube was loaded or became settled, or regions were reshaped.
    pub fn settled_version(&self) -> u64 {
        let settled: u64 = self.regions.iter().map(|r| r.settled_gen).sum();
        let cubes: u64 = self
            .regions
            .iter()
            .map(|r| r.space.cubes.len() as u64)
            .sum();
        settled ^ cubes << 24 ^ (self.regions.len() as u64) << 52
    }

    pub fn settled(&self, pos: IVec3) -> bool {
        self.owner
            .get(&section_of_cube(pos))
            .is_some_and(|&r| self.regions[r].settled.contains(&pos))
    }

    /// chiacraft (fast-flight-server): a loaded cube that still has the blocks it was generated
    /// with (`Space::generated_as`), nothing of a landing shown in place of its own and no power
    /// levels to show: what a client generating it has too.
    pub fn as_generated(&self, c: &Content, pos: IVec3) -> bool {
        let Some(r) = self.region_index(pos * 16) else { return false };
        let space = &self.regions[r].space;
        let (Some(copy), Some(cube)) = (space.generated_as.get(&pos), space.cubes.get(&pos)) else { return false };
        cube.same_as(copy) && !space.not_shown.keys().any(|&q| cube_of(q) == pos) && space.signals.levels_in(c, pos, cube).is_empty()
    }

    pub fn snapshot(&self, pos: IVec3) -> Option<Arc<Cube>> {
        let r = *self.owner.get(&section_of_cube(pos))?;
        self.regions[r].snapshot(pos)
    }

    /// Loaded cubes of nothing but air right under `pos`, at most `max`.
    pub fn air_below(&self, pos: IVec3, max: i32) -> i32 {
        (1..=max)
            .take_while(|&d| {
                self.snapshot(pos - IVec3::Y * d)
                    .is_some_and(|c| c.palette() == [crate::content::AIR])
            })
            .count() as i32
    }

    pub fn get(&self, p: IVec3) -> Option<u32> {
        let r = *self.owner.get(&section_of_cube(cube_of(p)))?;
        self.regions[r].get(0, p)
    }

    /// `fresh`: generated just now, not read from storage (chiacraft, fast-flight-server).
    pub fn insert(
        &mut self,
        c: &'static Content,
        pos: IVec3,
        mut cube: Cube,
        entities: &[u8],
        mut conn: u16,
        mut lit: super::dim::Lit,
        fresh: bool,
    ) {
        self.generating.remove(&pos);
        // Loaded meanwhile (an area edit loads what it opens up at once).
        if self.has(pos) {
            return;
        }
        let generated = cube.generated.take();
        // Edits made while it was being made.
        let edited = self.catch_up_edits(pos, &mut cube);
        // chiacraft (light-load): lit afresh over doubted saved light: saved again with it. One
        // read before it was doubted is lit whole here.
        let mut afresh = lit == super::dim::Lit::Afresh;
        if afresh {
            lit = super::dim::Lit::Prelit;
        }
        if lit == super::dim::Lit::Saved && self.light_missed.remove(&pos).is_some() {
            lit = super::dim::Lit::No;
            afresh = true;
        }
        if edited {
            lit = super::dim::Lit::No;
            conn = super::dim::see_through(c, &cube);
        }
        // chiacraft (fast-flight-server): what a client generating it makes too.
        let copy = (fresh && !edited).then(|| cube.block_copy());
        let r = self.region_for(c, section_of_cube(pos));
        let d = &mut self.regions[r];
        d.insert(c, pos, cube, lit);
        if let Some(copy) = copy {
            d.space.generated_as.insert(pos, copy);
        }
        d.space.conn.insert(pos, conn);
        if edited || afresh {
            d.space.modified.insert(pos);
        }
        // What the save held may need writing again once it is gone from here.
        let timers = super::persist::read_timers(c, entities);
        if !timers.is_empty() || entities.len() > 12 {
            d.on_disk.insert(pos);
        }
        d.space.restore_timers(timers);
        let mut bodies = Vec::new();
        let now = d.time;
        for (owner, inv, comps, blocks) in super::persist::read(c, entities, now) {
            let e = match owner {
                super::persist::SavedOwner::Block { id, block, old_position } => {
                    if d.entities.contains_owner(id) {
                        continue;
                    }
                    if c.game.has_block_data(block.kind) && d.block_data_fits(c, block) {
                        d.entities.insert_block(c, id, block, inv, comps);
                    } else {
                        let drop_at = old_position.unwrap_or_else(|| {
                            if d.has_space(block.frame) {
                                d.space_pose(block.frame).to_world(block.center())
                            } else {
                                pos.as_dvec3() * 16.0
                            }
                        });
                        for stack in inv.into_iter().flatten() {
                            d.spawn_item(0, c, drop_at, stack);
                        }
                    }
                    continue;
                }
                super::persist::SavedOwner::Entity(e) => e,
            };
            let id = e.id;
            if d.entities.contains_owner(id)
                || e.mount.is_some()
                    && e.frame
                        .is_some_and(|parent| !d.bodies.contains_key(&parent))
            {
                continue;
            }
            if let Some(saved) = blocks {
                let mut body = super::space::Space::from_saved(c, saved.blocks);
                body.restore_timers(saved.timers);
                if e.mount.is_some() || e.ship.is_some() {
                    body.track_mounted_blocks();
                }
                d.bodies.insert(id, Box::new(body));
                bodies.push(id);
            }
            d.entities.insert_with(c, e, inv, comps);
            d.entities.update_mount_pose(id);
        }
        for id in bodies {
            d.add_missing_on_body(c, id);
        }
        d.add_missing_block_data(0, c, pos);
        if let Some(g) = generated {
            d.joined(0, c, *g);
        }
    }

    /// Gives a cube coming from storage or generation the area edits made while it was away
    /// (or before it was ever generated), once each. Whether that changed it.
    pub fn catch_up_edits(&self, pos: IVec3, cube: &mut Cube) -> bool {
        super::area::catch_up(&self.edits, pos, cube)
    }

    /// Loaded cubes changed since they were generated or loaded (saved when they unload).
    pub fn modified(&self) -> impl Iterator<Item = IVec3> + '_ {
        self.regions
            .iter()
            .flat_map(|r| r.space.modified.iter().copied())
    }

    pub fn connectivity(&mut self, c: &Content, pos: IVec3) -> Option<u16> {
        let r = *self.owner.get(&section_of_cube(pos))?;
        self.regions[r].connectivity(c, pos)
    }

    pub fn settle_down(&mut self, pos: IVec3) {
        if let Some(&r) = self.owner.get(&section_of_cube(pos)) {
            self.regions[r].settle_down(pos);
        }
    }

    pub fn spawn_point(&self, c: &Content) -> DVec3 {
        let def = &c.dims[self.id as usize];
        let mut pos = def.spawn_at;
        if let Some((by, cb)) = def.spawn {
            let mut args = abi::SpawnArgs { seed: self.seed, pos: pos.into() };
            host::invoke(by, cb, &mut args);
            pos = args.pos.to_array();
        } else if let Some(p) = search_spawn(c, def, self.id, self.seed) {
            pos = p;
        }
        DVec3::new(pos[0] as f64 + 0.5, pos[1] as f64 + 1.0, pos[2] as f64 + 0.5)
    }

    /// Makes area edit `fill` (its id given here): every region's loaded cubes now, the rest
    /// when they load. `fresh` cubes are not loaded and filled whole: made directly.
    pub fn area_fill(&mut self, c: &'static Content, mut fill: super::area::AreaFill, fresh: &[IVec3]) {
        let start = std::time::Instant::now();
        fill.id = self.edits.last().map_or(1, |e| e.id + 1);
        Arc::make_mut(&mut self.edits).push(fill.clone());
        // Regions first (making one may merge others), then who gets what.
        for &cp in fresh {
            self.region_for(c, section_of_cube(cp));
        }
        let mut made: Vec<Vec<IVec3>> = vec![Vec::new(); self.regions.len()];
        for &cp in fresh {
            made[self.owner[&section_of_cube(cp)]].push(cp);
        }
        let mut total = super::area::FillStats::default();
        for (r, made) in self.regions.iter_mut().zip(&made) {
            let s = r.area_fill(c, &fill, made);
            total.cubes += s.cubes;
            total.whole += s.whole;
            total.relit += s.relit;
            total.edges += s.edges;
            total.apply_ms += s.apply_ms;
            total.light_ms += s.light_ms;
        }
        log::info!(
            "area fill {}: {} cubes changed ({} whole), {:.0} ms applying, {} relit in {:.0} ms, {} edge updates queued, {:.0} ms in all",
            fill.id,
            total.cubes,
            total.whole,
            total.apply_ms,
            total.relit,
            total.light_ms,
            total.edges,
            start.elapsed().as_secs_f64() * 1000.0
        );
    }

    pub fn set_time(&mut self, t: u64) {
        self.time = t;
        for r in &mut self.regions {
            r.time = t;
        }
    }

    /// `/time`: moves the sky only. `time` keeps counting, since everything waiting on a tick
    /// (flowing water, timers, growth, effects) is timed by it.
    pub fn set_day_time(&mut self, t: u64) {
        self.day_offset = t as i64 - self.time as i64;
        self.day_moved = true;
        for r in &mut self.regions {
            r.day_offset = self.day_offset;
        }
    }

    /// How fast the time of day runs from now (`Host::set_day_rate`): players hear at once.
    pub fn set_day_rate(&mut self, rate: f32) {
        let rate = if rate.is_finite() { rate.clamp(0.0, 100.0) as f64 } else { 1.0 };
        if rate != self.day_rate {
            self.day_rate = rate;
            self.day_moved = true;
        }
    }

    /// After a tick: a day running at another rate than ticks gains or loses the difference.
    pub fn run_day_clock(&mut self) {
        if self.day_rate == 1.0 {
            return;
        }
        self.day_rest += self.day_rate - 1.0;
        let whole = self.day_rest.trunc();
        if whole != 0.0 {
            self.day_rest -= whole;
            self.day_offset += whole as i64;
            for r in &mut self.regions {
                r.day_offset = self.day_offset;
            }
        }
    }

    pub fn set_weather(&mut self, weather: Option<u16>, ticks: u64) {
        self.weather = weather;
        self.weather_until = weather.map_or(0, |_| self.time.saturating_add(ticks));
        self.weather_moved = true;
        let field = self.weather_field(crate::content::content(), self.time);
        let only = self.rain_here();
        for r in &mut self.regions {
            r.weather = field;
            r.rain_in = only.clone();
        }
    }

    pub(super) fn weather_field(&self, c: &Content, tick: u64) -> crate::weather::WeatherField {
        crate::weather::WeatherField::new(c, self.id, self.seed, tick as f64, self.weather)
            .with_front(self.current_front(), tick as f64)
    }

    fn current_front(&self) -> Option<crate::weather::FrontTrack> {
        if self.time < self.manual_until {
            return self.preview_front;
        }
        self.front.filter(|_| self.weather == Some(self.mod_weather))
    }

    pub(super) fn weather_message(&self) -> crate::net::ToClient {
        crate::net::ToClient::Weather {
            id: self.weather_wire(),
            only: self.rain_here().map(|o| o.to_vec()),
            front: self.current_front(),
        }
    }

    pub fn weather_wire(&self) -> u32 {
        self.weather.map_or(crate::weather::AUTOMATIC, u32::from)
    }

    /// What happens in its sky from now on; players hear only of a change (the strength in 64ths,
    /// so a mod may set it every tick).
    pub fn set_sky_event(&mut self, kind: u32, strength: f32) {
        let q = |s: f32| (s * 64.0).round();
        if self.sky_event.0 == kind && q(self.sky_event.1) == q(strength) {
            return;
        }
        self.sky_event = (kind, strength);
        self.sky_event_moved = true;
    }

    /// Every biome's tint colors from now on (`tints`, see `Host::set_biome_tints`); players hear
    /// only of a change.
    pub fn set_tints(&mut self, tints: Vec<u32>) {
        if *self.tints == tints {
            return;
        }
        self.tints = Arc::new(tints);
        self.tints_moved = true;
    }

    /// Weather `weather` from now on only in `biomes` (none, or weather 0: clear everywhere): a
    /// mod's weather by place and season (chiacraft, `set_rain`), over the moving weather field.
    /// A `/weather` command's override wins until its time is up, then the mod's is back.
    /// Players hear only of a change.
    pub fn set_rain(&mut self, mut biomes: Vec<u32>, weather: u16) {
        biomes.sort_unstable();
        biomes.dedup();
        let weather = if biomes.is_empty() { 0 } else { weather };
        if self.rain_in.as_deref() == Some(&biomes) && self.mod_weather == weather {
            return;
        }
        if weather == 0 || !crate::content::content().game.weathers.get(weather as usize).is_some_and(|w| w.falls()) {
            self.front = None;
        } else if self.front.is_none() {
            // Surface wind is clockwise from north. Hold the storm track
            // through changes to the list of eligible biomes.
            self.front = Some(crate::weather::Front::seasonal(self.seed, self.id, self.air.1));
        }
        self.rain_in = Some(Arc::new(biomes));
        self.mod_weather = weather;
        if self.time >= self.manual_until {
            self.set_weather(Some(weather), u64::MAX);
        }
    }

    /// Where the weather falls: the mod's biomes, or wherever the field says (no mod saying, or a
    /// `/weather` command's time).
    pub fn rain_here(&self) -> Option<Arc<Vec<u32>>> {
        if self.time < self.manual_until { None } else { self.rain_in.clone() }
    }

    /// The air in its biomes from now on (`air`); players hear only of a change.
    pub fn set_air(&mut self, mut air: Vec<(u32, f32, f32, f32, u32)>, heading: f32) {
        air.sort_unstable_by_key(|a| a.0);
        air.dedup_by_key(|a| a.0);
        let heading = heading.rem_euclid(360.0);
        if self.air.0 == air && self.air.1 == heading {
            return;
        }
        self.air = Arc::new((air, heading));
        self.air_moved = true;
        for r in &mut self.regions {
            r.air = self.air.clone();
        }
    }

    /// `/weather`: everywhere for `ticks`, whatever a mod says, then the mod's again; `None`
    /// (the moving field) is the mod's at once when a mod says.
    pub fn set_manual_weather(&mut self, weather: Option<u16>, ticks: u64) {
        self.preview_front = None;
        if weather.is_none() && self.rain_in.is_some() {
            self.manual_until = 0;
            return self.set_weather(Some(self.mod_weather), u64::MAX);
        }
        self.manual_until = self.time.saturating_add(ticks);
        self.set_weather(weather, ticks);
    }

    /// Fires the dimension's timers that are due, in its first region; with none loaded they wait.
    pub fn tick_timers(&mut self, c: &Content) {
        for r in &mut self.regions {
            self.timers.append(&mut r.dim_timers);
        }
        let Some(r) = self.regions.first_mut() else { return };
        let time = self.time;
        self.timers.retain(|(at, event, data)| {
            let due = *at <= time;
            if due {
                r.emit(0, c, *event, data);
            }
            !due
        });
    }

    /// The moving weather field, or a forced weather until its time is up; under a mod's weather
    /// (`set_rain`) the mod's, back to it when a `/weather` command's time is up.
    pub fn tick_weather(&mut self, c: &Content, time: u64) {
        if self.weather.is_some() && time >= self.weather_until {
            self.preview_front = None;
            self.manual_until = 0;
            match self.rain_in {
                Some(_) => self.set_weather(Some(self.mod_weather), u64::MAX),
                None => self.set_weather(None, 0),
            }
        }
        let field = self.weather_field(c, time);
        for region in &mut self.regions {
            region.weather = field;
        }
        if c.dims[self.id as usize].has_weather()
            && let Some(r) = self.regions.first_mut()
        {
            let tick = abi::WeatherTick { dim: self.id, weather: field.at_pos(DVec3::ZERO) as u32 };
            r.emit_engine(0, c, abi::event::WEATHER_TICK, &tick);
        }
    }

    pub fn day_time(&self) -> u64 {
        self.time.saturating_add_signed(self.day_offset)
    }

    /// Recomputes regions from the sections in use: merges touching regions, splits separated
    /// parts. Data moves in parcels; each region keeps the part it holds most of.
    pub fn regionize(&mut self, c: &Content) {
        self.dirty = false;
        // Timers set on the dimension stay with it whatever happens to the regions.
        for r in &mut self.regions {
            self.timers.append(&mut r.dim_timers);
        }
        self.regions
            .retain(|r| !r.space.cubes.is_empty() || !r.entities.list.is_empty());
        let per_region: Vec<FxHashSet<IVec3>> = self.regions.iter().map(|r| r.sections()).collect();
        let all: Vec<IVec3> = per_region
            .iter()
            .flatten()
            .copied()
            .collect::<FxHashSet<_>>()
            .into_iter()
            .collect();
        let index: FxHashMap<IVec3, usize> = all.iter().enumerate().map(|(i, &s)| (s, i)).collect();
        let mut parent: Vec<usize> = (0..all.len()).collect();
        fn find(p: &mut [usize], mut x: usize) -> usize {
            while p[x] != x {
                p[x] = p[p[x]];
                x = p[x];
            }
            x
        }
        for (i, &s) in all.iter().enumerate() {
            for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if let Some(&j) = index.get(&(s + IVec3::new(dx, dy, dz))) {
                            let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                            if a != b {
                                parent[a.max(b)] = a.min(b);
                            }
                        }
                    }
                }
            }
        }
        // Canonical component ids: the smallest section in each, so the result does not depend on
        // hash order.
        let mut root_min: FxHashMap<usize, IVec3> = FxHashMap::default();
        for (i, &s) in all.iter().enumerate() {
            let r = find(&mut parent, i);
            let e = root_min.entry(r).or_insert(s);
            if (s.x, s.y, s.z) < (e.x, e.y, e.z) {
                *e = s;
            }
        }
        let comp_of = |s: IVec3, parent: &mut Vec<usize>| root_min[&find(parent, index[&s])];

        // Primary component of each region: where most of its sections are.
        let mut primary: Vec<Option<IVec3>> = Vec::new();
        for secs in &per_region {
            let mut counts: FxHashMap<IVec3, usize> = FxHashMap::default();
            for &s in secs {
                *counts.entry(comp_of(s, &mut parent)).or_default() += 1;
            }
            primary.push(
                counts
                    .into_iter()
                    .max_by(|a, b| {
                        a.1.cmp(&b.1)
                            .then((b.0.x, b.0.y, b.0.z).cmp(&(a.0.x, a.0.y, a.0.z)))
                    })
                    .map(|x| x.0),
            );
        }
        let sec_comp: FxHashMap<IVec3, IVec3> = all.iter().map(|&s| (s, comp_of(s, &mut parent))).collect();
        let changed = per_region
            .iter()
            .enumerate()
            .any(|(i, secs)| secs.iter().any(|s| Some(sec_comp[s]) != primary[i]))
            || {
                let mut seen = FxHashSet::default();
                primary.iter().flatten().any(|p| !seen.insert(*p))
            };
        if !changed {
            self.owner = per_region
                .iter()
                .enumerate()
                .flat_map(|(i, secs)| secs.iter().map(move |&s| (s, i)))
                .collect();
            return;
        }

        // Split: every region gives away what is not in its primary component.
        let mut parcels: Vec<(IVec3, super::dim::Parcel)> = Vec::new();
        for (i, r) in self.regions.iter_mut().enumerate() {
            let mine = primary[i];
            let foreign: FxHashSet<IVec3> = per_region[i]
                .iter()
                .filter(|s| Some(sec_comp[*s]) != mine)
                .map(|s| sec_comp[s])
                .collect();
            for comp in foreign {
                let sc = &sec_comp;
                parcels.push((comp, r.take_sections(|s| sc.get(&s) == Some(&comp))));
            }
        }
        // Merge: regions sharing a primary component fold into the first one.
        let mut by_comp: FxHashMap<IVec3, usize> = FxHashMap::default();
        let mut order: Vec<usize> = (0..self.regions.len()).collect();
        order.sort_by_key(|&i| primary[i].map(|p| (p.x, p.y, p.z)));
        let mut removed = vec![false; self.regions.len()];
        for i in order {
            let Some(p) = primary[i] else {
                removed[i] = true;
                continue;
            };
            match by_comp.get(&p) {
                Some(&target) => {
                    let all_parcel = self.regions[i].take_sections(|_| true);
                    self.regions[target].absorb(c, all_parcel);
                    removed[i] = true;
                    log::debug!("dimension {}: regions merged", self.id);
                }
                None => {
                    by_comp.insert(p, i);
                }
            }
        }
        for (comp, parcel) in parcels {
            let target = match by_comp.get(&comp) {
                Some(&t) => t,
                None => {
                    let t = self.new_region(comp);
                    removed.push(false);
                    by_comp.insert(comp, t);
                    log::debug!("dimension {}: region split", self.id);
                    t
                }
            };
            self.regions[target].absorb(c, parcel);
        }
        let mut i = 0;
        self.regions.retain(|_| {
            let keep = !removed[i];
            i += 1;
            keep
        });
        self.rebuild_owner();
    }

    fn rebuild_owner(&mut self) {
        self.owner.clear();
        for (i, r) in self.regions.iter().enumerate() {
            for s in r.sections() {
                self.owner.insert(s, i);
            }
        }
    }
}

/// Open ground near 0, 0 on the dimension's columns: biomes tagged `spawn_biome` first, then
/// any land above the sea, never where caves took the ground or in a scattered thing (trees).
fn search_spawn(c: &Content, def: &crate::content::DimensionDef, dim: u32, seed: u64) -> Option<[i32; 3]> {
    def.column(seed, 0, 0)?;
    let sea = def.sea_level().unwrap_or(i32::MIN + 2);
    let preferred = c.components.id(abi::comp::SPAWN_BIOME);
    let good = |x: i32, z: i32, prefer: bool| {
        let col = def.column(seed, x, z)?;
        let biome_ok = !prefer || preferred.is_some_and(|t| c.components.has(crate::components::BIOME, col.biome, t));
        (col.height != i32::MIN
            && col.height > sea + 1
            && biome_ok
            && !def.carved(seed, x, z)
            && !crate::features::stands_near(c, def, dim, seed, x, z))
        .then_some([x, col.height, z])
    };
    for prefer in [true, false] {
        for r in 0..200 {
            for k in 0..8 {
                let a = k as f64 / 8.0 * std::f64::consts::TAU;
                let (x, z) = ((r as f64 * 16.0 * a.cos()) as i32, (r as f64 * 16.0 * a.sin()) as i32);
                if let Some(p) = good(x, z, prefer) {
                    return Some(p);
                }
            }
        }
    }
    let col = def.column(seed, 0, 0)?;
    Some([0, col.height.max(def.sea_level().unwrap_or(col.height)), 0])
}
