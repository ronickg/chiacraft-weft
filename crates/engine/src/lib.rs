pub mod app;
pub mod assets;
pub mod audio;
pub mod gpu_layout;
pub mod kv;

pub mod bench;
pub mod block_model;
pub mod blocks;
pub mod client;
pub mod clipboard;
pub mod commands;
pub mod components;
pub mod conditions;
pub mod config;
pub mod content;
mod controller;
mod controller_screen;
pub mod dedicated;
pub mod denoise;
pub mod diag;
pub mod editor;
pub mod entries;
pub mod features;
pub mod game_screens;
mod generation;
// chiacraft (phone-controls): a buzz under the finger on a phone.
pub mod haptics;
pub mod hitbox;
pub mod host;
pub mod hud;
pub mod hud_editor;
pub mod input;
pub mod log;
pub mod loot;
pub mod mod_index;
pub mod model;
pub mod modloader;
pub mod mods_screen;
pub mod net;
pub mod packs;
pub mod paths;
pub mod physics;
pub mod post;
pub mod refs;
pub mod registry;
pub mod saves;
pub mod screens;
pub mod server;
pub mod settings;
pub mod shaders;
pub mod shape;
mod sign_text;
pub mod stack;
pub mod steps;
pub mod tag_bits;
pub mod template;
pub mod touch;
pub mod ui;
mod weather;
pub mod wire;
pub mod world;

// chiacraft's own parts (`chiacraft/`), under their old names too.
pub mod chiacraft;
pub use chiacraft::worlds::{admission, friends, links, saved_worlds, travel, world_address};
pub use chiacraft::{account_screen, bridge, package_trust};

pub use app::api::{exit_code, set_launch_options};
#[cfg(target_os = "android")]
pub use app::run_android;
pub use app::{BackendFactory, Options, Renderers, run};
#[cfg(target_os = "android")]
pub use winit::platform::android::activity::AndroidApp;

/// Background workers (generation, meshing, region ticks) leave two cores to the render and
/// server threads: a full pool starved the render thread during loading and frames missed vsync.
/// `weft export-models <dir>`: every entity kind whose model is made in code, any mod's, as a
/// `.geo.json` in `<dir>/<mod>/<name>.geo.json`, to go on with in Blockbench. How many.
pub fn export_models(opts: &Options, out: &std::path::Path) -> Result<usize, String> {
    let off = modloader::off_file(&opts.run_dir, false);
    let _mods =
        modloader::load(&opts.mod_dirs, &opts.package_dirs, &opts.cache_dir, &off, &opts.mods_off, &app::engine_assets(opts.dev), false)?;
    let mut n = 0;
    for k in content::content()
        .game
        .entities
        .iter()
        .filter(|k| !k.parts.is_empty())
    {
        let (ns, path) = k.name.split_once(':').unwrap_or(("core", &k.name));
        let file = out.join(ns).join(format!("{path}.geo.json"));
        std::fs::create_dir_all(file.parent().unwrap_or(out)).map_err(|e| e.to_string())?;
        std::fs::write(&file, model::save_geo(&k.name, &k.parts, k.texture_size)).map_err(|e| format!("{}: {e}", file.display()))?;
        n += 1;
    }
    Ok(n)
}

pub fn init_workers() {
    // The frame's own parallel work (culling, taking terrain) runs here and the main thread
    // waits for it: above the bulk pools, which keep every core busy while loading.
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(workers())
        .start_handler(|_| set_priority(PRIORITY_ABOVE_NORMAL))
        .build_global();
    set_priority(PRIORITY_ABOVE_NORMAL);
}

/// Cached worker count, since asking the system may take too much time on a hot path
pub(crate) fn workers() -> usize {
    static WORKERS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *WORKERS.get_or_init(|| {
        std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .saturating_sub(2)
            .max(1)
    })
}

/// chiacraft (near-threads, 12-06): `core:finish_threads`, the client's terrain finishing pool
/// (`client_terrain`); 0 (default): `workers()` as before. Its tasks wait inside (column starts, a
/// neighbour's light, locks) for most of their wall time (bands measure 12-06: on a core 21-34 %),
/// so more threads than cores may finish more. Read once when the pool starts.
pub fn finish_threads() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        let n = crate::config::by_name("core:finish_threads").map_or(0, |id| crate::config::get(id) as usize);
        if n == 0 { workers() } else { n.clamp(1, 128) }
    })
}

/// chiacraft (near-threads, 12-06): this thread's CPU time so far, in ns (0 where not known): a
/// pool's busy time against its threads' time on a core (`client::cube_times`).
pub fn thread_cpu_ns() -> u64 {
    #[cfg(unix)]
    {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: a valid out pointer; CLOCK_THREAD_CPUTIME_ID is the calling thread's clock.
        if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) } == 0 {
            return ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64;
        }
        0
    }
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default, Clone, Copy)]
        struct FileTime(u32, u32);
        unsafe extern "system" {
            fn GetCurrentThread() -> isize;
            fn GetThreadTimes(t: isize, c: *mut FileTime, e: *mut FileTime, k: *mut FileTime, u: *mut FileTime) -> i32;
        }
        let (mut c, mut e, mut k, mut u) = (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
        // SAFETY: valid out pointers; the pseudo handle of the calling thread.
        if unsafe { GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u) } != 0 {
            let t = |f: FileTime| ((f.1 as u64) << 32 | f.0 as u64) * 100;
            return t(k) + t(u);
        }
        0
    }
    #[cfg(not(any(unix, windows)))]
    0
}

