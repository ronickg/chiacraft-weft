//! Getting cubes: asking for what players' views need, taking in what was made, unloading the rest.

use super::*;

fn restore_cave_biomes(c: &Content, dim: u32, seed: u64, pos: IVec3, cube: &mut Cube) {
    if let (Some(terrain), Some(biomes)) = (&c.dims[dim as usize].terrain, &mut cube.biomes) {
        crate::world::cube::edit_biomes(biomes, |b| terrain.backfill_cave_biomes(seed, pos, b));
    }
}

/// chiacraft (joinwelcome, 12-05): cube loads' time from asked to a worker taking them up.
static QUEUED_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static QUEUED_N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Server {
    /// Inserts generated cubes and keeps the workers fed until `deadline`, between ticks.
    pub(super) fn load_until(&mut self, deadline: Instant) {
        let c = content();
        let mut refilled = Instant::now();
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let busy = |s: &Self| !s.backlog.is_empty() || s.dims.iter().any(|d| !d.generating.is_empty());
            if !busy(self) {
                // What just arrived may have opened up more to load: look before sleeping.
                self.request_generation(c);
                refilled = Instant::now();
                if !busy(self) {
                    break;
                }
            }
            let before = self.backlog.len();
            self.receive_generated(c, deadline);
            // Keep the queue full without redoing the visibility walk on every pass.
            if now - refilled > Duration::from_millis(5) {
                self.request_generation(c);
                refilled = Instant::now();
            }
            if self.backlog.len() == before {
                // Nothing could be inserted: wait for the next cube from the workers.
                match self
                    .gen_rx
                    .recv_timeout((deadline - Instant::now().min(deadline)).min(Duration::from_millis(2)))
                {
                    Ok(g) => self.backlog.push_back(g),
                    Err(_) => continue,
                }
            }
        }
    }

    /// `load` channel: where the pipeline stands; at trace level also why waiting cubes wait.
    pub(super) fn report_load(&mut self) {
        // chiacraft (import-guards, 12-09): an imported world's cubes made without a load.
        super::import_probe::report();
        // chiacraft (far-send probe, 12-08): whether far send's budget slows the tick.
        {
            let t: Vec<u64> = TICK_US
                .iter()
                .map(|a| a.swap(0, Ordering::Relaxed))
                .collect();
            log::debug!(
                target: "load",
                "server tick: {:.2} ms avg, {:.2} ms max over {} ticks",
                t[0] as f64 / 1000.0 / t[2].max(1) as f64,
                t[1] as f64 / 1000.0,
                t[2]
            );
        }
        let sh = &self.shared;
        let (made, put) = (sh.generated.load(Ordering::Relaxed), sh.inserted.load(Ordering::Relaxed));
        let (made_before, put_before) = std::mem::replace(&mut self.load_seen, (made, put));
        let generating: usize = self.dims.iter().map(|d| d.generating.len()).sum();
        log::debug!(
            target: "load",
            "generating {generating}, waiting to insert {}, wanted {}, unsent {} | last second: {} generated, {} inserted",
            self.backlog.len(),
            self.wanted.len(),
            sh.unsent.load(Ordering::Relaxed),
            made - made_before,
            put - put_before,
        );
        // chiacraft (lodall, 12-07): the workers' time per cube made since the last line, and how many
        // cores that kept busy: whether a 20x flight's loading is short of raw speed or of order.
        {
            static PREV: std::sync::Mutex<Option<(Instant, u64, u64)>> = std::sync::Mutex::new(None);
            let gen_ns = sh.gen_ns.load(Ordering::Relaxed);
            let mut prev = PREV.lock().unwrap();
            if let Some((t, m, g)) = *prev {
                let (dm, dg, dt) = (made.saturating_sub(m), gen_ns.saturating_sub(g), t.elapsed().as_secs_f64());
                log::debug!(
                    target: "load",
                    "generation since the last line: {dm} cubes in {dt:.2} s, {:.0} us each on a worker, {:.2} cores busy",
                    dg as f64 / 1000.0 / dm.max(1) as f64,
                    dg as f64 / 1e9 / dt.max(1e-3)
                );
            }
            *prev = Some((Instant::now(), made, gen_ns));
        }
        let n = made.max(1) as f64 * 1000.0;
        let stages: Vec<String> = dim::GEN_STAGES
            .iter()
            .zip(&dim::GEN_STAGE_NS)
            .map(|(name, ns)| format!("{name} {:.0}", ns.load(Ordering::Relaxed) as f64 / n))
            .collect();
        log::debug!(
            target: "load",
            "per cube so far (us): {} | {made} generated, {:.0} us each; {put} inserted, {:.0} us each",
            stages.join(", "),
            sh.gen_ns.load(Ordering::Relaxed) as f64 / n,
            sh.insert_ns.load(Ordering::Relaxed) as f64 / put.max(1) as f64 / 1000.0,
        );
        if let Some(line) = super::storage_lock::report() {
            let n = QUEUED_N.load(Ordering::Relaxed);
            log::debug!(
                target: "load",
                "{line}; cube loads waited {:.1} ms each for a worker ({n}); saves {} written, {} the same as stored",
                QUEUED_NS.load(Ordering::Relaxed) as f64 / 1e6 / n.max(1) as f64,
                crate::saves::SAVES_WRITTEN.load(Ordering::Relaxed),
                crate::saves::SAVES_SKIPPED.load(Ordering::Relaxed)
            );
        }
        if let Some(t) = content().dims.first().and_then(|d| d.terrain.as_ref()) {
            static PEAK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let (n, bytes) = t.cached();
            let peak = PEAK.fetch_max(bytes, Ordering::Relaxed).max(bytes);
            log::debug!(target: "load", "terrain column cache: {n} cube columns, {:.1} MB (peak {:.1} MB)", bytes as f64 / 1e6, peak as f64 / 1e6);
        }
        for dim in 0..4u32.min(content().dims.len() as u32) {
            let costs = crate::features::feature_costs(content(), dim, 12);
            if !costs.is_empty() {
                log::debug!(
                    target: "load",
                    "features of {} so far (s on workers, server and client): {}",
                    content().dims[dim as usize].name,
                    costs.iter().map(|(n, s)| format!("{n} {s:.1}")).collect::<Vec<_>>().join(", ")
                );
                // chiacraft (finish pool F0): their calls.
                log::debug!(
                    target: "load",
                    "feature calls of {} so far: {}",
                    content().dims[dim as usize].name,
                    crate::features::feature_calls_line(content(), dim, 12)
                );
                // chiacraft (finish pool F0b): the snapshot cubes their reads outside the cube go through.
                log::debug!(target: "load", "snapshot cubes so far: {}", crate::generation::snapshot_cubes_line());
                log::debug!(target: "load", "snapshot cubes by stage so far: {}", crate::generation::snapshot_stages_line());
                log::debug!(target: "load", "far detail cubes so far: {}", crate::generation::detail_cubes_line());
                log::debug!(target: "load", "tree points so far: {}", crate::generation::tree_points_line(crate::content::content()));
            }
        }
        if !crate::log::on(crate::log::Channel::Load, log::Level::Trace) || self.backlog.is_empty() {
            return;
        }
        // Same rule as `receive_generated`: a cube waits for the one above it.
        let queued: FxHashSet<(u32, IVec3)> = self.backlog.iter().map(|g| (g.dim, g.pos)).collect();
        let (mut above_queued, mut above_generating, mut above_unrequested, mut ready) = (0, 0, 0, 0);
        let mut stuck = Vec::new();
        for g in &self.backlog {
            let above = (g.dim, g.pos + IVec3::Y);
            if queued.contains(&above) {
                above_queued += 1;
            } else if self.dims[g.dim as usize].generating.contains(&above.1) {
                above_generating += 1;
            } else if self.wanted.contains(&above) {
                above_unrequested += 1;
                if stuck.len() < 5 {
                    stuck.push(format!("{} {}", g.dim, g.pos));
                }
            } else {
                ready += 1;
            }
        }
        log::trace!(
            target: "load",
            "waiting: {above_queued} for a queued cube above, {above_generating} for one generating, {above_unrequested} for one not requested yet {stuck:?}, {ready} ready (out of time)"
        );
    }

    pub(super) fn receive_generated(&mut self, c: &'static Content, deadline: Instant) {
        self.backlog.extend(self.gen_rx.try_iter());
        // Top-down so sky light is right the first time: a cube waits while the one above it is
        // still generating or waiting itself. Sorted to keep runs reproducible.
        let mut list: Vec<Generated> = self.backlog.drain(..).collect();
        list.sort_by_key(|g| (g.dim, -g.pos.y, g.pos.x, g.pos.z));
        let mut pending: FxHashSet<(u32, IVec3)> = list.iter().map(|g| (g.dim, g.pos)).collect();
        for g in list {
            if g.cube.is_none() {
                self.dims[g.dim as usize].generating.remove(&g.pos);
                pending.remove(&(g.dim, g.pos));
                continue;
            }
            let above = (g.dim, g.pos + IVec3::Y);
            let late = Instant::now() >= deadline;
            let above_coming =
                pending.contains(&above) || self.dims[g.dim as usize].generating.contains(&above.1) || self.wanted.contains(&above);
            if late || above_coming {
                self.backlog.push_back(g);
                continue;
            }
            pending.remove(&(g.dim, g.pos));
            self.wanted.remove(&(g.dim, g.pos));
            let t = Instant::now();
            self.dims[g.dim as usize].insert(c, g.pos, g.cube.unwrap(), &g.entities, g.conn, g.lit, g.fresh);
            self.shared
                .insert_ns
                .fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
            self.shared.inserted.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Cubes players need, nearest columns first and each column top-down; loading and
    /// generation run on the rayon pool.
    pub(super) fn request_generation(&mut self, c: &'static Content) {
        // Enough jobs to keep every worker busy for a whole tick; the backlog counts too so
        // generation never runs far ahead of lighting.
        let budget = crate::background().current_num_threads() * 64;
        let queued: FxHashSet<(u32, IVec3)> = self.backlog.iter().map(|g| (g.dim, g.pos)).collect();
        *self.shared.views.write() = self
            .players
            .iter()
            .filter(|p| p.streams_world())
            .map(|p| (p.dim, self.view(p)))
            .collect();
        // chiacraft (`load_queue`): cubes still waiting for a worker that no view or ticket
        // wants any more leave the queue now, not when a worker reaches them, so a teleport
        // frees the budget at once.
        let ranked = queue_on();
        if ranked {
            for (d, p) in self
                .gen_queue
                .drop_unwanted(|d, p| still_wanted(&self.shared, d, p))
            {
                self.dims[d as usize].generating.remove(&p);
            }
        }
        // Cubes the backlog waits on (the ones above, see `receive_generated`) go first, whatever
        // the budget: a backlog that fills the budget waiting for them would stall loading for good.
        let mut blockers: Vec<(u32, IVec3)> = self
            .backlog
            .iter()
            .map(|g| (g.dim, g.pos + IVec3::Y))
            .filter(|&(d, p)| self.wanted.contains(&(d, p)) && !queued.contains(&(d, p)))
            .collect();
        blockers.sort_unstable_by_key(|&(d, p)| (d, p.x, p.y, p.z));
        blockers.dedup();
        let mut rerank: FxHashMap<(u32, IVec3), i32> = FxHashMap::default();
        for (d, p) in blockers {
            if self.dims[d as usize].generating.contains(&p) {
                rerank.insert((d, p), load_queue::BLOCKER);
            } else {
                self.spawn_generation(d, p, load_queue::BLOCKER);
            }
        }
        let in_flight: usize = self.dims.iter().map(|d| d.generating.len()).sum::<usize>() + self.backlog.len();
        // A joining or teleported player's cubes skip the budget, like the blockers.
        let urgent_player = ranked
            && self
                .players
                .iter()
                .any(|p| p.arrival.is_some() || p.landing.is_some());
        if in_flight >= budget && !urgent_player {
            if ranked {
                self.gen_queue.rerank(rerank);
            }
            return;
        }
        let mut wanted: Vec<(i32, u32, IVec3)> = Vec::new();
        self.wanted.clear();
        let edited: Vec<Vec<IVec3>> = self.dims.iter_mut().map(|d| d.take_edited()).collect();
        for pi in 0..self.players.len() {
            let p = &self.players[pi];
            if !p.streams_world() {
                continue;
            }
            let view = self.view(p);
            let (center, r, h) = (view.center, view.radius, view.up);
            let pdim = p.dim;
            let edited = &edited[pdim as usize];
            let key = (pdim, view, self.dims[pdim as usize].settled_version());
            if p.gen_done == Some(key) && edited.is_empty() {
                continue;
            }
            let def = &c.dims[pdim as usize];
            let (_, hi) = view.loaded_y(def);
            let in_view = |pos: IVec3| view.contains_in(def, pos);
            // chiacraft: the cubes a joining or teleported player waits on (the client enters
            // once the 5x5 columns around it show) go ahead of everything else.
            if p.landing.is_some_and(|t| t.elapsed() > LANDING_FOR) {
                self.players[pi].landing = None;
            }
            let p = &self.players[pi];
            let urgent = ranked && (p.arrival.is_some() || p.landing.is_some());
            // Down to the land under the player (a cube into it): the client counts a column as
            // shown only once its cubes reach the ground (`World::column_shown`).
            let floor = if urgent {
                def.column(self.cfg.seed, center.x * 16 + 8, center.z * 16 + 8)
                    .map_or(center.y, |col| (col.height >> 4).min(center.y))
                    - 1
            } else {
                i32::MAX
            };
            let urgent_cube = |pos: IVec3| urgent && (pos.x - center.x).abs() <= 2 && (pos.z - center.z).abs() <= 2 && pos.y >= floor;
            let priority = |pos: IVec3| view.order(pos) - if urgent_cube(pos) { load_queue::URGENT } else { 0 };
            let mut urgent_left = false;
            let Server { players, dims, wanted: wanted_set, .. } = &mut *self;
            let dim = &mut dims[pdim as usize];
            let p = &mut players[pi];
            // The visibility fill follows the player and goes on from cubes that arrived.
            let vis = p.vis.get_or_insert_with(visibility::Visibility::new);
            let (arrived, left) = vis.update(dim, c, view, &in_view, NEAR, edited);
            let vis = p.vis.as_ref().unwrap();
            let mut missing: Vec<IVec3> = vis.waiting.keys().copied().collect();
            // Above the view the column is loaded up to open sky, so light coming down is right.
            let sky_column = |pos: IVec3| view.column(pos) && pos.y > center.y + h && pos.y <= hi;
            for y in center.y + h + 1..=hi {
                for dz in -r..=r {
                    for dx in -r..=r {
                        let pos = IVec3::new(center.x + dx, y, center.z + dz);
                        if sky_column(pos) && !dim.has(pos) {
                            missing.push(pos);
                        }
                    }
                }
            }
            // Columns capped by ground nobody will load are dark from above: their light is final.
            // Candidates: cubes just reached, and the ones under cubes that left the view.
            let tops: Vec<IVec3> = arrived
                .iter()
                .copied()
                .chain(left.iter().map(|&q| q - IVec3::Y))
                .filter(|&q| {
                    dim.has(q)
                        && !dim.settled(q)
                        && !dim.has(q + IVec3::Y)
                        && !vis.seen.contains(&(q + IVec3::Y))
                        && !sky_column(q + IVec3::Y)
                })
                .collect();
            for t in tops {
                dim.settle_down(t);
            }
            // Everything above a wanted cube up to the top of the range comes first, so light
            // always arrives from above before a cube is lit; otherwise it would be lit dark and
            // the whole column relit when the sky shows up. Solid cubes cost almost nothing.
            if def.sky_light {
                let mut seen: FxHashSet<IVec3> = missing.iter().copied().collect();
                let mut above = Vec::new();
                for &pos in &missing {
                    let mut q = pos + IVec3::Y;
                    while q.y <= hi && !dim.has(q) && seen.insert(q) {
                        above.push(q);
                        q += IVec3::Y;
                    }
                }
                missing.extend(above);
            }
            for &pos in &missing {
                urgent_left |= urgent_cube(pos);
                if queued.contains(&(pdim, pos)) {
                    continue;
                }
                let order = priority(pos);
                if dim.generating.contains(&pos) {
                    // Still queued, maybe: it moves with the view.
                    let r = rerank.entry((pdim, pos)).or_insert(order);
                    *r = (*r).min(order);
                } else {
                    wanted.push((order, pdim, pos));
                    wanted_set.insert((pdim, pos));
                }
            }
            if !urgent_left {
                p.landing = None;
            }
            self.players[pi].gen_done = missing.is_empty().then_some(key);
        }
        // What tickets keep, after what players see.
        for d in 0..self.dims.len() as u32 {
            let dim = &self.dims[d as usize];
            for pos in self.forced_missing(d, |p| dim.has(p)) {
                if !dim.generating.contains(&pos) && !queued.contains(&(d, pos)) {
                    wanted.push((i32::MAX, d, pos));
                    self.wanted.insert((d, pos));
                }
            }
        }
        if ranked {
            self.gen_queue.rerank(rerank);
        }
        if wanted.is_empty() {
            return;
        }
        wanted.sort_by_key(|w| w.0);
        // The best priority of a cube more than one player wants (not always next to each other).
        let mut seen = FxHashSet::default();
        wanted.retain(|w| seen.insert((w.1, w.2)));
        let urgent = wanted.partition_point(|w| w.0 < 0);
        for &(priority, dim, pos) in wanted
            .iter()
            .take(urgent.max(budget.saturating_sub(in_flight)))
        {
            self.spawn_generation(dim, pos, priority);
        }
    }

    /// Queues a cube to load or generate and adds a worker job that takes the best queued cube
    /// when it starts (chiacraft, `load_queue`); the cube arrives through `gen_rx`.
    pub(super) fn spawn_generation(&mut self, dim: u32, pos: IVec3, priority: i32) {
        // Off (`core:load_queue`): one priority for all, so workers take cubes in the order asked.
        let priority = if queue_on() { priority } else { 0 };
        self.dims[dim as usize].generating.insert(pos);
        self.gen_queue
            .push(priority, load_queue::Job { dim, pos, edits: self.dims[dim as usize].edits.clone(), asked: Instant::now() });
        let queue = self.gen_queue.clone();
        let tx = self.gen_tx.clone();
        let seed = self.cfg.seed;
        let storage = self.storage.clone();
        let shared = self.shared.clone();
        let scope = Scope::current().unwrap_or_else(Scope::now);
        let job = move || {
            // Every queued cube has its job, so an empty queue means another job took this one's
            // cube, or the cube was dropped.
            // A cube whose column's starts another worker is working out would wait for them here:
            // take the next best one meanwhile (`core:load_skip_busy`).
            let job = if crate::features::skip_busy() {
                queue.pop_skipping(crate::features::SKIP_LOOK, |j| crate::features::starts_busy(content(), j.dim, seed, j.pos.x, j.pos.z))
            } else {
                queue.pop()
            };
            let Some(load_queue::Job { dim, pos, edits, asked }) = job else { return };
            // chiacraft (joinwelcome): how long it waited for a worker (`report_load`).
            QUEUED_NS.fetch_add(asked.elapsed().as_nanos() as u64, Ordering::Relaxed);
            QUEUED_N.fetch_add(1, Ordering::Relaxed);
            scope.with(|| {
                if !still_wanted(&shared, dim, pos) {
                    let _ = tx.send(Generated { dim, pos, cube: None, entities: Vec::new(), conn: 0, lit: dim::Lit::No, fresh: false });
                    return;
                }
                let t = Instant::now();
                let mut st = t;
                // chiacraft (import-guards, 12-09): in an imported world, none from the formula inside it.
                let loaded = storage.map_or(Loaded::Formula, |s| load_checked(&s, dim, pos));
                let fresh = !matches!(loaded, Loaded::Got(_));
                dim::gen_stage(4, &mut st);
                let (cube, entities, lit) = match loaded {
                    Loaded::Got(l) => make_ready(content(), dim, seed, &edits, pos, Some(l), &mut st),
                    Loaded::Air => make_air(content(), dim, seed, &edits, pos, &mut st),
                    Loaded::Formula => make_ready(content(), dim, seed, &edits, pos, None, &mut st),
                };
                dim::gen_stage(5, &mut st);
                let conn = dim::see_through(content(), &cube);
                dim::gen_stage(6, &mut st);
                shared
                    .gen_ns
                    .fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                shared.generated.fetch_add(1, Ordering::Relaxed);
                let _ = tx.send(Generated { dim, pos, cube: Some(cube), entities, conn, lit, fresh });
            })
        };
        // chiacraft (server-load, 12-07, `core:load_pool`, 2; 0 off): a twin of each job on a small
        // pool of the server's own, below normal. Both take the best queued cube when they start
        // (the one that finds the queue empty returns), so the best cube waits at most for one
        // of these, not behind `background`'s far tile starts and LOD work: on the 5090's
        // imported worlds a cube load waited 266-509 ms for a worker there.
        if let Some(pool) = load_pool() {
            pool.spawn(job.clone());
        }
        crate::background().spawn(job);
    }

    /// chiacraft (light-load): cubes light taken back missed this tick (`Lighter::missed`), still
    /// not loaded, go to the storage: their saved light is doubted when they load. Before new loads
    /// are asked, every tick, so a cube missed now never loads trusting its old light.
    pub(super) fn mark_light_stale(&mut self) {
        for (di, d) in self.dims.iter_mut().enumerate() {
            let missed: Vec<IVec3> = d
                .regions
                .iter_mut()
                .flat_map(|r| std::mem::take(&mut r.space.light_missed))
                .collect();
            // Loaded cubes an edit relit that will not be saved with it: a copy on disk is old.
            let touched: Vec<IVec3> = d
                .regions
                .iter_mut()
                .flat_map(|r| {
                    let touched = std::mem::take(&mut r.space.light_touched);
                    let modified = &r.space.modified;
                    touched.into_iter().filter(move |p| !modified.contains(p))
                })
                .collect();
            if !touched.is_empty() {
                if let Some(s) = &self.storage {
                    s.lock().mark_light_stale(di as u32, touched);
                }
            }
            if missed.is_empty() {
                continue;
            }
            let missed: Vec<IVec3> = missed.into_iter().filter(|&p| !d.has(p)).collect();
            let tick = self.tick;
            // Long enough for any read already under way to have come in.
            d.light_missed.retain(|_, t| tick.saturating_sub(*t) < 200);
            d.light_missed.extend(missed.iter().map(|&p| (p, tick)));
            if let Some(s) = &self.storage {
                s.lock().mark_light_stale(di as u32, missed);
            }
        }
    }

    /// Every half second, so a fast flight drops a few thousand cubes at a time, not tens.
    pub(super) fn unload_unused(&mut self, c: &'static Content) {
        if self.tick % 10 != 0 {
            return;
        }
        self.expire_forced();
        for di in 0..self.dims.len() {
            let def = &c.dims[di];
            let views: Vec<(View, i32, i32)> = self
                .players
                .iter()
                .filter(|p| p.streams_world() && p.dim as usize == di)
                .map(|p| {
                    let view = self.view(p);
                    let (lo, hi) = view.loaded_y(def);
                    (view.grown(3), lo - 3, hi + 3)
                })
                .collect();
            let near = |pos: IVec3| {
                views
                    .iter()
                    .any(|&(v, lo, hi)| v.column(pos) && pos.y >= lo && pos.y <= hi)
            };
            let idle = self.idle_cubes(di as u32, near);
            let tickets: Vec<super::forced::Ticket> = self.forced[di].values().copied().collect();
            let storage = self.storage.clone();
            let d = &mut self.dims[di];
            for r in &mut d.regions {
                r.idle = idle.clone();
            }
            let before: usize = d.regions.iter().map(|r| r.space.cubes.len()).sum();
            for r in &mut d.regions {
                let removed = r.retain_cubes(c, |pos| {
                    views
                        .iter()
                        .any(|&(v, lo, hi)| v.column(pos) && pos.y >= lo && pos.y <= hi)
                        || tickets.iter().any(|t| t.contains(pos))
                });
                let around: Vec<_> = removed
                    .iter()
                    .map(|x| r.around(x.0, |p| removed.iter().find(|o| o.0 == p).map(|o| o.1.clone())))
                    .collect();
                let children =
                    if removed.iter().any(|entry| !entry.2.is_empty()) { r.entities.structure_children() } else { Default::default() };
                for ((pos, cube, inside), around) in removed.into_iter().zip(around) {
                    let inside = super::entity::Entities::indexed_structure_tree(&inside, &children);
                    if let Some(s) = &storage {
                        // Written in the background; loads queue behind it there.
                        let (s, mut bytes, dim) = (s.clone(), super::serialize_tree(c, r, &inside), r.id);
                        persist::append_timers(&mut bytes, c, &r.take_timers(pos));
                        let scope = Scope::current().unwrap_or_else(Scope::now);
                        crate::background()
                            .spawn(move || scope.with(|| crate::saves::save_shared(&s, c, dim, pos, &cube, &around, &bytes)));
                    }
                    for id in inside {
                        r.entities.remove(id, weft_abi::removal::UNLOADED);
                        r.bodies.remove(&id);
                    }
                }
                r.compact(0, c);
            }
            d.dirty |= d.regions.iter().map(|r| r.space.cubes.len()).sum::<usize>() != before;
        }
    }

    /// An area edit, with the cubes it opens up to players' views loaded first on every core:
    /// the visibility fill would reach them one wave of loading at a time otherwise (seconds of
    /// floating caves and holes into the sky). Cubes it fills whole are made, not generated.
    pub(super) fn area_fill(&mut self, c: &'static Content, dim: u32, fill: area::AreaFill) {
        let start = Instant::now();
        let views: Vec<View> = self
            .players
            .iter()
            .filter(|p| p.streams_world() && p.dim == dim)
            .map(|p| self.view(p))
            .collect();
        let def = &c.dims[dim as usize];
        let in_view = |cp: IVec3| views.iter().any(|v| v.contains_in(def, cp));
        // Blocks it keeps may be anywhere in terrain: such cubes are generated.
        let keeps = fill.keeps_any();
        let d = &self.dims[dim as usize];
        let (lo, hi) = fill.shape.bounds();
        let (lo, hi) = (((lo - 17.0) / 16.0).floor().as_ivec3(), ((hi + 17.0) / 16.0).floor().as_ivec3());
        let (mut whole, mut load) = (Vec::new(), Vec::new());
        for z in lo.z..=hi.z {
            for y in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    let cp = IVec3::new(x, y, z);
                    // The cubes it changes and the ones next to them.
                    if !fill.near(cp, 17.0) || d.has(cp) || !in_view(cp) {
                        continue;
                    }
                    if fill.covers(cp) && !keeps {
                        whole.push(cp);
                    } else {
                        load.push(cp);
                    }
                }
            }
        }
        let (seed, storage, edits) = (self.cfg.seed, self.storage.clone(), &self.dims[dim as usize].edits);
        let mut made: Vec<(IVec3, Cube, Vec<u8>, u16, dim::Lit, bool)> = load
            .par_iter()
            .map(|&pos| {
                // chiacraft (import-guards): as the cube loads (`load_checked`).
                let loaded = storage
                    .as_ref()
                    .map_or(Loaded::Formula, |s| load_checked(s, dim, pos));
                let fresh = !matches!(loaded, Loaded::Got(_));
                let mut st = Instant::now();
                let (cube, entities, lit) = match loaded {
                    Loaded::Got(l) => make_ready(c, dim, seed, edits, pos, Some(l), &mut st),
                    Loaded::Air => make_air(c, dim, seed, edits, pos, &mut st),
                    Loaded::Formula => make_ready(c, dim, seed, edits, pos, None, &mut st),
                };
                let conn = dim::see_through(c, &cube);
                (pos, cube, entities, conn, lit, fresh)
            })
            .collect();
        made.sort_unstable_by_key(|m| (-m.0.y, m.0.x, m.0.z));
        let loaded = made.len();
        for (pos, cube, entities, conn, lit, fresh) in made {
            self.dims[dim as usize].insert(c, pos, cube, &entities, conn, lit, fresh);
        }
        let size = hi - lo + 1;
        log::info!(
            "area fill of {} cubes across: loaded {loaded} cubes it opens up, made {} it fills whole, {:.0} ms",
            size.max_element(),
            whole.len(),
            start.elapsed().as_secs_f64() * 1000.0
        );
        self.dims[dim as usize].area_fill(c, fill, &whole);
        if let Some(e) = self.dims[dim as usize].edits.last() {
            let spec = e.spec(c);
            for p in self
                .players
                .iter_mut()
                .filter(|p| p.streams_world() && p.dim == dim)
            {
                p.conn
                    .send(ToClient::Edits { dim, specs: vec![spec.clone()], all: false });
            }
        }
    }
}

