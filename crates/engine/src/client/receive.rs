//! What the server said and what the terrain thread finished, taken once a frame.

use super::*;
use crate::net::codec::Wire;

fn entity_rotation(rotation: Option<[f32; 4]>) -> glam::DQuat {
    rotation.map_or(glam::DQuat::IDENTITY, |q| glam::Quat::from_array(q).as_dquat().normalize())
}

/// An interrupted loading batch. Keep the iterator so slicing a large
/// unload never moves the entire remaining tail on the render thread.
pub(super) struct PendingTerrain {
    resets: u64,
    items: std::vec::IntoIter<terrain::Out>,
    landings: Vec<u64>,
}

pub(super) struct Landing {
    destination: u64,
    cubes: Vec<IVec3>,
    ready: bool,
    despawned: bool,
    started: Instant,
}

impl Client {
    pub(super) fn receive(&mut self) {
        // World messages go to the terrain thread, all of a frame together.
        let mut fwd = Vec::new();
        let p = crate::diag::part("messages");
        while let Some(msg) = self.conn.recv() {
            self.receive_message(msg, &mut fwd);
        }
        drop(p);
        if !fwd.is_empty() {
            let _ = self.terrain.tx.send(terrain::In::Many(fwd));
        }
        let p = crate::diag::part("saved far columns");
        self.take_lod_columns();
        drop(p);
        let p = crate::diag::part("take terrain");
        self.take_terrain();
        drop(p);
        if self.conn.is_closed() && self.disconnected.is_none() {
            self.disconnected = Some("connection lost".into());
        }
        let _p = crate::diag::part("removed cubes");
        for pos in std::mem::take(&mut self.world.removed) {
            self.render.remove((0, pos));
        }
    }

