//! Authoritative simulation. Runs on its own thread; single player talks to it through the
//! in-process transport. Each dimension is a set of regions ticked in parallel.

mod achievements;
pub(crate) mod actions;
mod admission;
pub mod area;
pub(crate) mod assembly;
pub(crate) mod brain;
mod builtin;
pub(crate) mod buoyancy;
mod controls;
pub mod dim;
pub mod energy;
pub mod entity;
pub(crate) mod extend;
pub mod forced;
mod gaze;
mod guard;
pub mod holder;
mod import_probe;
mod light_bench;
pub(crate) mod let_go;
mod lightning;
mod liquid;
mod load;
mod load_queue;
mod lod_pool;
pub mod lod_store;
pub mod lod_tops;
mod mob_gizmos;
pub mod path;
mod player_file;
mod projectile;
mod sense;
pub mod signal;
pub mod space;
mod spawn;
pub(crate) mod storage_lock;
mod sync;
pub use builtin::COMMANDS as BUILTIN_COMMANDS;
pub use extend::explanation;
use load::send_far;
use player_file::{player_text, save_player, write_player};
mod grab;
pub mod menu;
pub mod persist;
mod placing;
pub mod regions;
pub mod riding;
pub mod structure;
pub mod terrain;
pub mod visibility;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use glam::{DVec3, IVec3};
use parking_lot::Mutex;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use weft_abi::{self as abi, ItemStack, component_flags as cf, entry_kind as ek};

pub use dim::{Dim, DimEvent};

use crate::commands::{Origin, Selector};
use crate::content::{Content, content};
use crate::net::{EntityView, ServerConn, ToClient, ToServer};
use crate::saves::Storage;
use crate::ui::text::{Arg, Msg};
use crate::world::{Cube, GameMode, View, cube_of};
use entity::Entity;
use menu::OpenMenu;
use regions::DimSet;

pub use crate::world::TPS;
const AUTOSAVE_TICKS: u64 = TPS as u64 * 30;
/// What the server accepts past a player's reach: room for a turn on the way there, and for what
/// moved meanwhile.
pub(crate) const BLOCK_SLACK: f64 = 1.5;
const ENTITY_SLACK: f64 = 3.0;
/// Players further away than vanilla's particle distance get no particles.
const PARTICLE_RANGE: f64 = 32.0;

/// Whether output for `who` from dimension `dim` reaches the player `entity` in dimension `at`,
/// standing at `pos`; `around` as in `Server::reached`.
pub fn reaches(
    who: weft_abi::Who,
    entity: u64,
    at: u32,
    pos: impl Fn() -> Option<DVec3>,
    dim: u32,
    around: impl Fn(DVec3) -> bool,
) -> bool {
    use weft_abi::Who;
    match who {
        Who::Around => at == dim && pos().is_some_and(around),
        Who::Player(id) => entity == id,
        Who::All => true,
        Who::Dimension(d) => at == d,
        Who::Near(d, c, r) => at == d && pos().is_some_and(|p| (p - crate::world::dvec(c)).length_squared() < r * r),
    }
}

#[derive(Clone)]
pub struct ServerConfig {
    pub seed: u64,
    /// View radius in cubes, sideways and up and down alike.
    pub view_radius: i32,
    /// `weft server`: nobody plays on this machine, so nobody owns the world by connecting first.
    pub dedicated: bool,
    /// The dedicated server's old allow list (keys, one a line): it becomes the world's allow list
    /// (chiacraft, `admission.json`) the first time the world starts without one.
    pub whitelist: Option<std::path::PathBuf>,
    /// The world's own key and certificate (chiacraft, `world_address`): its links are this key's,
    /// and it signs travel tickets.
    pub identity: Option<Arc<crate::world_address::WorldIdentity>>,
    pub player_list: std::path::PathBuf,
}

/// Which opening of a world this is (`World::session`): one more for each server started.
pub static SESSION: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub struct PlayerIdentity {
    pub name: String,
    /// Public key used by player saves and permissions.
    pub key: String,
}

pub type PlayerIdentities = Arc<parking_lot::RwLock<rustc_hash::FxHashMap<u64, Arc<PlayerIdentity>>>>;

pub struct Player {
    /// What `/title times` set for the next ones.
    title_times: Option<[f32; 3]>,
    pub identity: Arc<PlayerIdentity>,
    /// The skin this player sent, passed on to everyone who joins.
    skin: Option<Arc<crate::net::Skin>>,
    /// The same for their own model.
    avatar: Option<Arc<crate::net::AvatarData>>,
    /// The account identity key (hex) that vouched for `identity.key` on join, checked; None
    /// without one (chiacraft).
    pub account: Option<String>,
    conn: ServerConn,
    pub dim: u32,
    pub entity: u64,
    sent: FxHashSet<IVec3>,
    /// chiacraft (fast-flight-server): of `sent`, the cubes not sent because the client generates
    /// the same (`sync::send_cubes`): its own copy stands until one changes here, then it is sent.
    own: FxHashSet<IVec3>,
    /// chiacraft (fast-flight-server): where it was last tick and its smoothed speed (blocks a
    /// second, sideways and up alike), and whether it flies fast enough for the small view
    /// (`Server::note_pace`), with the ticks it has been slow since.
    pace: Option<(DVec3, f64)>,
    fast: bool,
    slow_ticks: u32,
    /// Sent cubes whose light was not final when they went (`load::send_far` sends cubes from
    /// storage, or loaded ones not settled yet): `send_cubes` sends each again once it settles here.
    provisional: FxHashSet<IVec3>,
    /// Cubes told about in `ToClient::Saved`, and the ones of them still to send, nearest last.
    announced: FxHashSet<IVec3>,
    /// The view `announced` was last brought up to: a new one is told about before any of its
    /// cubes go (`load::send_far`).
    announced_view: Option<View>,
    /// chiacraft (headers-async, 12-07): regions of the told view whose headers are still being
    /// read (`load::send_far`): no cube within a cube of one goes till it is in (`sync::send_cubes`).
    headers_wait: FxHashSet<IVec3>,
    to_send_far: Vec<IVec3>,
    /// chiacraft (far-send async, 12-08): its storage reads off the tick (`load::send_far`).
    far_async: load::FarAsync,
    known: FxHashSet<u64>,
    known_blocks: FxHashMap<u64, (crate::net::BlockView, bool)>,
    joined: bool,
    arrival: Option<player_file::Arrival>,
    sent_cracks: Vec<crate::net::Crack>,
    /// The tick rate its client has.
    sent_rate: u32,
    /// Its client has what bodies' lights give the cells of this dimension.
    glow_sent: bool,
    menu: Option<OpenMenu>,
    controller_edit: Option<u64>,
    window: u32,
    menu_request: u32,
    /// The frame its last move was in and where in that: walking and falls are measured there.
    last_place: (Option<u64>, DVec3),
    /// Times it died in this world, for `core:lives`.
    pub deaths: u32,

    first_sync: bool,
    /// View (dim, center, radius, height) whose cubes were all present at the last check, and the
    /// same plus the settled version when nothing was left to send. Lets idle ticks skip scanning
    /// the whole view volume.
    gen_done: Option<(u32, View, u64)>,
    /// What the player can see; only these cubes (and the sky column) get loaded.
    vis: Option<visibility::Visibility>,
    /// Settled cubes in range not sent yet (waiting for their neighbors), and the range they
    /// were gathered for: only cubes newly settled or newly in range are looked at.
    unsent: FxHashSet<IVec3>,
    sync_range: Option<View>,
    /// Set by teleports: moves sent before the client saw the teleport are stale and would read
    /// as a long fall, so they are ignored until one arrives near this point.
    teleported: Option<DVec3>,
    /// Since a teleport (chiacraft): until the cubes around the landing spot are loaded, they go
    /// ahead of everything else (`load_queue::URGENT`).
    landing: Option<Instant>,
    /// Gizmo groups the client shows.
    gizmos: Vec<String>,
    /// Walking speed and jump multipliers the client has (attributes).
    /// The view distance the client has (`ToServer::View`).
    view_radius: i32,
    /// chiacraft, probation (`admission`): seconds played in this world before this visit, when
    /// this visit began, whether the owner let them off, and when they were last told no.
    played: u64,
    since: Option<Instant>,
    lifted: bool,
    told: Option<Instant>,
    /// chiacraft, phase 4: the DID this player proved on chain (`did:chia:1…`) and its age in
    /// days, and a join waiting for that check (name, key, since).
    did: Option<String>,
    did_days: Option<u32>,
    /// The DID they claimed couldn't be checked (no chain peer answered): not counted as theirs;
    /// asked again now and then while they are here (`did_recheck`: when next, tries left), with
    /// the proof they gave (`did_proof`). `did_note`: what to tell them about it when they join.
    did_unchecked: bool,
    did_proof: String,
    did_recheck: Option<(Instant, u32)>,
    did_note: Option<crate::ui::text::Msg>,
    waiting: Option<(String, String, Instant)>,
    /// The join waits for the DID check, and for the achievements the rules asked about.
    did_pending: bool,
    proofs_pending: bool,
    /// Achievements shown when the world asked: (id, issuer identity hex), checked.
    achievements: Vec<(String, String)>,
}

impl Player {
    fn streams_world(&self) -> bool {
        self.joined || self.arrival.is_some()
    }
}

pub struct Generated {
    dim: u32,
    pos: IVec3,
    /// `None`: dropped unmade, nobody's view reached it any more when its turn came.
    cube: Option<Cube>,
    entities: Vec<u8>,
    conn: u16,
    /// chiacraft (light-load): how it was lit on its worker.
    lit: dim::Lit,
    /// chiacraft (fast-flight-server): generated, not read from storage.
    fresh: bool,
}

/// Cubes around a player that are loaded whether visible or not, so digging and walking into
/// sealed ground always finds blocks there.
pub const NEAR: i32 = 2;

/// Saved cubes beyond what is loaded sent to a player per tick (each read from disk).
const FAR_PER_TICK: usize = 256;

/// Ticks a player arriving through a portal can't be hurt (chiacraft): five seconds.
const ARRIVAL_PROTECTION: u32 = 100;

/// State the client thread may read or poke while the server runs.
#[derive(Default)]
pub struct Shared {
    /// Players in the world (chiacraft): entity and key, for mods asking who a player is.
    pub players: parking_lot::RwLock<Vec<(u64, String)>>,
    pub paused: AtomicBool,
    /// Save everything at the next turn of the loop (`ServerHandle::save_now`).
    pub save_now: AtomicBool,
    pub hosting: AtomicBool,
    pub tick_us: AtomicU64,
    pub regions: AtomicU64,
    /// Load pipeline counters for profiling: cubes generating or waiting for insertion, cubes a
    /// player should get but has not yet, and work done so far.
    pub pending: AtomicU64,
    pub unsent: AtomicU64,
    pub generated: AtomicU64,
    pub gen_ns: AtomicU64,
    pub inserted: AtomicU64,
    pub insert_ns: AtomicU64,
    /// Last tick split into `PHASES`, microseconds.
    pub phase_us: [AtomicU64; 6],
    /// Longest tick since a reader last swapped it out.
    pub tick_max_us: AtomicU64,
    /// Loaded cubes and live entities over all dimensions, refreshed every 10 ticks.
    pub cubes: AtomicU64,
    pub entities: AtomicU64,
    /// Where players load cubes (dim, center, radius, up, down), for generation jobs to skip
    /// cubes a fast player already left behind.
    pub views: parking_lot::RwLock<Vec<(u32, View)>>,
    /// Achievements mods granted this tick (chiacraft, `achievements`): the server signs them.
    pub grants: parking_lot::Mutex<Vec<crate::chiacraft::achievements::Grant>>,
    /// `weft --server --stats` (a load test, `crates/bots`): every tick's time and its phases in
    /// microseconds, kept until the stats line takes them (`dedicated::stats`).
    pub stats: AtomicBool,
    pub tick_samples: parking_lot::Mutex<Vec<(u32, [u32; 6])>>,
    /// Boxes of cubes tickets keep loaded (dim, lowest, highest cube), for the same.
    pub forced: parking_lot::RwLock<Vec<(u32, IVec3, IVec3)>>,
}