/// chiacraft (join-speed, 12-03): `Storage::load` with only the read under the storage lock;
/// decompressing and reading the cube happen outside it, so workers loading saved cubes no
/// longer wait on each other (the imported world's spawn: 742 us a cube, all in turn, lc9).
/// The cube stored at `pos`, its entities' bytes, and whether its saved light may hold light gone
/// since (`Storage::light_stale`).
/// `timer`: a far reader's, timing each part (`FarTimer`); None elsewhere.
fn load_unlocked(storage: &Arc<Mutex<Storage>>, dim: u32, pos: IVec3, timer: Option<&mut FarTimer>) -> Option<(Cube, Vec<u8>, bool)> {
    use super::storage_lock::{Site, lock};
    use crate::saves::{OpenStep, OpenedRegion, ReadPlan};
    let mut timer = timer;
    let mut step = |part: FarPart| {
        if let Some(t) = timer.as_deref_mut() {
            t.step(part);
        }
    };
    // chiacraft (joinwelcome, 12-05): the lock only to find the cube; its region opened and its
    // bytes read without it (the spawn's loads queued on it for 6.2 s on the 5090, jc_h5).
    let mut raw = None;
    // chiacraft (region-flight, 12-09): a wait on a region another reader opens is not a try.
    let (mut tries, mut waits) = (0, 0);
    while tries < 4 {
        tries += 1;
        step(FarPart::Plan);
        let plan = lock(storage, Site::CubeLoad).plan_read(dim, pos);
        match plan {
            ReadPlan::Wait(opening) if waits < 8 => {
                waits += 1;
                tries -= 1;
                step(FarPart::OpenWait);
                let t = std::time::Instant::now();
                opening.wait();
                region_open_waited(t.elapsed());
            }
            ReadPlan::Wait(_) => break,
            ReadPlan::None => return None,
            ReadPlan::Read(p) => {
                step(FarPart::Read);
                raw = Some(p.read()?);
                break;
            }
            // chiacraft (cubesave): being written without the lock: its bytes from memory.
            ReadPlan::Ready(r) => {
                raw = Some(r);
                break;
            }
            ReadPlan::Open { dim, r, path, writes } => {
                // chiacraft (region-ro, 12-08): each step of the open timed (pair R: every slow far
                // read was all open, the disk at 15%).
                REGION_OPENS[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let opened = OpenedRegion::open_to_read(path, &mut |s| {
                    step(match s {
                        OpenStep::Dir => FarPart::Dir,
                        OpenStep::OpenRw => FarPart::OpenRw,
                        OpenStep::Header => FarPart::Header,
                        OpenStep::Reader => FarPart::ReaderOpen,
                        OpenStep::Writer => FarPart::WriterOpen,
                        OpenStep::OpenRo => FarPart::OpenRo,
                    })
                });
                match opened {
                    Ok(opened) => {
                        step(FarPart::Install);
                        if lock(storage, Site::RegionOpen).install_region(dim, r, opened, writes) {
                            REGION_OPENS[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    Err(e) => {
                        lock(storage, Site::RegionOpen).open_failed(dim, r);
                        log::error!("opening the region of cube {pos}: {e}");
                        return None;
                    }
                }
            }
        }
    }
    // Saves kept changing its region: read as before, under the lock.
    let raw = match raw {
        Some(raw) => raw,
        None => {
            step(FarPart::Plan);
            lock(storage, Site::CubeLoad).load_raw(dim, pos)?
        }
    };
    step(FarPart::Decode);
    let missing = raw.missing_content();
    let stale = raw.light_stale;
    let (cube, entities, unknown, hash) = raw.decode_hashed();
    if missing || hash.is_some() || stale {
        step(FarPart::Unknown);
        let mut s = lock(storage, Site::CubeUnknown);
        s.loaded(dim, pos, unknown, hash);
        if stale {
            s.light_relit(dim, pos);
        }
    }
    Some((cube?, entities, stale))
}

/// chiacraft (import-guards, 12-09): what a cube load gave (`load_checked`).
enum Loaded {
    Got((Cube, Vec<u8>, bool)),
    /// Made as air: Minecraft's in an imported chunk.
    Air,
    /// Made from our terrain formula, as before.
    Formula,
}

/// chiacraft (import-guards, 12-09): `core:import_load_retry` (on): in an imported world a saved
/// cube whose region could not be opened or read is read again (three times, 25-75 ms apart)
/// before anything else is made; off: made at once, as before.
fn import_load_retry() -> bool {
    crate::config::try_by_name("core:import_load_retry").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (import-guards, 12-09): `core:import_air` (on): in an imported world a cube missing
/// from an imported chunk's column (and a saved one never read) is made as air, never from our
/// formula; off: from the formula, as before. Past the import's edge the formula still makes
/// the land.
fn import_air() -> bool {
    crate::config::try_by_name("core:import_air").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (import-guards, 12-09): `load_unlocked`, and when it finds nothing in an imported
/// world, why (`Storage::miss_kind`) and what is made instead (`import_probe`): an unreadable
/// saved cube read again; a cube missing from an imported chunk (Minecraft's air: the import saves
/// every section of a chunk) made as air, so our formula's land (tfallL0's spires) never stands in
/// the server's world, nor is sent or saved over the import.
fn load_checked(storage: &Arc<Mutex<Storage>>, dim: u32, pos: IVec3) -> Loaded {
    use super::import_probe::{Made, note};
    use super::storage_lock::{Site, lock};
    use crate::saves::Miss;
    if let Some(l) = load_unlocked(storage, dim, pos, None) {
        return Loaded::Got(l);
    }
    if !crate::saves::imported_dim(dim) {
        return Loaded::Formula;
    }
    let miss = lock(storage, Site::CubeLoad).miss_kind(dim, pos);
    let made = match miss {
        Miss::NoFile => Made::NoFile,
        Miss::NotInHeader => {
            if !lock(storage, Site::CubeLoad).column_imported(dim, pos) {
                Made::Edge
            } else if import_air() {
                Made::ColumnAir
            } else {
                Made::ColumnFormula
            }
        }
        Miss::Unreadable => {
            if import_load_retry() {
                for k in 1..=3u64 {
                    std::thread::sleep(std::time::Duration::from_millis(25 * k));
                    if let Some(l) = load_unlocked(storage, dim, pos, None) {
                        note(dim, pos, Made::Retried);
                        return Loaded::Got(l);
                    }
                }
            }
            log::warn!(target: "load", "saved cube {pos} of imported dimension {dim} could not be read");
            if import_air() { Made::UnreadableAir } else { Made::UnreadableFormula }
        }
    };
    note(dim, pos, made);
    match made {
        Made::ColumnAir | Made::UnreadableAir => Loaded::Air,
        _ => Loaded::Formula,
    }
}

/// chiacraft (import-guards): a cube made as air (`Loaded::Air`), with the biomes generation
/// gives it, lit as a generated one (`dim::prepare`).
fn make_air(c: &Content, dim: u32, seed: u64, edits: &[super::area::AreaFill], pos: IVec3, st: &mut Instant) -> (Cube, Vec<u8>, dim::Lit) {
    let generated = dim::generate(c, dim, seed, pos);
    let mut cube = Cube::uniform(crate::content::AIR, 0);
    cube.biomes = generated.biomes;
    *st = Instant::now();
    dim::prepare(c, dim, edits, pos, &mut cube);
    (cube, Vec::new(), dim::Lit::Prelit)
}

/// chiacraft (light-load, 12-05): a cube read from storage keeps its saved light where it can
/// (`dim::prepare_saved`); one generated is lit on its own (`dim::prepare`).
/// `st`: the stage clock, restarted once the cube is made so `prepare`'s stage times only that.
fn make_ready(
    c: &Content,
    dim: u32,
    seed: u64,
    edits: &[super::area::AreaFill],
    pos: IVec3,
    loaded: Option<(Cube, Vec<u8>, bool)>,
    st: &mut Instant,
) -> (Cube, Vec<u8>, dim::Lit) {
    match loaded {
        Some((mut cube, entities, stale)) => {
            restore_cave_biomes(c, dim, seed, pos, &mut cube);
            *st = Instant::now();
            if !light_load_on() {
                dim::prepare(c, dim, edits, pos, &mut cube);
                return (cube, entities, dim::Lit::Prelit);
            }
            let lit = match dim::prepare_saved(c, dim, edits, pos, &mut cube, stale) {
                true => dim::Lit::Saved,
                // Its saved light was doubted: written again with the new.
                false if stale => dim::Lit::Afresh,
                false => dim::Lit::Prelit,
            };
            (cube, entities, lit)
        }
        None => {
            let mut cube = dim::generate(c, dim, seed, pos);
            *st = Instant::now();
            dim::prepare(c, dim, edits, pos, &mut cube);
            (cube, Vec::new(), dim::Lit::Prelit)
        }
    }
}

/// chiacraft (light-load): `WEFT_LIGHT_LOAD=0` lights loaded cubes afresh as before, to compare.
fn light_load_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("WEFT_LIGHT_LOAD").map_or(true, |v| v != "0"))
}

/// The cubes in a player's view that differ from generation: told about first (the client
/// does not generate them), then sent, loaded ones as they are and the rest from storage with
/// the area edits made since they were saved.
pub(super) fn send_far(
    c: &'static Content,
    p: &mut Player,
    dim: &mut DimSet,
    storage: Option<&Arc<Mutex<Storage>>>,
    view: View,
    tick: u64,
) {
    // What the client generates: the view and the sky column above it.
    let def = &c.dims[p.dim as usize];
    let center = view.center;
    let in_view = |q: IVec3| view.loaded(def, q);
    // chiacraft (saved-guess, 12-07): told about `saved_ahead()` cubes past the view too (the
    // margin both ends keep, `sync::send_cubes`' `keep` and `client::terrain`'s): the client's view
    // runs ahead of the one the server has by a tick or two, and what it was not told about it
    // made from the formula (an imported world's 20x flight: our mountain where its lake is).
    // Only those in view are sent; the rest wait in `to_send_far` till they are.
    let told = view.grown(saved_ahead());
    let in_told = |q: IVec3| told.loaded(def, q);
    // A view it has not been told about yet is told at once, before `send_cubes` sends any of its
    // cubes this tick: the client generates what it is not told about, and a cube it generated
    // where the server has its own (open sky over a cave) gave its light to the server's cubes.
    // chiacraft (headers-async): looked at every tick while headers it waits on are being read.
    if tick % 10 == 0 || p.announced.is_empty() || p.announced_view != Some(view) || !p.headers_wait.is_empty() {
        p.announced_view = Some(view);
        let mut new: Vec<IVec3> = dim
            .modified()
            .filter(|&q| in_told(q) && !p.announced.contains(&q))
            .collect();
        // chiacraft (asyncsave, 12-08, `core:save_off_tick`): the storage only tried here, on the tick:
        // held by an autosave writing off it, this looked again the next tick (`announced_view`
        // cleared) instead of waiting out the save's hold.
        let held = match storage {
            Some(s) if super::save_off_tick() => {
                let g = super::storage_lock::try_lock(s, super::storage_lock::Site::SavedIn);
                if g.is_none() {
                    p.announced_view = None;
                }
                g.map(|g| (s, g))
            }
            Some(s) => Some((s, super::storage_lock::lock(s, super::storage_lock::Site::SavedIn))),
            None => None,
        };
        if let Some((s, mut st)) = held {
            // chiacraft (join-speed): only the regions the view touches are looked at (`saved_in`).
            let (lo_y, hi_y) = told.loaded_y(def);
            let lo = IVec3::new(center.x - told.radius, lo_y, center.z - told.radius);
            let hi = IVec3::new(center.x + told.radius, hi_y, center.z + told.radius);
            let announced = &p.announced;
            if headers_async() {
                // chiacraft (headers-async, 12-07): headers not read yet are read off the tick and
                // the lock; till theirs are in, cubes within a cube of those regions wait
                // (`sync::send_cubes`, and below), so what the client made there meanwhile is
                // dropped (`In::Saved`) before any of the server's cubes beside it come.
                let (cubes, waiting, to_read) = st.saved_in_known(p.dim, lo, hi, center, |q| in_told(q) && !announced.contains(&q));
                // chiacraft (headers-ahead, 12-09, `core:headers_ahead`): the dimension's other region
                // headers too, nearest the stretch ahead of the flight first, a few at a time on the
                // header threads' second queue (the view's own go first), so a region's header is in
                // before the view reaches it (tfallA1: "158 read in 4415 ms" while ahead fell to 0).
                let ahead = match headers_ahead_lead() {
                    Some(lead) => {
                        let want = HEADERS_AHEAD_CAP.saturating_sub(AHEAD_IN_FLIGHT.load(Ordering::Relaxed));
                        let key = p.far_async.ahead_key(center, lead);
                        st.headers_ahead(p.dim, want, key)
                    }
                    None => Vec::new(),
                };
                drop(st);
                new.extend(cubes);
                p.headers_wait = waiting.into_iter().collect();
                for (r, path) in to_read {
                    read_header_later(s, p.dim, r, path, Ahead::No);
                }
                // chiacraft (headers-ahead): those within a region of the stretch also opened once
                // their header is in (`open_region_ahead`, single-flight), so the far readers find
                // them open; the rest only known (open regions are capped, `REGIONS_OPEN`).
                let on_lead = p
                    .far_async
                    .on_lead(center, headers_ahead_lead().unwrap_or(0.0));
                for (r, path) in ahead {
                    let open = on_lead(r);
                    read_header_later(s, p.dim, r, path, if open { Ahead::Open } else { Ahead::Header });
                }
            } else {
                new.extend(st.saved_in(p.dim, lo, hi, |q| in_told(q) && !announced.contains(&q)));
            }
        }
        new.sort_unstable_by_key(|q| (q.x, q.y, q.z));
        new.dedup();
        if !new.is_empty() {
            p.announced.extend(new.iter().copied());
            p.conn
                .send(ToClient::Saved { dim: p.dim, cubes: new.clone() });
            p.to_send_far.extend(new);
            // chiacraft (far-send async, 12-08): nearest the stretch the player flies next first.
            let key = p.far_async.order(center, p.pace.map_or(0.0, |x| x.1));
            p.to_send_far
                .sort_unstable_by_key(|q| std::cmp::Reverse(key(*q)));
        }
    }
    let mut n = 0;
    // chiacraft (saved-guess): told about ahead of the view, kept for when it is in it.
    let mut ahead = Vec::new();
    // chiacraft (far-send, 12-08): by time (`core:far_send_ms`), not 256 a tick.
    let budget_ms = crate::config::try_by_name("core:far_send_ms").map_or(8.0, crate::config::get);
    let (cap, budget) =
        if budget_ms > 0.0 { (4096, Some(std::time::Duration::from_secs_f64(budget_ms / 1000.0))) } else { (FAR_PER_TICK, None) };
    let start = Instant::now();
    let mut sent_now = 0u64;
    let mut stopped = false;
    // chiacraft (far-send async, 12-08, `core:far_send_async`): storage read by the far readers off
    // the tick; here what they read is sent, and the next are asked for.
    let asynchronous = far_async_on() && storage.is_some();
    if asynchronous {
        p.far_async.set_view(view);
        for d in p.far_async.take_done() {
            if p.sent.contains(&d.pos) {
                continue;
            }
            if !in_view(d.pos) {
                if in_told(d.pos) {
                    ahead.push(d.pos);
                }
                continue;
            }
            let cube = match (dim.snapshot(d.pos), d.cube) {
                (Some(cube), _) => cube,
                (None, Some(mut cube)) => {
                    dim.catch_up_edits(d.pos, &mut cube);
                    Arc::new(cube)
                }
                (None, None) => continue,
            };
            p.send_terrain_cube(dim, d.pos, cube);
            p.sent.insert(d.pos);
            sent_now += 1;
            if !dim.settled(d.pos) {
                p.provisional.insert(d.pos);
            }
        }
    }
    let (cap, budget) = if asynchronous { (FAR_ASK_PER_TICK, None) } else { (cap, budget) };
    loop {
        if n >= cap || (n % 16 == 15 && budget.is_some_and(|b| start.elapsed() >= b)) {
            stopped = !p.to_send_far.is_empty();
            break;
        }
        let Some(pos) = p.to_send_far.pop() else { break };
        if p.sent.contains(&pos) {
            continue;
        }
        if !in_view(pos) || near_headers_wait(&p.headers_wait, pos) {
            if in_told(pos) {
                ahead.push(pos);
            }
            continue;
        }
        let cube = match dim.snapshot(pos) {
            Some(cube) => cube,
            None if asynchronous => {
                if p.far_async.asked(pos) {
                    continue;
                }
                if p.far_async.full() {
                    p.to_send_far.push(pos);
                    stopped = true;
                    break;
                }
                n += 1;
                p.far_async.ask(storage.unwrap(), p.dim, dim.seed(), pos);
                continue;
            }
            None => {
                n += 1;
                let Some((mut cube, _)) =
                    storage.and_then(|s| super::storage_lock::lock(s, super::storage_lock::Site::FarLoad).load(p.dim, pos))
                else {
                    continue;
                };
                restore_cave_biomes(c, p.dim, dim.seed(), pos, &mut cube);
                dim.catch_up_edits(pos, &mut cube);
                Arc::new(cube)
            }
        };
        p.send_terrain_cube(dim, pos, cube);
        p.sent.insert(pos);
        sent_now += 1;
        // Its light is final only once it settles here; till then it is the stored one, or what a
        // loaded cube has so far: sent again then (`send_cubes`).
        if !dim.settled(pos) {
            p.provisional.insert(pos);
        }
    }
    far_send_probe(p, view, n as u64, sent_now, start.elapsed(), stopped, tick);
    // The farthest wait first in line from the end (nearest last).
    if !ahead.is_empty() {
        ahead.reverse();
        p.to_send_far.splice(0..0, ahead);
    }
}

/// chiacraft (far-send async, 12-08): cubes asked of the far readers a tick, and at most in flight
/// for a player (2048 x ~20 KB read and not sent yet: 40 MB at worst).
const FAR_ASK_PER_TICK: usize = 1024;
const FAR_IN_FLIGHT: usize = 2048;

fn far_async_on() -> bool {
    crate::config::try_by_name("core:far_send_async").is_none_or(|id| crate::config::get(id) > 0.5)
}

/// A cube a far reader read (None: not stored after all, or dropped: its column left the view).
pub(super) struct FarDone {
    epoch: u64,
    pos: IVec3,
    cube: Option<Cube>,
}

struct FarJob {
    storage: std::sync::Weak<Mutex<Storage>>,
    dim: u32,
    seed: u64,
    pos: IVec3,
    epoch: u64,
    view: Arc<[std::sync::atomic::AtomicI32; 3]>,
    done: crossbeam_channel::Sender<FarDone>,
    /// When asked (`far_clock` µs): the queue wait.
    asked: u64,
}

/// chiacraft (far-send async, 12-08): a player's storage reads off the tick (`send_far`): asked,
/// the channel the readers answer on, the view they drop jobs outside of, and the flight's
/// direction for the send order.
pub(super) struct FarAsync {
    epoch: u64,
    asked: FxHashSet<IVec3>,
    tx: crossbeam_channel::Sender<FarDone>,
    rx: crossbeam_channel::Receiver<FarDone>,
    view: Arc<[std::sync::atomic::AtomicI32; 3]>,
    last_center: Option<IVec3>,
    dir: glam::DVec2,
}

impl Default for FarAsync {
    fn default() -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        FarAsync {
            epoch: 0,
            asked: FxHashSet::default(),
            tx,
            rx,
            view: Arc::new([const { std::sync::atomic::AtomicI32::new(0) }; 3]),
            last_center: None,
            dir: glam::DVec2::ZERO,
        }
    }
}

impl FarAsync {
    /// A dimension change: what is asked or read is for the old one.
    pub(super) fn reset(&mut self) {
        self.epoch += 1;
        self.asked.clear();
        self.last_center = None;
        self.dir = glam::DVec2::ZERO;
    }

    fn asked(&self, pos: IVec3) -> bool {
        self.asked.contains(&pos)
    }

    fn full(&self) -> bool {
        self.asked.len() >= FAR_IN_FLIGHT
    }

    fn set_view(&self, view: View) {
        self.view[0].store(view.center.x, Ordering::Relaxed);
        self.view[1].store(view.center.z, Ordering::Relaxed);
        self.view[2].store(view.radius, Ordering::Relaxed);
    }

    fn ask(&mut self, storage: &Arc<Mutex<Storage>>, dim: u32, seed: u64, pos: IVec3) {
        self.asked.insert(pos);
        FAR_READS[0].fetch_add(1, Ordering::Relaxed);
        far_reader()
            .send(FarJob {
                storage: Arc::downgrade(storage),
                dim,
                seed,
                pos,
                epoch: self.epoch,
                view: self.view.clone(),
                done: self.tx.clone(),
                asked: far_clock(),
            })
            .ok();
    }

    fn take_done(&mut self) -> Vec<FarDone> {
        let mut out = Vec::new();
        while let Ok(d) = self.rx.try_recv() {
            if d.epoch != self.epoch {
                continue;
            }
            self.asked.remove(&d.pos);
            out.push(d);
        }
        out
    }

    /// chiacraft (headers-ahead, 12-09): a region's key for its header read ahead (smaller first): flat
    /// distance in cubes from its centre to the stretch from `center` to `lead` cubes ahead along the
    /// smoothed flight direction (`order` keeps it; none yet: nearest `center`), and height.
    fn ahead_key(&self, center: IVec3, lead: f64) -> impl Fn(IVec3) -> Option<i64> {
        let a = glam::DVec2::new(center.x as f64, center.z as f64);
        let b = a + self.dir * lead;
        let half = crate::saves::REGION_CUBES as f64 / 2.0;
        let cy = center.y as f64;
        move |r: IVec3| {
            let c = r.as_dvec3() * crate::saves::REGION_CUBES as f64 + glam::DVec3::splat(half);
            let p = glam::DVec2::new(c.x, c.z);
            let ab = b - a;
            let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
            let flat = p.distance_squared(a + ab * t);
            // Past the far view's reach (4096 blocks) beyond the stretch: not yet (a huge world's
            // headers are not all read and kept at once).
            if flat > HEADERS_AHEAD_BEYOND * HEADERS_AHEAD_BEYOND {
                return None;
            }
            let dy = c.y - cy;
            Some(((flat + dy * dy * 0.25) * 16.0) as i64)
        }
    }

    /// chiacraft (headers-ahead, 12-09): whether region `r` lies within a region of the stretch from
    /// `center` to `lead` cubes ahead (`ahead_key`'s), flat and in height: opened ahead.
    fn on_lead(&self, center: IVec3, lead: f64) -> impl Fn(IVec3) -> bool {
        let key = self.ahead_key(center, lead);
        let side = crate::saves::REGION_CUBES as f64;
        move |r: IVec3| key(r).is_some_and(|k| (k as f64) <= side * side * 16.0)
    }

    /// The send order's key (smaller first): flat distance in cubes to the stretch from `center`
    /// to where the player is in 1.5 s at `speed` b/s along its smoothed direction, and height.
    fn order(&mut self, center: IVec3, speed: f64) -> impl Fn(IVec3) -> i64 {
        if let Some(last) = self.last_center.filter(|&l| l != center) {
            let d = (center - last).as_dvec3();
            let step = glam::DVec2::new(d.x, d.z).normalize_or_zero();
            self.dir = (self.dir * 0.5 + step).normalize_or_zero();
        }
        self.last_center = Some(center);
        let a = glam::DVec2::new(center.x as f64, center.z as f64);
        let b = a + self.dir * (speed * 1.5 / 16.0).min(24.0);
        move |q: IVec3| {
            let p = glam::DVec2::new(q.x as f64, q.z as f64);
            let ab = b - a;
            let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
            let flat = p.distance_squared(a + ab * t);
            let dy = (q.y - center.y) as f64;
            ((flat + dy * dy * 0.25) * 256.0) as i64
        }
    }
}

/// Far readers' counts since the last `far send:` line: asked, read, µs reading, dropped.
static FAR_READS: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// chiacraft (far-readers, 12-08): where a far reader is (`FarTimer`): waiting on its queue, the
/// storage lock and the plan, the region file's opening (off the lock), its install (the lock, and
/// a compaction if due), the cube's bytes read, their decode, the unknown-content lock, the cave
/// biomes, and the answer sent. `Woken`: off the queue, before the view check (a wake the system
/// is slow to schedule shows here and in the queue wait).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum FarPart {
    Idle,
    Plan,
    /// chiacraft (region-ro, 12-08): the region file's open, step by step (`OpenStep`): its
    /// folder, the read-write handle, the header, the reader, the writer; or the one read-only
    /// handle (`core:region_read_only`).
    Dir,
    OpenRw,
    Header,
    ReaderOpen,
    WriterOpen,
    OpenRo,
    /// chiacraft (region-flight, 12-09): waiting on a region another reader is opening.
    OpenWait,
    Install,
    Read,
    Decode,
    Unknown,
    Restore,
    Send,
    Woken,
}

const FAR_N: usize = 16;
const FAR_PARTS: [&str; FAR_N] = [
    "recv",
    "plan",
    "dir",
    "open rw",
    "header",
    "reader open",
    "writer open",
    "open ro",
    "open wait",
    "install",
    "read",
    "decode",
    "unknown",
    "restore",
    "send",
    "woken",
];
/// chiacraft (region-flight, 12-09): region files opened to read since the last `far readers`
/// line, and of them put in (the rest lost to another's open or a save): with single flight
/// about one open a region.
static REGION_OPENS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];
/// Waits on a region another reader was opening: count, µs in all, slowest µs.
static REGION_OPEN_WAITS: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

fn region_open_waited(took: std::time::Duration) {
    use std::sync::atomic::Ordering;
    let us = took.as_micros() as u64;
    REGION_OPEN_WAITS[0].fetch_add(1, Ordering::Relaxed);
    REGION_OPEN_WAITS[1].fetch_add(us, Ordering::Relaxed);
    REGION_OPEN_WAITS[2].fetch_max(us, Ordering::Relaxed);
}

/// chiacraft (region-flight, 12-09): region `r` of dimension `dim` opened ahead of the reads that
/// will need it (read only with `core:region_read_only`), off the storage lock, as the one open
/// of it (readers needing it meanwhile wait on it). False when it is open, being opened, has no
/// file, or failed. For the header read-ahead queue.
pub(crate) fn open_region_ahead(storage: &Arc<Mutex<Storage>>, dim: u32, r: IVec3) -> bool {
    use super::storage_lock::{Site, lock};
    use crate::saves::OpenedRegion;
    let Some((path, writes)) = lock(storage, Site::RegionOpen).plan_open_ahead(dim, r) else { return false };
    REGION_OPENS[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    match OpenedRegion::open_to_read(path, &mut |_| {}) {
        Ok(opened) => {
            let installed = lock(storage, Site::RegionOpen).install_region(dim, r, opened, writes);
            if installed {
                REGION_OPENS[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            installed
        }
        Err(e) => {
            lock(storage, Site::RegionOpen).open_failed(dim, r);
            log::error!("opening region {r} ahead: {e}");
            false
        }
    }
}
/// Per part since the last `far readers` line: µs in all, and the slowest µs.
static FAR_PART_US: [std::sync::atomic::AtomicU64; FAR_N] = [const { std::sync::atomic::AtomicU64::new(0) }; FAR_N];
static FAR_PART_MAX: [std::sync::atomic::AtomicU64; FAR_N] = [const { std::sync::atomic::AtomicU64::new(0) }; FAR_N];
/// A job's wait from asked to taken off the queue since the last line: µs in all, slowest µs, jobs.
static FAR_QUEUE: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];
/// A reader's part now and since when (µs from `far_clock`), for the stuck list.
struct FarSlot {
    part: std::sync::atomic::AtomicU8,
    since: std::sync::atomic::AtomicU64,
}
static FAR_SLOTS: std::sync::OnceLock<Vec<FarSlot>> = std::sync::OnceLock::new();

fn far_clock() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// A far reader's clock over one read: each `step` ends the part before and starts the next.
struct FarTimer {
    slot: usize,
    part: FarPart,
    at: u64,
    start: u64,
    parts: [u64; FAR_N],
}

impl FarTimer {
    /// A job just taken off the queue (asked at `asked`, `far_clock` µs).
    fn new(slot: usize, asked: u64) -> Self {
        let at = far_clock();
        let waited = at.saturating_sub(asked);
        FAR_QUEUE[0].fetch_add(waited, Ordering::Relaxed);
        FAR_QUEUE[1].fetch_max(waited, Ordering::Relaxed);
        FAR_QUEUE[2].fetch_add(1, Ordering::Relaxed);
        let mut t = FarTimer { slot, part: FarPart::Idle, at, start: at, parts: [0; FAR_N] };
        t.step(FarPart::Woken);
        t
    }

    fn step(&mut self, part: FarPart) {
        let now = far_clock();
        self.parts[self.part as usize] += now - self.at;
        self.part = part;
        self.at = now;
        if let Some(s) = FAR_SLOTS.get().and_then(|s| s.get(self.slot)) {
            s.since.store(now, Ordering::Relaxed);
            s.part.store(part as u8, Ordering::Relaxed);
        }
    }

    /// The job is over (answer sent): its parts counted, and one of a second or more logged at once;
    /// the reader back on its queue.
    fn end(mut self, pos: IVec3) {
        self.step(FarPart::Idle);
        for (i, &us) in self.parts.iter().enumerate().skip(1) {
            FAR_PART_US[i].fetch_add(us, Ordering::Relaxed);
            FAR_PART_MAX[i].fetch_max(us, Ordering::Relaxed);
        }
        let took = self.at - self.start;
        if took >= 1_000_000 {
            let parts: Vec<String> = (1..FAR_N)
                .filter(|&i| self.parts[i] >= 1000)
                .map(|i| format!("{} {:.0}", FAR_PARTS[i], self.parts[i] as f64 / 1000.0))
                .collect();
            log::debug!(target: "load", "far read of cube {pos} took {:.0} ms: {} (ms)", took as f64 / 1000.0, parts.join(", "));
        }
    }
}

/// chiacraft (far-readers, 12-08, `core:far_readers_above`): far readers above normal priority, as the
/// pools whose work they wait beside (rayon's, the server's, far records'): at normal, on Windows a
/// thread under busy above-normal ones runs only when the system's starvation boost lifts it (about
/// every 4 s), as the pairs' reads stalled 4-10 s. 0 = normal, as before.
fn far_readers_above() -> bool {
    crate::config::try_by_name("core:far_readers_above").is_none_or(|id| crate::config::get(id) > 0.5)
}

/// chiacraft (far-readers, 12-08, `core:far_readers`): how many far reader threads; 0 = three, as before.
fn far_reader_count() -> usize {
    let n = crate::config::try_by_name("core:far_readers").map_or(0.0, crate::config::get);
    if n < 0.5 { 3 } else { (n as usize).clamp(1, 32) }
}

fn far_reader() -> &'static crossbeam_channel::Sender<FarJob> {
    static TX: std::sync::OnceLock<crossbeam_channel::Sender<FarJob>> = std::sync::OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<FarJob>();
        let count = far_reader_count();
        let _ = FAR_SLOTS.set(
            (0..count)
                .map(|_| FarSlot { part: std::sync::atomic::AtomicU8::new(0), since: std::sync::atomic::AtomicU64::new(0) })
                .collect(),
        );
        let above = far_readers_above();
        log::info!(target: "load", "far readers: {count} threads, {} priority", if above { "above normal" } else { "normal" });
        for i in 0..count {
            let rx = rx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("far reader {i}"))
                .spawn(move || {
                    if above {
                        crate::set_priority(crate::PRIORITY_ABOVE_NORMAL);
                    }
                    while let Ok(job) = rx.recv() {
                        let mut timer = FarTimer::new(i, job.asked);
                        let (cx, cz, r) =
                            (job.view[0].load(Ordering::Relaxed), job.view[1].load(Ordering::Relaxed), job.view[2].load(Ordering::Relaxed));
                        let (dx, dz) = (job.pos.x - cx, job.pos.z - cz);
                        let gone = dx * dx + dz * dz > (r + 2) * (r + 2);
                        let cube = if gone {
                            FAR_READS[3].fetch_add(1, Ordering::Relaxed);
                            None
                        } else if let Some(s) = job.storage.upgrade() {
                            let t = Instant::now();
                            let cube = load_unlocked(&s, job.dim, job.pos, Some(&mut timer)).map(|(mut cube, _, _)| {
                                timer.step(FarPart::Restore);
                                restore_cave_biomes(content(), job.dim, job.seed, job.pos, &mut cube);
                                cube
                            });
                            FAR_READS[1].fetch_add(1, Ordering::Relaxed);
                            FAR_READS[2].fetch_add(t.elapsed().as_micros() as u64, Ordering::Relaxed);
                            cube
                        } else {
                            None
                        };
                        timer.step(FarPart::Send);
                        let _ = job
                            .done
                            .send(FarDone { epoch: job.epoch, pos: job.pos, cube });
                        timer.end(job.pos);
                    }
                });
        }
        tx
    })
}

