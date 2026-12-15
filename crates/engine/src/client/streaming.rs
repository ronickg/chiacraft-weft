//! Near-terrain flow control. Only the render thread admits jobs. Workers retire
//! them on every exit, including out-of-view rejection and an abandoned world.
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use glam::{DVec2, IVec2, IVec3};

use super::lod::ahead;

pub(super) fn setting(name: &str, fallback: f64) -> f64 {
    crate::config::try_by_name(name).map_or(fallback, crate::config::get)
}

// Inclusive upper bounds. Keep the overflow bin explicit in the trace.
const MS: [u64; 10] = [16, 32, 48, 64, 96, 128, 192, 256, 512, u64::MAX];
const MIN: usize = 512;
const MAX: usize = 8192;
const RESERVE: usize = 128;

#[derive(Default)]
struct Feedback {
    retired: AtomicU64,
    finished: AtomicU64,
    age: [AtomicU64; MS.len()],
}

pub(super) struct Ticket {
    feedback: Arc<Feedback>,
    sent: Instant,
}

impl Ticket {
    pub(super) fn finished(&self) {
        self.feedback.finished.fetch_add(1, Relaxed);
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let us = self.sent.elapsed().as_micros() as u64;
        let bin = MS.partition_point(|ms| ms.saturating_mul(1000) < us);
        self.feedback.age[bin].fetch_add(1, Relaxed);
        self.feedback.retired.fetch_add(1, Relaxed);
    }
}

pub(super) struct Admission {
    feedback: Arc<Feedback>,
    issued: u64,
    since: Instant,
    limit: usize,
    p90: u64,
    pressured: bool,
    pub sorted_lead: DVec2,
    pub needs_order: bool,
    pub frame: Dispatch,
}

#[derive(Default)]
pub(super) struct Dispatch {
    pub mode: u8,
    pub sent: usize,
    pub allowed: usize,
    pub reserved: usize,
    pub queued: usize,
    pub deferred: usize,
    pub late: usize,
    pub slot_busy: bool,
}

impl Default for Admission {
    fn default() -> Self {
        Self {
            feedback: Arc::default(),
            issued: 0,
            since: Instant::now(),
            limit: 4096,
            p90: 0,
            pressured: false,
            sorted_lead: DVec2::ZERO,
            needs_order: false,
            frame: Dispatch::default(),
        }
    }
}

impl Admission {
    pub fn begin(&mut self) {
        self.frame = Dispatch { mode: setting("core:stream_admission", 2.0) as u8, ..Default::default() };
        let elapsed = self.since.elapsed();
        if elapsed < Duration::from_millis(200) {
            return;
        }
        self.since = Instant::now();
        // A completion contributes to exactly one window, even across worker races.
        let bins = self.feedback.age.each_ref().map(|n| n.swap(0, Relaxed));
        let n = bins.iter().sum::<u64>();
        if n > 0 {
            let mut count = 0;
            for (ms, freq) in MS.into_iter().zip(bins) {
                count += freq;
                if count * 10 >= n * 9 {
                    self.p90 = ms;
                    break;
                }
            }
            // Target about 128 ms of retirements, including readback. Shrink
            // only after a slow window. Sparse demand alone isn't congestion.
            if self.p90 > 128 {
                let target = (n as f64 * 0.128 / elapsed.as_secs_f64()) as usize;
                self.limit = target.clamp(self.limit * 3 / 4, self.limit).max(MIN);
            } else if self.pressured && self.p90 <= 96 {
                self.limit = (self.limit + self.limit / 4).min(MAX);
            }
        } else if self.in_flight() == 0 {
            self.limit = 4096;
            self.p90 = 0;
        }
        self.pressured = false;
    }

    fn in_flight(&self) -> usize {
        self.issued.saturating_sub(self.feedback.retired.load(Relaxed)) as usize
    }

    pub fn ticket(&mut self, sent: Instant) -> Option<Ticket> {
        if self.frame.mode == 0 {
            return None;
        }
        self.issued += 1;
        Some(Ticket { feedback: self.feedback.clone(), sent })
    }

