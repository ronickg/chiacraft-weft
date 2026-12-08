//! chiacraft (host-alloc, 12-07): the Vulkan driver's own CPU memory, counted
//! (`core:vk_host_alloc`, a diagnostic, off). With it on, the instance and the device are made
//! with `VkAllocationCallbacks` that take their memory from the system heap (where the driver's
//! own would come from) and count it by Vulkan's allocation scope and by size, and once every 5 s
//! `vk host memory:` logs what is held. Objects made with no allocator of their own fall back to
//! the device's (or the instance's) callbacks, so this needs nothing at the ~100 other create
//! calls. Why: memhunt (12-07, mh2) found ~2 GB of the process's committed 1-64 MiB blocks,
//! growing in steps while far land streamed in fast flight, untouched by mimalloc's options and
//! far more than the upload memory (`Staging`, 80-144 MB): the driver was the likeliest owner.
//! A driver may still take some memory past the callbacks (its shader compiler, its own heaps):
//! the line counts only what it asks the callbacks for.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};

use ash::vk;

/// Vulkan's allocation scopes, in its order: command, object, cache, device, instance.
const SCOPES: [&str; 5] = ["command", "object", "cache", "device", "instance"];
/// Live bytes by size: under 64 KiB, 64 KiB-1 MiB, 1-64 MiB, 64 MiB and over.
const SIZES: [&str; 4] = ["<64K", "64K-1M", "1-64M", ">=64M"];
/// The header kept before each block: its size, alignment and scope, at least 16 bytes.
const HEAD: usize = 16;

static LIVE: [AtomicI64; 5] = [const { AtomicI64::new(0) }; 5];
static PEAK: [AtomicI64; 5] = [const { AtomicI64::new(0) }; 5];
static COUNT: [AtomicI64; 5] = [const { AtomicI64::new(0) }; 5];
static BY_SIZE: [AtomicI64; 4] = [const { AtomicI64::new(0) }; 4];
static CALLS: AtomicU64 = AtomicU64::new(0);
static TOTAL_PEAK: AtomicI64 = AtomicI64::new(0);
/// What the driver reports allocating outside the callbacks (`pfnInternalAllocation`): executable.
static INTERNAL: AtomicI64 = AtomicI64::new(0);