/// chiacraft (far-send probe, 12-08): sum, max and count of tick µs since the last `server tick:` line.
pub(super) static TICK_US: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// chiacraft (far-send probe, 12-08): once a second at debug, `far send:` the saved cubes read from
/// storage and sent to the player, the ms that took, the ticks the budget or cap stopped with cubes
/// left, and what it was told about in view but not sent yet, by distance band (blocks, flat) with
/// the nearest: told vs sent; the client's `lod ahead:` line has what arrived and shows.
fn far_send_probe(p: &Player, view: View, read: u64, sent: u64, took: std::time::Duration, stopped: bool, tick: u64) {
    use std::sync::atomic::AtomicU64;
    static SUM: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
    let add = |i: usize, v: u64| SUM[i].fetch_add(v, Ordering::Relaxed);
    add(0, read);
    add(1, sent);
    add(2, took.as_micros() as u64);
    add(3, u64::from(stopped));
    add(4, 1);
    if !tick.is_multiple_of(super::TPS as u64) || !crate::log::on(crate::log::Channel::Load, log::Level::Debug) {
        return;
    }
    let s: Vec<u64> = SUM.iter().map(|a| a.swap(0, Ordering::Relaxed)).collect();
    let r: Vec<u64> = FAR_READS
        .iter()
        .map(|a| a.swap(0, Ordering::Relaxed))
        .collect();
    let center = view.center;
    let mut bands = [0u32; 5];
    let mut nearest = i32::MAX;
    for &q in &p.to_send_far {
        if p.sent.contains(&q) || !view.column(q) {
            continue;
        }
        let d = q - center;
        let b = (((d.x * d.x + d.z * d.z) as f64).sqrt() * 16.0) as i32;
        nearest = nearest.min(b);
        bands[((b / 64) as usize).min(4)] += 1;
    }
    log::debug!(
        target: "load",
        "far send: {} read, {} sent in {:.1} ms over {} ticks, {} stopped with cubes left; told not sent in view {} (0-64 {}, 64-128 {}, 128-192 {}, 192-256 {}, 256+ {}), nearest {} b",
        s[0],
        s[1],
        s[2] as f64 / 1000.0,
        s[4],
        s[3],
        bands.iter().sum::<u32>(),
        bands[0],
        bands[1],
        bands[2],
        bands[3],
        bands[4],
        if nearest == i32::MAX { -1 } else { nearest }
    );
    if far_async_on() {
        // chiacraft (far-readers, 12-08): each part's µs a read and slowest ms, and the readers
        // in one part for over half a second now.
        let us: Vec<u64> = FAR_PART_US
            .iter()
            .map(|a| a.swap(0, Ordering::Relaxed))
            .collect();
        let max: Vec<u64> = FAR_PART_MAX
            .iter()
            .map(|a| a.swap(0, Ordering::Relaxed))
            .collect();
        let q: Vec<u64> = FAR_QUEUE
            .iter()
            .map(|a| a.swap(0, Ordering::Relaxed))
            .collect();
        let opens: Vec<u64> = REGION_OPENS
            .iter()
            .map(|a| a.swap(0, Ordering::Relaxed))
            .collect();
        let waits: Vec<u64> = REGION_OPEN_WAITS
            .iter()
            .map(|a| a.swap(0, Ordering::Relaxed))
            .collect();
        let kinds: Vec<u64> = crate::saves::REGION_OPEN_KINDS
            .iter()
            .map(|a| a.swap(0, Ordering::Relaxed))
            .collect();
        let jobs = q[2].max(1) as f64;
        let parts: Vec<String> = (1..FAR_N)
            .map(|i| format!("{} {:.0}/{:.1}", FAR_PARTS[i], us[i] as f64 / jobs, max[i] as f64 / 1000.0))
            .collect();
        let now = far_clock();
        let stuck: Vec<String> = FAR_SLOTS
            .get()
            .map(|slots| {
                slots
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| {
                        let part = s.part.load(Ordering::Relaxed) as usize;
                        let held = now.saturating_sub(s.since.load(Ordering::Relaxed));
                        (held >= 500_000).then(|| format!("{i} {} {:.0} ms", FAR_PARTS[part.min(FAR_N - 1)], held as f64 / 1000.0))
                    })
                    .collect()
            })
            .unwrap_or_default();
        log::debug!(
            target: "load",
            "far readers: {} asked, {} read ({:.0} us each), {} dropped out of view; {} in flight, {} queued; {} jobs, queue wait {:.1}/{:.1} ms each/max; parts us a job/max ms: {}; in one state over 0.5 s: {}; region opens {}, put in {} ({:.2} opens a region), {} waits on one opening ({:.1}/{:.1} ms each/max); region files opened: header {}, read {}, write {}, again after let go {}",
            r[0],
            r[1],
            r[2] as f64 / r[1].max(1) as f64,
            r[3],
            p.far_async.asked.len(),
            far_reader().len(),
            q[2],
            q[0] as f64 / jobs / 1000.0,
            q[1] as f64 / 1000.0,
            parts.join(", "),
            if stuck.is_empty() { "none".to_string() } else { stuck.join(", ") },
            opens[0],
            opens[1],
            opens[0] as f64 / opens[1].max(1) as f64,
            waits[0],
            waits[1] as f64 / waits[0].max(1) as f64 / 1000.0,
            waits[2] as f64 / 1000.0,
            kinds[crate::saves::REGION_OPEN_HEADER],
            kinds[crate::saves::REGION_OPEN_READ],
            kinds[crate::saves::REGION_OPEN_WRITE],
            kinds[crate::saves::REGION_OPEN_REOPEN]
        );
    }
}