    /// The saved far columns received (`ToClient::LodColumns`), taken in order for a few ms a
    /// frame: more while the world is still being entered behind the loading screen. A message
    /// cut in slices keeps its meaning: its first slice replaces or adds as it says, the rest add.
    fn take_lod_columns(&mut self) {
        // chiacraft (v64-speed): a step is about one store block (4096 columns at most, the
        // rest of the block a slice ends in): 16384 columns a step, four blocks rebuilt and written
        // to the swap, ran far past the budget at view 64 (217 ms a frame over one second).
        const SLICE: usize = 1 << 10;
        // Behind the loading screen 25 ms a frame. In play what the last frame left over under its
        // interval (2 ms kept back), 3 ms at least and 8 at most: the far view fills fast while
        // frames have room and never makes a frame late.
        let ms = if self.joined { (self.lod_frame_spare_ms + self.lod_spent_ms - 2.0).clamp(3.0, 8.0) } else { 25.0 };
        let budget = std::time::Duration::from_secs_f32(ms / 1000.0);
        let t = Instant::now();
        if self.joined && self.far_fill.is_none() && !self.far_fill_logged {
            self.far_fill = Some(t);
        }
        // chiacraft (rf1, 12-11, `core:lod_column_intake`): whole messages to the intake thread, which makes
        // the store; the frame takes in what it made (a store copy and each slice's bookkeeping) for at most
        // the budget. The key is read once a session (`Lod::column_intake`, LOD review F2).
        if self.lod.column_intake() {
            while self.lod_inbox.front().is_some_and(|m| m.4 == 0) {
                let (dim, all, part, cols, _, came, _) = self.lod_inbox.pop_front().expect("front");
                self.lod.intake_send(dim, all, part, cols, came);
            }
            let (n, firsts) = self.lod.intake_take(budget);
            if !self.joined && crate::chiacraft::join_timeline::active() {
                self.join_lod_columns.0 += n;
                self.join_lod_columns.1 += firsts;
            }
        }
        while t.elapsed() < budget {
            let queued = self.lod_inbox.len();
            let Some((dim, all, part, cols, done, came, began)) = self.lod_inbox.front_mut() else { break };
            let block = |c: &crate::server::lod_tops::LodColumn| crate::server::lod_store::block_of(c.x, c.z);
            // Ordered by the store's blocks first (the server sends whole lists so already), so
            // each slice fills whole blocks: one rebuild each.
            if *done == 0 && !cols.is_sorted_by_key(|c| (block(c).y, block(c).x)) {
                let mut keyed: Vec<_> = std::mem::take(cols)
                    .into_iter()
                    .map(|c| ((block(&c).y, block(&c).x), c))
                    .collect();
                keyed.sort_unstable_by_key(|k| k.0);
                *cols = keyed.into_iter().map(|k| k.1).collect();
            }
            // At least a slice, then on to the end of the block it ends in.
            let mut end = (*done + SLICE).min(cols.len());
            while end < cols.len() && block(&cols[end]) == block(&cols[end - 1]) {
                end += 1;
            }
            let (first, dim, all, part) = (*done == 0, *dim, *all, *part);
            let began = *began.get_or_insert_with(Instant::now);
            let came = *came;
            let slice = &cols[*done..end];
            let n = slice.len();
            let step = Instant::now();
            if first {
                self.lod.set_columns(dim, all, part, slice);
            } else {
                self.lod.set_columns(dim, false, true, slice);
            }
            // A part of a whole list after the frame its first part came: what was made since
            // without these columns is made again.
            if !first || part && !all {
                let (lo, hi) = slice
                    .iter()
                    .fold((glam::IVec2::MAX, glam::IVec2::MIN), |(lo, hi), c| {
                        let p = glam::IVec2::new(c.x, c.z);
                        (lo.min(p), hi.max(p))
                    });
                if !slice.is_empty() {
                    self.lod.columns_area_changed(lo, hi);
                }
            }
            *done = end;
            if end >= cols.len() {
                // chiacraft (region-landing, 12-12): a message of a whole list in (a region a message), with
                // how long it sat in the inbox and how long its slices took, against the list's start.
                if let Some(since) = self.lod.import_list_since(dim)
                    && let Some(c) = cols.first()
                {
                    let r = glam::IVec2::new(c.x, c.z).div_euclid(glam::IVec2::splat(crate::server::lod_tops::REGION_BLOCKS));
                    let at = glam::IVec2::new(self.player.pos.x.floor() as i32, self.player.pos.z.floor() as i32)
                        .div_euclid(glam::IVec2::splat(crate::server::lod_tops::REGION_BLOCKS));
                    let d = r - at;
                    log::debug!(
                        target: "load",
                        "lod region in {} {}: ring {}, +{:.0} ms after the list, came +{:.0}, sat {:.0} ms in the inbox, slices {:.0} ms, {} columns; {} messages behind it",
                        r.x,
                        r.y,
                        d.x.abs().max(d.y.abs()),
                        since.elapsed().as_secs_f64() * 1000.0,
                        came.saturating_duration_since(since).as_secs_f64() * 1000.0,
                        began.saturating_duration_since(came).as_secs_f64() * 1000.0,
                        began.elapsed().as_secs_f64() * 1000.0,
                        cols.len(),
                        queued - 1
                    );
                }
                // chiacraft (import-hold, 12-09): its regions are in only now, with every slice taken.
                self.lod.import_columns_in(dim, cols);
                self.lod_inbox.pop_front();
            }
            // chiacraft (v64-speed): a step far over its budget, to find what holds it (the swap's
            // writes, the merged cells, the tiles' marks).
            let ms = step.elapsed().as_secs_f32() * 1000.0;
            if ms > 20.0 {
                log::debug!(target: "frame", "slow saved far columns step {ms:.1} ms: {n} columns, first {first}, budget {:.1} ms", budget.as_secs_f32() * 1000.0);
            }
            if !self.joined && crate::chiacraft::join_timeline::active() {
                self.join_lod_columns.0 += n;
                self.join_lod_columns.1 += first as usize;
            }
        }
        self.lod_spent_ms = if self.lod_inbox.is_empty() && !self.lod.intake_busy() { 0.0 } else { t.elapsed().as_secs_f32() * 1000.0 };
        if !self.joined && crate::chiacraft::join_timeline::active() {
            self.join_lod_columns.2 += t.elapsed().as_secs_f64();
        }
        // The far view complete once after the entry: every saved far column taken and every
        // far tile the view wants made (`lod::settled`).
        if let Some(entered) = self.far_fill
            && self.lod_inbox.is_empty()
            && !self.lod.intake_busy()
            && crate::client::lod::settled()
        {
            log::info!(target: "join", "far view complete {:.2} s after the entry", entered.elapsed().as_secs_f64());
            self.far_fill = None;
            self.far_fill_logged = true;
        }
    }