/// chiacraft (farrec, 12-07): the frame's own helpers for far tiles' draw records (`WorldRenderer::draw`,
/// `core:far_records_parallel`): a few threads above normal priority that nothing else queues on, so the
/// frame never waits behind loading (the shared pool held it 20-70 ms, 11-04).
pub fn far_records() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        rayon::ThreadPoolBuilder::new()
            .num_threads((cores / 4).clamp(2, 4))
            .thread_name(|i| format!("far records {i}"))
            .start_handler(|_| set_priority(PRIORITY_ABOVE_NORMAL))
            .build()
            .expect("far records")
    })
}

/// The pool for bulk work queued by the thousand (generating and saving cubes). Work that
/// something waits for (region ticks, path searches, meshing) runs on the global pool: queued
/// behind a full generation backlog there, a tick or a frame waited for all of it.
pub fn background() -> &'static rayon::ThreadPool {
    static POOL: Pool = Pool::new();
    pool(&POOL, "background", workers(), true)
}

/// The client's own terrain: finishing the cubes the GPU made, the CPU's where it can't, and the
/// mods' features under them. Apart from `background`, where it waited in one queue behind the
/// integrated server's generation (a saturated pool while loading: finishing a cube took 0.3 to
/// 11 ms, perf review). `WEFT_SHARED_TERRAIN_POOL=1` puts it back on `background`, to compare.
pub fn client_terrain() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    static SHARED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *SHARED.get_or_init(|| std::env::var_os("WEFT_SHARED_TERRAIN_POOL").is_some()) {
        return background();
    }
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(finish_threads())
            .thread_name(|i| format!("client terrain {i}"))
            .start_handler(|_| lower_priority())
            .build()
            .expect("client terrain pool")
    })
}

/// Meshing: queued by the thousand while loading, so apart from the global pool, where the
/// frame's culling waited behind it.
pub fn meshing() -> &'static rayon::ThreadPool {
    static POOL: Pool = Pool::new();
    pool(&POOL, "mesh", workers(), true)
}

/// Meshing of what the player is looking at changing (around them, edits): a few threads of
/// normal priority, not behind the loading queue.
pub fn meshing_urgent() -> &'static rayon::ThreadPool {
    static POOL: Pool = Pool::new();
    pool(&POOL, "mesh urgent", 4, false)
}

pub type Pool = std::sync::OnceLock<rayon::ThreadPool>;

/// A pool of its own, made on first use; `low` puts it below normal priority with the bulk work.
pub fn pool(cell: &'static Pool, name: &'static str, threads: usize, low: bool) -> &'static rayon::ThreadPool {
    cell.get_or_init(|| {
        let b = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(move |i| format!("{name} {i}"));
        if low { b.start_handler(|_| lower_priority()) } else { b }
            .build()
            .expect(name)
    })
}

/// Bulk work runs below normal priority: with every core busy loading, the frame and the
/// server still get theirs when they need them.
pub fn lower_priority() {
    set_priority(PRIORITY_BELOW_NORMAL);
}

const PRIORITY_BELOW_NORMAL: i32 = -1;
pub(crate) const PRIORITY_ABOVE_NORMAL: i32 = 1;

/// The calling thread's scheduling priority (Windows values; Linux maps them onto nice; macOS only
/// with `WEFT_BULK_QOS=utility`).
pub(crate) fn set_priority(_priority: i32) {
    // macOS: nothing is set unless `WEFT_BULK_QOS=utility`, which runs bulk work as "utility" and
    // the frame's own as "user interactive", for an A/B on a Mac: utility may move far terrain
    // onto the efficiency cores and slow its fill (Planner, 11-05: not shipped until measured).
    #[cfg(target_os = "macos")]
    if std::env::var("WEFT_BULK_QOS").as_deref() == Ok("utility") {
        use libc::qos_class_t::{QOS_CLASS_DEFAULT, QOS_CLASS_USER_INTERACTIVE, QOS_CLASS_UTILITY};
        let class = match _priority {
            p if p > 0 => QOS_CLASS_USER_INTERACTIVE,
            p if p < 0 => QOS_CLASS_UTILITY,
            _ => QOS_CLASS_DEFAULT,
        };
        unsafe {
            libc::pthread_set_qos_class_self_np(class, 0);
        }
    }
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn GetCurrentThread() -> isize;
            fn SetThreadPriority(thread: isize, priority: i32) -> i32;
        }
        unsafe {
            SetThreadPriority(GetCurrentThread(), _priority);
        }
    }
    // Windows: +1 above normal, -1 below. Linux nice: lower is higher, so they flip. Raising
    // the priority needs a privilege and quietly does nothing without it.
    // Below normal is nice 10 (nice 1 hardly yielded to the frame with every core loading;
    // `WEFT_BULK_NICE=<n>` to compare).
    #[cfg(target_os = "linux")]
    {
        let below: i32 = std::env::var("WEFT_BULK_NICE")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10);
        let nice = if _priority < 0 { below } else { -_priority.clamp(0, 1) };
        let tid = unsafe { libc::syscall(libc::SYS_gettid) } as libc::id_t;
        unsafe {
            libc::setpriority(libc::PRIO_PROCESS, tid, nice);
        }
    }
}