/// chiacraft (headers-async, 12-07): whether cube `pos` is within a cube of a region whose header
/// is still being read (`Player::headers_wait`): light crosses at most one cube (15 < 16 blocks),
/// so only those could take light from a cube the client made where the server has its own.
pub(super) fn near_headers_wait(wait: &FxHashSet<IVec3>, pos: IVec3) -> bool {
    if wait.is_empty() {
        return false;
    }
    let (lo, hi) = (crate::saves::region_at(pos - IVec3::ONE), crate::saves::region_at(pos + IVec3::ONE));
    (lo.y..=hi.y).any(|y| (lo.z..=hi.z).any(|z| (lo.x..=hi.x).any(|x| wait.contains(&IVec3::new(x, y, z)))))
}

/// `core:headers_async`, read once (chiacraft, headers-async).
fn headers_async() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::try_by_name("core:headers_async").is_none_or(|id| crate::config::get(id) != 0.0))
}

/// A region header to read off the lock (`read_header_later`).
struct HeaderJob {
    storage: std::sync::Weak<Mutex<Storage>>,
    dim: u32,
    r: IVec3,
    path: std::path::PathBuf,
    /// chiacraft (headers-ahead): read ahead of the view (`core:headers_ahead`), not for it.
    ahead: Ahead,
}

