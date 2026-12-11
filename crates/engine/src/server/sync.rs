//! What each player hears every tick: cubes, entities, their own state, an open menu.

use super::*;

/// Entities' moves go to a player every tick within a third of `core:entity_send_distance`,
/// every 2nd tick within two thirds, every `FAR_EVERY`th beyond. (At its largest, 1024, all
/// within the simulation distance go every tick, as before it was there.)
const FAR_EVERY: u64 = 4;

/// An entity that moved in the last `FAR_EVERY` ticks, where it is now.
pub(super) struct Moved {
    mv: crate::net::Move,
    /// The tick it last moved.
    at: u64,
    /// Sent every tick it moves, however far.
    exact: bool,
}

/// How often moves go to a player this far away (squared), out of `send2`, the send
/// distance's square.
fn move_every(dist2: f64, send2: f64) -> u64 {
    if dist2 <= send2 / 9.0 {
        1
    } else if dist2 <= send2 * 4.0 / 9.0 {
        2
    } else {
        FAR_EVERY
    }
}

/// Whether a move goes now to a player hearing it every `every` ticks, on its own `phase`
/// (`tick` shifted by something of the player's): on its ticks, if it moved since the last one.
fn move_due(phase: u64, every: u64, moved_at: u64, tick: u64) -> bool {
    phase % every == 0 && moved_at + every > tick
}

impl Server {
    pub(super) fn sync_players(&mut self, c: &'static Content) {
        self.note_pace();
        let mining_now = self.mining_now();
        let settled: Vec<Vec<IVec3>> = self.dims.iter_mut().map(|d| d.take_settled()).collect();
        let moved = self.collect_moves(c);
        let open_blocks: FxHashSet<u64> = self
            .players
            .iter()
            .filter_map(|p| match p.menu.as_ref()?.on?.at {
                holder::At::Block(id) => Some(id),
                _ => None,
            })
            .collect();

        let mut unsent = 0u64;
        for pi in 0..self.players.len() {
            if !self.players[pi].streams_world() {
                continue;
            }
            let view = self.view(&self.players[pi]);
            let full = self.full_view(&self.players[pi]);
            let Server { players, dims, tick, storage, tick_rate, .. } = self;
            let p = &mut players[pi];
            let dim = &mut dims[p.dim as usize];
            let d = p.dim as usize;
            send_far(c, p, dim, storage.as_ref(), full, *tick);
            send_block_changes(p, dim);
            send_clock(p, dim, *tick, *tick_rate);
            if !p.joined {
                p.first_sync = false;
                unsent += send_cubes(p, dim, &c.dims[d], view, full, &settled[d]);
                continue;
            }
            send_mining(p, &mining_now[d], *tick);
            let viewer = dim
                .entity(p.entity)
                .map_or((DVec3::ZERO, GameMode::SURVIVAL), |e| (e.pos, e.mode));
            let send = crate::config::get(c.game.entity_send_distance);
            send_entities(c, p, dim, &moved[d], *tick, (send, view.radius as f64 * 16.0), viewer, &open_blocks);
            send_own_state(c, p, dim);
            let mut shapes = gizmos_for(p, dim, *tick, viewer.0);
            super::mob_gizmos::collect(c, p, dim, *tick, viewer.0, &mut shapes);
            if !shapes.is_empty() {
                p.conn.send(ToClient::Gizmos(shapes));
            }
            unsent += send_cubes(p, dim, &c.dims[d], view, full, &settled[d]);
        }
        self.shared.unsent.store(unsent, Ordering::Relaxed);
        log_cubes(self.tick);
        let pending = self.backlog.len() + self.dims.iter().map(|d| d.generating.len()).sum::<usize>();
        self.shared.pending.store(pending as u64, Ordering::Relaxed);
        self.clear_tick_changes();
        self.unload_unused(c);
    }

    /// Who is breaking what in each dimension, in tenths as crack pictures go, so most ticks
    /// nothing is sent.
    fn mining_now(&self) -> Vec<Vec<crate::net::Crack>> {
        self.dims
            .iter()
            .map(|d| {
                d.regions
                    .iter()
                    .flat_map(|r| &r.entities.list)
                    .filter(|e| !e.removed)
                    .filter_map(|e| e.mining.filter(|m| m.frame == 0).map(|m| (e.id, m)))
                    .map(|(id, m)| (id, m.pos, m.part, (m.progress.min(0.99) * 10.0).floor() / 10.0))
                    .collect()
            })
            .collect()
    }