    pub fn plan(&mut self, queued: usize, max: usize, view: (IVec2, i32)) -> Plan {
        let (a, b) = ahead::points();
        let predict = setting("core:stream_predict", 1.0) != 0.0 && b != a;
        let delay = self.p90.clamp(48, 256) as f64 / 1000.0;
        let velocity = ahead::velocity();
        let shift = if predict {
            (DVec2::new(velocity.x, velocity.z) * delay).clamp_length_max(a.distance(b))
        } else {
            DVec2::ZERO
        };
        // On fast flights a chunk boundary can enqueue over a thousand cubes
        // at once. Zero is an idle window with no retirements yet, so
        // pace the first moving batch too. Slow or overloaded queues can
        // still catch up, and urgent jobs retain their separate reserve.
        let active = self.frame.mode != 0 && view.1 > 0 && super::terrain::cube_queue_near();
        let enforce = active && self.frame.mode == 2;
        let burst = if enforce && predict && self.p90 <= 64 && queued <= self.limit {
            setting("core:stream_burst", 384.0) as usize
        } else {
            0
        };
        let pending = self.in_flight();
        let regular = self.limit.saturating_sub(pending).min(max);
        let reserve = (self.limit + RESERVE).saturating_sub(pending).min(max);
        self.pressured |= active && queued > regular;
        let regular = if burst == 0 { regular } else { regular.min(burst) };
        let reserve = reserve.min(regular + RESERVE);
        self.frame.queued = queued;
        self.frame.allowed = if active { regular } else { max };
        Plan {
            center: view.0,
            radius: view.1,
            stretch: (a, b),
            shift,
            predict,
            regular: if enforce { regular } else { max },
            ceiling: if enforce { reserve } else { max },
        }
    }

    pub fn trace(
        &self,
        id: u64,
        uploads: &Uploads,
        settle: &SettleStats,
        meshes: usize,
        columns: usize,
        CoverTrace { near, fallback, bare, fading, outside, handover, inner, ring_blocks }: CoverTrace,
        [far_us, far_writes, far_bytes, far_flags]: [u64; 4],
        [promote_us, promote_ready, promote_done, records_us]: [u64; 4],
    ) {
        let f = &self.frame;
        let predict = setting("core:stream_predict", 1.0) as u8;
        let paced = setting("core:stream_uploads", 1.0) as u8;
        let [drop_queue, drop_unpack, drop_finish, early] = super::terrain::drop_counts();
        let made = super::terrain::CUBES_MADE.load(Relaxed);
        let gone = super::terrain::CUBES_MADE_GONE.load(Relaxed);
        let retired = self.feedback.retired.load(Relaxed);
        let finished = self.feedback.finished.load(Relaxed);
        let column_cycles = uploads.column_cycles.unwrap_or(0);
        let column_us = uploads.column_us;
        let p90 = if self.p90 == u64::MAX { 513 } else { self.p90 };
        log::info!(target: "frame",
            "STREAM1 {id} predict={predict} paced={paced} near={near} fallback={fallback} bare={bare} drop_queue={drop_queue} drop_unpack={drop_unpack} drop_finish={drop_finish} early={early} made={made} gone={gone} mode={} limit={} allowed={} queued={} sent={} reserved={} late_rank={} slot_busy={} issued={} retired={} finished={} age90_ms={p90} mesh_queue={meshes} column_queue={columns} tint_read_us={} tint_write_us={} tint_bytes={} tint_skip={} tint_stale={} tint_pending={} mesh_bytes={} mesh_us={} prepare_us={} mesh_limited={} tint_clear_columns={} tint_clear_writes={} settle_us={} settle_slice_us={} settle_cubes={} settle_pending={} near_us={} collect_us={} near_upload_us={} near_count={} remesh_count={} mesh_waiting={} far_us={far_us} far_writes={far_writes} far_bytes={far_bytes} far_flags={far_flags} promote_us={promote_us} promote_ready={promote_ready} promote_done={promote_done} records_us={records_us} ring_blocks={ring_blocks} fallback_fade={fading} fallback_outer={outside} fallback_edge={handover} fallback_inner={inner} column_us={column_us} column_cycles={column_cycles} deferred={}",
            f.mode, self.limit, f.allowed, f.queued, f.sent, f.reserved, f.late, f.slot_busy as u8,
            self.issued, retired, finished, uploads.read_us, uploads.write_ns / 1000, uploads.bytes, uploads.skipped,
            uploads.stale, uploads.pending, uploads.mesh_bytes, uploads.mesh_us, uploads.prepare_us, uploads.limited as u8,
            uploads.clear_columns, uploads.clear_writes,
            settle.elapsed.as_micros(), settle.longest.as_micros(), settle.cubes, settle.pending,
            uploads.near_us, uploads.collect_us, uploads.near_upload_us, uploads.near_count, uploads.remesh_count, uploads.waiting, f.deferred);
    }
}