/// chiacraft (headers-ahead): what a header job is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ahead {
    /// The view needs it.
    No,
    /// Read ahead of the view.
    Header,
    /// Read ahead, and the region opened once it is in, if it has saved cubes (`open_region_ahead`).
    Open,
}

/// chiacraft (headers-ahead, 12-09): header reads ahead of the view at most in flight at once (about
/// half a second of the four threads, refilled every half second or sooner), so
/// the order follows the flight (refilled every `send_far` look, nearest the stretch ahead first).
const HEADERS_AHEAD_CAP: usize = 64;
/// chiacraft (headers-ahead): how far from the stretch ahead, in cubes, headers are read (4096 blocks).
const HEADERS_AHEAD_BEYOND: f64 = 256.0;
static AHEAD_IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Headers read ahead since the last batch line.
static AHEAD_READ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Regions opened ahead (`Ahead::Open`) since the last batch line.
static AHEAD_OPENED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// chiacraft (headers-ahead, 12-09): `core:headers_ahead`, the lead in blocks the dimension's region
/// headers are read ahead along the flight (0: none, only the view's, as before); cubes here.
fn headers_ahead_lead() -> Option<f64> {
    if !headers_async() {
        return None;
    }
    let blocks = crate::config::try_by_name("core:headers_ahead").map_or(1536.0, crate::config::get);
    (blocks > 0.0).then_some(blocks / 16.0)
}