pub const PHASES: [&str; 6] = ["insert", "messages", "regions", "request", "sync", "rest"];

/// Cubes sent to one player per tick; a client meshes about this many per frame anyway.
const SEND_PER_TICK: usize = 8192;

pub struct Server {
    pub cfg: ServerConfig,
    pub dims: Vec<DimSet>,
    pub players: Vec<Player>,
    identities: PlayerIdentities,
    pub tick: u64,
    /// `/tick`: ticks per second, the world held still (players still move), ticks left to step
    /// while frozen, and a sprint (ticks left, ticks in all, started) run without waiting.
    pub tick_rate: u32,
    pub frozen: bool,
    pub steps: u32,
    pub sprint: Option<(u32, u32, Instant)>,
    gen_tx: Sender<Generated>,
    gen_rx: Receiver<Generated>,
    /// Cubes waiting for a worker, best first (chiacraft, `load_queue`).
    gen_queue: Arc<load_queue::Queue>,
    incoming: Receiver<ServerConn>,
    /// Generated cubes waiting for insertion (lighting is budgeted per tick).
    backlog: std::collections::VecDeque<Generated>,
    /// Cubes some player still needs, as of the last request: a cube whose upper neighbor is
    /// among them waits for it, or it would be lit dark and relit when the sky arrives.
    wanted: FxHashSet<(u32, IVec3)>,
    storage: Option<Arc<Mutex<Storage>>>,
    shared: Arc<Shared>,
    next_id: Arc<AtomicU64>,
    /// Names last sent to clients as the online list.
    online: Vec<crate::net::PlayerListEntry>,
    player_list_text: std::collections::HashMap<String, String>,
    /// Generated and inserted totals at the last `load` report.
    load_seen: (u64, u64),
    /// World rule values by rule id.
    /// Synced config values as players last got them.
    configs: Vec<(u32, f64)>,
    /// Who may enter, and what newcomers may do (chiacraft, `admission`).
    pub gate: crate::admission::Gate,
    /// DID checks done in the background (chiacraft, `admission`).
    did_checks: (Sender<admission::DidChecked>, Receiver<admission::DidChecked>),
    /// Per dimension, cubes kept loaded with no player near (`forced`), by ticket key.
    forced: Vec<forced::Tickets>,
    /// chiacraft (lodstall, 12-05): whole lists of saved far columns still being sent, a few
    /// regions a tick (`send_lod_sweep`).
    lod_sweeps: Vec<LodSweep>,
    /// chiacraft (asyncsave, 12-08, `core:save_off_tick`): the autosave writing off the tick, if any.
    save_thread: Option<std::thread::JoinHandle<()>>,
}

/// chiacraft (lodstall, 12-05): a dimension's whole list of saved far columns on its way to the
/// players there after a rebuild: the regions still to send, the farthest first in the list.
struct LodSweep {
    dim: u32,
    regions: Vec<glam::IVec2>,
    first: bool,
    /// The regions not in memory, read from their files on a thread of their own in the order
    /// they are sent (`DimTops::index_reader`), and those read ahead of the one waited for.
    files: Option<Receiver<(glam::IVec2, Option<Vec<lod_tops::LodColumn>>)>>,
    ready: FxHashMap<glam::IVec2, Option<Vec<lod_tops::LodColumn>>>,
    /// `DimTops::index_reads` when the sweep began: a region read into memory since may have
    /// changed, and is sent as it is now instead of as read.
    since: u64,
    /// chiacraft (region-landing, 12-12): for the per-region `lod sweep region` debug line: when the
    /// sweep began, the region of the player it is ordered round, how many regions in all and sent so
    /// far, and since when the head region has waited for its file to be read.
    start: Instant,
    at: glam::IVec2,
    total: usize,
    sent: usize,
    wait_from: Option<Instant>,
}

/// chiacraft (lodstall): a tick's time for building and sending far column regions; one region at
/// least (a quarter million map lookups, about 10-30 ms on the laptop).
const LOD_SWEEP_BUDGET: Duration = Duration::from_millis(8);