    fn receive_message(&mut self, msg: ToClient, fwd: &mut Vec<terrain::In>) {
        match msg {
            ToClient::BodyGrab(body) => {
                self.grabbed_body = body;
                self.grab_turn = glam::Vec2::ZERO;
            }
            ToClient::ControllerEdit { controller, face, data } => {
                if let Some(settings) = crate::controller::Settings::from_bytes(&data) {
                    self.controller_edit = Some((controller, face, settings));
                    self.events.push(ClientEvent::ControllerEdit);
                }
            }
            ToClient::HelmProfile { mount, controller, data } => {
                self.helm_pilot = match crate::controller::Settings::from_bytes(&data) {
                    Some(crate::controller::Settings::Helm(profile)) => {
                        Some(crate::controller::Pilot { mount, controller, profile, held: u64::MAX, pulses: 0 })
                    }
                    _ => None,
                };
            }
            ToClient::PrepareJoin { dim, pos, seed, look } => {
                self.preparing_since = Some(Instant::now());
                crate::chiacraft::join_timeline::mark("prepare-join received");
                (self.player.yaw, self.player.pitch) = (look[0], look[1]);
                self.player.pos = pos;
                self.player.prev = pos;
                self.seed = seed;
                self.reset_terrain(dim, fwd);
            }
            ToClient::Welcome { player, vel, selected, flying, commands } => {
                self.player_id = player;
                self.player.vel = vel;
                self.player.flying = flying;
                self.selected = selected as usize;
                self.server_commands = commands
                    .into_iter()
                    .filter_map(|(name, usage, level)| {
                        let alts = crate::commands::parse_usage(&usage).ok()?;
                        let mut cmd = crate::commands::CommandDef::new(&name, &usage, alts, None, false);
                        cmd.level = level;
                        Some(cmd)
                    })
                    .collect();
                self.tick_accum = 0.0;
                self.joined = true;
                let (n, m, secs) = std::mem::take(&mut self.join_lod_columns);
                crate::chiacraft::join_timeline::mark(format_args!(
                    "client took {n} saved far columns of {m} messages before the welcome, {secs:.3} s of frames ({} messages wait)",
                    self.lod_inbox.len()
                ));
                crate::chiacraft::join_timeline::mark("welcome received: joined");
            }
            ToClient::Cube { dim, frame, pos, cube, edit } if dim == self.world.dim => {
                if frame == 0 {
                    super::world::note_received(10, pos);
                    fwd.push(terrain::In::Cube { pos, cube, edit });
                } else if let Some(space) = self.space_mut(frame) {
                    space.apply_update(terrain::Out::Cube { pos, cube, around: Default::default() });
                }
            }
            ToClient::Unload { dim, pos } if dim == self.world.dim => {
                super::world::note_received(12, pos);
                self.wires.cube_gone(0, pos);
                fwd.push(terrain::In::Unload(pos));
            }
            ToClient::Blocks { dim, frame, changes, extras, light } if dim == self.world.dim => {
                if frame == 0 {
                    for &(p, _) in &changes {
                        super::world::note_received(11, p);
                    }
                    fwd.push(terrain::In::Blocks(changes, extras, light));
                } else if let Some(space) = self.space_mut(frame) {
                    space.apply_update(terrain::Out::Blocks(changes, extras, light));
                }
            }
            ToClient::SpaceLanded { dim, frame, destination, cubes } if dim == self.world.dim => {
                if self.space(frame).is_some() && !self.landings.contains_key(&frame) {
                    let ready = destination != 0 || cubes.is_empty();
                    self.landings
                        .insert(frame, Landing { destination, cubes, ready, despawned: false, started: Instant::now() });
                    if !ready {
                        fwd.push(terrain::In::SpaceLanded(frame));
                    }
                }
            }
            ToClient::Saved { dim, cubes } if dim == self.world.dim => fwd.push(terrain::In::Saved(cubes)),
            ToClient::Edits { dim, specs, all } if dim == self.world.dim => {
                let c = content();
                let edits = specs
                    .iter()
                    .filter_map(|s| crate::server::area::AreaFill::parse(c, s))
                    .collect::<Vec<_>>();
                self.lod.set_edits(dim, all, &edits);
                fwd.push(terrain::In::Edits { edits, all });
            }
            ToClient::Signals { dim, frame, changes } if dim == self.world.dim => self.wires.power_changed(frame, &changes),
            ToClient::BodyGlow { dim, cells } if dim == self.world.dim => self.world.body_glow_changed(cells),
            ToClient::Clock { dim, time, ticks, weather, rate, day_rate } => {
                let rate = rate.max(1) as f64;
                if dim == self.world.dim {
                    self.world.time = time;
                    self.world.ticks = ticks;
                    // How fast the day runs (chiacraft, `DimSet::day_rate`).
                    self.day_rate = day_rate;
                    self.since_time = 0.0;
                    self.weather_override = u16::try_from(weather)
                        .ok()
                        .filter(|&id| (id as usize) < content().game.weathers.len());
                }
                self.tick_rate = rate;
            }
            ToClient::Teleport { dim, pos, frame } => self.teleported(dim, pos, frame, fwd),
            ToClient::Spawn(list) => self.spawn_entities(list),
            ToClient::Moves { tick, moves } => self.receive_moves(tick, moves),
            ToClient::BodyLight { frame, lights } => {
                if let Some(e) = self.entities.get_mut(&frame) {
                    e.world_light = lights.into_iter().collect();
                }
            }
            ToClient::BodyLean { frame, pivot, rot, ticks } => {
                if let Some(e) = self.entities.get_mut(&frame) {
                    let to = glam::Quat::from_array(rot).normalize();
                    e.lean = if to.abs_diff_eq(glam::Quat::IDENTITY, 1e-6) {
                        None
                    } else {
                        let from = e.lean.map_or(glam::Quat::IDENTITY, |l| l.now());
                        Some(super::Lean {
                            pivot: glam::Vec3::from_array(pivot),
                            from,
                            to,
                            secs: ticks as f32 / crate::world::TPS as f32,
                            t: 0.0,
                        })
                    };
                }
            }
            ToClient::BodyAir { frame, boxes } => {
                if let Some(e) = self.entities.get_mut(&frame) {
                    e.dry_boxes = boxes;
                }
            }
            ToClient::Swing { used_item, off_hand } => {
                self.swing_arm();
                self.hand_swing_off = off_hand;
                if used_item && !off_hand && !self.held().is_empty() {
                    self.hand_height = 0.0;
                }
            }
            ToClient::Taken(list) => {
                for (item, by) in list {
                    if let Some(e) = self.entities.get_mut(&item) {
                        e.pulled = Some((e.pos, by, 0.0));
                    }
                }
            }
            ToClient::BlockViews { dim, changed, removed } if dim == self.world.dim => {
                for id in removed {
                    self.showing_blocks.remove(&id);
                    self.environment.remote.remove(&id);
                    self.entity_components.retain(|(owner, _), _| *owner != id);
                }
                for view in changed {
                    self.showing_blocks
                        .entry(view.id)
                        .and_modify(|block| block.view = view)
                        .or_insert_with(|| super::ClientBlock { view, shown: Vec::new(), animation_target: 0.0, animation_pose: None });
                }
            }
            ToClient::Despawn(ids) => {
                if self
                    .grabbed_body
                    .is_some_and(|body| ids.iter().any(|(id, _)| *id == body))
                {
                    self.grabbed_body = None;
                    self.grab_turn = glam::Vec2::ZERO;
                }
                let arriving = self.arriving_tick();
                self.entity_components
                    .retain(|(e, _), _| !ids.iter().any(|g| g.0 == *e));
                for &(id, killed) in &ids {
                    self.environment.remote.remove(&id);
                    self.environment.static_entities.remove(&id);
                    if let Some(landing) = self.landings.get_mut(&id) {
                        landing.despawned = true;
                        continue;
                    }
                    // What is stuck in one that died goes down with it.
                    let host = self.entities.get(&id).and_then(|e| e.stuck).map(|s| s.host);
                    let host_dies = host.is_some_and(|h| {
                        ids.contains(&(h, true))
                            || self.entities.get(&h).is_some_and(|h| h.dying.is_some())
                            || (h == self.player_id && self.me.dying.is_some())
                    });
                    // Killed mobs stay a moment for the death animation, taken items until
                    // they reach the taker.
                    match self.entities.get_mut(&id) {
                        Some(e) if e.pulled.is_some() => {}
                        Some(e) if host_dies => {
                            if let Some(s) = &mut e.stuck {
                                s.leaving = true;
                            }
                        }
                        Some(e) if (killed || e.health <= 0.0) && e.item.is_empty() && e.dying.is_none() => {
                            (e.dying, e.died_at) = (Some(0.0), arriving);
                        }
                        _ => {
                            self.entities.remove(&id);
                        }
                    }
                }
            }
            ToClient::Players(entries) => {
                self.players = entries.iter().map(|p| p.name.clone()).collect();
                self.player_list = entries;
                self.player_list_revision = self.player_list_revision.wrapping_add(1);
            }
            ToClient::Inventory(slots) => {
                for (i, s) in slots {
                    if let Some(dst) = self.inventory.get_mut(i as usize) {
                        *dst = s;
                    }
                }
            }
            ToClient::Components(list) => {
                for (k, v) in list {
                    self.engine_field(self.player_id, k, &v);
                    self.components.insert(k, v);
                }
            }
            ToClient::OpenMenu { kind, window, slots, owner, block, name, prediction_limits, request } => {
                if request != 0 && request == self.pending_menu {
                    self.pending_menu = 0;
                    if self.menu.is_none() {
                        self.conn.send(ToServer::CloseMenu(window));
                        return;
                    }
                    if let Some(menu) = &mut self.menu
                        && menu.window == 0
                        && menu.kind == kind
                        && menu.block == block
                        && menu.slots.len() == slots as usize
                    {
                        menu.window = window;
                        menu.owner = owner;
                        menu.name = name;
                        menu.prediction_limits = prediction_limits;
                        for action in &menu.pending {
                            self.conn.send(action.message(window));
                        }
                        return;
                    }
                }
                self.drag = None;
                self.menu =
                    Some(ClientMenu::new(kind, window, owner, block, name, vec![ItemStack::EMPTY; slots as usize], prediction_limits));
                self.events.push(ClientEvent::OpenMenu);
            }
            ToClient::MenuRefused(request) => {
                if request == self.pending_menu {
                    self.pending_menu = 0;
                    if self.menu.as_ref().is_some_and(|menu| menu.window == 0) {
                        self.menu = None;
                        self.events.push(ClientEvent::CloseMenu);
                    }
                }
            }
            ToClient::MenuUpdate { window, through, slots, cursor } => {
                if let Some(m) = &mut self.menu
                    && m.window == window
                {
                    for (i, s) in slots {
                        if let Some(dst) = m.confirmed_slots.get_mut(i as usize) {
                            *dst = s;
                        }
                    }
                    if let Some((stack, targets)) = cursor {
                        m.confirmed_cursor = stack;
                        m.confirmed_targets = targets;
                    }
                    while m
                        .pending
                        .front()
                        .is_some_and(|click| click.sequence <= through)
                    {
                        m.pending.pop_front();
                    }
                    m.replay_clicks();
                }
            }
            ToClient::CloseMenu(window) => {
                if self.menu.as_ref().is_none_or(|menu| menu.window != window) {
                    return;
                }
                self.menu = None;
                self.drag = None;
                self.sweep.clear();
                self.picking.clear();
                self.events.push(ClientEvent::CloseMenu);
            }
            ToClient::BreakRefused { frame, pos } => {
                self.refused_break = Some((frame, pos));
                if self
                    .breaking
                    .is_some_and(|(f, p, _)| (f, p) == (frame, pos))
                {
                    self.breaking = None;
                }
            }
            ToClient::Using(ticks) => {
                self.using = ticks.map(|(t, _)| (0.0, t as f32));
                self.using_off = ticks.is_some_and(|(_, off)| off);
            }
            ToClient::Air { air, heading } => self.world.air = (air, heading),
            ToClient::SkyEvent { kind, strength } => {
                let began = if kind == self.sky_event.0 { self.sky_event.2 } else { crate::shaders::clock() };
                self.sky_event = (kind, strength, began);
            }
            ToClient::SkyLanding { pos, seconds } => self.sky_landing = Some((pos, crate::shaders::clock() + seconds)),
            ToClient::Tints { tints } => self.world.set_tints(tints),
            // The weather's id comes in `Clock` (`weather_override`); this says where it falls
            // (chiacraft: a mod's rain by biome).
            ToClient::Weather { id: _, only, front } => {
                self.world.rain_in = only;
                self.front = front;
            }

            ToClient::EntitySwing { id, off } => {
                let arriving = self.arriving_tick();
                if let Some(e) = self.entities.get_mut(&id) {
                    // Past halfway it starts over, as vanilla's.
                    if e.arm_swing.is_none_or(|p| p >= 0.5) {
                        e.swing_at = Some(arriving);
                    }
                    e.swing_off = off;
                }
            }
            ToClient::Cracks(list) => self.others_mining = list,
            ToClient::StopSprint => self.sprint_stopped = true,
            // chiacraft (join-speed, 12-03): kept in order and taken in a few at a time
            // (`take_lod_columns`): a big world's join sent every saved far column at once (92
            // million on the imported world), all taken in one frame, 8.6 s before the entry (lc9).
            ToClient::LodColumns { dim, all, part, cols } => self.lod_inbox.push_back((dim, all, part, cols, 0, Instant::now(), None)),
            ToClient::LodFar { dim, grid } => self.lod.set_imported(dim, grid),
            // chiacraft (import-hold, 12-08): taken at once; the columns' own regions are marked in as
            // they are taken from `lod_inbox`.
            ToClient::LodRegions { dim, pending, done } => self.lod.set_regions(dim, &pending, &done),
            ToClient::Camera { mode, locked, transition, easing } => self.camera_from_server(mode, locked, transition, easing),
            ToClient::Knock { push } => {
                let push = Vec3::from_array(push).as_dvec3();
                let resist = self.attribute(crate::registry::attr::KNOCKBACK_RESISTANCE) as f64;
                self.player.vel = physics::knock(self.player.vel, push, self.player.on_ground, resist);
            }
            ToClient::Velocity { add } => self.player.vel += Vec3::from_array(add).as_dvec3(),
            ToClient::SetVelocity(v) => self.player.vel = Vec3::from_array(v).as_dvec3(),
            ToClient::Look([yaw, pitch]) => (self.player.yaw, self.player.pitch) = (yaw, pitch),
            ToClient::Flying(on) => self.player.flying = on,
            ToClient::Selected(slot) => self.selected = (slot as usize).min(content().game.player_layout.hotbar.saturating_sub(1) as usize),
            ToClient::Died => self.dead = true,
            ToClient::Show(s) => {
                let in_chat = s.place == weft_abi::show_place::CHAT;
                if in_chat {
                    log::info!("[chat] {} {:?}", s.msg.key, s.msg.args);
                }
                let hidden = match crate::settings::chat_visibility() {
                    crate::settings::ChatVisibility::All => false,
                    crate::settings::ChatVisibility::System => s.from == crate::net::Shown::PLAYER,
                    crate::settings::ChatVisibility::Hidden => s.from != crate::net::Shown::REPLY,
                };
                if !(in_chat && hidden) {
                    self.show(s);
                }
            }
            ToClient::CommandReply { id, lines } => {
                self.command_replies.insert(id, lines);
            }
            ToClient::Disconnect(reason) => {
                self.disconnected.get_or_insert(reason);
            }
            ToClient::Achievement(json) => crate::chiacraft::achievements::received(&json),
            ToClient::AchievementAnchor { hash, anchor } => crate::chiacraft::achievements::anchored(&hash, &anchor),
            ToClient::Revocations(json) => crate::chiacraft::achievements::revocations_received(&json),
            ToClient::AskAchievement { id } => self.send(crate::net::ToServer::Proofs(crate::chiacraft::achievements::proofs(&id))),
            ToClient::Refused(why) => {
                self.disconnected = Some(why.key.clone());
                self.refused = Some(why);
            }
            ToClient::Gizmos(shapes) => self.gizmos.receive(shapes),
            ToClient::Packet { channel, data } => self.packets.push((channel, data)),
            ToClient::SharedComponents(list) => {
                for (id, comp, bytes) in list {
                    self.engine_field(id, comp, &bytes);
                    self.entity_components.insert((id, comp), bytes);
                }
            }
            // The same values in one process; a remote server's win while joined.
            ToClient::Configs(list) => {
                for (id, v) in list {
                    crate::config::put_from_server(id, v);
                }
            }
            ToClient::Skin { entity, skin } => {
                self.entity_render.skin_pending.push((entity, skin));
                self.player_list_revision = self.player_list_revision.wrapping_add(1);
            }
            ToClient::Avatar { entity, avatar } => self
                .entity_render
                .avatar_pending
                .push((entity, std::sync::Arc::new(avatar))),
            ToClient::PlayerGone { entity } => self.entity_render.gone_pending.push(entity),
            ToClient::PlayAction(list) => {
                let arriving = self.arriving_tick();
                for (id, name, looping) in list {
                    if id == self.player_id {
                        self.me.action = (!name.is_empty()).then(|| (name, self.me.age, looping));
                    } else if let Some(e) = self.entities.get_mut(&id) {
                        let start = ((arriving - e.born).max(0.0) / crate::world::TPS as f64) as f32;
                        e.action = (!name.is_empty()).then(|| (name, start, looping));
                    }
                }
            }
            ToClient::Sounds(list) => {
                self.sounds.extend(
                    list.into_iter()
                        .map(|(sound, pos, volume, pitch)| crate::audio::Play { sound, pos, volume, pitch }),
                );
            }
            ToClient::Lightning(strike) if strike.dim == self.world.dim => {
                let late = (self.world.ticks.saturating_sub(strike.tick) as f64 / self.tick_rate) as f32;
                let listener = self.render_camera().pos;
                // The flash packs draw (chiacraft, `Scene::lightning`): which way the strike lies
                // from the camera (radians, clockwise from -z), so the pack's bolt is where it is.
                let to = strike.end - listener;
                let seen = (0.0, self.rng.float(), (to.x as f32).atan2(-to.z as f32));
                self.lightning_seen = seen;
                self.lightnings = self.lightnings.wrapping_add(1);
                self.lightning
                    .receive(strike, late, listener, &mut self.soundscape);
            }
            ToClient::Particles(list) => {
                for b in &list {
                    self.particles.spawn(b, &self.world);
                }
            }
            _ => {}
        }
    }