/// chiacraft (headers-async, 12-07): reads region `r`'s header on the header threads (four: a
/// cold file opens in 35-70 ms on the 5090, I/O bound) and puts it in under the lock, in the
/// order asked (nearest first). Logs each batch once the queue runs empty. chiacraft
/// (headers-ahead): those `ahead` of the view on a second queue, taken only when the view's is empty.
fn read_header_later(storage: &Arc<Mutex<Storage>>, dim: u32, r: IVec3, path: std::path::PathBuf, ahead: Ahead) {
    type Tx = crossbeam_channel::Sender<HeaderJob>;
    static TX: std::sync::OnceLock<(Tx, Tx)> = std::sync::OnceLock::new();
    let (now, later) = TX.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<HeaderJob>();
        let (tx_ahead, rx_ahead) = crossbeam_channel::unbounded::<HeaderJob>();
        for i in 0..4 {
            let (rx, rx_ahead) = (rx.clone(), rx_ahead.clone());
            let _ = std::thread::Builder::new()
                .name(format!("region headers {i}"))
                .spawn(move || {
                    loop {
                        let job = match rx.try_recv() {
                            Ok(job) => job,
                            Err(_) => crossbeam_channel::select_biased! {
                                recv(rx) -> j => match j { Ok(j) => j, Err(_) => break },
                                recv(rx_ahead) -> j => match j { Ok(j) => j, Err(_) => break },
                            },
                        };
                        let t = Instant::now();
                        let storage = job.storage.upgrade();
                        // chiacraft (region-lru, 12-09, `core:region_header_handover`): the header read
                        // through the region's own open, handed over to the readers.
                        let (mask, opened) = match &storage {
                            Some(s) if crate::saves::region_header_handover() => header_open(s, job.dim, job.r, &job.path),
                            _ => (crate::saves::read_header(&job.path), false),
                        };
                        let ms = t.elapsed().as_secs_f64() * 1e3;
                        let any = mask.iter().any(|&w| w != 0);
                        if let Some(s) = storage {
                            super::storage_lock::lock(&s, super::storage_lock::Site::HeaderRead).header_read(job.dim, job.r, mask);
                            if job.ahead == Ahead::Open && any && (opened || open_region_ahead(&s, job.dim, job.r)) {
                                AHEAD_OPENED.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        if job.ahead != Ahead::No {
                            AHEAD_IN_FLIGHT.fetch_sub(1, Ordering::Relaxed);
                            AHEAD_READ.fetch_add(1, Ordering::Relaxed);
                        }
                        note_header(ms, rx.is_empty() && rx_ahead.is_empty());
                    }
                });
        }
        (tx, tx_ahead)
    });
    if ahead != Ahead::No {
        AHEAD_IN_FLIGHT.fetch_add(1, Ordering::Relaxed);
    }
    let _ = (if ahead != Ahead::No { later } else { now }).send(HeaderJob { storage: Arc::downgrade(storage), dim, r, path, ahead });
}

