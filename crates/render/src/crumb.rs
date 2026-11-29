//! chiacraft: what each thread is compiling now, for a crash report and the next start's fallback.
//!
//! A driver's compiler that faults (NVIDIA's `nvgpucomp64.dll` on an RTX 3070, 11-29: on a warm
//! thread, minutes into a world, with nothing in the log naming the pipeline) leaves a report
//! that says only which DLL. Each compile marks its thread here with the pipeline and the set it
//! belongs to (`WarmTag`: the world set plain, traced or path traced, and whose shaders), the
//! crash handler prints the faulting thread's mark (and the others'), and writes the set so the
//! next start leaves out only that one (`weft_engine::app`, `compile-crash.txt`).

use std::cell::{Cell, RefCell};
use std::sync::Mutex;

/// The plain world set (no tracing): the pack's look, or the engine's own.
pub const SET_PLAIN: &str = "plain";
/// The traced world set (`core:rt_shadows`, `core:rt_reflections`): the world shader with the
/// scene's bindings, its G-buffer and depth prepass pipelines.
pub const SET_TRACED: &str = "traced";
/// The path tracer (`core:path_traced`): its pipelines and computes.
pub const SET_PATH: &str = "path trace";

/// Which set a pipeline compiled behind belongs to, and whose shaders (a pack's name, or
/// `engine`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WarmTag {
    pub set: &'static str,
    pub shaders: String,
}

impl std::fmt::Display for WarmTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}, {}", self.shaders, self.set)
    }
}

/// One thread's mark: the pipeline's label and its set, if it was given one.
#[derive(Clone, Debug)]
pub struct Crumb {
    pub label: String,
    pub tag: Option<WarmTag>,
}

impl std::fmt::Display for Crumb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.tag {
            Some(t) => write!(f, "{} [{t}]", self.label),
            None => f.write_str(&self.label),
        }
    }
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static ALL: Mutex<Vec<(u64, Crumb)>> = Mutex::new(Vec::new());

thread_local! {
    static ID: Cell<u64> = const { Cell::new(0) };
    /// This thread's own, read by the crash handler on the faulting thread without a lock.
    static HERE: RefCell<Option<Crumb>> = const { RefCell::new(None) };
    /// The tags `tag_next` gave for the next warm or precompile asked on this thread.
    static NEXT: RefCell<Vec<WarmTag>> = const { RefCell::new(Vec::new()) };
}

fn id() -> u64 {
    ID.with(|i| {
        if i.get() == 0 {
            i.set(NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        }
        i.get()
    })
}

/// Marks this thread as compiling `label` (of set `tag`), until `done`.
pub fn compiling(label: &str, tag: Option<&WarmTag>) {
    let crumb = Crumb { label: label.to_string(), tag: tag.cloned() };
    let me = id();
    if let Ok(mut all) = ALL.lock() {
        all.retain(|c| c.0 != me);
        all.push((me, crumb.clone()));
    }
    HERE.with(|h| {
        if let Ok(mut h) = h.try_borrow_mut() {
            *h = Some(crumb);
        }
    });
}

/// This thread compiles nothing now.
pub fn done() {
    let me = id();
    if let Ok(mut all) = ALL.lock() {
        all.retain(|c| c.0 != me);
    }
    HERE.with(|h| {
        if let Ok(mut h) = h.try_borrow_mut() {
            *h = None;
        }
    });
}

/// What this thread compiles now. Never waits or panics: called from a crash handler.
pub fn here() -> Option<Crumb> {
    HERE.try_with(|h| h.try_borrow().ok().and_then(|h| h.clone()))
        .ok()
        .flatten()
}

/// What the other threads compile now (empty should the lock be held: a crash may hold it).
pub fn others() -> Vec<Crumb> {
    let me = ID.try_with(Cell::get).unwrap_or(0);
    ALL.try_lock()
        .map(|all| {
            all.iter()
                .filter(|c| c.0 != me)
                .map(|c| c.1.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The sets of the next warm asked on this thread (`Backend::warm_pipelines_with`): one per
/// pipeline description, in order; or the set of the next `Backend::precompile` (one).
pub fn tag_next(tags: Vec<WarmTag>) {
    NEXT.with(|n| *n.borrow_mut() = tags);
}

/// The tags `tag_next` gave, taken (a backend's warm or precompile).
pub fn take_tags() -> Vec<WarmTag> {
    NEXT.with(|n| std::mem::take(&mut *n.borrow_mut()))
}

/// `WEFT_TEST_COMPILE_FAULT=pack|traced|pt` (proof runs only): a native fault raised on purpose in
/// the first compile of that set (a pack's plain set, a traced set, the path tracer), as a
/// driver's compiler faults, so the crash report, `compile-crash.txt` and the next start's
/// fallback can be seen without the card that crashes. Call after `compiling`.
pub fn test_fault(name: &str, tag: Option<&WarmTag>) {
    static WANT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let Some(want) = WANT.get_or_init(|| std::env::var("WEFT_TEST_COMPILE_FAULT").ok()) else { return };
    let Some(t) = tag else { return };
    let hit = match want.as_str() {
        "pack" => t.set == SET_PLAIN && t.shaders.starts_with("pack "),
        "traced" => t.set == SET_TRACED,
        "pt" => t.set == SET_PATH,
        _ => false,
    };
    if hit {
        log::warn!("WEFT_TEST_COMPILE_FAULT={want}: a native fault raised on purpose compiling {name} [{t}]");
        // A write to an unmapped page: SIGSEGV/SIGBUS, or an access violation on Windows.
        unsafe { std::hint::black_box(16usize as *mut u8).write_volatile(1) };
    }
}