    /// Entities that moved in the last `FAR_EVERY` ticks, per dimension (all regions), where
    /// they are now.
    fn collect_moves(&mut self, c: &'static Content) -> Vec<Vec<Moved>> {
        let tick = self.tick;
        let mut moved: Vec<Vec<Moved>> = Vec::with_capacity(self.dims.len());
        for d in &mut self.dims {
            let mut m = Vec::new();
            for r in &mut d.regions {
                r.publish_spaces();
                r.mirror_fields(c);
                r.entities.find_changes(&c.game.synced_comps);
                for e in r.entities.list.iter_mut().filter(|e| !e.removed) {
                    let now = crate::net::Move {
                        id: e.id,
                        pos: e.pos,
                        yaw: e.yaw,
                        pitch: e.pitch,
                        body_yaw: e.body_yaw,
                        strode: e.strode,
                        stride: e.stride,
                        pose: e.pose,
                        flags: (if e.sprinting { crate::net::move_flags::SPRINTING } else { 0 })
                            | (if e.mode.has(crate::tag_bits::game_mode::HIDDEN) { crate::net::move_flags::HIDDEN_MODE } else { 0 }),
                        frame: e.frame.unwrap_or(0),
                        rotation: e.wire_rotation(),
                    };
                    // Solid bodies every tick: clients show them between server positions, and a
                    // body that stops must say so (two equal positions).
                    let solid = c.game.entities[e.kind as usize].is(crate::tag_bits::entity::SOLID);
                    if solid
                        || e.sent.is_none_or(|s| {
                            (s.pos - now.pos).length_squared() > 1e-6
                                || (s.yaw - now.yaw).abs() > 0.01
                                || (s.pitch - now.pitch).abs() > 0.01
                                || s.body_yaw != now.body_yaw
                                || s.strode != now.strode
                                || s.stride != now.stride
                                || s.pose != now.pose
                                || s.flags != now.flags
                                || s.frame != now.frame
                        })
                    {
                        if e.sent.is_some() {
                            e.moved_at = tick;
                        }
                        e.sent = Some(now);
                    }
                    if e.moved_at + FAR_EVERY > tick
                        && let Some(mv) = e.sent
                    {
                        // Bodies and what rides them go every tick: clients time bodies by the
                        // tick and place riders on them.
                        let exact = solid || e.frame.is_some();
                        m.push(Moved { mv, at: e.moved_at, exact });
                    }
                }
            }
            moved.push(m);
        }
        moved
    }

    /// This tick's lists were heard by everyone.
    fn clear_tick_changes(&mut self) {
        for d in &mut self.dims {
            d.day_moved = false;
            d.weather_moved = false;
            d.air_moved = false;
            d.sky_event_moved = false;
            d.landings.clear();
            d.tints_moved = false;
            for r in &mut d.regions {
                for space in std::iter::once(&mut r.space).chain(r.bodies.values_mut()) {
                    space.resend.clear();
                    space.resend_load.clear();
                    space.light_sent.clear();
                    space.lit = false;
                    space.changes.clear();
                    space.extra_changes.clear();
                    space.signals.level_changes.clear();
                    space.body_light_changes.clear();
                    space.world_light_changed = false;
                    space.dry_changed = false;
                    space.lean_moved = None;
                }
                r.bodies.values_mut().for_each(|space| space.edited.clear());
                r.entities.killed.clear();
                r.entities.taken.clear();
                r.entities.told.clear();
                r.entities.dirty_comp.clear();
                r.gizmos.clear();
                // Block inventory changes must reach the save.
                let anchored: Vec<IVec3> = r
                    .entities
                    .dirty_inv
                    .iter()
                    .filter_map(|id| {
                        r.entities
                            .blocks
                            .get(id)
                            .filter(|block| block.frame == 0)
                            .map(|block| cube_of(block.cell))
                    })
                    .collect();
                r.space.modified.extend(anchored);
                r.entities.dirty_inv.clear();
            }
        }
    }
}

fn send_block_changes(p: &mut Player, dim: &DimSet) {
    for reg in &dim.regions {
        // For what the client works out itself; all of it when it gets here, then what changes.
        let glow: Vec<(IVec3, [u8; 3])> =
            if !p.glow_sent { reg.space.body_light.iter().map(|(c, v)| (*c, *v)).collect() } else { reg.space.body_light_changes.clone() };
        if !glow.is_empty() {
            p.conn.send(ToClient::BodyGlow { dim: p.dim, cells: glow });
        }
        send_space_changes(&mut p.conn, p.dim, 0, &reg.space, |cube| p.sent.contains(&cube));
    }
    p.glow_sent = true;
    send_changed_own(p, dim);
}