/// chiacraft (region-lru, 12-09, `core:region_header_handover`): region `r`'s header for a header
/// thread, read by opening the region as a reader would (single flight) and putting it in when it
/// has saved cubes, so the readers find it open. Its saved bits, and whether it was put in. Open
/// already: its bits; being opened by another: the header read alone, as before.
fn header_open(storage: &Arc<Mutex<Storage>>, dim: u32, r: IVec3, path: &std::path::Path) -> (crate::saves::SavedMask, bool) {
    use super::storage_lock::{Site, lock};
    use crate::saves::{HeaderPlan, OpenedRegion};
    let plan = lock(storage, Site::HeaderRead).plan_open_header(dim, r);
    match plan {
        HeaderPlan::Known(mask) => (mask, false),
        HeaderPlan::Alone => (crate::saves::read_header(path), false),
        HeaderPlan::Open(path, writes) => match OpenedRegion::open_for_header(path) {
            Ok(opened) => {
                let mask = opened.mask();
                let mut s = lock(storage, Site::HeaderRead);
                s.header_read(dim, r, mask);
                if mask.iter().any(|&w| w != 0) {
                    let put = s.install_region(dim, r, opened, writes);
                    if put {
                        REGION_OPENS[1].fetch_add(1, Ordering::Relaxed);
                    }
                    (mask, put)
                } else {
                    // Nothing saved in it: nothing to read, let go.
                    s.open_failed(dim, r);
                    (mask, false)
                }
            }
            Err(_) => {
                lock(storage, Site::HeaderRead).open_failed(dim, r);
                (crate::saves::SavedMask::default(), false)
            }
        },
    }
}