struct Callbacks(vk::AllocationCallbacks<'static>);
// SAFETY: no user data; the function pointers are plain functions.
unsafe impl Sync for Callbacks {}
unsafe impl Send for Callbacks {}

static ON: OnceLock<Callbacks> = OnceLock::new();

/// Turns the counting on, before the instance is made; later calls change nothing.
pub fn enable() {
    ON.get_or_init(|| {
        Callbacks(
            vk::AllocationCallbacks::default()
                .pfn_allocation(Some(allocation))
                .pfn_reallocation(Some(reallocation))
                .pfn_free(Some(free))
                .pfn_internal_allocation(Some(internal_allocation))
                .pfn_internal_free(Some(internal_free)),
        )
    });
}

/// The callbacks for the instance and the device (and their destruction), None while off.
pub fn callbacks() -> Option<&'static vk::AllocationCallbacks<'static>> {
    ON.get().map(|c| &c.0)
}

fn size_class(size: usize) -> usize {
    match size {
        s if s < 64 << 10 => 0,
        s if s < 1 << 20 => 1,
        s if s < 64 << 20 => 2,
        _ => 3,
    }
}

fn count(size: usize, scope: usize, sign: i64) {
    let s = size as i64 * sign;
    let live = LIVE[scope].fetch_add(s, Relaxed) + s;
    if sign > 0 {
        PEAK[scope].fetch_max(live, Relaxed);
        let total: i64 = LIVE.iter().map(|l| l.load(Relaxed)).sum();
        TOTAL_PEAK.fetch_max(total, Relaxed);
        CALLS.fetch_add(1, Relaxed);
    }
    COUNT[scope].fetch_add(sign, Relaxed);
    BY_SIZE[size_class(size)].fetch_add(s, Relaxed);
}

fn layout(size: usize, align: usize) -> Option<(Layout, usize)> {
    let align = align.max(HEAD).next_power_of_two();
    let head = align; // keeps the block aligned; the header sits in its last 16 bytes
    Layout::from_size_align(size.checked_add(head)?, align)
        .ok()
        .map(|l| (l, head))
}

unsafe fn alloc_block(size: usize, align: usize, scope: usize) -> *mut c_void {
    let Some((l, head)) = layout(size.max(1), align) else {
        return std::ptr::null_mut();
    };
    // SAFETY: a non-zero layout.
    let base = unsafe { System.alloc(l) };
    if base.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: `head` >= 16 bytes lie before the block, inside the allocation.
    unsafe {
        let p = base.add(head);
        let h = p.sub(HEAD) as *mut u64;
        h.write(size as u64);
        h.add(1).write(((align as u64) << 8) | scope as u64);
        count(size, scope, 1);
        p as *mut c_void
    }
}

/// The block's size, alignment and scope, from its header.
unsafe fn header(p: *mut c_void) -> (usize, usize, usize) {
    // SAFETY: `p` came from `alloc_block`.
    unsafe {
        let h = (p as *mut u8).sub(HEAD) as *const u64;
        let meta = h.add(1).read();
        (h.read() as usize, (meta >> 8) as usize, (meta & 0xff) as usize)
    }
}

unsafe fn free_block(p: *mut c_void) {
    if p.is_null() {
        return;
    }
    // SAFETY: `p` came from `alloc_block`, with this header and layout.
    unsafe {
        let (size, align, scope) = header(p);
        let (l, head) = layout(size.max(1), align).expect("a layout that was made before");
        count(size, scope, -1);
        System.dealloc((p as *mut u8).sub(head), l);
    }
}

fn scope_index(s: vk::SystemAllocationScope) -> usize {
    (s.as_raw() as usize).min(4)
}

unsafe extern "system" fn allocation(_: *mut c_void, size: usize, align: usize, scope: vk::SystemAllocationScope) -> *mut c_void {
    // SAFETY: plain allocation.
    unsafe { alloc_block(size, align, scope_index(scope)) }
}

unsafe extern "system" fn reallocation(
    _: *mut c_void,
    original: *mut c_void,
    size: usize,
    align: usize,
    scope: vk::SystemAllocationScope,
) -> *mut c_void {
    // SAFETY: `original` is null or ours; Vulkan's rules: null acts as an allocation, size 0 as
    // a free, and a failure leaves the original as it was.
    unsafe {
        if original.is_null() {
            return alloc_block(size, align, scope_index(scope));
        }
        if size == 0 {
            free_block(original);
            return std::ptr::null_mut();
        }
        let p = alloc_block(size, align, scope_index(scope));
        if p.is_null() {
            return p;
        }
        let (old, _, _) = header(original);
        std::ptr::copy_nonoverlapping(original as *const u8, p as *mut u8, old.min(size));
        free_block(original);
        p
    }
}

unsafe extern "system" fn free(_: *mut c_void, p: *mut c_void) {
    // SAFETY: `p` is null or ours.
    unsafe { free_block(p) }
}

unsafe extern "system" fn internal_allocation(_: *mut c_void, size: usize, _: vk::InternalAllocationType, _: vk::SystemAllocationScope) {
    INTERNAL.fetch_add(size as i64, Relaxed);
}

unsafe extern "system" fn internal_free(_: *mut c_void, size: usize, _: vk::InternalAllocationType, _: vk::SystemAllocationScope) {
    INTERNAL.fetch_sub(size as i64, Relaxed);
}

/// Once every 5 s while on: `vk host memory:` with the live bytes by scope and by size.
pub fn report() {
    if ON.get().is_none() {
        return;
    }
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if last.is_some_and(|t| t.elapsed().as_secs() < 5) {
        return;
    }
    *last = Some(std::time::Instant::now());
    let mb = |b: i64| b as f64 / 1048576.0;
    let total: i64 = LIVE.iter().map(|l| l.load(Relaxed)).sum();
    let blocks: i64 = COUNT.iter().map(|c| c.load(Relaxed)).sum();
    let scopes: Vec<String> = SCOPES
        .iter()
        .enumerate()
        .map(|(i, n)| {
            format!("{n} {:.1} MB in {} (peak {:.1})", mb(LIVE[i].load(Relaxed)), COUNT[i].load(Relaxed), mb(PEAK[i].load(Relaxed)))
        })
        .collect();
    let sizes: Vec<String> = SIZES
        .iter()
        .enumerate()
        .map(|(i, n)| format!("{n} {:.1} MB", mb(BY_SIZE[i].load(Relaxed))))
        .collect();
    log::info!(
        target: "alloc",
        "vk host memory: {:.1} MB live in {blocks} blocks (peak {:.1} MB, {} allocations so far); by scope: {}; by size: {}; driver internal {:.1} MB",
        mb(total),
        mb(TOTAL_PEAK.load(Relaxed)),
        CALLS.load(Relaxed),
        scopes.join(", "),
        sizes.join(", "),
        mb(INTERNAL.load(Relaxed)),
    );
}