/// Handle the client side uses to reach a running server thread.
pub struct ServerHandle {
    pub connect: Sender<ServerConn>,
    /// Lines typed into a dedicated server.
    pub console: Sender<String>,
    pub shared: Arc<Shared>,
    /// The content the world plays with (chiacraft: the game's may change while it runs).
    pub content: &'static Content,
    /// The world's folder (none for a world that isn't saved).
    pub dir: Option<std::path::PathBuf>,
    /// The server's own values of the synced settings (`config::playing_in`).
    pub configs: Arc<crate::config::ServerValues>,
    stop: Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ServerHandle {
    pub fn stop(&mut self) {
        let _ = self.stop.send(());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    pub fn set_paused(&self, p: bool) {
        self.shared.paused.store(p, Ordering::Relaxed);
    }

    /// Saves the world and its players soon, paused or not (Android may end an app in the
    /// background without a word).
    pub fn save_now(&self) {
        self.shared.save_now.store(true, Ordering::Relaxed);
    }

    pub fn is_hosting(&self) -> bool {
        self.shared.hosting.load(Ordering::Relaxed)
    }

    pub fn tick_ms(&self) -> f32 {
        self.shared.tick_us.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// Nothing left to generate, insert or send.
    pub fn idle(&self) -> bool {
        self.shared.pending.load(Ordering::Relaxed) == 0 && self.shared.unsent.load(Ordering::Relaxed) == 0
    }

    /// Cubes generated and their average cost on a worker, cubes inserted and their average
    /// cost (lighting) on the server thread, in microseconds.
    pub fn load_stats(&self) -> (u64, f64, u64, f64) {
        let s = &self.shared;
        let (g, i) = (s.generated.load(Ordering::Relaxed), s.inserted.load(Ordering::Relaxed));
        let avg = |ns: u64, n: u64| ns as f64 / n.max(1) as f64 / 1000.0;
        (g, avg(s.gen_ns.load(Ordering::Relaxed), g), i, avg(s.insert_ns.load(Ordering::Relaxed), i))
    }

    pub fn phases(&self) -> [f32; 6] {
        std::array::from_fn(|i| self.shared.phase_us[i].load(Ordering::Relaxed) as f32 / 1000.0)
    }

    pub fn regions(&self) -> u32 {
        self.shared.regions.load(Ordering::Relaxed) as u32
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// chiacraft (asyncsave, 12-08): `core:save_off_tick`, on unless set off.
fn save_off_tick() -> bool {
    crate::config::try_by_name("core:save_off_tick").is_none_or(|id| crate::config::get(id) > 0.5)
}

/// chiacraft (asyncsave, 12-08): `core:flush_off_lock`, on unless set off.
fn flush_off_lock() -> bool {
    crate::config::try_by_name("core:flush_off_lock").is_none_or(|id| crate::config::get(id) > 0.5)
}

/// What a server's threads take as theirs (chiacraft): its world's content and its own values of
/// the settings it decides, whatever the game in the same process plays meanwhile.
#[derive(Clone)]
pub struct Scope {
    pub content: &'static Content,
    configs: Arc<crate::config::ServerValues>,
    info: Option<Arc<ServerInfo>>,
}

/// What chiacraft's mods may ask of the server whose thread they run on (`bridge`): its players
/// and its world's key.
pub struct ServerInfo {
    pub shared: Arc<Shared>,
    pub world_key: Option<String>,
    pub identity: Option<Arc<crate::world_address::WorldIdentity>>,
    /// The world's folder (none for a world that isn't saved).
    pub dir: Option<std::path::PathBuf>,
    /// Which run of a server this is, counted from 1 in this game: a world opened again is a new
    /// run (sandboxed mods start over in each).
    pub run: u64,
}

static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

thread_local! {
    static INFO: std::cell::RefCell<Option<Arc<ServerInfo>>> = const { std::cell::RefCell::new(None) };
}

/// The server this thread is running, if it is a server's.
pub fn current_info() -> Option<Arc<ServerInfo>> {
    INFO.with(|i| i.borrow().clone())
}

impl Scope {
    /// The game's content and settings as they are now: what a world opened now plays with.
    pub fn now() -> Scope {
        Scope { content: content(), configs: crate::config::server_values(), info: None }
    }

    /// This thread's own scope, if it is a server's.
    fn current() -> Option<Scope> {
        Some(Scope { content: content(), configs: crate::config::thread_values()?, info: current_info() })
    }

    /// This thread is the server's from now on.
    fn enter(&self) {
        crate::content::for_thread(self.content);
        crate::config::for_thread(Some(self.configs.clone()));
        INFO.with(|i| *i.borrow_mut() = self.info.clone());
    }

    /// Runs `f` as the server's (its jobs on the pools the game shares).
    pub fn with<R>(&self, f: impl FnOnce() -> R) -> R {
        struct Restore(Option<Arc<ServerInfo>>);
        impl Drop for Restore {
            fn drop(&mut self) {
                INFO.with(|i| *i.borrow_mut() = self.0.take());
            }
        }
        let _restore = Restore(INFO.with(|i| std::mem::replace(&mut *i.borrow_mut(), self.info.clone())));
        crate::content::with(self.content, || crate::config::with(self.configs.clone(), f))
    }
}

pub fn spawn(cfg: ServerConfig, storage: Option<Storage>) -> ServerHandle {
    let (connect, incoming) = unbounded();
    let (stop, stop_rx) = unbounded::<()>();
    let (console, console_rx) = unbounded::<String>();
    let shared = Arc::new(Shared::default());
    let sh = shared.clone();
    let mut scope = Scope::now();
    scope.info = Some(Arc::new(ServerInfo {
        shared: shared.clone(),
        world_key: cfg.identity.as_ref().map(|i| i.key()),
        identity: cfg.identity.clone(),
        dir: storage.as_ref().map(|s| s.meta.dir.clone()),
        run: RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
    }));
    let world_content = scope.content;
    let configs = scope.configs.clone();
    let dir = storage.as_ref().map(|s| s.meta.dir.clone());
    let thread = std::thread::Builder::new()
        .name("server".into())
        .spawn(move || {
            // The server's parallel work (region ticks, entities) runs on a pool of its own whose
            // threads are the server's, as the server thread is.
            scope.enter();
            crate::diag::mark_server_thread();
            let pool_scope = scope.clone();
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(crate::workers())
                .thread_name(|i| format!("server {i}"))
                .start_handler(move |_| {
                    pool_scope.enter();
                    crate::diag::mark_server_thread();
                    crate::set_priority(crate::PRIORITY_ABOVE_NORMAL);
                })
                .build()
                .expect("server pool");
            pool.install(move || run(cfg, incoming, storage, sh, stop_rx, console_rx));
        })
        .expect("spawning server thread");
    ServerHandle { connect, console, shared, content: world_content, dir, configs, stop, thread: Some(thread) }
}

fn run(
    cfg: ServerConfig,
    incoming: Receiver<ServerConn>,
    storage: Option<Storage>,
    sh: Arc<Shared>,
    stop_rx: Receiver<()>,
    console_rx: Receiver<String>,
) {
    let mut server = Server::new(cfg, incoming, storage, sh);
    let mut next = Instant::now();
    loop {
        if stop_rx.try_recv().is_ok() {
            break;
        }
        while let Ok(line) = console_rx.try_recv() {
            server.console(&line);
        }
        if server.shared.save_now.swap(false, Ordering::Relaxed) {
            server.save_all(true);
        }
        if server.shared.paused.load(Ordering::Relaxed) {
            server.idle();
        } else {
            server.tick();
        }
        if server.sprint.is_some() {
            next = Instant::now();
            continue;
        }
        let step = Duration::from_secs_f64(1.0 / server.tick_rate.max(1) as f64);
        next += step;
        // The rest of the tick goes to loading instead of sleeping.
        server.load_until(next.checked_sub(Duration::from_millis(2)).unwrap_or(next));
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > step * 10 {
            // Far behind (debugger, huge load): skip instead of fast-forwarding.
            next = now;
        }
    }
    server.shutdown();
}

/// chiacraft: the moderation commands the world's owner may always use, cheats or not: bans and
/// who gets in (`server::admission`). Not `/op`, `/rule`, `/tick` or any game command.
pub(crate) const OWNER_MODERATION: &[&str] =
    &["ban", "tempban", "unban", "bans", "allow", "probation", "revoke", "achievementrule", "didrule", "banlist"];

impl Server {
    /// A line typed into a dedicated server. The answers go to the log, which is what it shows.
    fn console(&mut self, line: &str) {
        let mut words = line.split_whitespace();
        let command = words.next().unwrap_or("");
        let name = words.next().unwrap_or("");
        let find = |s: &Self| {
            s.players
                .iter()
                .position(|p| p.joined && p.identity.name == name)
        };
        match command {
            "" => {}
            "list" => {
                let names: Vec<&str> = self
                    .players
                    .iter()
                    .filter(|p| p.joined)
                    .map(|p| p.identity.name.as_str())
                    .collect();
                log::info!("{} online: {}", names.len(), names.join(", "));
            }
            "say" => {
                let text = line
                    .trim_start()
                    .strip_prefix("say")
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let msg = Msg::new("chat.message", vec![Arg::Text("Server".into()), Arg::Text(text)]);
                for p in &mut self.players {
                    p.conn
                        .send(ToClient::Show(crate::net::Shown::chat(msg.clone())));
                }
            }
            "op" | "deop" => match find(self) {
                Some(pi) => {
                    let level = if command == "deop" {
                        abi::permission::EVERYONE
                    } else {
                        words
                            .next()
                            .and_then(|l| l.parse().ok())
                            .unwrap_or(abi::permission::GAME_MASTER)
                            .min(abi::permission::OWNER)
                    };
                    self.set_permission(pi, level);
                    log::info!("{name} now has permission level {level}");
                }
                None => log::info!("{name:?} is not online"),
            },
            _ => log::info!("commands here: stop, list, say <text>, op <player> [level], deop <player>"),
        }
    }

    /// Where `/structure save` writes and `load` reads: `structures/` beside the saves.
    pub fn structures_dir(&self) -> Option<std::path::PathBuf> {
        let dir = self.storage.as_ref()?.lock().meta.dir.clone();
        Some(dir.parent()?.parent()?.join("structures"))
    }

    pub fn new(cfg: ServerConfig, incoming: Receiver<ServerConn>, storage: Option<Storage>, shared: Arc<Shared>) -> Server {
        SESSION.fetch_add(1, Ordering::Relaxed);
        let c = content();
        let next_id = Arc::new(AtomicU64::new(storage.as_ref().map_or(1, |s| s.meta.next_entity.max(1))));
        let identities = PlayerIdentities::default();
        let mut dims: Vec<DimSet> = (0..c.dims.len() as u32)
            .map(|i| DimSet::new(i, cfg.seed, next_id.clone(), identities.clone()))
            .collect();
        if let Some(s) = &storage {
            for (name, t) in &s.meta.times {
                if let Some(i) = c.game.catalog.find(ek::DIMENSION, name) {
                    dims[i as usize].set_time(*t);
                }
            }
            for (name, weather, until) in &s.meta.weather {
                if let (Some(&i), Some(&w)) = (c.game.catalog.ids(ek::DIMENSION).get(name), c.game.catalog.ids(ek::WEATHER).get(weather)) {
                    let d = &mut dims[i as usize];
                    d.set_weather(Some(w as u16), 0);
                    d.weather_until = *until;
                }
            }
            for (name, at, event, data) in &s.meta.timers {
                if let (Some(&i), Some(&e)) = (c.game.catalog.ids(ek::DIMENSION).get(name), c.game.event_names.get(event)) {
                    dims[i as usize]
                        .timers
                        .push((*at, e, data.as_slice().into()));
                }
            }
            for (name, o) in &s.meta.day_offsets {
                if let Some(i) = c.game.catalog.find(ek::DIMENSION, name) {
                    dims[i as usize].day_offset = *o;
                }
            }
            for (name, spec) in &s.meta.edits {
                let (Some(&i), Some(fill)) = (c.game.catalog.ids(ek::DIMENSION).get(name), area::AreaFill::parse(c, spec)) else {
                    continue;
                };
                Arc::make_mut(&mut dims[i as usize].edits).push(fill);
            }
        }
        let (gen_tx, gen_rx) = unbounded();
        crate::config::load_world(storage.as_ref().map_or(&[][..], |s| &s.meta.configs));
        let gate = admission::gate(&cfg, storage.as_ref().map(|s| s.meta.dir.clone()));
        let forced_specs = storage
            .as_ref()
            .map_or(Vec::new(), |s| s.meta.forced.clone());
        let mut server = Server {
            dims,
            players: Vec::new(),
            identities,
            tick: 0,
            gen_tx,
            gen_rx,
            gen_queue: Arc::default(),
            incoming,
            backlog: Default::default(),
            lod_sweeps: Vec::new(),
            save_thread: None,
            wanted: FxHashSet::default(),
            storage: storage.map(|s| Arc::new(Mutex::new(s))),
            shared,
            next_id,
            online: Vec::new(),
            player_list_text: std::fs::read(&cfg.player_list)
                .ok()
                .and_then(|bytes| match serde_json::from_slice(&bytes) {
                    Ok(text) => Some(text),
                    Err(e) => {
                        log::warn!("{}: {e}", cfg.player_list.display());
                        None
                    }
                })
                .unwrap_or_default(),
            cfg,
            tick_rate: TPS,
            frozen: false,
            steps: 0,
            sprint: None,
            load_seen: (0, 0),
            configs: crate::config::synced(),
            gate,
            did_checks: unbounded(),
            forced: vec![Default::default(); c.dims.len()],
        };
        server.read_forced(c, &forced_specs);
        server
    }

    /// Synced settings the host changed since the last tick, to everyone.
    fn send_configs(&mut self) {
        let now = crate::config::synced();
        if now == self.configs {
            return;
        }
        let changed: Vec<(u32, f64)> = now
            .iter()
            .filter(|v| !self.configs.contains(v))
            .copied()
            .collect();
        for p in &mut self.players {
            p.conn.send(ToClient::Configs(changed.clone()));
        }
        self.configs = now;
    }

    /// Paused single player: keep talking to the client but do not advance the world.
    fn idle(&mut self) {
        let c = content();
        self.accept();
        self.receive_generated(c, Instant::now() + Duration::from_millis(15));
        self.handle_messages(c);
        self.finish_joins(c);
        self.send_lod_changes();
        self.send_lod_sweep();
        self.apply_lod_reads();
        self.sync_players(c);
    }

    fn shutdown(&mut self) {
        // What the players did last (the `Leave` of who closed the game), and everyone's cursor
        // and crafting grid back in their inventory before it is saved.
        let c = content();
        self.handle_messages(c);
        let Server { players, dims, .. } = self;
        for p in players.iter_mut().filter(|p| p.joined) {
            if let (Some(m), Some(r)) = (p.menu.take(), dims[p.dim as usize].entity_region(p.entity)) {
                menu::close(m, r, c, p.entity);
            }
        }
        for p in &mut self.players {
            p.conn.send(ToClient::Disconnect("server closed".into()));
        }
        self.save_all(true);
    }

    fn accept(&mut self) {
        while let Ok(conn) = self.incoming.try_recv() {
            self.players.push(Player {
                title_times: None,
                skin: None,
                avatar: None,
                identity: Arc::default(),
                account: None,
                conn,
                dim: 0,
                entity: 0,
                sent: FxHashSet::default(),
                own: FxHashSet::default(),
                pace: None,
                fast: false,
                slow_ticks: 0,
                provisional: FxHashSet::default(),
                announced: FxHashSet::default(),
                announced_view: None,
                headers_wait: FxHashSet::default(),
                to_send_far: Vec::new(),
                far_async: load::FarAsync::default(),
                known: FxHashSet::default(),
                known_blocks: FxHashMap::default(),
                joined: false,
                arrival: None,
                sent_rate: 0,
                glow_sent: false,
                sent_cracks: Vec::new(),
                menu: None,
                controller_edit: None,
                window: 0,
                menu_request: 0,
                last_place: (None, DVec3::ZERO),
                deaths: 0,

                first_sync: true,
                gen_done: None,
                unsent: FxHashSet::default(),
                sync_range: None,
                vis: None,
                teleported: None,
                landing: None,
                gizmos: Vec::new(),
                view_radius: self.cfg.view_radius,
                played: 0,
                since: None,
                lifted: false,
                told: None,
                did: None,
                did_days: None,
                did_unchecked: false,
                did_proof: String::new(),
                did_recheck: None,
                did_note: None,
                waiting: None,
                did_pending: false,
                proofs_pending: false,
                achievements: Vec::new(),
            });
        }
    }

    pub fn tick(&mut self) {
        let start = Instant::now();
        let c = content();
        let mut phase = Instant::now();
        let mut lap = |i: usize, shared: &Shared| {
            let now = Instant::now();
            shared.phase_us[i].store((now - phase).as_micros() as u64, Ordering::Relaxed);
            phase = now;
        };
        self.accept();
        self.receive_generated(c, start + Duration::from_millis(15));
        lap(0, &self.shared);
        self.handle_messages(c);
        let players: Vec<(u64, String)> = self
            .players
            .iter()
            .map(|p| (p.entity, p.identity.key.clone()))
            .collect();
        if *self.shared.players.read() != players {
            *self.shared.players.write() = players;
        }
        self.send_configs();
        if self.tick % 20 == 0 {
            self.send_lod_changes();
        }
        self.send_lod_sweep();
        self.apply_lod_reads();
        lap(1, &self.shared);

        // Every region of every dimension is independent: tick them all in parallel. A frozen
        // world only runs the ticks it is stepped.
        let runs = !self.frozen || self.steps > 0 || self.sprint.is_some();
        // Hands go on while frozen for players, who still act.
        for r in self.dims.iter_mut().flat_map(|d| &mut d.regions) {
            r.finish_uses(0, c, !runs);
            r.mine(c, !runs);
        }
        self.steps -= (self.frozen && self.steps > 0) as u32;
        for d in self.dims.iter_mut().filter(|_| runs) {
            let mut groups: Vec<String> = self
                .players
                .iter()
                .filter(|p| p.dim == d.id)
                .flat_map(|p| p.gizmos.iter().cloned())
                .collect();
            groups.sort();
            groups.dedup();
            let groups: Arc<[String]> = groups.into();
            let t = d.time;
            for r in &mut d.regions {
                r.time = t;
                r.gizmo_groups = groups.clone();
            }
            d.time += 1;
            d.run_day_clock();
            d.tick_timers(c);
            d.tick_weather(c, t);
        }
        if runs {
            let tick_rate = self.tick_rate;
            let spawning = !c.game.spawns.is_empty() && crate::config::get(c.game.mob_spawning) != 0.0;
            let cap = crate::config::get(c.game.mob_spawn_limit) as u64;
            let budget = (spawning && cap != 0 && self.dims.iter().any(|d| d.time.is_multiple_of(40))).then(|| {
                let count = self
                    .dims
                    .iter()
                    .flat_map(|d| &d.regions)
                    .flat_map(|r| &r.entities.list)
                    .filter(|e| !e.player && e.is_body() && e.alive() && !c.game.entities[e.kind as usize].category_name.is_empty())
                    .count() as u64;
                AtomicU64::new(cap.saturating_sub(count))
            });
            let players: Vec<_> = self
                .dims
                .iter()
                .map(|d| {
                    (spawning && d.time.is_multiple_of(40) && c.dims[d.id as usize].editable).then(|| {
                        spawn::Players::new(
                            d.regions
                                .iter()
                                .flat_map(|r| &r.entities.list)
                                .filter(|e| e.player && !e.removed && e.alive())
                                .map(|e| e.pos),
                        )
                    })
                })
                .collect();
            self.dims
                .par_iter_mut()
                .zip(players.par_iter())
                .flat_map(|(d, players)| d.regions.par_iter_mut().map(move |r| (r, players.as_ref())))
                .for_each(|(r, players)| r.tick(c, tick_rate, players, budget.as_ref()));
            self.tick_lightning(c);
        }
        lap(2, &self.shared);
        if let Some((left, all, start)) = &mut self.sprint {
            *left -= 1;
            if *left == 0 {
                let note = Msg::new("command.tick.sprinted", vec![Arg::Int(*all as i64), Arg::Int(start.elapsed().as_millis() as i64)]);
                for p in &mut self.players {
                    p.conn
                        .send(ToClient::Show(crate::net::Shown::chat(note.clone())));
                }
                self.sprint = None;
            }
        }

        self.dim_events(c);
        for pi in 0..self.players.len() {
            let Server { players, dims, .. } = self;
            let p = &mut players[pi];
            let Some(r) = dims[p.dim as usize].entity_region(p.entity) else { continue };
            if p.menu
                .as_ref()
                .is_some_and(|m| menu::out_of_reach(m, r, p.entity))
            {
                if let Some(m) = p.menu.take() {
                    menu::close(m, r, c, p.entity);
                    p.conn.send(ToClient::CloseMenu(p.window));
                }
            }
            if let Some(m) = &mut p.menu {
                menu::tick(m, r, c, p.entity);
            }
        }
        self.finish_joins(c);
        self.mark_light_stale();
        self.request_generation(c);
        lap(3, &self.shared);
        self.sync_players(c);
        lap(4, &self.shared);
        if self.tick % 20 == 0 || self.online.len() != self.players.iter().filter(|p| p.joined).count() {
            let online: Vec<_> = self
                .players
                .iter()
                .enumerate()
                .filter(|(_, p)| p.joined)
                .map(|(i, p)| {
                    let display = self
                        .player_list_text
                        .get(&p.identity.key)
                        .or_else(|| self.player_list_text.get(&p.identity.name))
                        .or_else(|| self.player_list_text.get("*"))
                        .map(|s| s.replace("{name}", &crate::ui::text::escape(&p.identity.name)));
                    crate::net::PlayerListEntry {
                        entity: p.entity,
                        name: p.identity.name.clone(),
                        operator: self.permission_of(i) > abi::permission::EVERYONE,
                        ping_ms: p.conn.ping_ms(),
                        display,
                    }
                })
                .collect();
            if online != self.online {
                for p in self.players.iter_mut().filter(|p| p.joined) {
                    p.conn.send(ToClient::Players(online.clone()));
                }
                self.online = online;
            }
        }
        if self.tick % 10 == 0 {
            for d in &mut self.dims {
                if d.dirty || self.tick % 100 == 0 {
                    d.regionize(c);
                }
            }
            let n: usize = self.dims.iter().map(|d| d.regions.len()).sum();
            self.shared.regions.store(n as u64, Ordering::Relaxed);
            let regions = || self.dims.iter().flat_map(|d| d.regions.iter());
            self.shared
                .cubes
                .store(regions().map(|r| r.space.cubes.len() as u64).sum(), Ordering::Relaxed);
            self.shared.entities.store(
                regions()
                    .map(|r| r.entities.list.iter().filter(|e| !e.removed).count() as u64)
                    .sum(),
                Ordering::Relaxed,
            );
        }
        if self.tick % TPS as u64 == 0 && crate::log::on(crate::log::Channel::Load, log::Level::Debug) {
            self.report_load();
        }
        self.tick += 1;
        if self.tick % AUTOSAVE_TICKS == 0 {
            self.save_all(false);
        }
        // Bans or followed ban lists changed on disk (an edit, a fetched list): whoever is
        // banned now leaves (chiacraft, `admission`).
        if self.tick % (TPS as u64 * 5) == 0 && self.gate.take_changed() {
            self.send_banned_away(c);
        }
        self.did_answers(c);
        self.sign_achievements();
        if self.tick % (TPS as u64 * 60) == 0 {
            self.anchor_achievements();
        }
        lap(5, &self.shared);
        let us = start.elapsed().as_micros() as u64;
        self.shared.tick_us.store(us, Ordering::Relaxed);
        self.shared.tick_max_us.fetch_max(us, Ordering::Relaxed);
        // chiacraft (far-send probe, 12-08): ticks' time over the second, for `server tick:` (`report_load`).
        load::TICK_US[0].fetch_add(us, Ordering::Relaxed);
        load::TICK_US[1].fetch_max(us, Ordering::Relaxed);
        load::TICK_US[2].fetch_add(1, Ordering::Relaxed);
        if self.shared.stats.load(Ordering::Relaxed) {
            let phases = std::array::from_fn(|i| self.shared.phase_us[i].load(Ordering::Relaxed) as u32);
            self.shared.tick_samples.lock().push((us as u32, phases));
        }
    }

    /// Whatever a player's or mod's action changed takes effect at once, wherever it reached:
    /// neighbor updates, events to their handlers, what regions report to players.
    fn settle(&mut self, c: &'static Content) {
        for d in &mut self.dims {
            for r in &mut d.regions {
                r.settle_actions(c);
            }
        }
        self.dim_events(c);
    }

    fn dim_events(&mut self, c: &'static Content) {
        let mut events = Vec::new();
        for d in &mut self.dims {
            for r in &mut d.regions {
                events.append(&mut r.events);
            }
        }
        if events.is_empty() {
            return;
        }
        // Particles and sounds of the whole tick go out as one message of each per player.
        let mut bursts: Vec<Vec<abi::ParticleBurst>> = vec![Vec::new(); self.players.len()];
        let mut sounds: Vec<Vec<(u32, Option<DVec3>, f32, f32)>> = vec![Vec::new(); self.players.len()];
        for ev in events {
            match ev {
                DimEvent::Show { dim, who, shown } => {
                    for pi in self.reached(dim, who, |_| true) {
                        self.players[pi].conn.send(ToClient::Show(shown.clone()));
                    }
                }
                DimEvent::PlayAction { id, name, looping } => {
                    for p in self
                        .players
                        .iter_mut()
                        .filter(|p| p.joined && (p.known.contains(&id) || p.entity == id))
                    {
                        p.conn
                            .send(ToClient::PlayAction(vec![(id, name.clone(), looping)]));
                    }
                }
                DimEvent::Sound { dim, who, sound, pos: at, volume, pitch } => {
                    let range = c
                        .game
                        .sounds
                        .get(sound as usize)
                        .map_or(16.0, |d| d.range * volume.max(1.0)) as f64;
                    let heard = |pos: DVec3| at.is_none_or(|at| (pos - at).length_squared() < range * range);
                    for pi in self.reached(dim, who, heard) {
                        sounds[pi].push((sound, at, volume, pitch));
                    }
                }
                DimEvent::Particles { dim, who, burst } => {
                    let at = crate::world::dvec(burst.pos);
                    for pi in self.reached(dim, who, |pos| (pos - at).length_squared() < PARTICLE_RANGE * PARTICLE_RANGE) {
                        bursts[pi].push(burst);
                    }
                }
                DimEvent::OpenMenu { player, menu, on, block } => {
                    if let Some(pi) = self.players.iter().position(|p| p.entity == player) {
                        self.open_menu(c, pi, menu, on, block);
                    }
                }
                DimEvent::Died { entity, cause, killer, name } => {
                    let Server { players, dims, .. } = self;
                    let mut name = name;
                    if let Some(p) = players.iter_mut().find(|p| p.entity == entity) {
                        // The menu first: what is on the cursor and in the crafting grid goes
                        // back to the inventory, and falls with the rest.
                        if let Some(r) = dims[p.dim as usize].entity_region(entity) {
                            if let Some(m) = p.menu.take() {
                                menu::close(m, r, c, entity);
                                p.conn.send(ToClient::CloseMenu(p.window));
                            }
                            r.entities.comps.remove(&(entity, c.game.fields.trash));
                            if crate::config::get(c.game.keep_inventory) == 0.0 {
                                r.drop_inventory(0, c, entity);
                            }
                        }
                        p.deaths += 1;
                        p.conn.send(ToClient::Died);
                        log::info!("{} died", p.identity.name);
                        name = Some(p.identity.name.clone());
                    }
                    if let Some(name) = name {
                        let line = death_message(c, cause, killer, name);
                        for q in players.iter_mut().filter(|q| q.joined) {
                            q.conn
                                .send(ToClient::Show(crate::net::Shown::chat(line.clone())));
                        }
                    }
                }
                DimEvent::SetPermission { player, level } => {
                    if let Some(pi) = self
                        .players
                        .iter()
                        .position(|p| p.joined && p.entity == player)
                    {
                        self.set_permission(pi, level);
                    }
                }
                DimEvent::SetAir { dim, air, heading } => self.dims[dim as usize].set_air(air, heading),
                DimEvent::SetSkyEvent { dim, kind, strength } => self.dims[dim as usize].set_sky_event(kind, strength),
                DimEvent::SkyLanding { dim, pos, seconds } => self.dims[dim as usize].landings.push((pos, seconds)),
                DimEvent::SetTints { dim, tints } => self.dims[dim as usize].set_tints(tints),
                DimEvent::SetRain { dim, biomes, weather } => {
                    // Only where weather comes at all.
                    if c.dims[dim as usize].has_weather() {
                        self.dims[dim as usize].set_rain(biomes, weather)
                    }
                }
                DimEvent::SetWeather { dim, weather, ticks } => self.dims[dim as usize].set_weather(Some(weather), ticks as u64),

                // What the entity's own client hears of its uses: everyone else sees the swing.
                DimEvent::Using { entity, using } => {
                    if let Some(p) = self.players.iter_mut().find(|p| p.entity == entity) {
                        p.conn.send(ToClient::Using(using));
                    }
                }
                DimEvent::Used { entity, off } => {
                    if let Some(p) = self.players.iter_mut().find(|p| p.entity == entity) {
                        p.conn
                            .send(ToClient::Swing { used_item: true, off_hand: off });
                    }
                }
                DimEvent::EntitySwing { id, off } => {
                    for p in self
                        .players
                        .iter_mut()
                        .filter(|p| p.joined && p.entity != id && p.known.contains(&id))
                    {
                        p.conn.send(ToClient::EntitySwing { id, off });
                    }
                }
                DimEvent::GrabReleased(player) => {
                    if let Some(pi) = self.player_index(player) {
                        self.players[pi].conn.send(ToClient::BodyGrab(None));
                    }
                }
                DimEvent::Controller { player, controller, face, data } => {
                    if let Some(pi) = self.player_index(player) {
                        self.players[pi].controller_edit = Some(controller);
                        self.players[pi]
                            .conn
                            .send(ToClient::ControllerEdit { controller, face, data });
                    }
                }
                DimEvent::HelmProfile { player, mount, controller, data } => {
                    if let Some(pi) = self.player_index(player) {
                        self.players[pi]
                            .conn
                            .send(ToClient::HelmProfile { mount, controller, data });
                    }
                }
                DimEvent::ForceLoad { dim, key, min, max, mode, ticks } => self.force_load(dim, key, min, max, mode, ticks),
                DimEvent::Camera { player, mode, locked, transition, easing } => {
                    if let Some(p) = self
                        .players
                        .iter_mut()
                        .find(|p| p.joined && p.entity == player)
                    {
                        p.conn
                            .send(ToClient::Camera { mode, locked, transition, easing });
                    }
                }
                DimEvent::StopSprint { player } => {
                    if let Some(p) = self
                        .players
                        .iter_mut()
                        .find(|p| p.joined && p.entity == player)
                    {
                        p.conn.send(ToClient::StopSprint);
                    }
                }
                DimEvent::Packet { dim, who, channel, data } => {
                    for pi in self.reached(dim, who, |_| true) {
                        self.players[pi]
                            .conn
                            .send(ToClient::Packet { channel, data: data.clone() });
                    }
                }
                DimEvent::Teleport { from, id, dim, pos } => {
                    let to = if dim == u32::MAX { from } else { dim };
                    if (to as usize) < self.dims.len() && pos.is_finite() {
                        self.teleport(c, from, id, to, pos);
                    }
                }
                DimEvent::SetTime { dim, time } => self.dims[dim as usize].set_day_time(time),
                DimEvent::SetDayRate { dim, rate } => self.dims[dim as usize].set_day_rate(rate),
                DimEvent::SkipTicks { dim, ticks } => {
                    let d = &mut self.dims[dim as usize];
                    d.set_time(d.time.saturating_add(ticks));
                }
                DimEvent::AreaFill { dim, fill } => self.area_fill(c, dim, fill),
                DimEvent::SetMode { player, mode } => {
                    if let Some(pi) = self.player_index(player) {
                        self.set_mode(pi, mode);
                    }
                }
            }
        }
        for ((p, list), sounds) in self.players.iter_mut().zip(bursts).zip(sounds) {
            if !list.is_empty() {
                p.conn.send(ToClient::Particles(list));
            }
            if !sounds.is_empty() {
                p.conn.send(ToClient::Sounds(sounds));
            }
        }
    }

    fn open_menu(&mut self, c: &'static Content, pi: usize, kind: u32, on: Option<holder::Inv>, block: u32) {
        if kind as usize >= c.game.menus.len() {
            return;
        }
        // Probation (chiacraft): no containers a block keeps (a chest, a furnace) yet.
        // A placed block's own data (`BlockData`): its inventory is the block's.
        let on_block = block != 0 || matches!(on.map(|inv| inv.at), Some(holder::At::Block(_)));
        if on_block && !self.may(pi, admission::Act::Containers) {
            return;
        }
        let Server { players, dims, .. } = self;
        let p = &mut players[pi];
        let Some(r) = dims[p.dim as usize].entity_region(p.entity) else { return };
        if let Some(m) = p.menu.take() {
            menu::close(m, r, c, p.entity);
        }
        p.window += 1;
        let mut m = menu::open(r, c, p.entity, kind, on);
        m.on_block = block != 0;
        let owner = m.owner();
        // The title: the owner's own name (the held stack's), else the block it stands on.
        let name = match on.map(|inv| inv.at) {
            Some(holder::At::Stack { entity, slot }) => {
                crate::stack::name(&holder::get(r, c, holder::Inv::own(holder::At::Entity(entity)), slot)).unwrap_or_default()
            }
            _ => {
                let sign = c
                    .components
                    .id(abi::comp::SIGN_TEXT)
                    .and_then(|comp| r.entities.comps.get(&(owner, comp)));
                sign.or_else(|| r.entities.comps.get(&(owner, c.game.name_comp)))
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default()
            }
        };
        let block = if block != 0 { block } else { r.block_part(owner, c).map_or(0, |(_, part)| part.state) };
        p.conn.send(ToClient::OpenMenu {
            kind,
            window: p.window,
            slots: m.slots.len() as u32,
            owner,
            block,
            name,
            prediction_limits: m.prediction_limits(p.entity),
            request: p.menu_request,
        });
        p.menu = Some(m);
    }

    /// Every column of `dim` distant terrain shows other than the terrain says, to player `pi`.
    pub(super) fn send_lod_columns(&mut self, pi: usize, dim: u32) {
        if let Some(s) = &self.storage {
            let p = &self.players[pi];
            let d = &self.dims[p.dim as usize];
            let pos = p
                .arrival
                .as_ref()
                .map_or_else(|| d.entity(p.entity).map_or(DVec3::ZERO, |e| e.pos), |a| a.data.entity.pos);
            let t = std::time::Instant::now();
            let regions = storage_lock::lock(s, storage_lock::Site::Join).lod_columns(dim, near_chunk(pos));
            let (n_regions, n_cols) = (regions.len(), regions.iter().map(Vec::len).sum::<usize>());
            let read = t.elapsed();
            for m in lod_region_messages(dim, regions) {
                self.players[pi].conn.send(m);
            }
            let far = s.lock().far[dim as usize].clone();
            self.players[pi].conn.send(lod_far(dim, far));
            // chiacraft (join-speed): what a join's saved far columns cost the server.
            crate::chiacraft::join_timeline::mark(format_args!(
                "server: saved far columns sent: {n_cols} in {n_regions} regions (read {:.3} s, sent {:.3} s)",
                read.as_secs_f64(),
                (t.elapsed() - read).as_secs_f64()
            ));
        }
    }

    /// Columns whose distant top changed as cubes were saved, to the players in their dimension.
    fn send_lod_changes(&mut self) {
        // chiacraft: every 5 s, the saved far runs near the players kept in memory, the rest let go.
        let keep: Option<Vec<(u32, glam::IVec2, i32)>> = self.tick.is_multiple_of(TPS as u64 * 5).then(|| {
            self.players
                .iter()
                .filter(|p| p.streams_world())
                .map(|p| {
                    let dim = &self.dims[p.dim as usize];
                    let pos = p
                        .arrival
                        .as_ref()
                        .map_or_else(|| dim.entity(p.entity).map_or(DVec3::ZERO, |e| e.pos), |a| a.data.entity.pos);
                    let chunk: IVec3 = pos.floor().as_ivec3() >> 4;
                    (p.dim, glam::IVec2::new(chunk.x, chunk.z), p.view_radius)
                })
                .collect()
        });
        let Some(storage) = self.storage.clone() else { return };
        let Some(mut s) = storage_lock::try_lock(&storage, storage_lock::Site::LodTick) else { return };
        if let Some(keep) = keep {
            for dim in 0..s.lod.len() as u32 {
                let centers: Vec<(glam::IVec2, i32)> = keep
                    .iter()
                    .filter(|k| k.0 == dim)
                    .map(|k| (k.1, k.2))
                    .collect();
                s.lod_keep(dim, &centers);
            }
        }
        let c = content();
        let seed = self.cfg.seed;
        let changed: Vec<_> = s
            .lod
            .iter_mut()
            .enumerate()
            .map(|(dim, tops)| {
                let dim = dim as u32;
                tops.finish_checks(c, dim, seed);
                // chiacraft (lodspikes): the cubes saved during a rebuild, once their regions are in.
                tops.refresh_later_some(c, dim, seed);
                let all = tops.finish_rebuild(c, dim, seed);
                // chiacraft (lodstale, 12-06): the regions a rebuild wrote, before the changes.
                let swaps = tops.take_swaps();
                // A whole list is sent below in parts, straight from the columns.
                let cols = if all { Vec::new() } else { tops.take_changed() };
                (dim, all, cols, swaps)
            })
            .filter(|(_, all, cols, swaps)| *all || !cols.is_empty() || !swaps.is_empty())
            .collect();
        for (dim, all, cols, swaps) in changed {
            // chiacraft (lodstale): each a later part of the whole list the players were sent from
            // the old index (`DimTops::stale_by_region`): swapped in place, nothing cleared first.
            for (_, part) in swaps {
                let m = ToClient::LodColumns { dim, all: false, part: true, cols: part };
                for p in self
                    .players
                    .iter_mut()
                    .filter(|p| p.streams_world() && p.dim == dim)
                {
                    p.conn.send(m.clone());
                }
            }
            if !all && cols.is_empty() {
                continue;
            }
            if all {
                // chiacraft (lod-ab, 11-28): the whole list in parts, each sent as it is copied.
                // Copied whole first, the 411,610-chunk import's 105 million columns asked for one
                // 7.6 GB block and the game died (g3c).
                // chiacraft (join-speed, 12-03): a region a part, nearest the players' first one
                // first (`DimTops::regions_near`), so a part fills whole blocks of the client's
                // store instead of touching all of them.
                // chiacraft (lodstall, 12-05): a few regions a tick (`send_lod_sweep`). All in this
                // tick, the server thread built and sent an import's 92 million columns for
                // minutes (laptop lfi_c3: no chat, /tp or saves from 800 s to past 1000 s).
                let near = self
                    .players
                    .iter()
                    .find(|p| p.streams_world() && p.dim == dim)
                    .map_or(glam::IVec2::ZERO, |p| {
                        let d = &self.dims[p.dim as usize];
                        let pos = d.entity(p.entity).map_or(DVec3::ZERO, |e| e.pos);
                        glam::IVec2::new(pos.x.floor() as i32, pos.z.floor() as i32)
                    });
                let tops = &s.lod[dim as usize];
                let mut regions = tops.regions_near(near);
                // chiacraft (lodstall): a rebuild hands over only the regions near the players;
                // the others come from their files, read off the server thread.
                let from_files: Vec<glam::IVec2> = regions
                    .iter()
                    .copied()
                    .filter(|&r| tops.on_file_only(r))
                    .collect();
                let since = tops.index_reads();
                let files = (!from_files.is_empty()).then(|| tops.index_reader(from_files));
                regions.reverse();
                // chiacraft (import-hold, 12-08): the regions on their way, for the clients' hold.
                let m = ToClient::LodRegions { dim, pending: regions.iter().map(|r| (r.x, r.y)).collect(), done: Vec::new() };
                for p in self
                    .players
                    .iter_mut()
                    .filter(|p| p.streams_world() && p.dim == dim)
                {
                    p.conn.send(m.clone());
                }
                self.lod_sweeps.retain(|w| w.dim != dim);
                let (at, total) = (near.div_euclid(glam::IVec2::splat(lod_tops::REGION_BLOCKS)), regions.len());
                self.lod_sweeps.push(LodSweep {
                    dim,
                    regions,
                    first: true,
                    files,
                    ready: FxHashMap::default(),
                    since,
                    start: Instant::now(),
                    at,
                    total,
                    sent: 0,
                    wait_from: None,
                });
                log::info!(
                    "saved far columns of dimension {dim}: the whole list to send, {} regions",
                    self.lod_sweeps.last().map_or(0, |w| w.regions.len())
                );
                continue;
            }
            let cols = lod_columns(cols.iter());
            for p in self
                .players
                .iter_mut()
                .filter(|p| p.streams_world() && p.dim == dim)
            {
                p.conn
                    .send(ToClient::LodColumns { dim, all, part: false, cols: cols.clone() });
            }
        }
        drop(s);
    }

    /// chiacraft (lodstall, 12-05): the whole lists of saved far columns on their way
    /// (`lod_sweeps`), regions for `LOD_SWEEP_BUDGET` a tick, each part sent as it is built. The
    /// storage is only tried: a save holding it puts the sweep off a tick. Columns that change
    /// meanwhile go out as changes (`send_lod_changes`); their region, if still to come, carries
    /// them as they are then.
    fn send_lod_sweep(&mut self) {
        if self.lod_sweeps.is_empty() {
            return;
        }
        let Some(storage) = self.storage.clone() else {
            self.lod_sweeps.clear();
            return;
        };
        let Some(s) = storage.try_lock() else { return };
        let t = Instant::now();
        let mut sweeps = std::mem::take(&mut self.lod_sweeps);
        // chiacraft (import-hold): regions sent with no columns, said once a tick.
        let mut empty: Vec<(u32, (i32, i32))> = Vec::new();
        for w in &mut sweeps {
            let Some(tops) = s.lod.get(w.dim as usize) else {
                w.regions.clear();
                continue;
            };
            if w.first && w.regions.is_empty() {
                self.send_lod_part(w.dim, true, Vec::new());
                w.first = false;
            }
            while let Some(&r) = w.regions.last() {
                let from_file = tops.on_file_only(r) && !tops.read_since(r, w.since);
                let part = if from_file {
                    // Read on the reader's thread: wait for it (a later tick) if it isn't there yet.
                    let mut got = w.ready.remove(&r);
                    let mut gone = false;
                    while got.is_none() {
                        match w.files.as_ref().map(|rx| rx.try_recv()) {
                            Some(Ok((k, cols))) if k == r => got = Some(cols),
                            Some(Ok((k, cols))) => {
                                w.ready.insert(k, cols);
                            }
                            Some(Err(crossbeam_channel::TryRecvError::Empty)) => break,
                            _ => {
                                gone = true;
                                break;
                            }
                        }
                    }
                    match got {
                        Some(Some(cols)) => cols,
                        Some(None) => {
                            log::error!("saved LOD index region {r} could not be read; its far columns are not sent");
                            Vec::new()
                        }
                        None if gone => tops.region_part(r),
                        None => {
                            w.wait_from.get_or_insert_with(Instant::now);
                            break;
                        }
                    }
                } else {
                    w.ready.remove(&r);
                    tops.region_part(r)
                };
                w.regions.pop();
                // chiacraft (region-landing, 12-12): each region as it goes, to place a near region's late
                // landing (tfECDe1: ring-1 regions, sent 2nd and 3rd, in at the client ~3.5-4 s): its rank,
                // ring round the player, time since the sweep began and waited for its file.
                let waited = w.wait_from.take().map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
                w.sent += 1;
                let d = r - w.at;
                log::debug!(
                    target: "load",
                    "lod sweep region {} {}: rank {} of {}, ring {}, +{:.0} ms, {} columns, {}, waited {waited:.0} ms for its file",
                    r.x,
                    r.y,
                    w.sent,
                    w.total,
                    d.x.abs().max(d.y.abs()),
                    w.start.elapsed().as_secs_f64() * 1000.0,
                    part.len(),
                    if from_file { "read on the reader thread" } else { "from memory" }
                );
                if part.is_empty() {
                    empty.push((w.dim, (r.x, r.y)));
                }
                if !part.is_empty() || w.first {
                    self.send_lod_part(w.dim, w.first, part);
                    w.first = false;
                }
                if t.elapsed() >= LOD_SWEEP_BUDGET {
                    break;
                }
            }
            if w.regions.is_empty() {
                log::info!("saved far columns of dimension {}: the whole list sent", w.dim);
            }
            if t.elapsed() >= LOD_SWEEP_BUDGET {
                break;
            }
        }
        sweeps.retain(|w| !w.regions.is_empty() || w.first);
        self.lod_sweeps = sweeps;
        empty.sort_unstable();
        for chunk in empty.chunk_by(|a, b| a.0 == b.0) {
            let dim = chunk[0].0;
            let m = ToClient::LodRegions { dim, pending: Vec::new(), done: chunk.iter().map(|e| e.1).collect() };
            for p in self
                .players
                .iter_mut()
                .filter(|p| p.streams_world() && p.dim == dim)
            {
                p.conn.send(m.clone());
            }
        }
    }

    /// chiacraft (lodstall, 12-05): the saved far regions near the players that `keep_near`'s
    /// thread read, put in memory a few a tick (`DimTops::apply_near_reads`); the storage only
    /// tried, as the sweep's.
    fn apply_lod_reads(&mut self) {
        let Some(storage) = self.storage.clone() else { return };
        // chiacraft (lodspikes): timed as its own site (`near put`), so the lock log shows its holds.
        let Some(mut s) = storage_lock::try_lock(&storage, storage_lock::Site::NearPut) else { return };
        for tops in s.lod.iter_mut() {
            tops.apply_near_reads(LOD_SWEEP_BUDGET / 2);
        }
    }

    /// One part of a dimension's whole list of saved far columns (`send_lod_changes`), to the
    /// players there: the first replaces what they have, the others add to it.
    fn send_lod_part(&mut self, dim: u32, first: bool, cols: Vec<lod_tops::LodColumn>) {
        for p in self
            .players
            .iter_mut()
            .filter(|p| p.streams_world() && p.dim == dim)
        {
            p.conn
                .send(ToClient::LodColumns { dim, all: first, part: !first, cols: cols.clone() });
        }
    }

    fn save_all(&mut self, players: bool) {
        // chiacraft (asyncsave, 12-08, `core:save_off_tick`): an autosave gathers what it saves on
        // the tick (the cubes' bytes, the world's values, the players' files) and writes it on a
        // thread of its own, as Minecraft's IO worker and Paper's region file IO thread do. Written
        // here, every 30 s the tick stopped 70-370 ms (lodall ahd: `saved 6 cubes in 211 ms`), most of
        // it the far files' flush under the storage lock (`saves::flush_shared`). One at a time: an
        // autosave due while the last still writes is skipped; any other save waits for it first.
        let off_tick = !players && save_off_tick();
        if off_tick && self.save_thread.as_ref().is_some_and(|h| !h.is_finished()) {
            log::debug!(target: "load", "autosave skipped: the last one is still writing");
            return;
        }
        if let Some(h) = self.save_thread.take() {
            let _ = h.join();
        }
        for r in self.dims.iter_mut().flat_map(|d| d.regions.iter_mut()) {
            r.finish_moving(crate::content::content());
        }
        let Some(storage) = self.storage.clone() else { return };
        let c = content();
        let t = Instant::now();
        // chiacraft (joinwelcome, 12-05): the cubes are gathered first and saved at once without
        // holding the storage (`saves::save_shared`); held for all of them, every load waited.
        let mut jobs: Vec<(u32, IVec3, Arc<crate::world::cube::Cube>, crate::server::lod_tops::Around, Vec<u8>)> = Vec::new();
        let mut n = 0;
        for d in &mut self.dims {
            for r in &mut d.regions {
                // Cubes where something happened, and the ones entities are in (they move and
                // spawn in untouched cubes too).
                let mut cubes: Vec<IVec3> = std::mem::take(&mut r.space.modified).into_iter().collect();
                cubes.extend(r.on_disk.iter().copied());
                let mut roots: FxHashMap<IVec3, Vec<u64>> = FxHashMap::default();
                for e in r.entities.list.iter().filter(|e| e.saved_with_cube()) {
                    roots
                        .entry(cube_of(e.pos.floor().as_ivec3()))
                        .or_default()
                        .push(e.id);
                }
                for (&cube, ids) in &r.entities.blocks_in_cube {
                    roots.entry(cube).or_default().extend(ids);
                }
                cubes.extend(roots.keys().copied());
                cubes.sort_unstable_by_key(|p| (p.x, p.y, p.z));
                cubes.dedup();
                let children = r.entities.structure_children();
                let mut components: FxHashMap<u64, Vec<_>> = FxHashMap::default();
                for (&(id, kind), bytes) in &r.entities.comps {
                    components
                        .entry(id)
                        .or_default()
                        .push((kind, bytes.as_ref()));
                }
                for pos in cubes {
                    if let Some(cube) = r.space.cubes.get(&pos) {
                        let ids = roots.get(&pos).map_or(&[][..], Vec::as_slice);
                        let tree = entity::Entities::indexed_structure_tree(ids, &children);
                        let mut bytes = serialize_indexed(c, r, &tree, |id| components.get(&id).cloned().unwrap_or_default());
                        let ticks = r.timers_in(pos);
                        persist::append_timers(&mut bytes, c, &ticks);
                        jobs.push((r.id, pos, cube.clone(), r.around(pos, |_| None), bytes));
                        if !ids.is_empty() || !ticks.is_empty() {
                            r.on_disk.insert(pos);
                        } else {
                            r.on_disk.remove(&pos);
                        }
                        n += 1;
                    }
                }
            }
        }
        let times: Vec<(String, u64)> = self
            .dims
            .iter()
            .map(|d| (c.dims[d.id as usize].name.clone(), d.time))
            .collect();
        let day_offsets: Vec<(String, i64)> = self
            .dims
            .iter()
            .filter(|d| d.day_offset != 0)
            .map(|d| (c.dims[d.id as usize].name.clone(), d.day_offset))
            .collect();
        let weather: Vec<(String, String, u64)> = self
            .dims
            .iter()
            .filter_map(|d| {
                // A preview is transient. Saving only its weather id would
                // restore uniform thunder across the world.
                if d.preview_front.is_some() {
                    return None;
                }
                let id = d.weather?;
                Some((c.dims[d.id as usize].name.clone(), c.game.weathers[id as usize].name.clone(), d.weather_until))
            })
            .collect();
        let timers: Vec<(String, u64, String, Vec<u8>)> = self
            .dims
            .iter()
            .flat_map(|d| {
                d.timers
                    .iter()
                    .chain(d.regions.iter().flat_map(|r| &r.dim_timers))
                    .map(|(at, e, data)| (c.dims[d.id as usize].name.clone(), *at, c.game.events[*e as usize].name.clone(), data.to_vec()))
            })
            .collect();
        let edits: Vec<(String, String)> = self
            .dims
            .iter()
            .flat_map(|d| {
                d.edits
                    .iter()
                    .map(|e| (c.dims[d.id as usize].name.clone(), e.spec(c)))
            })
            .collect();
        let configs = crate::config::world_values();
        let forced = self.forced_specs(c);
        let next_entity = self.next_id.load(Ordering::Relaxed);
        let player_files: Vec<_> = self
            .players
            .iter()
            .filter(|p| p.joined || players)
            .filter_map(|p| player_text(p, self.dims[p.dim as usize].entity_region_ref(p.entity)?))
            .collect();
        let gathered = t.elapsed().as_secs_f64() * 1000.0;
        let scope = Scope::current().unwrap_or_else(Scope::now);
        let thread_scope = scope.clone();
        let work = move || {
            {
                use rayon::prelude::*;
                // On the server's content and settings, as its own thread is (`Scope`).
                jobs.par_iter().for_each(|(dim, pos, cube, around, bytes)| {
                    scope.with(|| crate::saves::save_shared(&storage, c, *dim, *pos, cube, around, bytes))
                });
            }
            let off_lock = flush_off_lock();
            {
                let mut s = storage_lock::lock(&storage, storage_lock::Site::WorldSave);
                s.meta.times = times;
                s.meta.day_offsets = day_offsets;
                s.meta.weather = weather;
                s.meta.timers = timers;
                s.meta.edits = edits;
                s.meta.configs = configs;
                s.meta.forced = forced;
                s.meta.next_entity = next_entity;
                for f in &player_files {
                    write_player(&s, f);
                }
                if !off_lock {
                    s.flush();
                }
            }
            if off_lock {
                crate::saves::flush_shared(&storage);
            }
            if n > 0 {
                log::info!(
                    "saved {n} cubes in {:.1} ms{}",
                    t.elapsed().as_secs_f64() * 1000.0,
                    if off_tick { format!(" ({gathered:.1} ms of it on the tick)") } else { String::new() }
                );
            }
        };
        if !off_tick {
            work();
            return;
        }
        match std::thread::Builder::new()
            .name("autosave".into())
            .spawn(move || thread_scope.with(work))
        {
            Ok(h) => self.save_thread = Some(h),
            Err(e) => log::error!("autosave: no thread ({e}); not saved this time"),
        }
    }

    fn set_mode(&mut self, pi: usize, mode: GameMode) {
        let (dim, entity) = (self.players[pi].dim, self.players[pi].entity);
        if let Some(r) = self.dims[dim as usize].entity_region(entity) {
            if let Some(e) = r.entities.get_mut(entity) {
                e.mode = mode;
            }
            r.keep_sources(content(), entity);
        }
    }

    /// chiacraft: whether player `pi` may run `def`: its level, or the world's owner on a world
    /// without cheats using a moderation command (`OWNER_MODERATION`), so a host can always put
    /// out a troublemaker.
    pub(crate) fn may_run(&self, pi: usize, def: &crate::commands::CommandDef) -> bool {
        self.permission_of(pi) >= def.level || (OWNER_MODERATION.contains(&def.name.as_str()) && self.is_world_owner(pi))
    }

    pub(crate) fn permission_of(&self, pi: usize) -> u32 {
        let p = &self.players[pi];
        self.dims[p.dim as usize]
            .entity(p.entity)
            .map_or(0, |e| e.permission)
    }

    /// One way to change what a player may do: known to its entity (mods ask there), to its
    /// client (what to offer), and to the world's file by the player's key.
    pub(crate) fn set_permission(&mut self, pi: usize, level: u32) {
        let Server { players, dims, storage, .. } = self;
        let p = &mut players[pi];
        if let Some(e) = dims[p.dim as usize]
            .entity_region(p.entity)
            .and_then(|r| r.entities.get_mut(p.entity))
        {
            e.permission = level;
        }
        if let Some(st) = storage {
            let mut st = st.lock();
            st.meta.ops.retain(|o| o.0 != p.identity.key);
            if level > 0 {
                st.meta.ops.push((p.identity.key.clone(), level));
            }
        }
    }

    /// Moves a player (with inventory and components) to a position, possibly in another
    /// dimension or region, without reloading anything.
    pub fn change_dim(&mut self, c: &'static Content, pi: usize, to: u32, pos: DVec3) {
        let Server { players, dims, storage, .. } = self;
        let p = &mut players[pi];
        let from = p.dim as usize;
        if let Some(r) = dims[from].entity_region(p.entity) {
            if let Some(m) = p.menu.take() {
                menu::close(m, r, c, p.entity);
                p.conn.send(ToClient::CloseMenu(p.window));
            }
        }
        let taken = dims[from].entity_region(p.entity).and_then(|r| {
            let entity = r.entities.take(p.entity)?;
            r.clean_observations();
            Some(entity)
        });
        let mut frame = None;
        if let Some((mut e, inv, mut comps)) = taken {
            extend::rebase_clock(c, &mut e, &mut comps, dims[to as usize].time as i64 - dims[from].time as i64);
            e.pos = pos;
            let id = e.id;
            let r = dims[to as usize].ensure_region(c, pos);
            let hw = e.dims(c).half_width;
            frame = r
                .body_under(c, pos, hw)
                .map(|(b, at)| (b, at.to_local(pos)));
            e.frame = frame.map(|f| f.0);
            r.entities.insert_with(c, e, inv, comps);
            // The client hears its inventory again (component changes are found by comparing).
            r.entities.dirty_inv.insert(id);
        }
        if p.dim != to {
            p.dim = to;
            p.glow_sent = false;
            p.sent.clear();
            p.own.clear();
            (p.pace, p.fast) = (None, false);
            p.provisional.clear();
            p.announced.clear();
            p.announced_view = None;
            p.headers_wait.clear();
            p.to_send_far.clear();
            p.far_async.reset();
            p.gen_done = None;
            p.unsent.clear();
            p.sync_range = None;
            p.vis = None;
            p.known.clear();
            p.known_blocks.clear();
        }
        p.last_place = (None, pos);
        p.teleported = Some(pos);
        p.landing = Some(Instant::now());
        p.conn.send(ToClient::Teleport { dim: to, pos, frame });
        if from != to as usize
            && let Some(s) = storage
        {
            let regions = storage_lock::lock(s, storage_lock::Site::Join).lod_columns(to, near_chunk(pos));
            for m in lod_region_messages(to, regions) {
                players[pi].conn.send(m);
            }
            let far = s.lock().far[to as usize].clone();
            players[pi].conn.send(lod_far(to, far));
        }
        let p = &mut players[pi];
        p.conn
            .send(ToClient::Edits { dim: to, specs: dims[to as usize].edits.iter().map(|e| e.spec(c)).collect(), all: true });
        let d = &dims[to as usize];
        p.conn.send(ToClient::Clock {
            dim: to,
            time: d.day_time(),
            ticks: d.time,
            weather: d.weather_wire(),
            rate: p.sent_rate,
            day_rate: d.day_rate as f32,
        });
        p.conn.send(d.weather_message());
        p.conn
            .send(ToClient::Air { air: d.air.0.clone(), heading: d.air.1 });
        let (kind, strength) = d.sky_event;
        p.conn.send(ToClient::SkyEvent { kind, strength });
        if to == c.void_dim && from != to as usize {
            p.conn
                .send(ToClient::Show(crate::net::Shown::chat(void_note(c))));
        }
    }

    fn command(&mut self, c: &'static Content, pi: usize, line: &str) -> Vec<Msg> {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some(&name) = tokens.first() else { return Vec::new() };
        let Some(def) = c.commands.iter().find(|d| d.name == name) else {
            return vec![Msg::new("command.unknown", vec![Arg::Text(name.to_string())])];
        };
        if def.client {
            return vec![Msg::new("command.client_only", vec![Arg::Text(name.to_string())])];
        }
        if !self.may_run(pi, def) {
            // chiacraft: the host's log notes every refusal.
            log::info!(
                "refused /{name} for {}: it asks for level {}, they have {}",
                self.players[pi].identity.name,
                def.level,
                self.permission_of(pi)
            );
            return vec![Msg::new("command.no_permission", vec![Arg::Text(name.to_string()), Arg::Int(def.level as i64)])];
        }
        let (dim, entity) = (self.players[pi].dim, self.players[pi].entity);
        let here = self.dims[dim as usize]
            .entity_region_ref(entity)
            .and_then(|r| r.entities.get(entity))
            .map_or_else(Origin::default, |e| Origin { pos: e.pos, yaw: e.yaw, pitch: e.pitch });
        let players: Vec<String> = self
            .players
            .iter()
            .filter(|p| p.joined)
            .map(|p| p.identity.name.clone())
            .collect();
        let (args, handler) = match def.parse(c, &tokens[1..], here, &players) {
            Ok(a) => a,
            Err(e) => {
                return vec![Msg::new(
                    "command.error_usage",
                    vec![Arg::Msg(e), Arg::Text(def.name.clone()), Arg::Text(def.usage_for(&tokens[1..]))],
                )];
            }
        };
        // Selectors become entity ids before mods see them.
        let selected: Vec<Option<String>> = args
            .values
            .iter()
            .map(|v| match v {
                Some(crate::commands::Value::Targets(s)) => Some(
                    self.select(pi, s, here.pos)
                        .iter()
                        .map(|t| t.1.to_string())
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                _ => None,
            })
            .collect();
        let reply = match handler {
            None => self.builtin(c, pi, name, &args, here.pos),
            Some((owner, cb)) => {
                let Some((r, player)) = self.region(pi) else { return Vec::new() };
                let values = crate::commands::abi_values(&args, &selected);
                let mut reply: Vec<Msg> = Vec::new();
                let reply_ptr = &mut reply as *mut Vec<Msg> as *mut core::ffi::c_void;
                r.call(0, owner, cb, |w| abi::CommandArgs {
                    world: w,
                    player,
                    values: values.as_ptr(),
                    count: values.len() as u32,
                    reply: reply_ptr,
                    client: std::ptr::null_mut(),
                });
                reply
            }
        };
        // Commands also run outside players' messages (the console, scripts).
        self.settle(c);
        reply
    }

    /// Entities a selector picks as (dimension, id), in the order it asks for. `@e` looks in the
    /// runner's dimension, player selectors in all of them.
    fn select(&self, pi: usize, s: &Selector, here: DVec3) -> Vec<(u32, u64)> {
        let me = &self.players[pi];
        let mut found: Vec<(u32, u64, f64)> = Vec::new();
        let mut consider = |dim: u32, e: &Entity| {
            // Selectors only see entities present in the world.
            if !e.in_world() {
                return;
            }
            if let Some((kind, neg)) = s.kind {
                if (e.kind == kind) == neg {
                    return;
                }
            }
            let d = if dim == me.dim { (e.pos - here).length() } else { f64::INFINITY };
            if s.distance.is_some_and(|(lo, hi)| d < lo || d > hi) {
                return;
            }
            found.push((dim, e.id, d));
        };
        if s.base == 'e' {
            for r in &self.dims[me.dim as usize].regions {
                for e in r.entities.list.iter().filter(|e| !e.removed) {
                    if s.name.as_ref().is_none_or(|n| {
                        self.players
                            .iter()
                            .any(|p| p.joined && p.entity == e.id && &p.identity.name == n)
                    }) {
                        consider(me.dim, e);
                    }
                }
            }
        } else {
            for p in self.players.iter().filter(|p| p.joined) {
                let mine = p.entity == me.entity;
                if (s.base == 's' && !mine) || s.name.as_ref().is_some_and(|n| &p.identity.name != n) {
                    continue;
                }
                if let Some(e) = self.dims[p.dim as usize].entity(p.entity) {
                    consider(p.dim, e);
                }
            }
        }
        let sort = s.sort.as_deref().unwrap_or(match s.base {
            'p' => "nearest",
            'r' => "random",
            _ => "arbitrary",
        });
        match sort {
            "nearest" => found.sort_by(|a, b| a.2.total_cmp(&b.2)),
            "furthest" => found.sort_by(|a, b| b.2.total_cmp(&a.2)),
            "random" => {
                let mut rng = weft_noise::Rng(self.tick);
                for i in (1..found.len()).rev() {
                    found.swap(i, rng.below(i as u64 + 1) as usize);
                }
            }
            _ => {}
        }
        let limit = s
            .limit
            .unwrap_or(if matches!(s.base, 'p' | 'r' | 's') { 1 } else { usize::MAX });
        found.into_iter().take(limit).map(|f| (f.0, f.1)).collect()
    }

    /// Puts text on the screens of `who`.
    /// Text for `who`, from no dimension (`Who::Around` reaches nobody).
    pub fn show(&mut self, who: weft_abi::Who, shown: crate::net::Shown) {
        for pi in self.reached(u32::MAX, who, |_| true) {
            self.players[pi].conn.send(ToClient::Show(shown.clone()));
        }
    }

    /// The players output for `who` from dimension `dim` reaches; `around` says whom it reaches by
    /// itself there, by where they stand (`Who::Around`).
    pub fn reached(&self, dim: u32, who: weft_abi::Who, around: impl Fn(DVec3) -> bool) -> Vec<usize> {
        (0..self.players.len())
            .filter(|&pi| {
                let p = &self.players[pi];
                let pos = || self.dims[p.dim as usize].entity(p.entity).map(|e| e.pos);
                p.joined && reaches(who, p.entity, p.dim, pos, dim, &around)
            })
            .collect()
    }

    fn player_index(&self, entity: u64) -> Option<usize> {
        self.players
            .iter()
            .position(|p| p.joined && p.entity == entity)
    }

    /// Moves any entity; players go through `change_dim` so their client follows. Changing
    /// dimension asks `enter_dimension` first.
    fn teleport(&mut self, c: &'static Content, dim: u32, id: u64, to_dim: u32, pos: DVec3) {
        let id = if let Some(r) = self.dims[dim as usize].entity_region_ref(id)
            && let Some(e) = r.entities.get(id).filter(|e| e.mount.is_some())
        {
            let root = r.entities.follows(e);
            if root.mount.is_some() {
                return;
            }
            root.id
        } else {
            id
        };
        if dim != to_dim {
            let Some(r) = self.dims[dim as usize].entity_region(id) else { return };
            let mut q = abi::Query { entity: id, dim: to_dim, ..abi::Query::DEFAULT };
            if !r.ask(0, c, abi::action::ENTER_DIMENSION, &mut q) {
                return;
            }
        }
        if dim != to_dim {
            if let Some(r) = self.dims[dim as usize].entity_region(id) {
                r.emit_engine(0, c, abi::action::ENTER_DIMENSION, &abi::DimensionChange { entity: id, from: dim, to: to_dim });
            }
        }
        // Off what it rides, as in vanilla; what rides it comes along.
        let riders = match self.dims[dim as usize].entity_region(id) {
            Some(r) => {
                r.leave(c, id);
                r.riders_of(id)
            }
            None => Vec::new(),
        };
        self.move_entity(c, dim, id, to_dim, pos);
        for rider in riders {
            self.move_entity(c, dim, rider, to_dim, pos);
        }
    }

    /// `id` to `pos` in `to_dim`, a player's client told; riding or carried, it stays so.
    fn move_entity(&mut self, c: &'static Content, dim: u32, id: u64, to_dim: u32, pos: DVec3) {
        if let Some(pi) = self.player_index(id) {
            self.change_dim(c, pi, to_dim, pos);
            return;
        }
        let Some(from) = self.dims[dim as usize].entity_region(id) else { return };
        let attached = from.entities.structure_tree(&[id]);
        let Some((mut e, inv, mut comps)) = from.entities.take(id) else { return };
        // The blocks of a structure travel with its entity.
        let structure = from.bodies.remove(&id);
        let blocks = from.entities.take_blocks(attached.iter().copied());
        let on_it: Vec<_> = attached
            .into_iter()
            .skip(1)
            .filter_map(|b| Some((from.entities.take(b)?, from.bodies.remove(&b))))
            .collect();
        from.clean_observations();
        let delta = pos - e.pos;
        e.pos = pos;
        let by = self.dims[to_dim as usize].time as i64 - self.dims[dim as usize].time as i64;
        extend::rebase_clock(c, &mut e, &mut comps, by);
        let r = self.dims[to_dim as usize].ensure_region(c, pos);
        r.entities.insert_with(c, e, inv, comps);
        if let Some(mut s) = structure {
            // It says what it gives all over again, where it is now.
            (s.cell, s.in_touch) = (None, false);
            r.bodies.insert(id, s);
        }
        for (id, block, inv, mut comps) in blocks {
            extend::rebase_component_clock(c, &mut comps, by);
            r.entities.insert_block(c, id, block, inv, comps);
        }
        for ((mut b, inv, mut comps), structure) in on_it {
            let id = b.id;
            b.pos += delta;
            extend::rebase_clock(c, &mut b, &mut comps, by);
            r.entities.insert_with(c, b, inv, comps);
            if let Some(mut space) = structure {
                (space.cell, space.in_touch) = (None, false);
                r.bodies.insert(id, space);
            }
        }
    }

    fn position_of(&self, dim: u32, id: u64) -> Option<DVec3> {
        self.dims[dim as usize]
            .entity_region_ref(id)
            .and_then(|r| r.entities.get(id))
            .map(|e| e.pos)
    }

    fn builtin(&mut self, c: &'static Content, pi: usize, name: &str, a: &crate::commands::Args, here: DVec3) -> Vec<Msg> {
        let me = (self.players[pi].dim, self.players[pi].entity);
        match builtin::COMMANDS.iter().find(|b| b.0 == name) {
            Some(b) => (b.2)(self, &builtin::Ctx { c, pi, a, here, me }),
            None => vec![Msg::new("command.unknown", vec![Arg::Text(name.to_string())])],
        }
    }

    /// What a player sees (the client generates it).
    fn full_view(&self, p: &Player) -> View {
        let dim = &self.dims[p.dim as usize];
        let pos = p
            .arrival
            .as_ref()
            .map_or_else(|| dim.entity(p.entity).map_or(DVec3::ZERO, |e| e.pos), |arrival| arrival.data.entity.pos);
        let center = (pos.floor().as_ivec3()) >> 4;
        let r = p.view_radius;
        View::around(center, r, dim.air_below(center, View::air_probe(r)))
    }

    /// What the server loads, simulates and sends whole around a player: the view cut to the
    /// simulation distance. Beyond it clients generate the world themselves and get only what
    /// differs from generation (`send_far`).
    fn view(&self, p: &Player) -> View {
        // chiacraft (fast-flight-server): flying fast in creative or spectator, only what is
        // right round it (`note_pace`): nothing to simulate at that speed, and generating the
        // whole simulation distance on the way took the workers the far land and the client need.
        let n = if p.fast { NEAR } else { crate::config::get(content().game.simulation_distance) as i32 };
        self.full_view(p).cut(n)
    }

    /// chiacraft (fast-flight-server): each player's speed, smoothed over about half a second,
    /// once a tick. Above `core:fast_flight_speed` blocks a second (0: never) in creative or
    /// spectator its view shrinks to `NEAR` (`view`); under half that for a second it grows back.
    /// A jump of more than 64 blocks in a tick is a teleport, not speed.
    pub(super) fn note_pace(&mut self) {
        let limit = crate::config::try_by_name("core:fast_flight_speed").map_or(40.0, crate::config::get);
        for i in 0..self.players.len() {
            let p = &self.players[i];
            let Some((pos, mode)) = self.dims[p.dim as usize]
                .entity(p.entity)
                .map(|e| (e.pos, e.mode))
            else {
                continue;
            };
            let p = &mut self.players[i];
            let speed = match p.pace {
                Some((last, speed)) if last.distance(pos) <= 64.0 => speed * 0.9 + last.distance(pos) * TPS as f64 * 0.1,
                _ => 0.0,
            };
            p.pace = Some((pos, speed));
            let free = mode == GameMode::CREATIVE || mode == GameMode::SPECTATOR;
            if limit > 0.0 && free && speed > limit {
                if !p.fast {
                    log::info!(target: "load", "player {} flies {speed:.0} b/s: simulation view {NEAR} cubes round it", p.entity);
                }
                (p.fast, p.slow_ticks) = (true, 0);
            } else if p.fast {
                p.slow_ticks = if free && speed > limit * 0.5 { 0 } else { p.slow_ticks + 1 };
                if p.slow_ticks >= TPS || !free || limit <= 0.0 {
                    p.fast = false;
                    log::info!(target: "load", "player {} slowed to {speed:.0} b/s: full simulation view again", p.entity);
                }
            }
        }
    }
}

pub(super) fn serialize(c: &Content, d: &Dim, ids: &[u64]) -> Vec<u8> {
    // What is on a body comes right after it, for it to be there when those are read back.
    serialize_tree(c, d, &d.entities.structure_tree(ids))
}

pub(super) fn serialize_tree(c: &Content, d: &Dim, ids: &[u64]) -> Vec<u8> {
    let owners: FxHashSet<_> = ids.iter().copied().collect();
    let mut components: FxHashMap<_, Vec<_>> = FxHashMap::default();
    if !owners.is_empty() {
        for (&(id, comp), bytes) in &d.entities.comps {
            if owners.contains(&id) {
                components
                    .entry(id)
                    .or_default()
                    .push((comp, bytes.as_ref()));
            }
        }
    }
    serialize_indexed(c, d, ids, |id| components.remove(&id).unwrap_or_default())
}

fn serialize_indexed<'a>(c: &Content, d: &'a Dim, ids: &[u64], mut components: impl FnMut(u64) -> Vec<(u32, &'a [u8])>) -> Vec<u8> {
    let list: Vec<persist::ToSave> = ids
        .iter()
        .filter_map(|&id| {
            let owner = if let Some(e) = d.entities.get(id) {
                persist::SaveOwner::Entity(e)
            } else {
                persist::SaveOwner::Block(id, *d.entities.blocks.get(&id)?)
            };
            Some((owner, d.entities.inventories.get(&id), components(id), d.bodies.get(&id).map(Box::as_ref)))
        })
        .collect();
    let mut out = Vec::new();
    persist::write(c, &mut out, &list, d.time);
    out
}

/// Said to a player arriving in the engine's void.
/// "X was slain by Zombie": the killer may be a literal nickname or a localized name.
fn death_message(c: &Content, cause: u32, by: Option<Arg>, name: String) -> Msg {
    let def = c.game.damage_causes.get(cause as usize);
    let key = match (def, &by) {
        (Some(d), Some(_)) if !d.death_message_by.is_empty() => d.death_message_by.clone(),
        (Some(d), _) if !d.death_message.is_empty() => d.death_message.clone(),
        _ => "death.generic".to_string(),
    };
    let mut args = vec![Arg::Text(name)];
    args.extend(by);
    Msg::new(&key, args)
}

fn void_note(c: &Content) -> Msg {
    Msg::new(if c.spawn_dim == c.void_dim { "void.no_dimension" } else { "void.here" }, Vec::new())
}

/// chiacraft, test only: an imported world's far terrain for dimension `dim`, or none (`ToClient::LodFar`).
fn lod_far(dim: u32, far: Option<std::sync::Arc<Vec<u8>>>) -> ToClient {
    ToClient::LodFar { dim, grid: far.map(|f| (*f).clone()).unwrap_or_default() }
}

/// chiacraft: the chunk column at `pos`.
fn near_chunk(pos: DVec3) -> glam::IVec2 {
    let c: IVec3 = pos.floor().as_ivec3() >> 4;
    glam::IVec2::new(c.x, c.z)
}

/// chiacraft: a join's saved far columns, one message per region nearest first (the first
/// replaces what the client had); upstream built one message of every column.
/// chiacraft (import-hold, 12-08): first the regions on their way (`ToClient::LodRegions`), each
/// by its first column: the client takes the columns a few at a time and holds a far tile over a
/// region of an imported world till its columns are taken.
fn lod_region_messages(dim: u32, regions: Vec<Vec<lod_tops::LodColumn>>) -> Vec<ToClient> {
    if regions.is_empty() {
        return vec![ToClient::LodColumns { dim, all: true, part: false, cols: Vec::new() }];
    }
    let side = glam::IVec2::splat(lod_tops::REGION_BLOCKS);
    let pending = regions
        .iter()
        .filter_map(|cols| cols.first())
        .map(|col| glam::IVec2::new(col.x, col.z).div_euclid(side))
        .map(|r| (r.x, r.y))
        .collect();
    std::iter::once(ToClient::LodRegions { dim, pending, done: Vec::new() })
        .chain(
            regions
                .into_iter()
                .enumerate()
                .map(|(i, cols)| ToClient::LodColumns { dim, all: i == 0, part: i > 0, cols }),
        )
        .collect()
}

/// The saved far columns as sent (`ToClient::LodColumns`).
fn lod_columns<'a>(cols: impl Iterator<Item = &'a lod_tops::LodColumn>) -> Vec<lod_tops::LodColumn> {
    cols.cloned().collect()
}