/// The header threads' batch so far: (headers, since, slowest ms).
static HEADER_BATCH: std::sync::Mutex<Option<(u32, Instant, f64)>> = std::sync::Mutex::new(None);

fn note_header(ms: f64, last: bool) {
    let mut b = HEADER_BATCH.lock().unwrap();
    let e = b.get_or_insert((0, Instant::now() - Duration::from_secs_f64(ms / 1e3), 0.0));
    e.0 += 1;
    e.2 = e.2.max(ms);
    if last {
        let (n, since, max) = b.take().expect("just set");
        log::info!(
            target: "load",
            "region headers: {n} read off the storage lock in {:.0} ms (slowest {max:.0} ms), {} of them ahead, {} regions opened ahead",
            since.elapsed().as_secs_f64() * 1e3,
            AHEAD_READ.swap(0, Ordering::Relaxed),
            AHEAD_OPENED.swap(0, Ordering::Relaxed)
        );
    }
}

/// chiacraft (saved-guess, 12-07): `core:saved_ahead`, cubes past the view a player is told the
/// saved ones of (`send_far`); at most 2, the margin both ends keep those they were told of in.
fn saved_ahead() -> i32 {
    crate::config::try_by_name("core:saved_ahead")
        .map_or(2, |id| crate::config::get(id) as i32)
        .clamp(0, 2)
}

/// `core:load_queue`, on unless set off (chiacraft, `load_queue`).
fn queue_on() -> bool {
    crate::config::try_by_name("core:load_queue").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// How long a teleport's landing spot goes first at most (chiacraft, `load_queue`).
const LANDING_FOR: Duration = Duration::from_secs(60);

/// Whether a view or ticket still wants a cube: generation jobs and the queue drop the rest.
/// Columns go up to open sky, so nothing above the view's floor counts as left behind.
fn still_wanted(shared: &Shared, dim: u32, pos: IVec3) -> bool {
    shared.views.read().iter().any(|&(d, v)| {
        let v = v.grown(2);
        d == dim && v.column(pos) && pos.y >= v.center.y - v.down
    }) || shared
        .forced
        .read()
        .iter()
        .any(|&(d, lo, hi)| d == dim && pos.cmpge(lo).all() && pos.cmple(hi).all())
}

/// chiacraft (server-load, 12-07): the server's own cube-load pool (`core:load_pool` threads, 2;
/// 0: none, every job on `background` as before). Sized beside the client's far mesh pool (3):
/// both below normal. Read once.
fn load_pool() -> Option<&'static rayon::ThreadPool> {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    static POOL: crate::Pool = crate::Pool::new();
    let n =
        *N.get_or_init(|| crate::config::try_by_name("core:load_pool").map_or(2, |id| crate::config::get(id).clamp(0.0, 16.0) as usize));
    // chiacraft (far-readers, 12-08, `core:load_pool_priority`): its threads below normal (0, as
    // before), normal (1) or above normal (2), as the far readers: in the 5090's pairs generation
    // stopped (0 a second) in the same seconds the far readers did, and both this pool and
    // `background` sit below normal under the above-normal pools.
    (n > 0).then(|| {
        POOL.get_or_init(|| {
            let level = crate::config::try_by_name("core:load_pool_priority")
                .map_or(0.0, crate::config::get)
                .round()
                .clamp(0.0, 2.0) as i32;
            let (priority, name) = [(-1, "below normal"), (0, "normal"), (crate::PRIORITY_ABOVE_NORMAL, "above normal")][level as usize];
            log::info!(target: "load", "server load: {n} threads, {name} priority");
            rayon::ThreadPoolBuilder::new()
                .num_threads(n)
                .thread_name(|i| format!("server load {i}"))
                .start_handler(move |_| crate::set_priority(priority))
                .build()
                .expect("server load")
        })
    })
}

#[cfg(test)]
mod headers_tests {
    use super::*;

    /// chiacraft (headers-async): a cube is held back while a region within a cube of it waits
    /// for its header (light crosses at most one cube), and only then.
    #[test]
    fn cubes_beside_a_region_still_read_wait() {
        let wait: FxHashSet<IVec3> = [IVec3::new(1, 0, 0)].into_iter().collect();
        assert!(near_headers_wait(&wait, IVec3::new(8, 3, 3)), "in it");
        assert!(near_headers_wait(&wait, IVec3::new(7, 3, 3)), "the cube beside it");
        assert!(near_headers_wait(&wait, IVec3::new(7, -1, 8)), "a corner away");
        assert!(!near_headers_wait(&wait, IVec3::new(6, 3, 3)), "two cubes away");
        assert!(!near_headers_wait(&wait, IVec3::new(17, 3, 3)), "two cubes past it");
        assert!(!near_headers_wait(&FxHashSet::default(), IVec3::new(8, 3, 3)));
    }
}