    fn teleported(&mut self, dim: u32, pos: DVec3, frame: Option<(u64, DVec3)>, fwd: &mut Vec<terrain::In>) {
        self.landing = Some(Instant::now());
        if dim != self.world.dim {
            self.reset_terrain(dim, fwd);
            self.entities.clear();
            self.showing_blocks.clear();
            self.particles.clear();
            self.wake_render.clear();
            self.entity_components.clear();
        }
        let at = self.body_tick(self.body_clock);
        let on = frame.and_then(|(id, rel)| {
            self.entities
                .get(&id)
                .map(|b| (id, b.known(at).to_world(rel)))
        });
        let pos = on.map_or(pos, |o| o.1);
        self.player.support = on.map(|o| o.0);
        // Off whatever it rode, or the next step would put it back there.
        self.player.riding = None;
        self.player.pos = pos;
        self.player.prev = pos;
        self.player.vel = DVec3::ZERO;
        self.me.surface_pos = pos;
    }

    fn spawn_entities(&mut self, list: Vec<crate::net::EntityView>) {
        for e in list {
            if content()
                .components
                .id(weft_abi::environment::COMPONENT)
                .is_some_and(|id| {
                    content()
                        .components
                        .bytes(crate::components::ENTITY, e.kind, id)
                        .is_some()
                })
            {
                self.environment.static_entities.insert(e.id);
            }
            self.entity_render.changed_items.insert(e.id);
            let mut shown = ClientEntity::new(e.kind, e.pos, e.yaw, e.pitch);
            shown.hidden_mode = e.hidden_mode;
            if e.has_space {
                self.landings.remove(&e.id);
                self.render.remove_frame(e.id);
                shown.structure = Some(Box::new(ClientWorld::structure(self.world.dim)));
            }
            shown.target_rotation = entity_rotation(e.rotation);
            (shown.born, shown.body_yaw, shown.body_target) = (e.born as f64, e.body_yaw, e.body_yaw);
            (shown.walk, shown.walk_target, shown.swing, shown.swing_target) = (e.strode, e.strode, e.stride, e.stride);
            self.entities.insert(e.id, shown);
        }
    }