/// chiacraft (fast-flight-server): what `send_cubes` sent as made by the client and was then
/// changed here goes whole now, after its changes: the client may not have made its own yet
/// (changes to a cube it lacks are lost there), and from now on the cube is the server's. A cube
/// sent whole for its light (`Space::resend`) is the server's already.
fn send_changed_own(p: &mut Player, dim: &DimSet) {
    if p.own.is_empty() {
        return;
    }
    let mut changed = Vec::new();
    for reg in &dim.regions {
        let s = &reg.space;
        for (pos, _) in s.resend.iter().chain(&s.resend_load) {
            p.own.remove(pos);
        }
        changed.extend(s.changes.iter().map(|(q, _)| cube_of(*q)));
        changed.extend(s.extra_changes.iter().map(|(q, _)| cube_of(*q)));
        changed.extend(
            s.signals
                .level_changes
                .iter()
                .map(|(q, ..)| cube_of(q.cell)),
        );
    }
    changed.sort_unstable_by_key(|q| q.to_array());
    changed.dedup();
    for pos in changed {
        if p.own.remove(&pos)
            && let Some(cube) = dim.snapshot(pos)
        {
            p.send_terrain_cube(dim, pos, cube);
            CUBES[2].fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// chiacraft (fast-flight-server): `core:skip_generated_cubes` (on): cubes a client generates the
/// same are not sent to it; off sends every simulated cube, as before (A/B).
fn skip_generated() -> bool {
    crate::config::try_by_name("core:skip_generated_cubes").map_or(true, |id| crate::config::get(id) > 0.5)
}

/// chiacraft (import-edge-send, 12-10): `core:import_send_formula` (on). In an imported world the
/// client makes no cubes of its own (`core:import_guesses` 0), so a cube the server made from our
/// formula (past the import's edge: a region with no file, or a chunk the import never saved) is
/// sent like any other; skipped as "the client's own" (`skip_generated`) it was drawn by no one:
/// at view 8 a teleport past the edge (ffr_o1/o2) left 15 cubes on the client for 60 s and the
/// near ring empty at every view. 0 = skipped as before.
fn import_send_formula(dim: u32) -> bool {
    crate::saves::imported_dim(dim) && crate::config::try_by_name("core:import_send_formula").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (fast-flight-server): simulated cubes sent, not sent (the client's own), and sent later
/// once changed; logged every 10 s (`log_cubes`).
static CUBES: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

pub(super) fn log_cubes(tick: u64) {
    if tick % (10 * TPS as u64) != 0 {
        return;
    }
    let n: Vec<u64> = CUBES.iter().map(|a| a.swap(0, Ordering::Relaxed)).collect();
    if n.iter().any(|&v| v > 0) {
        log::info!(
            target: "load",
            "simulated cubes in 10 s: {} sent, {} not sent (the client generates the same), {} of those sent once changed",
            n[0],
            n[1],
            n[2]
        );
    }
}

fn send_space_changes(conn: &mut crate::net::ServerConn, dim: u32, frame: u64, space: &super::space::Space, sent: impl Fn(IVec3) -> bool) {
    // chiacraft (light-load): what an edit's light costs on the wire, for `light=debug`.
    let count = log::log_enabled!(target: "light", log::Level::Debug);
    let (mut whole, mut whole_bytes) = (0usize, 0usize);
    for (pos, cube) in &space.resend {
        if sent(*pos) {
            let m = ToClient::Cube { dim, frame, pos: *pos, cube: cube.clone(), edit: true };
            if count {
                whole += 1;
                whole_bytes += crate::net::codec::encode_client(&m).len();
            }
            conn.send(m);
        }
    }
    // chiacraft (NU1): whole cubes only a load relit, not an edit.
    for (pos, cube) in &space.resend_load {
        if sent(*pos) {
            conn.send(ToClient::Cube { dim, frame, pos: *pos, cube: cube.clone(), edit: false });
        }
    }
    let light: Option<Vec<_>> = space.lit.then(|| {
        space
            .light_sent
            .iter()
            .filter(|(cp, _)| sent(*cp))
            .cloned()
            .collect()
    });
    let changes: Vec<_> = space
        .changes
        .iter()
        .filter(|(pos, _)| sent(cube_of(*pos)))
        .copied()
        .collect();
    let extras: Vec<_> = space
        .extra_changes
        .iter()
        .filter(|(pos, _)| sent(cube_of(*pos)))
        .cloned()
        .collect();
    if !changes.is_empty() || !extras.is_empty() || light.as_ref().is_some_and(|l| !l.is_empty()) {
        let m = ToClient::Blocks { dim, frame, changes, extras, light };
        if count {
            let ToClient::Blocks { changes, light, .. } = &m else { unreachable!() };
            let cells: usize = light.iter().flatten().map(|(_, l)| l.len()).sum();
            let cubes = light.as_ref().map_or(0, Vec::len);
            log::debug!(
                target: "light",
                "edit sent: {} block changes, light of {cells} cells in {cubes} cubes, {} B; {whole} whole cubes, {whole_bytes} B",
                changes.len(),
                crate::net::codec::encode_client(&m).len()
            );
        }
        conn.send(m);
    } else if count && whole > 0 {
        log::debug!(target: "light", "edit sent: 0 block changes, light of 0 cells in 0 cubes, 0 B; {whole} whole cubes, {whole_bytes} B");
    }
    let changes: Vec<_> = space
        .signals
        .level_changes
        .iter()
        .filter(|(pos, ..)| sent(cube_of(pos.cell)))
        .copied()
        .collect();
    if !changes.is_empty() {
        conn.send(ToClient::Signals { dim, frame, changes });
    }
}

/// Everyone else's mining in this dimension: cracks for those near, and their arms.
fn send_mining(p: &mut Player, cracks: &[crate::net::Crack], tick: u64) {
    let mine: Vec<crate::net::Crack> = cracks
        .iter()
        .copied()
        .filter(|m| m.0 != p.entity && p.known.contains(&m.0))
        .collect();
    if mine != p.sent_cracks {
        p.conn.send(ToClient::Cracks(mine.clone()));
        p.sent_cracks = mine;
    }
    if tick % 5 == 0 {
        for m in cracks
            .iter()
            .filter(|m| m.0 != p.entity && p.known.contains(&m.0))
        {
            p.conn.send(ToClient::EntitySwing { id: m.0, off: false });
        }
    }
}

fn send_clock(p: &mut Player, dim: &DimSet, tick: u64, rate: u32) {
    if p.first_sync || p.sent_rate != rate || dim.weather_moved || dim.day_moved || tick % TPS as u64 == 0 {
        p.sent_rate = rate;
        p.conn.send(ToClient::Clock {
            dim: p.dim,
            time: dim.day_time(),
            ticks: dim.time,
            weather: dim.weather_wire(),
            rate,
            day_rate: dim.day_rate as f32,
        });
    }
    // chiacraft: a mod's weather by place, its air, its sky, its tints.
    if dim.weather_moved || p.first_sync {
        p.conn
            .send(ToClient::Weather { id: dim.weather_wire(), only: dim.rain_here().map(|o| o.to_vec()) });
    }
    if dim.air_moved || p.first_sync {
        p.conn
            .send(ToClient::Air { air: dim.air.0.clone(), heading: dim.air.1 });
    }
    if dim.sky_event_moved || p.first_sync {
        p.conn
            .send(ToClient::SkyEvent { kind: dim.sky_event.0, strength: dim.sky_event.1 });
    }
    for &(pos, seconds) in &dim.landings {
        p.conn.send(ToClient::SkyLanding { pos, seconds });
    }
    if dim.tints_moved || (p.first_sync && !dim.tints.is_empty()) {
        p.conn.send(ToClient::Tints { tints: dim.tints.to_vec() });
    }
}

/// Entities within the send distance (and the simulated blocks): spawn new ones, despawn gone
/// ones, stream movement.
fn send_entities(
    c: &'static Content,
    p: &mut Player,
    dim: &DimSet,
    moved: &[Moved],
    tick: u64,
    (send, simulated): (f64, f64),
    (me, me_mode): (DVec3, GameMode),
    open_blocks: &FxHashSet<u64>,
) {
    let range2 = send.min(simulated).powi(2);
    let mount = dim
        .entity(p.entity)
        .and_then(|e| e.vehicle)
        .map(|(id, _)| id);
    let mut spawn = Vec::new();
    let mut visible = FxHashSet::default();
    for reg in &dim.regions {
        // Spectators are seen only by other spectators.
        // Hidden ones are seen by the hidden alone.
        let hidden = |m: GameMode| m.has(crate::tag_bits::game_mode::HIDDEN);
        let shown = |e: &&Entity| !hidden(e.mode) || hidden(me_mode);
        // A dead player is gone for the others (its death animation plays) until it respawns.
        for e in reg
            .entities
            .list
            .iter()
            .filter(|e| e.in_world() && e.id != p.entity && (!e.player || e.alive()))
            .filter(shown)
        {
            if !p.known.contains(&e.id)
                && reg
                    .bodies
                    .get(&e.id)
                    .and_then(|space| space.transfer.as_ref())
                    .is_some_and(|transfer| transfer.shown_at.is_some())
            {
                continue;
            }
            if Some(e.id) != mount && (e.pos - me).length_squared() > range2 {
                let near_body = reg
                    .bodies
                    .get(&e.id)
                    .and_then(|b| b.bounds)
                    .is_some_and(|(lo, hi)| {
                        let bounds = e
                            .body_place()
                            .box_to_world(crate::physics::Aabb { min: lo.as_dvec3(), max: (hi + IVec3::ONE).as_dvec3() });
                        (me - me.clamp(bounds.min, bounds.max)).length_squared() <= range2
                    });
                if !near_body {
                    continue;
                }
            }
            visible.insert(e.id);
            if !p.known.contains(&e.id) {
                spawn.push(EntityView {
                    id: e.id,
                    kind: e.kind,
                    has_space: reg.bodies.contains_key(&e.id),
                    hidden_mode: hidden(e.mode),
                    pos: e.pos,
                    yaw: e.yaw,
                    pitch: e.pitch,
                    born: tick.saturating_sub(e.age),
                    body_yaw: e.body_yaw,
                    strode: e.strode,
                    stride: e.stride,
                    rotation: e.wire_rotation(),
                });
            }
        }
    }
    let taken: Vec<(u64, u64)> = dim
        .regions
        .iter()
        .flat_map(|r| r.entities.taken.iter())
        .filter(|t| p.known.contains(&t.0))
        .copied()
        .collect();
    if !taken.is_empty() {
        p.conn.send(ToClient::Taken(taken));
    }
    // A mob killed this tick is gone already: the flag starts its death animation.
    let killed = |id: &u64| dim.regions.iter().any(|r| r.entities.killed.contains(id));
    let gone: Vec<(u64, bool)> = p
        .known
        .iter()
        .copied()
        .filter(|id| !visible.contains(id))
        .map(|id| (id, killed(&id)))
        .collect();
    if !gone.is_empty() {
        p.conn.send(ToClient::Despawn(gone));
    }
    // Components every viewer gets: all of newly seen entities, changes of known ones.
    let mut shared: Vec<(u64, u32, Vec<u8>)> = Vec::new();
    for reg in &dim.regions {
        for &(id, comp) in &reg.entities.dirty_comp {
            if id != p.entity
                && p.known.contains(&id)
                && visible.contains(&id)
                && c.game.components[comp as usize].flags & cf::SYNC_WATCHERS != 0
            {
                shared.extend(
                    reg.entities
                        .comps
                        .get(&(id, comp))
                        .map(|b| (id, comp, b.to_vec())),
                );
            }
        }
        for v in &spawn {
            for &comp in &c.game.watched_comps {
                shared.extend(
                    reg.entities
                        .comps
                        .get(&(v.id, comp))
                        .map(|b| (v.id, comp, b.to_vec())),
                );
            }
        }
    }
    if !spawn.is_empty() {
        p.conn.send(ToClient::Spawn(spawn));
    }
    for reg in &dim.regions {
        for (&frame, space) in &reg.bodies {
            if !visible.contains(&frame) {
                continue;
            }
            let new = !p.known.contains(&frame);
            if if new { !space.dry_boxes.is_empty() } else { space.dry_changed } {
                p.conn
                    .send(ToClient::BodyAir { frame, boxes: space.dry_boxes.clone() });
            }
            if new || space.world_light_changed {
                p.conn.send(ToClient::BodyLight {
                    frame,
                    lights: space
                        .world_light
                        .iter()
                        .map(|(&pos, &light)| (pos, light))
                        .collect(),
                });
            }
            // How it leans (chiacraft, felling): all of it when first seen, then when told.
            if let Some(ticks) = if new { space.lean.map(|_| 0) } else { space.lean_moved } {
                let (pivot, rot) = space.lean.unwrap_or(([0.0; 3], [0.0, 0.0, 0.0, 1.0]));
                p.conn.send(ToClient::BodyLean { frame, pivot, rot, ticks });
            }
            if new {
                for (&pos, cube) in &space.cubes {
                    p.send_space_cube(c, frame, pos, cube.clone(), Some(space));
                }
            } else {
                send_space_changes(&mut p.conn, p.dim, frame, space, |_| true);
            }
        }
    }
    for reg in &dim.regions {
        for (&frame, space) in &reg.bodies {
            let Some(transfer) = space
                .transfer
                .as_ref()
                .filter(|transfer| transfer.shown_at == Some(reg.time) && visible.contains(&frame))
            else {
                continue;
            };
            let destination = transfer.destination;
            let mut cubes: Vec<_> = transfer
                .parts
                .values()
                .flat_map(|&(pos, part)| {
                    let footprint = part.footprint(c);
                    std::iter::once(cube_of(pos))
                        .chain(footprint.iter().map(|&d| cube_of(pos + d)))
                        .collect::<Vec<_>>()
                })
                .filter(|pos| if destination == 0 { p.sent.contains(pos) } else { visible.contains(&destination) })
                .collect();
            cubes.sort_unstable_by_key(|pos| pos.to_array());
            cubes.dedup();
            p.conn
                .send(ToClient::SpaceLanded { dim: p.dim, frame, destination, cubes });
        }
    }
    if !shared.is_empty() {
        p.conn.send(ToClient::SharedComponents(shared));
    }
    // Far ones every few ticks, where they are now if they moved since the last time (each
    // player on its own ticks, so not all at once).
    let due = |m: &Moved| {
        let every = if m.exact { 1 } else { move_every((m.mv.pos - me).length_squared(), send * send) };
        move_due(tick + p.entity, every, m.at, tick)
    };
    let moves: Vec<crate::net::Move> = moved
        .iter()
        .filter(|m| p.known.contains(&m.mv.id) && visible.contains(&m.mv.id) && due(m))
        .map(|m| m.mv)
        .collect();
    // Every tick, moving or not: clients show what they see by its timeline, clips included.
    p.conn.send(ToClient::Moves { tick, moves });
    send_block_views(c, p, dim, &visible, me, range2, open_blocks);
    p.known = visible;
}

fn send_block_views(
    c: &Content,
    p: &mut Player,
    dim: &DimSet,
    bodies: &FxHashSet<u64>,
    eye: DVec3,
    range2: f64,
    open_blocks: &FxHashSet<u64>,
) {
    let mut changed = Vec::new();
    let mut shared = Vec::new();
    let sign_text = c.components.id(weft_abi::comp::SIGN_TEXT);
    for reg in &dim.regions {
        let data = &reg.entities;
        for &id in &data.public_blocks {
            let block = data.blocks[&id];
            if block.frame != 0 && !bodies.contains(&block.frame) {
                continue;
            }
            let local = block.center();
            let def = &c.game.block_data[&block.kind];
            let animation = def.animation.as_ref();
            let streamed_model = animation.is_some() && (block.frame != 0 || p.sent.contains(&cube_of(block.cell)));
            if !streamed_model
                && reg
                    .space_pose(block.frame)
                    .to_world(local)
                    .distance_squared(eye)
                    > range2
            {
                continue;
            }
            let sign = sign_text.is_some_and(|id| def.watched.contains(&id));
            let view = crate::net::BlockView {
                id,
                frame: block.frame,
                local,
                animation_state: (animation.is_some() || sign)
                    .then(|| reg.block_part(id, c).map(|(_, part)| part.state))
                    .flatten(),
                menu_open: animation.is_some_and(|a| a.menu) && open_blocks.contains(&id),
            };
            let old = p
                .known_blocks
                .insert(id, (view, true))
                .map(|(view, _)| view);
            if old != Some(view) {
                changed.push(view);
            }
            for &comp in &def.watched {
                if old.is_none() || data.dirty_comp.contains(&(id, comp)) {
                    if let Some(value) = data.comps.get(&(id, comp)) {
                        shared.push((id, comp, value.to_vec()));
                    }
                }
            }
        }
    }
    let mut removed = Vec::new();
    p.known_blocks.retain(|&id, (_, seen)| {
        let visible = std::mem::take(seen);
        if !visible {
            removed.push(id);
        }
        visible
    });
    if !changed.is_empty() || !removed.is_empty() {
        p.conn
            .send(ToClient::BlockViews { dim: p.dim, changed, removed });
    }
    if !shared.is_empty() {
        p.conn.send(ToClient::SharedComponents(shared));
    }
}

/// What only the player itself hears: pushes, movement numbers, inventory, components, its menu.
fn send_own_state(c: &'static Content, p: &mut Player, dim: &mut DimSet) {
    let Some(reg) = dim.entity_region(p.entity) else { return };
    for &(_, told) in reg.entities.told.iter().filter(|h| h.0 == p.entity) {
        p.conn.send(match told {
            entity::Told::Knock(push) => ToClient::Knock { push },
            entity::Told::Add(add) => ToClient::Velocity { add },
            entity::Told::Velocity(v) => ToClient::SetVelocity(v),
            entity::Told::Look(look) => ToClient::Look(look),
            entity::Told::Flying(on) => ToClient::Flying(on),
            entity::Told::Selected(slot) => ToClient::Selected(slot),
        });
    }
    // Own inventory and synced components.
    if p.first_sync || reg.entities.dirty_inv.contains(&p.entity) {
        if let Some(inv) = reg.entities.inventories.get(&p.entity) {
            p.conn.send(ToClient::Inventory(
                inv.iter()
                    .enumerate()
                    .map(|(i, s)| (i as u32, crate::stack::for_client(*s)))
                    .collect(),
            ));
        }
    }
    let comps: Vec<(u32, Vec<u8>)> = reg
        .entities
        .comps
        .iter()
        .filter(|((id, comp), _)| {
            *id == p.entity
                && c.game.components[*comp as usize].flags & cf::SYNC_OWNER != 0
                && (p.first_sync || reg.entities.dirty_comp.contains(&(*id, *comp)))
        })
        .map(|((_, comp), b)| (*comp, b.to_vec()))
        .collect();
    if !comps.is_empty() {
        p.conn.send(ToClient::Components(comps));
    }
    p.first_sync = false;
    if let Some(m) = &mut p.menu {
        // The machine's menu-synced components, all at first, then what changed.
        let owner = m.owner();
        let first = !std::mem::replace(&mut m.comps_sent, true);
        let comps: Vec<(u64, u32, Vec<u8>)> = c
            .game
            .menu_comps
            .iter()
            .filter(|&&comp| owner != 0 && (first || reg.entities.dirty_comp.contains(&(owner, comp))))
            .filter_map(|&comp| {
                reg.entities
                    .comps
                    .get(&(owner, comp))
                    .map(|b| (owner, comp, b.to_vec()))
            })
            .collect();
        if !comps.is_empty() {
            p.conn.send(ToClient::SharedComponents(comps));
        }
        let (slots, cursor) = menu::changes(m, reg, c, p.entity);
        if !slots.is_empty() || cursor.is_some() || m.sent_sequence != m.click_sequence {
            m.sent_sequence = m.click_sequence;
            p.conn
                .send(ToClient::MenuUpdate { window: p.window, through: m.click_sequence, slots, cursor });
        }
    }
}

/// Cubes that came into view, nearest first, and unloading those far behind. Returns how many are
/// still waiting for their turn.
fn send_cubes(p: &mut Player, dim: &DimSet, def: &crate::content::DimensionDef, view: View, full: View, settled: &[IVec3]) -> u64 {
    let (center, r, h, down) = (view.center, view.radius, view.up, view.down);
    let in_range = |pos: IVec3| view.contains_in(def, pos);
    let moved = p.sync_range != Some(view);
    if moved {
        // Settled cubes that came into range; the ones that left are unloaded below.
        let was = p.sync_range;
        p.unsent.retain(|&q| in_range(q));
        for dy in -down..=h {
            for dz in -r..=r {
                for dx in -r..=r {
                    let pos = center + IVec3::new(dx, dy, dz);
                    if in_range(pos)
                        && !was.is_some_and(|w| w.contains(pos))
                        && (!p.sent.contains(&pos) || p.provisional.contains(&pos))
                        && dim.settled(pos)
                    {
                        p.unsent.insert(pos);
                    }
                }
            }
        }
        p.sync_range = Some(view);
    }
    p.unsent.extend(
        settled
            .iter()
            .copied()
            .filter(|&q| in_range(q) && (!p.sent.contains(&q) || p.provisional.contains(&q))),
    );
    // Send a cube once its neighbors exist and its sky light is final.
    let mut to_send: Vec<(i32, IVec3)> = p
        .unsent
        .iter()
        .copied()
        // chiacraft (headers-async): none within a cube of a region whose header is still read.
        .filter(|&pos| !super::load::near_headers_wait(&p.headers_wait, pos))
        .filter(|&pos| {
            crate::world::DIRS.iter().all(|d| {
                let n = pos + *d;
                dim.has(n) || !in_range(n) || !p.vis.as_ref().is_some_and(|v| v.seen.contains(&n))
            })
        })
        .map(|pos| {
            let d = pos - center;
            (d.x * d.x + d.z * d.z + d.y * d.y, pos)
        })
        .collect();
    to_send.sort_by_key(|t| t.0);
    let unsent = to_send.len().saturating_sub(SEND_PER_TICK) as u64;
    let skip = skip_generated() && !import_send_formula(p.dim);
    for &(_, pos) in to_send.iter().take(SEND_PER_TICK) {
        if let Some(cube) = dim.snapshot(pos) {
            // chiacraft (fast-flight-server): a cube the client generates the same is not sent:
            // its own copy stays, not replaced, relit nor meshed again (`Player::own`).
            if skip
                && full.loaded(def, pos)
                && !p.announced.contains(&pos)
                && !p.provisional.contains(&pos)
                && dim.as_generated(crate::content::content(), pos)
            {
                p.own.insert(pos);
                CUBES[1].fetch_add(1, Ordering::Relaxed);
            } else {
                p.send_terrain_cube(dim, pos, cube);
                CUBES[0].fetch_add(1, Ordering::Relaxed);
            }
            p.sent.insert(pos);
            p.provisional.remove(&pos);
            p.unsent.remove(&pos);
        }
    }
    if !moved {
        return unsent;
    }
    // A cube more around it, against flicker at the edge.
    let keep = full.grown(2);
    let (_, hi) = full.loaded_y(def);
    let gone = |pos: IVec3| !(keep.column(pos) && pos.y >= keep.center.y - keep.down && pos.y <= hi + 2);
    p.announced.retain(|&q| !gone(q));
    let far: Vec<IVec3> = p.sent.iter().copied().filter(|&q| gone(q)).collect();
    for pos in far {
        p.sent.remove(&pos);
        p.own.remove(&pos);
        p.provisional.remove(&pos);
        p.conn.send(ToClient::Unload { dim: p.dim, pos });
    }
    unsent
}

/// Gizmo shapes for one player: what mods drew in the groups it shows, and every second the
/// engine's server-side groups.
pub(super) fn gizmos_for(p: &Player, dim: &DimSet, tick: u64, me: DVec3) -> Vec<crate::net::GizmoShape> {
    use crate::net::GizmoShape;
    let mut out: Vec<GizmoShape> = Vec::new();
    for r in &dim.regions {
        out.extend(
            r.gizmos
                .iter()
                .filter(|(who, g)| {
                    (g.group.is_empty() || g.group == GizmoShape::ASSEMBLY || p.gizmos.contains(&g.group))
                        && super::reaches(*who, p.entity, p.dim, || Some(me), dim.id, |_| true)
                })
                .map(|(_, g)| g.clone()),
        );
    }
    if tick % TPS as u64 != 0 {
        return out;
    }
    let on = |g: &str| p.gizmos.iter().any(|x| x == g);
    let shape = |group: &str, kind: u8, a: DVec3, b: DVec3, color: u32| GizmoShape::shape(group, kind, a, b, color, TPS + 2);
    if on("regions") {
        const COLORS: [u32; 6] = [0xFF4040FF, 0x40FF40FF, 0x4080FFFF, 0xFFFF40FF, 0xFF40FFFF, 0x40FFFFFF];
        for (i, r) in dim.regions.iter().enumerate() {
            let (Some(lo), Some(hi)) = (r.space.cubes.keys().copied().reduce(IVec3::min), r.space.cubes.keys().copied().reduce(IVec3::max))
            else {
                continue;
            };
            let (a, b) = ((lo * 16).as_dvec3() + 0.05, ((hi + 1) * 16).as_dvec3() - 0.05);
            out.push(shape("regions", 1, a, b, COLORS[i % COLORS.len()]));
        }
    }
    if let Some(v) = p.vis.as_ref().filter(|_| on("visibility")) {
        let here: IVec3 = me.floor().as_ivec3() >> 4;
        for &c in &v.seen {
            let d = c - here;
            if d.x.abs() > 8 || d.z.abs() > 8 || d.y.abs() > 4 {
                continue;
            }
            let color = if dim.has(c) { 0x40FF60FF } else { 0xFFA030FF };
            let m = (c * 16).as_dvec3() + 8.0;
            for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
                out.push(shape("visibility", 0, m - axis, m + axis, color));
            }
        }
    }
    out
}

impl Player {
    /// What has power in a cube this player just got.
    pub(super) fn send_terrain_cube(&mut self, dim: &DimSet, pos: IVec3, cube: Arc<Cube>) {
        // chiacraft (import-guards): a formula cube of an imported world sent (`import_probe`).
        super::import_probe::sent(self.dim, pos);
        let space = dim
            .region_index(pos * 16)
            .map(|index| &*dim.regions[index].space);
        self.send_space_cube(crate::content::content(), 0, pos, cube, space);
    }

    fn send_space_cube(&mut self, c: &Content, frame: u64, pos: IVec3, cube: Arc<Cube>, space: Option<&super::space::Space>) {
        let (cube, changes) = if let Some(space) = space {
            let changes = space
                .cubes
                .get(&pos)
                .map(|actual| space.signals.levels_in(c, pos, actual))
                .unwrap_or_default();
            (space.visible_cube(pos, cube), changes)
        } else {
            (cube, Vec::new())
        };
        self.conn
            .send(ToClient::Cube { dim: self.dim, frame, pos, cube, edit: false });
        if !changes.is_empty() {
            self.conn
                .send(ToClient::Signals { dim: self.dim, frame, changes });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_go_less_often_farther_away() {
        let send2 = 96.0f64 * 96.0;
        let every = |d: f64| move_every(d * d, send2);
        assert_eq!((every(0.0), every(32.0), every(33.0), every(64.0), every(65.0), every(500.0)), (1, 1, 2, 2, FAR_EVERY, FAR_EVERY));
        // At the largest send distance everything simulated goes every tick, as before.
        assert_eq!(move_every(128.0 * 128.0, 1024.0 * 1024.0), 1);
    }

    /// An entity moving on some ticks, its player now near, now far: every move reaches it
    /// within the tier's interval, and the last one always does.
    #[test]
    fn a_skipped_tick_loses_no_move() {
        let moves_at = [3u64, 4, 9, 10, 11, 17, 30, 31, 32, 33, 34, 50];
        for phase in 0..FAR_EVERY {
            let mut moved_at = 0;
            let mut heard_at = 0;
            for tick in 1..80u64 {
                if moves_at.contains(&tick) {
                    moved_at = tick;
                }
                let every = [1, 2, FAR_EVERY][(tick / 7 % 3) as usize];
                // `collect_moves` lists it while it moved within the longest interval.
                if moved_at + FAR_EVERY > tick && move_due(tick + phase, every, moved_at, tick) {
                    heard_at = tick;
                }
                // Heard since it last moved, or its tick to hear isn't here yet.
                assert!(
                    heard_at >= moved_at || tick < moved_at + FAR_EVERY,
                    "phase {phase}: moved at {moved_at}, heard at {heard_at}, tick {tick}"
                );
            }
            assert!(heard_at >= 50, "phase {phase}: the last move is heard");
        }
    }
}