pub(super) struct Plan {
    center: IVec2,
    radius: i32,
    stretch: (DVec2, DVec2),
    shift: DVec2,
    pub predict: bool,
    pub regular: usize,
    pub ceiling: usize,
}

impl Plan {
    pub fn lead(&self) -> DVec2 {
        self.stretch.1 - self.stretch.0
    }

    pub fn urgent(&self, p: IVec3) -> bool {
        (IVec2::new(p.x, p.z) - self.center).abs().max_element() <= 3
    }

    // Defer likely-to-expire columns by ordering only. A reversal, stop or
    // spare capacity can use them immediately without a cancel/re-request loop.
    pub fn rank(&self, p: IVec3, prioritize: bool) -> (u8, i64, std::cmp::Reverse<i32>) {
        let d = (IVec2::new(p.x, p.z) - self.center).as_dvec2();
        let late = self.predict && d.dot(self.shift) < 0.0
            && (d - self.shift / 16.0).length_squared() > f64::from(self.radius + 2).powi(2);
        let tier = if prioritize && self.urgent(p) {
            0
        } else if late {
            2
        } else {
            1
        };
        (tier, super::terrain_gpu::cube_score(p, self.stretch), std::cmp::Reverse(p.y))
    }
}

#[derive(Default)]
pub(super) struct SettleStats {
    pub cubes: usize,
    pub elapsed: Duration,
    pub longest: Duration,
    pub pending: usize,
}

/// Each far-covered probe belongs to exactly one category. The moving
/// handover band is expected to contain mixed detail, even on a cache hit.
#[derive(Default)]
pub(super) struct CoverTrace {
    pub near: usize,
    pub fallback: usize,
    pub bare: usize,
    pub fading: usize,
    pub outside: usize,
    pub handover: usize,
    pub inner: usize,
    pub ring_blocks: u32,
}

/// Diagnostic only. Compare with elapsed time to spot long waits or
/// descheduling. Cycles are not a clock and must not be converted to seconds.
#[cfg(windows)]
pub(super) fn thread_cycles() -> Option<u64> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn QueryThreadCycleTime(thread: *mut std::ffi::c_void, cycles: *mut u64) -> i32;
    }
    let mut cycles = 0;
    // SAFETY: the current-thread pseudo-handle is valid during this call,
    // and the output points to a live, writable u64.
    (unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) } != 0).then_some(cycles)
}

#[cfg(not(windows))]
pub(super) fn thread_cycles() -> Option<u64> {
    None
}

#[derive(Default)]
pub(super) struct Uploads {
    pub column_us: u128,
    pub column_cycles: Option<u64>,
    pub read_us: u128,
    pub write_ns: u128,
    pub clear_columns: usize,
    pub clear_writes: usize,
    pub bytes: usize,
    pub skipped: usize,
    pub stale: usize,
    pub pending: usize,
    pub mesh_bytes: usize,
    pub mesh_us: u128,
    pub near_us: u128,
    pub collect_us: u128,
    pub near_upload_us: u128,
    pub near_count: usize,
    pub remesh_count: usize,
    pub waiting: usize,
    pub prepare_us: u128,
    pub limited: bool,
}

pub(super) fn mesh_bytes(r: &super::world::MeshResult) -> usize {
    let mesh = &r.mesh;
    mesh.faces.iter().map(|v| v.len() * 16).sum::<usize>()
        + mesh.quads.iter().map(|v| v.len() * 32).sum::<usize>()
        + mesh.lights.len() * 8
}