    fn receive_moves(&mut self, tick: u64, list: Vec<crate::net::Move>) {
        // A long stall (or the first move) starts the timeline over.
        let sample = self.body_clock - STEP + self.accum - tick as f64 / self.tick_rate;
        match self.tick_offset {
            Some(o) if (sample - o).abs() < 0.25 => self.offset_target += (sample - self.offset_target) * 0.1,
            _ => (self.tick_offset, self.offset_target) = (Some(sample), sample),
        }
        let solid = |k: u32| content().game.entities[k as usize].is(crate::tag_bits::entity::SOLID);
        // Physics looks a step of its own back, many ticks at a high `/tick rate`.
        let keep = ((self.tick_rate * STEP).ceil() as usize * 2 + 4).max(8);
        // The mount this client steers goes where it moves it.
        let driving = self.me.vehicle.and_then(|(id, seat)| {
            let mount = self.entities.get(&id)?;
            content().game.entities[mount.kind as usize]
                .seats
                .get(seat as usize)?
                .steers
                .then_some(id)
        });
        use crate::net::move_flags;
        for crate::net::Move { id, pos, yaw, pitch, body_yaw, strode, stride, pose, flags, frame, rotation } in list.iter().copied() {
            if let Some(e) = self.entities.get_mut(&id) {
                e.hidden_mode = flags & move_flags::HIDDEN_MODE != 0;
                (e.body_target, e.walk_target, e.swing_target) = (body_yaw, strode, stride);
                let crouching = pose == Pose::CROUCH;
                if crouching != e.crouch_at.2 {
                    e.crouch_at = (tick as f64, e.crouched, crouching);
                }
                if Some(id) == driving {
                    continue;
                }
                (e.pose, e.sprinting) = (pose, flags & move_flags::SPRINTING != 0);
                let was = e.target;
                let rot = entity_rotation(rotation);
                let was_rotation = std::mem::replace(&mut e.target_rotation, rot);
                e.target = pos;
                e.target_yaw = yaw;
                e.target_pitch = pitch;
                e.frame = frame;
                if solid(e.kind) {
                    // A paused server keeps sending the same tick: one sample per
                    // tick, or two at the same time make an endless speed.
                    let t = tick as f64;
                    // It starts from where it appeared, or its first move is a jump.
                    if e.track.is_empty() {
                        e.track.push_back((t - 1.0, was, was_rotation));
                    }
                    match e.track.back_mut() {
                        Some(last) if last.0 == t => *last = (t, pos, rot),
                        Some(last) if last.0 > t => {
                            e.track.clear();
                            e.track.push_back((t, pos, rot));
                        }
                        _ => e.track.push_back((t, pos, rot)),
                    }
                    while e.track.len() > keep {
                        e.track.pop_front();
                    }
                }
            }
        }
        // Riders relative to their body, both where the server had them this tick.
        let drawn_at = self.anim_tick();
        for &crate::net::Move { id, pos, frame, .. } in &list {
            let body = self
                .entities
                .get(&frame)
                .filter(|_| frame != 0)
                .map(|b| (crate::physics::Transform::rotated(b.target, b.target_rotation), b.place_at(drawn_at)));
            let Some(e) = self.entities.get_mut(&id) else { continue };
            match body {
                Some((target, shown)) => {
                    if e.rel_target.is_none() {
                        e.rel = shown.to_local(e.pos);
                    }
                    e.rel_target = Some(target.to_local(pos));
                }
                None => e.rel_target = None,
            }
        }
    }

    /// What the terrain thread finished, a batch at a time (shown together), for a few
    /// milliseconds a frame: taking all that came at once froze frames while flying. A loading
    /// batch may be cut there (a step of the view unloads a slice of the world); one with edits
    /// is taken whole.
    fn take_terrain(&mut self) {
        let start = Instant::now();
        // chiacraft (terrain thread T0, `core:load_times`): its time, cubes and cuts a second.
        let counting = super::cube_times::on();
        let mut cubes = 0u64;
        let mut cut = 0u64;
        // chiacraft (lod-flight, `core:end_batch_budget`): cubes earlier batches left to make
        // ready go first, then new batches carry theirs over too.
        let carry = end_batch_budget();
        // Old work goes first. A late batch can wait until the next frame instead
        // of repeatedly extending this frame's terrain budget.
        self.stream_settle = Default::default();
        // Drain outstanding work even if the player just disabled the budget.
        if self.world.has_pending_batch() {
            let _p = crate::diag::part("end batch: settle");
            self.world
                .settle_budgeted(start, self.budget, &mut self.stream_settle);
        }
        while start.elapsed() < self.budget {
            let (resets, whole, mut items, mut landings) = match self.terrain_left.take() {
                Some(b) => (b.resets, false, b.items, b.landings),
                None => match self.terrain.rx.try_recv() {
                    Ok(b) => (b.resets, b.whole, b.out.into_iter(), b.landings),
                    Err(_) => break,
                },
            };
            if resets != self.terrain_resets {
                continue;
            }
            // end_batch expands each touched position to up to 27 neighbors
            // outside the deadline. Bound a slice to fit the local path
            // (a new cube counts as both touched and fresh). Check the same
            // deadline again after settling. Never split an atomic edit.
            let slice = carry && !whole && landings.is_empty();
            let mut applied = 0;
            self.world.begin_batch(whole);
            while let Some(o) = items.next() {
                if counting && matches!(o, terrain::Out::Cube { .. }) {
                    cubes += 1;
                }
                self.world.apply_update(o);
                applied += 1;
                if !whole && ((slice && applied >= world::LOAD_SLICE) || start.elapsed() >= self.budget) {
                    if items.len() != 0 {
                        cut += 1;
                        self.terrain_left = Some(PendingTerrain { resets, items, landings: std::mem::take(&mut landings) });
                    }
                    break;
                }
            }
            let _p = crate::diag::part("end batch (no budget)");
            // A batch a landing waits for is made ready now (`finish_landings` reads it).
            self.world.end_batch(carry && landings.is_empty());
            drop(_p);
            if carry && self.world.has_pending_batch() {
                let _p = crate::diag::part("end batch: settle");
                self.world
                    .settle_budgeted(start, self.budget, &mut self.stream_settle);
            }
            for frame in landings {
                if let Some(landing) = self.landings.get_mut(&frame) {
                    landing.ready = true;
                }
            }
        }
        if counting {
            use super::cube_times as ct;
            use std::sync::atomic::Ordering::Relaxed;
            ct::TAKE_NS.fetch_add(start.elapsed().as_nanos() as u64, Relaxed);
            ct::TAKE_CUBES.fetch_add(cubes, Relaxed);
            ct::TAKE_CUT.fetch_add(cut, Relaxed);
            ct::TAKE_FRAMES.fetch_add(1, Relaxed);
            if self.terrain_left.is_some() || !self.terrain.rx.is_empty() {
                ct::TAKE_LEFT.fetch_add(1, Relaxed);
            }
        }
    }

    pub(super) fn finish_landings(&mut self) {
        let shown: Vec<_> = self
            .landings
            .iter()
            .filter_map(|(&frame, landing)| {
                let waiting = !landing.ready
                    || landing.cubes.iter().any(|&pos| {
                        self.space(landing.destination)
                            .is_some_and(|space| space.mesh_pending(pos))
                            || landing.destination == 0
                                && self
                                    .meshes
                                    .iter()
                                    .any(|mesh| mesh.pos == pos && self.world.current(mesh))
                    });
                (!waiting || landing.started.elapsed() >= world::HOLD_MAX).then_some(frame)
            })
            .collect();
        for frame in shown {
            let landing = self.landings.remove(&frame).unwrap();
            if landing.despawned {
                self.entities.remove(&frame);
            } else if let Some(entity) = self.entities.get_mut(&frame) {
                entity.structure = None;
            }
        }
    }
}

/// chiacraft (lod-flight, 12-07): a loading batch's cubes are made ready a budget at a time
/// (`ClientWorld::settle`), not all in the frame the batch ends (`core:end_batch_budget`), live.
fn end_batch_budget() -> bool {
    crate::config::by_name("core:end_batch_budget").is_some_and(|id| crate::config::get(id) != 0.0)
}
