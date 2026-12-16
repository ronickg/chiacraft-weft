//! Draws meshed cubes. All face records live in a few big storage-buffer pages; each frame the CPU
//! culls cubes and writes one indirect draw per (cube, layer) plus the cube origin it uses.
//! Cubes of moving structures are meshed in the structure's own coordinates and drawn moved
//! by its pose (an offset per structure, `origin.w` in the shader): a block placed on one
//! remeshes only its cube.

use glam::{DVec3, IVec2, IVec3, Mat4, Vec3, Vec4};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use weft_render::*;

use super::mesher::Mesh;
use super::textures::GameTextures;
use crate::content::Content;

pub(super) mod far_lod;
mod horizon;
mod rt;
pub use crate::gpu_layout::Globals;

/// Initial atlas upload. Keep partially filled texture indices out of tile
/// records and the GPU terrain description, even if a world reload interrupts it.
struct ForestUpload {
    remaining: std::vec::IntoIter<Vec<Vec<u8>>>,
    textures: Vec<(TextureId, u32)>,
}

const FACE_WORDS: u32 = 4;
const QUAD_WORDS: u32 = 8;
const PAGE_BYTES: u64 = 64 << 20;
/// upstream Weft: bound LOD geometry independently of the full-detail terrain faces sharing its pool.
// This includes pressure from textures, render targets and other GPU work.
// Adjust only the reclaimable terrain cache, through its existing eviction path.
static LOD_PERCENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(100);

fn next_share(percent: usize, budget: u64, used: u64) -> usize {
    let free = budget.saturating_sub(used);
    if free < budget / 10 {
        percent.saturating_sub(10).max(50)
    } else if free > budget / 5 {
        (percent + 5).min(100)
    } else {
        percent
    }
}

pub(super) fn poll_budget(gpu: &dyn Backend) {
    use std::sync::atomic::Ordering::Relaxed;
    use std::time::{Duration, Instant};
    thread_local! { static LAST: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) }; }
    LAST.with(|last| {
        if last
            .get()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        last.set(Some(Instant::now()));
        let read = |name| crate::config::try_by_name(name).map_or(0.0, crate::config::get);
        let auto = read("core:gpu_budget") != 0.0 && read("core:lod_face_mb") == 0.0;
        let percent = if let Some((budget, used)) = auto.then(|| gpu.memory_budget()).flatten() {
            let share = next_share(LOD_PERCENT.load(Relaxed), budget, used);
            log::info!(target: "frame", "VRAM1 budget={budget} used={used} lod_percent={share}");
            share
        } else {
            100
        };
        LOD_PERCENT.store(percent, Relaxed);
    });
}

/// chiacraft (farevict, 12-07, LOD study #2): upstream's fixed 192 MiB, now the floor of `lod_face_bytes`.
const LOD_FACE_BYTES: usize = 192 << 20;
/// chiacraft (farevict, 12-07, LOD study #2): the far-tile face memory, `core:lod_face_mb`, or with 0 by the
/// GPU: a sixteenth of its own memory (`core:gpu_memory_mb`, Vulkan), 192 MiB to 2 GiB (the 5090's 32 GB
/// 2 GiB, a 6 GB laptop 384 MiB), 512 MiB where it is not known (Metal), upstream's 192 MiB on a phone.
/// Pages are taken as tiles need them, so a bigger cap costs memory only when the view asks for more.
/// Upstream's 192 MiB for every GPU held far detail down (far_detail 6 and 8 dropped, 11-xx) and freed
/// land the camera would fly back over.
fn lod_selection_bytes() -> usize {
    let read = |name: &str| crate::config::try_by_name(name).map_or(0.0, crate::config::get);
    let set = read("core:lod_face_mb");
    if set > 0.0 {
        return ((set as usize) << 20).max(64 << 20);
    }
    let base = match read("core:gpu_memory_mb") as usize {
        _ if cfg!(target_os = "android") => LOD_FACE_BYTES,
        0 => 512 << 20,
        mb => ((mb / 16) << 20).clamp(LOD_FACE_BYTES, 2048 << 20),
    };
    let percent = LOD_PERCENT.load(std::sync::atomic::Ordering::Relaxed);
    (base / 100 * percent + base % 100 * percent / 100).max(64 << 20)
}
/// Keep extra space for tiles that were just visible, without spending it on
/// finer picks. On a 6 GiB GPU a 512-chunk turn can otherwise evict the
/// previous view before its replacement even finishes uploading.
pub(super) fn lod_face_bytes() -> usize {
    let selected = lod_selection_bytes();
    let read = |name: &str| crate::config::try_by_name(name).map_or(0.0, crate::config::get);
    if !cfg!(target_os = "android")
        && read("core:lod_face_mb") == 0.0
        && read("core:gpu_class") == 2.0
        && (4096..=8192).contains(&(read("core:gpu_memory_mb") as usize))
    {
        selected + (selected * 2 / 3).min(256 << 20)
    } else {
        selected
    }
}

pub(super) fn lod_selection_quads() -> usize {
    lod_selection_bytes() / (FACE_WORDS as usize * 4)
}

/// chiacraft (ringbudget): the far-tile budget in quads, for lod.rs's log.
pub(super) fn lod_budget_quads() -> usize {
    lod_face_bytes() / (FACE_WORDS as usize * 4)
}
/// How far from the camera, in blocks, translucent quads are kept sorted far to near. Past that
/// overlaps are too small to tell.
const SORT_REACH: f64 = 48.0;
/// Translucent quads re-sorted in one go up to which the frame thread sorts them itself
/// (`sort_translucent`), not the pool.
const PARALLEL_SORT: usize = 16_384;
/// chiacraft (frame-passes, 12-07): translucent cubes nearer than this (blocks from the eye to
/// their middle) are sorted again on every block the eye crosses; farther ones by
/// `core:sort_far_step`.
const SORT_NEAR: f64 = 24.0;

/// `core:sort_far_step` (chiacraft, frame-passes): blocks the eye moves before a translucent cube
/// past `SORT_NEAR` is sorted again (0: every block, as before). Read once.
fn sort_far_step() -> i32 {
    static V: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *V.get_or_init(|| crate::config::try_by_name("core:sort_far_step").map_or(4, |id| crate::config::get(id) as i32))
}

/// `core:shadow_list_share` (chiacraft, frame-passes): the near cascade's see-through records
/// handed to the tint pass after it (off: it walks every region again). Read once.
fn shadow_list_share() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::try_by_name("core:shadow_list_share").is_none_or(|id| crate::config::get(id) != 0.0))
}
/// A cube holds at most 6 * 4096 faces; plants and boxes add a few quads per block.
const MAX_QUADS_PER_DRAW: u32 = 6 * 4096 * 2;

#[derive(Clone, Copy)]
struct Alloc {
    page: u32,
    offset: u32,
    len: u32,
}

struct Pool {
    words: u32,
    /// chiacraft (memory-leaks, 12-06): a page given back (`release_empty`) leaves a hole (`None`)
    /// the next new page fills, so live allocations keep their page numbers.
    pages: Vec<Option<(BufferId, FreeList)>>,
    label: &'static str,
}

/// Free ranges of a page by start and by (length, start): best fit and merging with the
/// neighbors in log time. A big edit frees and allocates tens of thousands of ranges at once,
/// which a scanned list took seconds for.
#[derive(Default)]
struct FreeList {
    by_start: std::collections::BTreeMap<u32, u32>,
    by_len: std::collections::BTreeSet<(u32, u32)>,
}

impl FreeList {
    fn add(&mut self, start: u32, len: u32) {
        self.by_start.insert(start, len);
        self.by_len.insert((len, start));
    }

    fn take(&mut self, start: u32, len: u32) {
        self.by_start.remove(&start);
        self.by_len.remove(&(len, start));
    }
}

impl Pool {
    fn records_per_page(&self) -> u32 {
        (PAGE_BYTES / (self.words as u64 * 4)) as u32
    }

    /// upstream Weft: `alloc`, or none for more than a page.
    fn try_alloc(&mut self, gpu: &mut dyn Backend, n: u32) -> Option<Alloc> {
        (n <= self.records_per_page()).then(|| self.alloc(gpu, n))
    }

    fn buffer(&self, page: u32) -> BufferId {
        self.pages[page as usize]
            .as_ref()
            .expect("a live allocation's page")
            .0
    }

    /// Any page's buffer (a placeholder binding), none before the first.
    fn any_buffer(&self) -> Option<BufferId> {
        self.pages.iter().flatten().next().map(|p| p.0)
    }

    /// Pages held and how many hold nothing (the memory lines).
    fn page_counts(&self) -> (usize, usize) {
        let per = self.records_per_page();
        let held = self.pages.iter().flatten().count();
        let empty = self
            .pages
            .iter()
            .flatten()
            .filter(|(_, free)| free.by_start.get(&0) == Some(&per))
            .count();
        (held, empty)
    }

    /// chiacraft (memory-leaks, 12-06): upstream Weft gives every empty page back each update; ours kept
    /// them all, so after a long flight or teleports the pool stayed at its high-water mark (64 MB a
    /// page, light-memory study). Here the empty pages past `spare` are given back, at most one a call
    /// (one buffer freed a frame, no hitch), the highest first; `spare` empty ones stay for the next
    /// burst so a page isn't freed and made again over and over.
    fn release_empty(&mut self, gpu: &mut dyn Backend, spare: usize) -> bool {
        let per = self.records_per_page();
        let empty: Vec<usize> = self
            .pages
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.as_ref()
                    .is_some_and(|(_, free)| free.by_start.get(&0) == Some(&per))
            })
            .map(|(i, _)| i)
            .collect();
        if empty.len() <= spare {
            return false;
        }
        let i = *empty.last().unwrap();
        let (buffer, _) = self.pages[i].take().unwrap();
        gpu.destroy_buffer(buffer);
        while self.pages.last().is_some_and(Option::is_none) {
            self.pages.pop();
        }
        true
    }

    /// Keep the layer order and allocate once per mesh. Time the allocator
    /// separately from the copies so a new page is distinguishable from staging.
    fn upload_layers<const N: usize>(&mut self, gpu: &mut dyn Backend, count: u32, layers: &[Vec<[u32; N]>]) -> Alloc
    where
        [u32; N]: bytemuck::Pod,
    {
        debug_assert_eq!(self.words as usize, N);
        let trace = log::log_enabled!(target: "frame", log::Level::Info);
        let start = trace.then(std::time::Instant::now);
        let a = self.alloc(gpu, count);
        let allocated = trace.then(std::time::Instant::now);
        let page = self.buffer(a.page);
        let mut at = a.offset as u64 * N as u64 * 4;
        for layer in layers.iter().filter(|v| !v.is_empty()) {
            let data = bytemuck::cast_slice(layer);
            gpu.write_buffer(page, at, data);
            at += data.len() as u64;
        }
        if let (Some(start), Some(allocated)) = (start, allocated)
            && start.elapsed().as_micros() >= 1000
        {
            log::info!(target: "frame", "MESHWRITE1 {} page={} bytes={} alloc_us={} write_us={}",
                self.label, a.page, count as usize * N * 4, allocated.duration_since(start).as_micros(), allocated.elapsed().as_micros());
        }
        a
    }

    fn alloc(&mut self, gpu: &mut dyn Backend, n: u32) -> Alloc {
        let per = self.records_per_page();
        assert!(n <= per, "mesh larger than a page");
        for (pi, (_, free)) in self
            .pages
            .iter_mut()
            .enumerate()
            .filter_map(|(i, p)| Some((i, p.as_mut()?)))
        {
            if let Some(&(len, start)) = free.by_len.range((n, 0)..).next() {
                free.take(start, len);
                if len > n {
                    free.add(start + n, len - n);
                }
                return Alloc { page: pi as u32, offset: start, len: n };
            }
        }
        let _span = crate::diag::span("mesh pool/new page");
        let buf = gpu.create_buffer(PAGE_BYTES, usage::STORAGE, self.label);
        let mut free = FreeList::default();
        if per > n {
            free.add(n, per - n);
        }
        let page = if let Some(i) = self.pages.iter().position(Option::is_none) {
            self.pages[i] = Some((buf, free));
            i
        } else {
            self.pages.push(Some((buf, free)));
            self.pages.len() - 1
        };
        Alloc { page: page as u32, offset: 0, len: n }
    }

    fn free(&mut self, a: Alloc) {
        let free = &mut self.pages[a.page as usize]
            .as_mut()
            .expect("a live allocation's page")
            .1;
        let (mut start, mut len) = (a.offset, a.len);
        if let Some((&s, &l)) = free
            .by_start
            .range(..start)
            .next_back()
            .filter(|(s, l)| **s + **l == start)
        {
            free.take(s, l);
            (start, len) = (s, l + len);
        }
        if let Some(&l) = free.by_start.get(&(start + len)) {
            free.take(start + len, l);
            len += l;
        }
        free.add(start, len);
    }
}

#[derive(Clone, Copy)]
struct GpuMesh {
    /// Its places in `CubeTable`, none for `u32::MAX`.
    slots: [u32; 6],
    faces: Option<Alloc>,
    /// Per layer (`mesher::LAYERS`), per direction rank (see `mesher::DIR_RANK`).
    face_counts: [[u32; 6]; 4],
    quads: Option<Alloc>,
    quad_counts: [u32; 4],
    /// chiacraft: per layer, the box its records take (`mesher::Mesh::bounds`).
    bounds: [super::mesher::Bounds; 4],
}

#[derive(Clone, Copy)]
pub struct Camera {
    pub pos: DVec3,
    pub yaw: f32,
    pub pitch: f32,
    pub fov: f32,
    /// Walking sway in view space: offset, roll and extra pitch (vanilla's view bobbing).
    pub bob: (Vec3, f32, f32),
}

impl Camera {
    pub fn forward(&self) -> Vec3 {
        crate::physics::look_dir(self.yaw, self.pitch).as_vec3()
    }

    /// The walking sway alone, in view space: the world moves by it, and so does the hand.
    pub fn bobbing(&self) -> Mat4 {
        let (offset, roll, pitch) = self.bob;
        Mat4::from_translation(offset) * Mat4::from_rotation_z(roll) * Mat4::from_rotation_x(pitch)
    }

    pub fn view(&self) -> Mat4 {
        self.bobbing() * glam::camera::rh::view::look_to_mat4(Vec3::ZERO, self.forward(), Vec3::Y)
    }

    /// The projection the world is drawn with: `proj_plain` moved by this frame's jitter
    /// (`post::jitter`, a fraction of a pixel; none without temporal anti-aliasing).
    pub fn proj(&self, aspect: f32) -> Mat4 {
        let mut m = self.proj_plain(aspect);
        let j = crate::post::jitter();
        if j != glam::Vec2::ZERO {
            // Clip x and y moved by j times w: the whole image moved by j in NDC.
            for c in [&mut m.x_axis, &mut m.y_axis, &mut m.z_axis, &mut m.w_axis] {
                c.x += j.x * c.w;
                c.y += j.y * c.w;
            }
        }
        m
    }

    /// The projection without the jitter.
    pub fn proj_plain(&self, aspect: f32) -> Mat4 {
        // Y-up clip space: naga already flips Y for Vulkan.
        glam::camera::rh::proj::directx::perspective_infinite_reverse(self.fov.to_radians(), aspect, 0.05)
    }
}

/// One indirect draw: kind (0 faces, 1 quads, 3 distant terrain), layer, page, arguments, cube origin (w: offset
/// index), cube center relative to the camera.
/// chiacraft: and the box its records take in the cube (`mesher::Bounds`; translucent draws are
/// tested by it, `core:tight_cull`).
type DrawRecord = (u8, u8, u32, DrawIndexedArgs, [i32; 4], Vec3, super::mesher::Bounds);

// Shadow records need only the indirect arguments and per-draw origin.
// Group them as they are emitted instead of sorting full world records,
// including centers and mesh bounds, for each cascade.
#[derive(Default)]
struct ShadowBatches {
    pages: Vec<Vec<(DrawIndexedArgs, [i32; 4])>>,
    stride: usize,
    len: u32,
}

impl ShadowBatches {
    fn reset(&mut self, stride: usize) {
        for bucket in &mut self.pages {
            bucket.clear();
        }
        self.stride = stride.max(1);
        self.len = 0;
    }

    fn push(&mut self, kind: u8, layer: u8, page: u32, args: DrawIndexedArgs, origin: [i32; 4]) {
        debug_assert!(page < self.stride as u32 && layer < 3);
        let i = (kind as usize * 3 + layer as usize) * self.stride + page as usize;
        if i >= self.pages.len() {
            self.pages.resize_with(i + 1, Vec::new);
        }
        self.pages[i].push((args, origin));
        self.len += 1;
    }
}

/// chiacraft (farrec, 12-07): a run of far draw records: (see-through, kind, layer, page), the order
/// `draw` puts them in (opaque first), and its records with their boxes.
type FarKey = (bool, u8, u8, u32);
type FarBucket = (FarKey, Vec<(DrawRecord, [i32; 6])>);
/// One fading tile's morph grid and the (bucket, index) of each record it drew.
type FarMorph = (Vec<(u32, u32)>, std::sync::Arc<[i32]>);

/// chiacraft (farrec): far tiles a chunk of `far_records`' work takes (`core:far_records_parallel`; fewer
/// tiles than this stay on the frame thread).
const FAR_CHUNK: usize = 256;

/// chiacraft (farrec): `core:far_records_parallel`, far tiles' draw records made in chunks on `far_records`
/// (on); off: all on the frame thread, as before (the same records either way).
fn far_records_parallel() -> bool {
    crate::config::try_by_name("core:far_records_parallel").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (prehelp, 12-08): `core:near_frame_helpers`, the world draw's near cull, run counts and writes on
/// `crate::frame_par` (on); off: on the global pool, the frame thread asleep until they are done, as before.
fn near_frame_helpers() -> bool {
    crate::config::try_by_name("core:near_frame_helpers").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (lod-redesign, 12-10): `core:trans_sort_frame`, the world draw's translucent records sorted on the
/// frame thread (on), never waiting on the global pool; off: rayon's parallel sort, as before.
fn trans_sort_frame() -> bool {
    crate::config::try_by_name("core:trans_sort_frame").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (farhelp, 12-08): `core:far_frame_helpers`, the parallel far work (`core:far_records_parallel`)
/// on `crate::frame_par`, the frame thread taking chunks itself and never sleeping (on); off: on `far_records`
/// with the frame thread waiting asleep, as before (it woke 10-40 ms late with meshing on every core).
fn far_frame_helpers() -> bool {
    crate::config::try_by_name("core:far_frame_helpers").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (farrec2): `core:far_cover_cache` (on) and its debug check `core:far_cover_check` (off).
fn far_cover_cache() -> bool {
    crate::config::try_by_name("core:far_cover_cache").is_none_or(|id| crate::config::get(id) != 0.0)
}
fn far_cover_check() -> bool {
    crate::config::try_by_name("core:far_cover_check").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (farrec2, 12-07, R2 of `reports/cpu-offload-status-2026-12-07.md`): a far tile's cover test as
/// last found: its heights and spill when asked, what `lod::cover_scan` said and whether those columns
/// were done fading in. Asked again when a column it rests on changes (`CoverCache::index`).
#[derive(Clone, Copy)]
struct CoverEntry {
    tile: (i32, i32, i32),
    cover: super::lod::Cover,
    settled: bool,
}

/// chiacraft (farrec2): every far tile's `CoverEntry`, and by mask column the tiles whose entry read it
/// (a covered tile: all its columns; one not: the column it failed on). `Lod::update_mask` hands over the
/// columns it changed (`WorldRenderer::lod_mask_dirty`), whose tiles are dropped here.
#[derive(Default)]
struct CoverCache {
    entries: FxHashMap<super::lod::TileKey, CoverEntry>,
    index: FxHashMap<IVec2, Vec<super::lod::TileKey>>,
    listed: usize,
    // Reuse small reverse lists across column invalidations and mask shifts.
    spare: Vec<Vec<super::lod::TileKey>>,
}

impl CoverCache {
    fn clear(&mut self) {
        self.entries.clear();
        for (_, mut tiles) in self.index.drain() {
            if self.spare.len() < 4096 && tiles.capacity() <= 16 {
                tiles.clear();
                self.spare.push(tiles);
            }
        }
        self.listed = 0;
    }

    /// Drops the entries resting on `cols`, adding the tiles whose entry went to `dropped` (`FarSignals`).
    fn forget(&mut self, cols: &[IVec2], dropped: &mut Vec<super::lod::TileKey>) {
        for col in cols {
            if let Some(mut tiles) = self.index.remove(col) {
                self.listed -= tiles.len();
                for t in tiles.drain(..) {
                    if self.entries.remove(&t).is_some() {
                        dropped.push(t);
                    }
                }
                if self.spare.len() < 4096 && tiles.capacity() <= 16 {
                    self.spare.push(tiles);
                }
            }
        }
    }

    fn insert(&mut self, key: super::lod::TileKey, e: CoverEntry) {
        use super::lod::Cover;
        let mut list = |col: IVec2| {
            let tiles = self.index.entry(col).or_insert_with(|| self.spare.pop().unwrap_or_default());
            // A sibling column can invalidate the entry while this link survives.
            // Only one link is needed to invalidate it again.
            if tiles.len() > 16 || !tiles.contains(&key) {
                tiles.push(key);
                self.listed += 1;
            }
        };
        match e.cover {
            Cover::Covered(first, last, _) => {
                for z in first.y..=last.y {
                    for x in first.x..=last.x {
                        list(IVec2::new(x, z));
                    }
                }
            }
            Cover::Fails(col) => list(col),
            Cover::Never => {}
        }
        self.entries.insert(key, e);
    }
}

/// chiacraft (farsig, 12-08, for R4's GPU `FarTable`, `core:far_gpu_table`): what changed under the far
/// tiles since the previous `draw`, made each frame before the far loop (`WorldRenderer::far_signals`).
/// A tile the table holds goes back to the CPU loop when it shows up in `changed` or `cover_dropped`,
/// when `hidden_gen` moved and its `behind` differs, or when `globals_changed` (drop all).
#[derive(Default)]
#[allow(dead_code)] // read by R4's FarTable
struct FarSignals {
    /// Tiles uploaded or removed (`set_cpu_lod`, `remove_cpu_lod`), in order, repeats kept.
    changed: Vec<super::lod::TileKey>,
    /// Tiles whose `CoverEntry` was dropped over the mask columns that changed (`CoverCache::forget`).
    cover_dropped: Vec<super::lod::TileKey>,
    /// Bumped whenever `lod_hidden` (behind nearer far land) was replaced or dropped. A tile left out of it
    /// on its upload moves nothing here: it is in `changed`.
    hidden_gen: u64,
    /// The settings every far record is made under (`KeptGlobals`) changed this frame.
    globals_changed: bool,
}

/// Camera-independent tile data shared by CPU draws and GPU table preparation.
struct FarStatic {
    alloc: (u32, u32),
    ys: (i32, i32, i32),
    counts: super::lod::Counts,
    behind: bool,
}

/// The far tiles' quads, counts per part and side, heights and spill (`WorldRenderer::lod`).
type FarTiles = FxHashMap<super::lod::TileKey, (Alloc, super::lod::Counts, (i32, i32), i32)>;

fn far_static(tiles: &FarTiles, hidden: Option<&HorizonCache>, key: super::lod::TileKey) -> Option<FarStatic> {
    let &(a, counts, (y0, y1), spill) = tiles.get(&key)?;
    Some(FarStatic {
        alloc: (a.page, a.offset),
        ys: (y0, y1, spill),
        counts,
        behind: hidden.is_some_and(|c| c.hidden.contains(&key)),
    })
}

/// chiacraft (far-gpu-table): far tiles put into the table a frame at most (each may scan its cover).
const FAR_TABLE_PUTS: usize = 1024;

/// chiacraft (farkept): `core:far_records_kept` (off until measured) and `core:far_giveup_probe` (on).
fn far_records_kept() -> bool {
    crate::config::try_by_name("core:far_records_kept").is_some_and(|id| crate::config::get(id) != 0.0)
}
fn far_giveup_probe() -> bool {
    crate::config::try_by_name("core:far_giveup_probe").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (farkept, 12-07, option A of `far-records-r2-design-1207.md`): what a far tile's records
/// were made from; while every one stays the same, so do its records but for the camera offset.
#[derive(Clone, Copy, PartialEq)]
struct KeptInputs {
    alloc: (u32, u32),
    ys: (i32, i32, i32),
    counts: super::lod::Counts,
    fade: u32,
    ground_kind: u8,
    covered: bool,
    behind: bool,
    seen: [bool; 6],
    near_cubes: bool,
}

/// chiacraft (farkept): a far tile's draw records with `origin` in cubes from the world's (not the
/// camera's) and what they added to the counts. Its `center` and box are the frame's.
struct KeptTile {
    inputs: KeptInputs,
    recs: Vec<(u8, u8, u32, DrawIndexedArgs, [i32; 4])>,
    drawn: u64,
    kind: [u64; 3],
    horizon: u64,
}

/// chiacraft (farkept): the settings every kept record was made under; a change starts over.
type KeptGlobals = (bool, i32, u32, bool, bool, bool);

/// chiacraft (farrec): what the far tiles drew, per frame (`WorldRenderer::lod_drawn` and the rest).
#[derive(Default)]
struct FarSums {
    drawn: u64,
    drawn_level: [u64; 8],
    drawn_kind: [u64; 3],
    giveup_kind: [u64; 3],
    horizon_quads: u64,
    mask_level: [u64; 8],
    coverable_level: [u64; 8],
    /// chiacraft (farrec2): tiles whose cover was scanned this frame, and (`core:far_cover_check`) tiles
    /// whose cached cover differed from a fresh one.
    cover_scans: u64,
    cover_wrong: u64,
    kept_hits: u64,
}

/// chiacraft (farrec): one chunk of far tiles' draw records, by run, in the order its tiles came.
#[derive(Default)]
struct FarChunk {
    promotions: Vec<(super::lod::TileKey, super::far_table::FarFacts)>,
    buckets: Vec<FarBucket>,
    /// The bucket the last record went to (a tile's records mostly share one).
    last: usize,
    /// Where the current tile's records went (bucket, index), for its morph slot (`mark`).
    cur: Vec<(u32, u32)>,
    /// A fading tile's records and its height grid: its morph slot is set in `join`, in tile order.
    morphs: Vec<FarMorph>,
    sums: FarSums,
    /// chiacraft (farrec2): cover tests made this frame, for `CoverCache` once the chunks are joined.
    cover_new: Vec<(super::lod::TileKey, CoverEntry)>,
    /// chiacraft (farkept): tiles whose records were made anew this frame, for `lod_kept`; and how many
    /// were reused.
    kept_new: Vec<(super::lod::TileKey, KeptTile)>,
    /// chiacraft (lodall, 12-07, `frame` debug): when the chunk started after the records began, how
    /// long it took, its tiles, and its slowest tile (ms, key), for the `far records slow` line.
    probe: Option<(f32, f32, usize, f32, Option<super::lod::TileKey>)>,
}

impl FarChunk {
    /// A new tile begins.
    fn mark(&mut self) {
        self.cur.clear();
    }

    fn push(&mut self, r: (DrawRecord, [i32; 6])) {
        let key = (r.0.1 == 2, r.0.0, r.0.1, r.0.2);
        let b = if self.buckets.get(self.last).is_some_and(|b| b.0 == key) {
            self.last
        } else if let Some(b) = self.buckets.iter().position(|b| b.0 == key) {
            b
        } else {
            self.buckets.push((key, Vec::new()));
            self.buckets.len() - 1
        };
        self.last = b;
        self.cur.push((b as u32, self.buckets[b].1.len() as u32));
        self.buckets[b].1.push(r);
    }

    /// The chunks as one list of runs in draw order, each near to far (ties in tile order, as the one
    /// stable sort over every record did), the fading tiles' grids in slot order (the first
    /// `MORPH_MASK` in tile order get one) and the counts summed.
    fn join(mut chunks: Vec<FarChunk>, parallel: bool) -> (Vec<FarBucket>, Vec<std::sync::Arc<[i32]>>, FarSums) {
        use crate::gpu_layout::lod_draw::{MORPH_MASK, MORPH_SHIFT};
        let mut sums = FarSums::default();
        let mut morphs: Vec<std::sync::Arc<[i32]>> = Vec::new();
        for c in &mut chunks {
            let s = &c.sums;
            sums.drawn += s.drawn;
            sums.horizon_quads += s.horizon_quads;
            sums.cover_scans += s.cover_scans;
            sums.cover_wrong += s.cover_wrong;
            sums.kept_hits += s.kept_hits;
            for k in 0..8 {
                sums.drawn_level[k] += s.drawn_level[k];
                sums.mask_level[k] += s.mask_level[k];
                sums.coverable_level[k] += s.coverable_level[k];
            }
            for k in 0..3 {
                sums.drawn_kind[k] += s.drawn_kind[k];
                sums.giveup_kind[k] += s.giveup_kind[k];
            }
            for (recs, grid) in std::mem::take(&mut c.morphs) {
                if morphs.len() >= MORPH_MASK as usize {
                    continue;
                }
                morphs.push(grid);
                let slot = (morphs.len() as i32) << MORPH_SHIFT;
                for (b, i) in recs {
                    c.buckets[b as usize].1[i as usize].0.4[3] |= slot;
                }
            }
        }
        let mut keys: Vec<FarKey> = chunks
            .iter()
            .flat_map(|c| c.buckets.iter().map(|b| b.0))
            .collect();
        keys.sort_unstable();
        keys.dedup();
        let mut out: Vec<FarBucket> = keys.into_iter().map(|k| (k, Vec::new())).collect();
        for c in chunks {
            for (key, recs) in c.buckets {
                let b = out
                    .binary_search_by(|o| o.0.cmp(&key))
                    .expect("every key was collected");
                if out[b].1.is_empty() {
                    out[b].1 = recs;
                } else {
                    out[b].1.extend(recs);
                }
            }
        }
        let near_first = |b: &mut FarBucket| b.1.sort_by_key(|d| d.0.5.length_squared().to_bits());
        if parallel && far_frame_helpers() {
            crate::frame_par_each(&mut out, &near_first);
        } else if parallel {
            crate::far_records().install(|| out.par_iter_mut().for_each(near_first));
        } else {
            out.iter_mut().for_each(near_first);
        }
        (out, morphs, sums)
    }
}

/// chiacraft (frame-passes): the near cascade's see-through records for the tint pass: the
/// `draw_shadow` call that made them, its light's bits, camera cube and leaning count.
type ShadowShare = (u64, [u32; 16], IVec3, usize);

/// A mapped buffer written from every core, each record by one.
#[derive(Clone, Copy)]
struct Mapped(*mut u8);

unsafe impl Send for Mapped {}
unsafe impl Sync for Mapped {}

impl Mapped {
    /// SAFETY: `off` + what is written there stays inside the buffer.
    unsafe fn at(&self, off: usize) -> *mut u8 {
        unsafe { self.0.add(off) }
    }
}

/// Blocks over which the cubes fade into distant terrain, before `lod_fade`: `core:cube_fade_band`
/// (chiacraft, lod-ab 11-29: was 24 fixed; Ronald wants the cube edge invisible in flight, Manager: a
/// wider overlap band). 0 turns the fade off.
/// chiacraft (far ground split probe, 12-06): whether the cubes hold column `col` whole between block
/// heights `ys` (`cubes_have` true there at every pixel but for the fade band): shown, its layers set,
/// faded in. `at`: the mask's centre column and half width.
fn column_held(mask: &[u32], at: (IVec2, i32), col: IVec2, ys: (i32, i32)) -> bool {
    let (center, half) = at;
    if mask.is_empty() || (col - center).abs().max_element() > half {
        return false;
    }
    let w = 2 * half + 1;
    let header = 2 * ((w * w) as usize).div_ceil(32);
    // chiacraft (lodall fix 12-07): the layers word's top bit is lod-handover's PER_CUBE flag.
    let (base, stride) = (mask[header] as i32, (mask[header + 1] & !crate::client::lod::PER_CUBE) as usize);
    let i = (col.y.rem_euclid(w) * w + col.x.rem_euclid(w)) as usize;
    if mask[i / 32] & (1 << (i % 32)) == 0 {
        return false;
    }
    let (bottom, top) = ((ys.0 >> 4) - base, (ys.1 >> 4) - base);
    if bottom < 0 || top < bottom || top as usize / 32 >= stride {
        return false;
    }
    let column = header + 2 + i * stride;
    if !(bottom..=top).all(|l| mask[column + l as usize / 32] >> (l % 32) & 1 != 0) {
        return false;
    }
    fades_settled(mask, half, col, col)
}

/// chiacraft (far ground cull, 12-06): whether every column from `first` to `last` has its fade-in
/// done (its byte 255, `Lod::update_mask`), as `cubes_have` reads it.
fn fades_settled(mask: &[u32], half: i32, first: IVec2, last: IVec2) -> bool {
    let w = 2 * half + 1;
    let header = 2 * ((w * w) as usize).div_ceil(32);
    let Some(&stride) = mask.get(header + 1) else { return false };
    // The high bit selects per-cube handover. Counting it as layer words
    // puts the fade bytes past the buffer, so even fully covered tiles draw.
    let layers = (stride & !crate::client::lod::PER_CUBE) as usize;
    let fades = header + 2 + (w * w) as usize * layers;
    (first.y..=last.y).all(|z| {
        (first.x..=last.x).all(|x| {
            let i = (z.rem_euclid(w) * w + x.rem_euclid(w)) as usize;
            mask.get(fades + i / 4)
                .is_some_and(|v| (v >> ((i % 4) * 8)) & 255 == 255)
        })
    })
}

pub(crate) fn fade_band() -> u32 {
    crate::config::by_name("core:cube_fade_band")
        .map_or(32, |id| crate::config::get(id).max(0.0) as u32)
        .min(255)
}
/// The share of distant terrain's reach past which its tiles take `lod_end_pipe` (chiacraft): the
/// pack fades the land out from there (`fs_lod_end`).
pub const END_FADE: f32 = 0.85;

/// Meshes are kept in regions of this many cubes a side (log2), culled as a whole first.
const REGION: i32 = 3;
/// Meshes in view up to which the frame thread culls and writes the draws itself (`draw`): about
/// a millisecond; a view of 12 on the Mac held about 9,000 draws.
const SERIAL_CULL: usize = 24_576;

fn region_of(key: MeshKey) -> (u64, IVec3) {
    (key.0, key.1 >> REGION)
}

/// A structure's lean (chiacraft): its pivot (own coordinates) and rotation.
type Lean = (Vec3, glam::Quat);
/// Where each moving structure was drawn last frame (world position) and how it leaned, by id.
type StructuresBefore = FxHashMap<u64, (DVec3, Option<Lean>)>;
/// Which sides of a box from `lo` to `hi` (relative to the camera) its faces may show, by
/// direction rank (`mesher::DIR_RANK`: +X +Y +Z -X -Y -Z): a face is seen only from where its
/// normal points.
fn seen_sides(lo: Vec3, hi: Vec3) -> [bool; 6] {
    [lo.x < 0.0, lo.y < 0.0, lo.z < 0.0, hi.x > 0.0, hi.y > 0.0, hi.z > 0.0]
}

/// Draw ranges from `start`, through groups of records (how many, whether drawn) lying one
/// after another: neighbors drawn become one range.
fn runs<'a>(start: u32, groups: impl IntoIterator<Item = (&'a u32, bool)>, mut emit: impl FnMut(u32, u32)) {
    let (mut off, mut run) = (start, None);
    for (&n, drawn) in groups {
        if n > 0 && drawn {
            run = Some(run.map_or((off, n), |(s, len)| (s, len + n)));
        } else if n > 0
            && let Some((s, len)) = run.take()
        {
            emit(s, len);
        }
        off += n;
    }
    if let Some((s, len)) = run {
        emit(s, len);
    }
}

/// The draws of one visible mesh (its corner `lo` relative to the camera, `k` its structure or
/// 0), returning the faces drawn. A face direction can be seen only from the side its normal
/// points to; contiguous visible runs become one draw.
/// Which way faces a mesh at `lo` (camera relative) shows the camera: by rank +X +Y +Z -X -Y -Z.
fn camera_sides(lo: Vec3) -> [bool; 6] {
    seen_sides(lo, lo + Vec3::splat(16.0))
}

/// chiacraft (v64-speed): whether a region (or a far tile, by its origin and level) is in share
/// `part.0` of `part.1` of a shadow map drawn over several frames (`Client::render_far_shadows`):
/// spread by a hash, so each share is a scatter over the whole map and costs about as much.
fn in_part(x: i32, y: i32, z: i32, part: (u32, u32)) -> bool {
    if part.1 <= 1 {
        return true;
    }
    let h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ (z as u32).wrapping_mul(0xC2B2_AE3D);
    (h.wrapping_mul(0x27D4_EB2F) >> 16) % part.1 == part.0
}

/// Only emit the requested layers. Offsets still include all preceding layers.
#[allow(clippy::too_many_arguments)]
fn mesh_draws(
    m: &GpuMesh,
    key: MeshKey,
    center: Vec3,
    k: i32,
    cam_cube: IVec3,
    seen: [bool; 6],
    layers: std::ops::Range<usize>,
    mut emit: impl FnMut(DrawRecord),
) -> u64 {
    let rel = if k == 0 { key.1 - cam_cube } else { key.1 };
    let origin = [rel.x, rel.y, rel.z, k];
    let mut faces = 0u64;
    let args = |s: u32, len: u32| DrawIndexedArgs {
        indices: len * 6,
        instances: 1,
        first_index: 0,
        vertex_offset: (s * 4) as i32,
        first_instance: 0,
    };
    if let Some(a) = m.faces {
        let mut off = a.offset;
        for layer in 0..4 {
            let counts = m.face_counts[layer];
            if layers.contains(&layer) {
                runs(off, counts.iter().zip(seen), |s, len| {
                    faces += len as u64;
                    emit((0, layer as u8, a.page, args(s, len), origin, center, m.bounds[layer]));
                });
            }
            off += counts.iter().sum::<u32>();
        }
    }
    if let Some(a) = m.quads {
        let mut off = a.offset;
        for layer in 0..4 {
            let n = m.quad_counts[layer];
            if n > 0 && layers.contains(&layer) {
                emit((1, layer as u8, a.page, args(off, n), origin, center, m.bounds[layer]));
            }
            off += n;
        }
    }
    faces
}

/// A mesh's place: the structure (entity) it belongs to, 0 for the world, and its cube.
pub type MeshKey = (u64, IVec3);

/// A cube's translucent quads and where they are on the GPU.
struct SortedQuads {
    water_only: bool,
    page: u32,
    offset: u32,
    quads: Vec<[u32; 8]>,
    /// The block the camera was in when they were put in order, in the cube's own coordinates.
    seen_from: Option<IVec3>,
}

/// Which blocks around the camera cast shadows, kept on the GPU for shader packs (`solid_at`
/// in the world shader's prelude); only while the chosen pack's world shader uses it. 16^3 cube
/// slots addressed by cube position modulo 16: first a tag per slot (cube x y z, 1 when
/// filled), then 128 words of bits per slot in `cube::index` order.
struct Solid {
    buf: BufferId,
    on: bool,
    /// Per slot: the cube it holds and the `cube_rev` of its blocks then.
    held: Vec<Option<(IVec3, u32)>>,
    /// The tags as uploaded: sent whole when one changes, since copies within a frame have no
    /// order between them and a slot's tag must never lose to an older write.
    tags: Vec<[u32; 4]>,
    /// Per block state: casts a shadow.
    casts: Vec<bool>,
    /// The center and the world's `revision` of the last pass that finished: while both stay,
    /// nothing is looked at (the 15³ cubes' lookups were a cost every frame).
    done: Option<(IVec3, u32)>,
}

const SOLID_SLOTS: usize = 4096;
/// Cubes rebuilt per frame at most; the rest follow in the next frames, nearest first. At 192 a
/// step into the next cube rebuilt up to 192 x 4096 blocks in one frame, a burst of 1-3 ms
/// (reports/performance.md); 32 spreads a step's new shell over a few frames.
const SOLID_PER_FRAME: usize = 32;

impl Solid {
    fn new(gpu: &mut dyn Backend, c: &Content) -> Solid {
        let casts = c
            .states
            .iter()
            .map(|st| st.opacity > 0 && st.liquid.is_none())
            .collect();
        let mut s =
            Solid { buf: gpu.create_buffer(4, usage::STORAGE, "solid"), on: false, held: Vec::new(), tags: Vec::new(), casts, done: None };
        s.set_on(gpu, crate::packs::pack_uses("world.wgsl", "solid_at"));
        s
    }

    fn set_on(&mut self, gpu: &mut dyn Backend, on: bool) {
        if on == self.on {
            return;
        }
        gpu.destroy_buffer(self.buf);
        self.on = on;
        self.held = vec![None; if on { SOLID_SLOTS } else { 0 }];
        self.done = None;
        self.tags = vec![[0; 4]; if on { SOLID_SLOTS } else { 0 }];
        let words = if on { SOLID_SLOTS * (4 + 128) } else { 1 };
        self.buf = gpu.create_buffer(words as u64 * 4, usage::STORAGE, "solid");
        gpu.write_buffer(self.buf, 0, &vec![0u8; words * 4]);
    }
}

/// The world's colour pipelines from one shader: faces and quads (opaque, cutout, translucent),
/// distant terrain, and when the pack has them its open tiles, split cutouts and fading cubes.
struct ColorPipes {
    face: [PipelineId; 4],
    quad: [PipelineId; 4],
    lod: PipelineId,
    water: Option<PipelineId>,
    lod_open: Option<PipelineId>,
    lod_mesh: [Option<PipelineId>; 2],
    lod_end: Option<PipelineId>,
    lod_on_depth: Option<[PipelineId; 3]>,
    cutout_split: Option<[PipelineId; 4]>,
    fade: Option<[PipelineId; 6]>,
}

/// chiacraft (first-compile-4): a world shader for a switched setting composed on a thread of its
/// own (`reload_with`), its SPIR-V written there too (`Backend::warm_prep`): the 30-60 ms parse
/// and the SPIR-V were most of the switch's 110-250 ms frame (fc3ct, 12-04). `finish_reload`
/// warms it behind once composed.
struct Composing {
    job: std::thread::JoinHandle<Composed>,
    rt: bool,
    pt: bool,
    ground: bool,
    bake: crate::gpu_layout::Bake,
    started: std::time::Instant,
}

/// `Composing`'s result: the shader and its slots, the ms its parse took and with its SPIR-V.
type Composed = (Result<(Shader, crate::shaders::Slots), ShaderError>, f32, f32);

/// chiacraft (first-compile-4): the world shader's entry points `warm` may make pipelines of
/// (`Composing`'s SPIR-V written ahead); one left out is written when warmed, as before.
const WORLD_ENTRIES: &[&str] = &[
    "vs_face",
    "vs_quad",
    "vs_lod",
    "vs_lod_depth_open",
    "vs_lod_depth_mask",
    "vs_lod_depth_edge",
    "vs_face_depth",
    "vs_face_coverage",
    "vs_forest",
    "vs_lod_far",
    "vs_forest_shadow",
    "fs_opaque",
    "fs_opaque_face",
    "fs_cutout",
    "fs_translucent",
    "fs_layers",
    "fs_water_quads",
    "fs_lod",
    "fs_lod_open",
    "fs_lod_end",
    "fs_lod_depth",
    "fs_lod_end_depth",
    "fs_opaque_fade",
    "fs_cutout_fade",
    "fs_translucent_fade",
    "fs_forest",
    "fs_lod_surface",
    "fs_lod_far",
    "fs_lod_far_water",
    "fs_forest_shadow",
    "fs_shadow_tint",
    "fs_shadow",
    "fs_lod_shadow",
];

/// chiacraft (fast-leaves, 12-05): the opaque cube faces' fragment entry: `fs_opaque_face` (no
/// liquids' discard, so Mali keeps early depth and hidden-surface removal) where the shader has it,
/// else `fs_opaque`.
fn opaque_face_entry(shader: &Shader) -> &'static str {
    if shader
        .module
        .entry_points
        .iter()
        .any(|e| e.name == "fs_opaque_face")
    {
        "fs_opaque_face"
    } else {
        "fs_opaque"
    }
}

/// The calm sets' entries (`compose_calm`): colour only, shadows coming from the plain shader.
const CALM_ENTRIES: &[&str] = &[
    "vs_face",
    "vs_quad",
    "vs_lod",
    "fs_opaque",
    "fs_opaque_face",
    "fs_cutout",
    "fs_translucent",
    "fs_layers",
    "fs_water_quads",
    "fs_lod",
    "fs_lod_open",
    "fs_lod_end",
    "fs_opaque_fade",
    "fs_cutout_fade",
    "fs_translucent_fade",
];

/// What `warm` makes besides of the first calm set (the distant terrain's).
const CALM_FIRST_ENTRIES: &[&str] = &["vs_forest", "vs_lod_far", "fs_forest", "fs_lod_surface", "fs_lod_far", "fs_lod_far_water"];

/// A world shader composed and compiling behind (`WorldRenderer::reload_shaders_behind`): what
/// `finish_reload_now` makes its pipelines from.
struct PendingReload {
    shader: Shader,
    slots: crate::shaders::Slots,
    rt: bool,
    /// chiacraft: with the path tracer (`core:path_traced`).
    pt: bool,
    ground: bool,
    /// chiacraft: the look switches it was composed with (`gpu_layout::Bake`).
    bake: crate::gpu_layout::Bake,
    ticket: u64,
    started: std::time::Instant,
}

/// chiacraft (horizon cull, 12-06): see `WorldRenderer::lod_hidden`.
struct HorizonCache {
    eye: DVec3,
    drawn: u64,
    used: Vec<super::lod::TileKey>,
    hidden: FxHashSet<super::lod::TileKey>,
}

/// chiacraft (horizon cull, 12-07): a `horizon::hidden` run on its own thread, so a recompute never
/// lands on the frame (20x flight's tail). `epoch`: `WorldRenderer::lod_occ_epoch` when it started
/// (ground changed since: thrown away); `touched`: tiles uploaded since, left out of what it hid.
struct HorizonJob {
    run: HorizonRun,
    epoch: u64,
    touched: Vec<super::lod::TileKey>,
}

/// chiacraft (horizon-nojoin, 12-08): how a horizon run's result comes back. `Join`: the thread joined once
/// it says it is finished, as before; on Windows the join waits for the OS thread to exit, and that thread,
/// at normal priority under the global pool's above-normal meshing on every core, held the frame 11-49 ms
/// (cT2 "world/lod horizon 49.38"). `Chan` (`core:horizon_no_join`): the result sent over a channel, the
/// thread left to end on its own; the frame only polls.
enum HorizonRun {
    Join(std::thread::JoinHandle<Option<(HorizonCache, f64)>>),
    Chan(std::sync::mpsc::Receiver<(HorizonCache, f64)>),
}

impl HorizonRun {
    /// The result when the run is done; `Some(None)` for a run that ended without one (a panic).
    fn take_done(&mut self) -> Option<Option<(HorizonCache, f64)>> {
        match self {
            HorizonRun::Join(h) => h.is_finished().then(|| None),
            HorizonRun::Chan(rx) => match rx.try_recv() {
                Ok(v) => Some(Some(v)),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(None),
            },
        }
    }
}

/// chiacraft (rf2, 12-11, `core:horizon_worker`, off until proven): the horizon runs on one long-lived
/// thread, not a thread each: at 20x flight a run starts most frames (RF10: ~1200 threads made and ended
/// in 10 s), and each thread's making, its first allocations and its end cost on their own (more on the
/// laptop). Read live; the run in flight finishes where it started.
fn horizon_worker_on() -> bool {
    crate::config::try_by_name("core:horizon_worker").is_some_and(|id| crate::config::get(id) != 0.0)
}

type HorizonWork = Box<dyn FnOnce() + Send>;

/// The long-lived horizon thread's queue (made on first use; none if it could not start).
fn horizon_worker() -> Option<&'static std::sync::mpsc::Sender<HorizonWork>> {
    static W: std::sync::OnceLock<Option<std::sync::mpsc::Sender<HorizonWork>>> = std::sync::OnceLock::new();
    W.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<HorizonWork>();
        std::thread::Builder::new()
            .name("horizon".into())
            .spawn(move || {
                for work in rx {
                    work();
                }
            })
            .ok()
            .map(|_| tx)
    })
    .as_ref()
}

/// chiacraft (rf2): horizon runs started and threads made for them, for the line every 10 s.
static HORIZON_RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static HORIZON_SPAWNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (rf2): every 10 s, "horizon runs: N started, M threads made for them (worker on|off)".
fn horizon_runs_line() {
    use std::sync::atomic::Ordering::Relaxed;
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    match *last {
        None => *last = Some(now),
        Some(t) if now - t >= std::time::Duration::from_secs(10) => {
            *last = Some(now);
            log::info!(
                target: "load",
                "horizon runs: last {:.0} s {} started, {} threads made for them (core:horizon_worker {})",
                (now - t).as_secs_f64(),
                HORIZON_RUNS.swap(0, Relaxed),
                HORIZON_SPAWNS.swap(0, Relaxed),
                if horizon_worker_on() { "on" } else { "off" }
            );
        }
        Some(_) => {}
    }
}

/// chiacraft (horizon-nojoin, 12-08): `core:horizon_no_join` (on), see `HorizonRun`.
fn horizon_no_join() -> bool {
    crate::config::try_by_name("core:horizon_no_join").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (prepass-warm, 12-07): the rastered cube prepass is on (`core:prepass_cubes`) and is
/// warmed behind, never made on the main thread (`core:prepass_warm`).
fn pre_raster_warm() -> bool {
    crate::settings::prepass_warm() && crate::settings::prepass_cubes() > 0
}

/// A drawn tile's share of `HorizonCache::drawn` (a sum, so the order of `lod_draw` doesn't matter).
fn tile_hash(k: super::lod::TileKey) -> u64 {
    let v = (u64::from(k.level) << 56) ^ ((k.x as u32 as u64) << 28) ^ (k.z as u32 as u64);
    v.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .rotate_left(29)
        .wrapping_mul(0xBF58_476D_1CE4_E5B9)
}

pub struct WorldRenderer {
    /// Moving structures as drawn last frame, for their motion (the offsets' second part).
    structures_before: StructuresBefore,
    /// Depth only, from the sun, for `sun_shadows` packs: faces solid, faces cutout, quads solid,
    /// quads cutout. Solid blocks have no fragment shader (nothing to leave out, and a pass without
    /// `discard` keeps Apple GPUs' hidden-surface removal on); cutout ones the pack's `fs_shadow`.
    shadow_pipes: Option<[PipelineId; 4]>,
    /// Distant terrain into the far cascade, when the pack's `world.wgsl` has `fs_lod_shadow` (it
    /// leaves out the columns cubes show, as `fs_lod` does): hills and canopies past the render
    /// distance cast shadows too.
    lod_shadow_pipe: Option<PipelineId>,
    /// chiacraft (lod-ab, 11-28): the distant trees into the far cascade, each turned to the sun
    /// (the pack's `vs_forest_shadow`/`fs_forest_shadow`), drawn with `core:shadow_far_trees`.
    forest_shadow_pipe: Option<PipelineId>,
    /// The see-through layer from the sun into the near cascade's tint maps (`draw_shadow` with
    /// `tint`), when the pack's `world.wgsl` has `fs_shadow_tint`: faces, quads. Each writes the
    /// light a pane lets through (Rgba8Unorm) and its own depth, the nearest pane kept.
    shadow_tint_pipes: Option<[PipelineId; 2]>,
    /// Counts every change to the terrain drawn (cubes or distant tiles uploaded or removed): a
    /// cached shadow map is drawn again when it moves (`Client::render_shadows`).
    pub terrain_epoch: u64,
    /// chiacraft (lod-ab, 11-28): the distant tree quads in the far shadow map as last drawn.
    pub far_forest_quads: u64,
    /// The shadow pass's own per-frame draws (`draw_shadow`), apart from the camera's.
    /// Per shadow cascade (near, far): each pass writes its own draws.
    /// Per shadow pass (near, far, near tint): each pass writes its own draws.
    shadow_origins: [Vec<(BufferId, u32)>; 4],
    shadow_indirect: [Vec<(BufferId, u32)>; 4],
    shadow_offsets: [Vec<(BufferId, u32)>; 4],
    /// By mesh layer: opaque, cutout, translucent, upper layers of faces.
    face_pipes: [PipelineId; 4],
    quad_pipes: [PipelineId; 4],
    water_pipe: Option<PipelineId>,
    lod_pipe: PipelineId,
    /// Distant terrain's tiles that lie wholly outside the cubes' mask (`lod_half`), when the pack's
    /// `world.wgsl` has `fs_lod_open`: no `discard`, which can't happen there anyway, so a tiled GPU
    /// keeps its hidden-surface removal for them (Android port: on the Pixel 10's PowerVR the
    /// discard alone cost a third of the world pass at the vista).
    lod_open_pipe: Option<PipelineId>,
    lod_mesh: [Option<PipelineId>; 2],
    /// Those of them that reach toward where distant terrain ends (past `END_FADE` of its reach),
    /// when the pack's `world.wgsl` has `fs_lod_end` (chiacraft, Far view): faded out there by an
    /// ordered dither, so what is drawn behind (the sky, the cloud layer seen edge on) shows
    /// through, as Distant Horizons fades its far edge (`dh_fade`). Only that last ring takes the
    /// `discard` (on a phone's tiled GPU it costs: Android keeps the plain open path there).
    lod_end_pipe: Option<PipelineId>,
    /// chiacraft (farcost, 12-04): distant terrain's depth alone, laid before the world's pass
    /// (`core:lod_prepass`, `depth_prepass`) for its ground tiles of kind 3, 6 and 7: `vs_lod` with
    /// `fs_lod_depth`, with no fragment, with `fs_lod_end_depth` (each discarding where its colour
    /// entry does). Then `lod_on_depth` shades them where the depth is theirs: each far pixel once.
    /// Far hills drew over each other with the pack's whole far light (hv7imp at Medium: flat far
    /// pixels took 80-90% off distant terrain's share of the world pass). None on a phone, whose
    /// tiled GPU removes hidden pixels itself, or when the pack lacks an entry.
    lod_depth_pipes: Option<[PipelineId; 3]>,
    /// `fs_lod`, `fs_lod_open` and `fs_lod_end` tested Equal and writing no depth (a colour set's:
    /// traded with the calm sets).
    lod_on_depth: Option<[PipelineId; 3]>,
    /// This frame's `draw` drew distant terrain on its laid depth (`lod_on_depth`).
    lod_pre_now: bool,
    /// chiacraft (cavecost): the ground kinds laid first this frame (`core:lod_prepass_kinds`, less
    /// the tiles in the cubes' mask while `lod_pre_enclosed`).
    lod_pre_kinds: u8,
    /// chiacraft (cavecost, 12-05): no sky light at the camera (`Client::enclosed`: a cave, under
    /// a roof), set before each `draw`. Laid first there, the far tiles in the cubes' mask (the
    /// ground over and around the camera, mostly left out by their discard) cost the laptop's
    /// world pass 3.3 ms at the cave pose (7.4 against 4.1 ms without the prepass, lfc2) with
    /// nothing in front of them yet; drawn after the cubes they are hidden before they shade.
    /// Outdoors those tiles are most of the prepass's gain (vista 10.8 -> 6.2 ms).
    pub lod_pre_enclosed: bool,
    /// `core:lod_prepass` 2: which way is the faster, by the world pass's GPU time.
    pub lod_pre_auto: LodPrepassAuto,
    /// Cutout blocks (leaves) in two passes, when the pack has `fs_cutout_depth` and
    /// `fs_cutout_shade` and `cutout_prepass()`: their depth with the alpha test alone (no color),
    /// then their color where the depth is theirs, with no `discard`. Faces depth, faces shade,
    /// quads depth, quads shade. The same picture; a tiled GPU then keeps hidden-surface removal
    /// for the shading (Android port: on the Pixel 10 the leaves' discard cost the forest about a
    /// third of its world pass).
    cutout_split: Option<[PipelineId; 4]>,
    /// Faces opaque, cutout, translucent, then quads the same, for the cubes near where they end,
    /// when the pack's `world.wgsl` has `fs_opaque_fade`: dithered away toward `lod_fade`, distant
    /// terrain taking the pixels they leave (Distant Horizons' fade), so the edge isn't a line.
    /// Only those meshes, so the rest keep early depth (no `discard`).
    fade_pipes: Option<[PipelineId; 6]>,
    /// The calm colour pipelines (`calm_pipes`): calm, then calm and dry. None where the pack
    /// doesn't use `CALM` (or `DRY`). The set of level `calm_level` (`set_calm`) is in use, and its
    /// place here holds the plain ones meanwhile.
    calm_sets: [Option<ColorPipes>; 2],
    calm_level: u8,
    /// The calm shaders whose pipelines are compiling behind (`warm_calm`), and since when.
    calm_pending: [Option<Shader>; 2],
    calm_since: std::time::Instant,
    calm_ticket: u64,
    /// A world shader compiling behind for a switched setting (`reload_shaders_behind`), the
    /// pipelines in use drawing until `finish_reload` puts its in.
    reload_pending: Option<PendingReload>,
    /// chiacraft (first-compile-4): a switched setting's world shader composing on a thread, before
    /// `reload_pending` (`Composing`).
    composing: Option<Composing>,
    /// chiacraft (first-compile-4): the calm variants composing on a thread (`compose_calm`).
    calm_composing: Option<std::thread::JoinHandle<[Option<Shader>; 2]>>,
    /// chiacraft: `reload_shaders_warmed` is making the pipelines (no warm first).
    skip_warm: bool,
    /// chiacraft: the calm variants of the world shader just put in, composed and warmed on a
    /// later frame (`compose_calm`), not in the switch's (85 ms of an Ultra switch's 221 ms
    /// frame on the 5090 composed them with the path tracer, sv 11-29).
    calm_compose: bool,
    /// `core:rt_prewarm` (chiacraft): the traced world shader and the path tracer compiled behind
    /// at start into the kept pipeline cache, so a later switch to tracing finds them (`prewarm`):
    /// its batch's ticket and start while it runs, and whether it was started.
    prewarm: Option<(u64, std::time::Instant)>,
    prewarm_started: bool,
    /// How far from the camera (blocks, across) the cubes end while distant terrain is shown; 0:
    /// no fade. Cubes past it aren't drawn.
    pub lod_fade: u32,
    /// chiacraft (far ground cull, 12-06): the cubes' mask as last uploaded (`set_lod_mask`), its centre
    /// column and half width, for `draw` to leave out the in-mask far ground whose every pixel `fs_lod`
    /// would discard (`covered_columns`).
    pub lod_mask_cpu: (Vec<u32>, (IVec2, i32)),
    /// chiacraft (farrec2, 12-07): the mask columns changed since `draw` last looked, and whether all were
    /// (`Lod::update_mask`), for `lod_cover`.
    pub lod_mask_dirty: (Vec<IVec2>, bool),
    lod_cover: CoverCache,
    /// chiacraft (farkept): `KeptTile`s by tile (`core:far_records_kept`), and the settings they were made under.
    lod_kept: FxHashMap<super::lod::TileKey, KeptTile>,
    lod_kept_globals: Option<KeptGlobals>,
    /// chiacraft (farsig): this frame's `FarSignals`; the tiles uploaded or removed since the last `draw`;
    /// `lod_hidden`'s generation; the far record settings last frame (whether or not records are kept).
    far_signals: FarSignals,
    /// chiacraft (far-gpu-table, `core:far_gpu_table`): the settled far tiles whose draws the GPU makes
    /// (`far_cull.wgsl`), the horizon set it last read (`lod_hidden_gen`), this frame's tiles left to the
    /// CPU's far loop, whether the table's draws go out this frame, and the frame slot they were made in.
    far_table: super::far_table::FarTable,
    far_promote_stats: [u64; 4],
    far_table_hidden_gen: u64,
    far_walk: Vec<(super::lod::TileKey, f32)>,
    far_held: Vec<u32>,
    far_table_draw: bool,
    far_table_slot: usize,
    /// chiacraft (far-gpu-table): on a GPU without draw counts, each bucket issues about what its slot's
    /// cull wrote last time and room (`capped_draws`), as the cube table's groups do; not after a turn.
    far_table_capped: bool,
    /// chiacraft (far-gpu-table): the held tiles last marked behind nearer far land, cleared and marked
    /// anew when `lod_hidden` is replaced or dropped (Far draw records' review: O(old + new hidden)).
    far_table_behind: Vec<super::lod::TileKey>,
    /// Far tiles drawn from the GPU table this frame (the `lod` log: the Hi-Z give-up counts leave them out).
    pub lod_table_tiles: usize,
    lod_far_changed: Vec<super::lod::TileKey>,
    lod_hidden_gen: u64,
    lod_far_globals: Option<KeptGlobals>,
    /// Distant terrain tiles (`lod`): their quads (in `faces`, four words like a face), counts per
    /// part and side, the heights they span and how far past the tile they reach; the ones to draw
    /// this frame and their fade; and the columns whose cubes show
    /// their ground (`Lod::mask`, half its width), where their pixels are left to the cubes.
    lod: FarTiles,
    lod_clusters: FxHashMap<super::lod::TileKey, super::far_table::Clusters>,
    lod_quads: usize,
    pub lod_draw: Vec<(super::lod::TileKey, f32)>,
    /// chiacraft (masked parent, `core:lod_masked_parent`): parents drawn beside `lod_draw` over part of themselves:
    /// the quadrants each draws (bit x + 2 z) and its fade (`Lod::draw_masked`).
    pub lod_masked: Vec<(super::lod::TileKey, u8, f32)>,
    /// chiacraft (lod-morph): the height grids of the `lod_draw` tiles fading over their parents
    /// (`Lod::morph_grid`), written after each frame's draws in `origins` (`lod_draw` MORPH).
    pub lod_morph: FxHashMap<super::lod::TileKey, std::sync::Arc<[i32]>>,
    /// upstream Weft's: the coarsest tiles made and drawn on the GPU alone (`far_lod`), the
    /// forest atlases (`upload_forest`), and its sun-shadow tiles (unused here: our packs' cascades
    /// draw `lod_draw`).
    pub(super) far_lod: far_lod::FarLod,
    /// chiacraft (far-slab, 12-07): this frame's view for the far tiles' frustum test
    /// (`core:far_slab`), set in `draw` for `draw_translucent` too.
    far_cull: Option<far_lod::FarCull>,
    forest_textures: Vec<(TextureId, u32)>,
    forest_upload: Option<ForestUpload>,
    pub(super) lod_shadow_tiles: Vec<(super::lod::TileKey, f32)>,
    pub(super) lod_shadow_hole: i32,
    /// Distant forests and see-through surfaces (upstream Weft's `vs_forest`/`fs_forest`,
    /// `fs_lod_surface`), from the engine's world shader where the pack lacks them.
    lod_extra: Option<[PipelineId; 2]>,
    pub lod_half: u32,
    lod_mask: (BufferId, usize),
    faces: Pool,
    quads: Pool,
    /// Index into its region's meshes by key. A frame culls the regions, then goes through the
    /// meshes of the ones seen, nearest first, in parallel.
    meshes: FxHashMap<MeshKey, usize>,
    regions: FxHashMap<(u64, IVec3), Vec<(MeshKey, GpuMesh)>>,
    /// Meshes the CPU has nothing to do for each frame, there being no translucent draws: they are
    /// in `table` and not in `regions`.
    table_only: FxHashMap<MeshKey, usize>,
    /// Keep opaque meshes together in shadow traversal order. Only edits and
    /// point queries need to hash a cube key, once per mesh instead of once
    /// per visible cascade. The map above holds the swap-remove indices.
    table_only_regions: FxHashMap<IVec3, Vec<(IVec3, GpuMesh)>>,
    table: CubeTable,
    globals: Vec<BufferId>,
    /// The sun-shadow passes' own (`draw_shadow`, no fade): they are recorded after the world's,
    /// and writing the world's buffer took its fade end and the rest away for the whole frame.
    shadow_globals: Vec<BufferId>,
    origins: Vec<(BufferId, u32)>,
    /// Per frame: camera-relative positions of the structures drawn (index 0: none, the world).
    offsets: Vec<(BufferId, u32)>,
    rotations: Vec<(BufferId, u32)>,
    dry_volumes: Vec<(BufferId, u32)>,
    indirect: Vec<(BufferId, u32)>,
    /// Not drawing what the last frame shows to be behind something.
    pub occlusion: Occlusion,
    /// Of the last `draw`: its runs (kind, layer, page, first record, records), and its
    /// translucent draws, sorted far to near.
    runs: Vec<(u8, u8, u32, u32, u32)>,
    trans: Vec<DrawRecord>,
    /// Translucent quads by cube, to keep them in order.
    sorted: FxHashMap<MeshKey, SortedQuads>,
    /// chiacraft (NU1, 12-11, `core:remesh_same`): the hash of each drawn cube's mesh, where it had one.
    mesh_hashes: FxHashMap<MeshKey, u64>,
    /// The block the camera was in at the last sort, unless there is more to sort since.
    sorted_from: Option<IVec3>,
    /// chiacraft (n3-glass, 12-09, `core:trans_fresh`): the world's cubes with see-through draws put
    /// lately, and when: their translucent records skip the last frame's depth test for
    /// `core:cube_fresh_ms`, as `CubeTable`'s `FRESH` places do (`occlusion.wgsl`'s `test`).
    trans_put: FxHashMap<IVec3, std::time::Instant>,
    /// chiacraft (frame-passes, 12-07): `draw_shadow` calls so far, and the near cascade's
    /// see-through records with what made them (call, light, camera cube, leaning ones), for the
    /// tint pass right after it to take instead of walking every region again
    /// (`core:shadow_list_share`).
    shadow_calls: u64,
    shadow_share: Option<ShadowShare>,
    // Reuse capacity, never visibility, between frames. The tint list may also
    // be passed to the immediately following draw if shadow_share matches.
    shadow_tint_draws: Vec<DrawRecord>,
    shadow_batches: ShadowBatches,
    shadow_chunks: Vec<(ShadowBatches, Vec<DrawRecord>)>,
    /// Draws of each region seen, kept between frames.
    parts: Vec<Vec<DrawRecord>>,
    /// Of the last `draw`: where its translucent draws start in `scratch.2`, and the buffers
    /// they use (globals, origins, indirect, offsets, the frame's scene).
    translucent: usize,
    buffers: Option<(BufferId, BufferId, BufferId, BufferId, BufferId, BufferId, BufferId)>,
    /// Biome table, then per block column of the loaded area its blended colors: tiles of
    /// 16x16 blocks addressed by column position modulo `tint_tiles`.
    biomes: BufferId,
    biome_table: Vec<u32>,
    tint_tiles: u32,
    tint_clock: std::time::Instant,
    water_tints: Vec<Option<(IVec2, [u32; 256])>>,
    // Direct-mapped by GPU slot. Collisions only lose a chance to skip a write.
    tint_cache: Vec<Option<(IVec2, Box<[u32]>)>>,
    tex_info: BufferId,
    anim: BufferId,
    /// Block shader slot per texture id (`shader_table`).
    tex_shader: BufferId,
    /// `GameTextures::glow_buffer`, bound as it is.
    glow: BufferId,
    /// `GameTextures::mat_buffer`, the same.
    mat: BufferId,
    /// `GameTextures::generation` the tables were built from.
    tex_generation: u64,
    /// Where the (empty) overlay table starts in `anim`, for the shader pack (`g.extra.x`).
    overlays: u32,
    /// (0 1 2)(0 2 3) for as many quads as one draw can hold; every face and quad draw shares it
    /// so each corner is shaded once instead of once per triangle.
    quad_index: BufferId,
    solid: Solid,
    pub drawn: u32,
    pub faces_drawn: u64,
    /// Ray tracing's scene (`rt.rs`, `core:rt_shadows`), and its compute pipeline where the GPU
    /// has ray queries.
    rt: Option<rt::RtScene>,
    rt_expand: Option<PipelineId>,
    /// The world shader traces (`gpu_layout::set_rt_prelude`; the shader pack's `world.wgsl` calls
    /// `rt_sun`): every draw then binds the scene, which is kept while it does.
    rt_compiled: bool,
    rt_wanted: bool,
    /// The shader pack's `world.wgsl` calls `rt_sun` (as of the last composing).
    rt_pack: bool,
    /// Only maintain a probe atlas for packs that sample it.
    pub(super) uses_radiance: bool,
    /// What the scene is traced for: sun shadows, reflections (`set_rt_modes`).
    rt_modes: (bool, bool),
    /// The path tracer (`rt.rs` `path_trace`, the pack's `pathtrace.wgsl`): its compute and its
    /// composite, made with the traced world shader; its output per frame slot.
    /// The path tracer's pipelines: the trace, the composite, the radiance cache's resolve, the
    /// finish after a denoiser (`pt_finish`).
    pt_pipes: Option<[PipelineId; 4]>,
    /// chiacraft: the traced world shader in use was made with the path tracer (`core:path_traced`
    /// on then): `set_rt` asks for a reload when the setting changes.
    pt_compiled: bool,
    pt_out: Vec<(BufferId, u32)>,
    /// The radiance cache (`pathtrace.wgsl`'s `pt_cache`, `gpu_layout::PT_CACHE` cells), made zeroed
    /// with the first traced frame.
    pt_cache: Option<BufferId>,
    /// (chiacraft) The settings' generation (`config::generation`) the radiance cache was last zeroed at.
    pt_cache_gen: u64,
    /// chiacraft: the lamps' reservoirs (ReSTIR, `core:pt_restir`), 16 bytes a pixel, two that
    /// take turns (this frame's written, last frame's read), made zeroed; and the pixels they hold.
    pt_res: Option<([BufferId; 2], u32)>,
    /// When the traced scene was last switched on, until the path tracer first draws (its log line).
    pt_wait: Option<std::time::Instant>,
    /// Each meshed world cube's light-giving blocks (`Mesh::lights`), kept whether or not anything
    /// traces, and whether they changed since the GPU's table (`rt::RtLights`) was made.
    cube_lights: FxHashMap<IVec3, Vec<u64>>,
    /// Lights that are not the meshes' blocks (`set_body_lights`: bodies' and entities', such as
    /// torches, whose own cell the meshes see as air) by cube, as `Mesh::lights` holds them, and
    /// the change count taken.
    body_lights: FxHashMap<IVec3, Vec<u64>>,
    body_epoch: u64,
    lights_dirty: bool,
    /// chiacraft (act-cost): world cubes whose `cube_lights` came or went since the client last
    /// took them (`take_light_changes`), so its far particles keep their own short list
    /// (`Client::far_ambient`) instead of reading every light in view each tick.
    light_changes: Vec<IVec3>,
    pt_lights: Option<rt::RtLights>,
    /// The path tracer's G-buffer (`rt.rs` `gbuffer_pass`): its pipelines (faces opaque, faces
    /// cutout, quads opaque, quads cutout), the last `draw`'s opaque and cutout table draws (kind,
    /// layer, page, group, first, draws) with its frame slot (the CPU-made runs before
    /// `translucent` are drawn again too), and its images (albedo, normal, spec) at the world's size.
    gb_pipes: Option<[PipelineId; 4]>,
    /// The opaque depth prepass (`rt.rs` `depth_prepass`, `core:depth_prepass`, while the world's
    /// shader traces): depth alone for faces opaque, faces cutout, quads opaque, quads cutout,
    /// then the world's own entries for the same four where the depth equals theirs, written no
    /// more. `prepass_now`: this frame's `draw` drew with the second four.
    pre_pipes: Option<[PipelineId; 8]>,
    /// chiacraft (prepass-warm, 12-07): the rastered prepass's pipelines warming behind since the world
    /// opened, with the shader to make them from once in (`finish_reload`).
    pre_warm: Option<(u64, Shader)>,
    prepass_now: bool,
    gb_draws: Vec<(u8, u8, u32, u32, u32, u32)>,
    gb_draws_slot: usize,
    pub gb_images: Option<(TextureId, TextureId, TextureId, (u32, u32))>,
    /// The path tracer's light (`path_trace`), at the world's size, Rgba16F: diffuse (rgb divided
    /// by the albedo; a the bounce's distance) and specular (rgb divided by `pt_spec_albedo`; a the
    /// reflection's distance, 65504 the sky), for the denoisers.
    pub pt_images: Option<(TextureId, TextureId, (u32, u32))>,
    /// The denoised light a denoiser writes for `pt_finish` (Rgba16F, the world's size; `pt_light`).
    pt_light_image: Option<(TextureId, (u32, u32))>,
    /// The setting changed: the app composes the world shader again (`reload_shaders`).
    pub rt_reload: bool,
    /// Whether the world shader was composed with the ground map (`gpu_layout::set_ground_prelude`).
    ground_compiled: bool,
    /// chiacraft (far-ground-draw): `core:prepass_cubes` was on (> 0) when the world shader was last
    /// asked for (`prepass_switch`).
    pre_raster: bool,
    /// chiacraft: what the world shader was last composed with (`gpu_layout::Bake`).
    bake_compiled: crate::gpu_layout::Bake,
    /// Distant terrain quads drawn, before the occlusion test.
    pub lod_drawn: u64,
    /// chiacraft (farcost): `lod_drawn` by the tiles' level (the BENCH line's far quads by level).
    pub lod_drawn_level: [u64; 8],
    /// chiacraft (farcost): of them, the ground's by kind: in the cubes' mask (3), open (6), toward the end (7).
    pub lod_drawn_kind: [u64; 3],
    /// chiacraft (prepass-cost, 12-05, a probe): of `lod_drawn_kind`, the quads in records whose box the
    /// occlusion test can't judge (`occlusion.wgsl`'s `hidden`: a corner behind the last frame's camera,
    /// or off its screen), so never culled however hidden: the room finer boxes would have.
    pub lod_giveup_kind: [u64; 3],
    /// chiacraft (horizon cull, 12-06): far quads (ground, surface, plants) of tiles nearer far land
    /// hides (`horizon::hidden`), left out with `core:lod_horizon` 1, only counted with 2.
    pub lod_horizon_quads: u64,
    /// chiacraft (horizon cull): since the bench line last took them, ms on the render thread
    /// (starting and taking runs), ms in `horizon::hidden` on its own thread, its runs, the frames,
    /// and the frames drawn uncut (no result for this eye yet).
    pub lod_horizon_time: std::cell::Cell<(f64, f64, u32, u32, u32)>,
    /// chiacraft (horizon cull): the hidden tiles, the eye they were found from (they hold for every
    /// eye within `horizon::EYE`), the drawn tiles' sum it saw and the tiles whose ground hid them.
    /// None: find them again (ground under a tile changed or went).
    lod_hidden: Option<HorizonCache>,
    /// chiacraft (horizon cull): the run finding them anew, if one is going.
    lod_job: Option<HorizonJob>,
    /// chiacraft (horizon cull): counts occluders replaced or removed (a run started before is stale).
    lod_occ_epoch: u64,
    /// chiacraft (horizon cull): each far tile's lowest solid tops (`horizon::Occluder`).
    lod_occ: FxHashMap<super::lod::TileKey, std::sync::Arc<horizon::Occluder>>,
    /// chiacraft (far ground split, 12-06, probe, `core:gpu_probes`): per level, the in-mask far ground
    /// quads drawn on `fs_lod` and their share over columns the cubes hold whole (shown over the tile's
    /// heights, faded in, nearer than their fade band), weighted by those columns' share of the tile:
    /// what drawing only a tile's other columns could leave out.
    pub lod_mask_level: [u64; 8],
    pub lod_coverable_level: [u64; 8],
}

/// Block shaders: `fn shade(p: BlockPixel) -> vec4<f32>` in `shaders/block/<name>.wgsl`, for
/// blocks with a `shader` component.
pub const HOOK: crate::shaders::Hook = crate::shaders::Hook {
    kind: "block",
    entry: "shade",
    dispatch: "block_shade",
    params: "p: BlockPixel",
    args: "p",
    ret: "vec4<f32>",
    fallback: "return vec4(p.albedo.rgb * p.light, p.albedo.a);",
};

/// Until what `Backend::precompile` started (the path tracer's computes, `warm`) is compiled, so
/// that making them finds it instead of compiling them again.
fn wait_compiled(gpu: &mut dyn Backend) {
    while gpu.compiling() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

pub fn world_shader(assets: &crate::assets::Assets) -> Result<(Shader, crate::shaders::Slots), ShaderError> {
    let snippets = crate::shaders::snippets(assets, &HOOK);
    let (s, mut slots) = crate::packs::compose(assets, "world.wgsl", &[(&HOOK, &snippets)])?;
    Ok((s, slots.pop().unwrap_or_default()))
}

/// Block shader slot per texture id: a block's `shader` goes with its textures.
fn shader_table(gpu: &mut dyn Backend, c: &Content, textures: &GameTextures, slots: &crate::shaders::Slots) -> BufferId {
    let mut table = vec![0u32; textures.count().max(1)];
    if let Some(comp) = c.components.id(weft_abi::comp::SHADER) {
        for (i, s) in c.states.iter().enumerate() {
            let Some(name) = c.components.text(crate::components::BLOCK, i as u32, comp) else { continue };
            let slot = slots.slot(name);
            // (chiacraft) A waived snippet (`shaders::Slots::waived`: a shader pack's, the pack off)
            // draws as the hook's fallback, as meant: no warning.
            if slot == 0 && slots.waived.iter().any(|w| w == name) {
                continue;
            }
            if slot == 0 {
                log::warn!("block {}: no block shader {name}", c.block_of(i as u32).name);
                continue;
            }
            for t in s
                .textures
                .iter()
                .chain(s.boxes.iter().flat_map(|b| b.textures.iter()))
            {
                if let Some(e) = table.get_mut(*t as usize) {
                    *e = slot;
                }
            }
        }
    }
    let buf = gpu.create_buffer((table.len() * 4) as u64, usage::STORAGE, "texture shaders");
    gpu.write_buffer(buf, 0, bytemuck::cast_slice(&table));
    buf
}

impl WorldRenderer {
    pub fn new(
        gpu: &mut dyn Backend,
        c: &Content,
        textures: &GameTextures,
        assets: &crate::assets::Assets,
    ) -> Result<WorldRenderer, String> {
        // Traced sun shadows (`core:rt_shadows` where the GPU has ray queries): the world shader
        // with the scene's bindings; should that fail, the shader without (`rt.rs`).
        let rt_expand = rt::RtScene::expand_pipeline(gpu, assets);
        let rt_pack = crate::packs::pack_uses("world.wgsl", "rt_sun");
        // chiacraft: the world opens with the plain shader whatever `core:rt_*` say; the traced
        // one compiles behind from the first frame (`set_rt` asks for it, `reload_shaders_behind`,
        // `finish_reload`) and goes in once compiled. Made here, it held the join for minutes cold
        // (a fresh RTX 3070 install sat on the menu ~200 s, then NVIDIA's compiler crashed, 11-29).
        let mut rt_compiled = false;
        crate::gpu_layout::set_rt_prelude(rt_compiled);
        let ground_compiled = crate::settings::ground_map();
        crate::gpu_layout::set_ground_prelude(ground_compiled);
        let bake_compiled = crate::packs::bake_wanted();
        crate::gpu_layout::set_bake_prelude(bake_compiled.clone());
        let started = std::time::Instant::now();
        let mut calm = [None, None];
        let made = world_shader(assets)
            .map_err(|e| e.0)
            .and_then(|(s, slots)| {
                calm = Self::calm_shaders(assets);
                let pt = (rt_compiled && rt::pt_setting())
                    .then(|| rt::pt_shader(assets))
                    .flatten();
                Self::warm(gpu, &[&s], Some(&s), rt_compiled, pt.as_ref(), Vec::new(), false, false);
                Ok((Self::pipelines(gpu, &s)?, s, slots))
            });
        let made = match made {
            Err(e) if rt_compiled => {
                log::error!("world shader with traced shadows: {e}; without them");
                rt_compiled = false;
                crate::gpu_layout::set_rt_prelude(false);
                world_shader(assets)
                    .map_err(|e| e.0)
                    .and_then(|(s, slots)| Ok((Self::pipelines(gpu, &s)?, s, slots)))
            }
            m => m,
        };
        let ((face_pipes, quad_pipes, lod_pipe), shader, slots) = made?;
        crate::gpu_layout::set_bake_in_use(bake_compiled.clone());
        let fade_pipes = Self::fade_pipelines(gpu, &shader);
        let lod_open_pipe = Self::lod_open_pipeline(gpu, &shader, "fs_lod_open");
        let lod_end_pipe = Self::lod_open_pipeline(gpu, &shader, "fs_lod_end");
        let lod_depth_pipes = Self::lod_depth_pipelines(gpu, &shader, false);
        let lod_on_depth = Self::lod_depth_pipelines(gpu, &shader, true);
        let cutout_split = Self::cutout_split_pipelines(gpu, &shader);
        let shadow_pipes = Self::shadow_pipelines(gpu, &shader);
        let lod_shadow_pipe = Self::lod_shadow_pipeline(gpu, &shader, shadow_pipes.is_some());
        let forest_shadow_pipe = Self::forest_shadow_pipeline(gpu, &shader, shadow_pipes.is_some());
        let lod_engine = Self::lod_engine_shader(&shader, assets);
        let lod_extra = Self::lod_extra_pipelines(gpu, lod_engine.as_ref().unwrap_or(&shader));
        let mut far_lod = far_lod::FarLod::default();
        far_lod.reload(gpu, lod_engine.as_ref().unwrap_or(&shader));
        let shadow_tint_pipes = Self::shadow_tint_pipelines(gpu, &shader, shadow_pipes.is_some());
        let tex_shader = shader_table(gpu, c, textures, &slots);

        let (tex_info, anim, overlays) = Self::texture_info(gpu, textures);

        // chiacraft (terrain-wins): far faces keep a biome in 8 bits (`far_lod::WORDS`); past 254 the
        // pack's far snow falls back to the camera's for those biomes.
        if c.biomes.len() > 255 {
            log::warn!("{} biomes: far tiles carry only the first 255 for snow", c.biomes.len());
        }
        // Tint kind colors per biome, then the blended columns (`set_tint_tiles`).
        let biome_data: Vec<u32> = if c.biomes.is_empty() {
            c.tint_kinds.iter().map(|k| k.1).collect()
        } else {
            c.biomes
                .iter()
                .flat_map(|b| b.tints.iter().copied())
                .collect()
        };
        let biomes = gpu.create_buffer((biome_data.len() * 4) as u64, usage::STORAGE, "biomes");
        gpu.write_buffer(biomes, 0, bytemuck::cast_slice(&biome_data));

        let indices: Vec<u32> = (0..MAX_QUADS_PER_DRAW)
            .flat_map(|q| [0, 1, 2, 0, 2, 3].map(|i| q * 4 + i))
            .collect();
        let quad_index = gpu.create_buffer((indices.len() * 4) as u64, usage::INDEX, "quad indices");
        gpu.write_buffer(quad_index, 0, bytemuck::cast_slice(&indices));

        let frames = gpu.frames_in_flight();
        let globals = (0..frames)
            .map(|_| gpu.create_buffer(size_of::<Globals>() as u64, usage::STORAGE | usage::HOST, "globals"))
            .collect();
        let shadow_globals = (0..frames)
            .map(|_| gpu.create_buffer(size_of::<Globals>() as u64, usage::STORAGE | usage::HOST, "shadow globals"))
            .collect();
        let mut renderer = WorldRenderer {
            shadow_pipes,
            lod_shadow_pipe,
            forest_shadow_pipe,
            shadow_tint_pipes,
            terrain_epoch: 0,
            far_forest_quads: 0,
            shadow_origins: Default::default(),
            shadow_indirect: Default::default(),
            shadow_offsets: Default::default(),
            face_pipes,
            quad_pipes,
            water_pipe: Self::water_pipeline(gpu, &shader),
            lod_pipe,
            lod_open_pipe,
            lod_mesh: Self::lod_mesh_pipelines(gpu, &shader),
            lod_end_pipe,
            lod_depth_pipes,
            lod_on_depth,
            lod_pre_now: false,
            lod_pre_kinds: 7,
            lod_pre_enclosed: false,
            lod_pre_auto: LodPrepassAuto::default(),
            cutout_split,
            fade_pipes,
            lod_fade: 0,
            lod_mask_cpu: (Vec::new(), (IVec2::ZERO, 0)),
            lod_mask_dirty: (Vec::new(), true),
            lod_cover: CoverCache::default(),
            lod_kept: FxHashMap::default(),
            lod_kept_globals: None,
            far_signals: FarSignals::default(),
            far_table: Default::default(),
            far_promote_stats: [0; 4],
            far_table_hidden_gen: 0,
            far_walk: Vec::new(),
            far_held: Vec::new(),
            far_table_draw: false,
            far_table_slot: 0,
            far_table_capped: false,
            far_table_behind: Vec::new(),
            lod_table_tiles: 0,
            lod_far_changed: Vec::new(),
            lod_hidden_gen: 0,
            lod_far_globals: None,
            lod: FxHashMap::default(),
            lod_clusters: FxHashMap::default(),
            lod_quads: 0,
            lod_draw: Vec::new(),
            lod_masked: Vec::new(),
            lod_morph: FxHashMap::default(),
            far_lod,
            far_cull: None,
            forest_textures: Vec::new(),
            forest_upload: None,
            lod_shadow_tiles: Vec::new(),
            lod_shadow_hole: 0,
            lod_extra,
            lod_half: 0,
            lod_mask: (gpu.create_buffer(4, usage::STORAGE, "lod mask"), 1),
            faces: Pool { words: FACE_WORDS, pages: Vec::new(), label: "face page" },
            quads: Pool { words: QUAD_WORDS, pages: Vec::new(), label: "quad page" },
            meshes: FxHashMap::default(),
            regions: FxHashMap::default(),
            table_only: FxHashMap::default(),
            table_only_regions: FxHashMap::default(),
            table: CubeTable::new(gpu),
            parts: Vec::new(),
            offsets: Vec::new(),
            structures_before: StructuresBefore::default(),
            rotations: Vec::new(),
            dry_volumes: Vec::new(),
            globals,
            shadow_globals,
            origins: Vec::new(),
            indirect: Vec::new(),
            occlusion: Occlusion::new(gpu, assets)?,
            runs: Vec::new(),
            trans: Vec::new(),
            sorted: FxHashMap::default(),
            mesh_hashes: FxHashMap::default(),
            sorted_from: None,
            trans_put: FxHashMap::default(),
            shadow_calls: 0,
            shadow_share: None,
            shadow_tint_draws: Vec::new(),
            shadow_batches: ShadowBatches::default(),
            shadow_chunks: Vec::new(),
            translucent: 0,
            buffers: None,
            biomes,
            biome_table: biome_data,
            tint_tiles: 0,
            tint_clock: std::time::Instant::now(),
            water_tints: Vec::new(),
            tint_cache: Vec::new(),
            tex_info,
            anim,
            glow: textures.glow_buffer(),
            mat: textures.mat_buffer(),
            tex_shader,
            tex_generation: textures.generation(),
            overlays,
            quad_index,
            solid: Solid::new(gpu, c),
            drawn: 0,
            faces_drawn: 0,
            rt: match (rt_expand, rt::rt_setting()) {
                (Some(p), true) => Some(rt::RtScene::new(gpu, p)),
                _ => None,
            },
            rt_expand,
            rt_compiled,
            rt_wanted: rt_expand.is_some() && rt::rt_setting(),
            rt_pack,
            uses_radiance: crate::packs::pack_uses("world.wgsl", "scene.radiance_cascades"),
            rt_modes: (false, false),
            pt_pipes: if rt_compiled && rt::pt_setting() {
                wait_compiled(gpu);
                rt::pt_pipelines(gpu, assets)
            } else {
                None
            },
            pt_compiled: rt_compiled && rt::pt_setting(),
            pt_out: Vec::new(),
            pt_cache: None,
            pt_cache_gen: 0,
            pt_res: None,
            pt_wait: None,
            cube_lights: FxHashMap::default(),
            body_lights: FxHashMap::default(),
            body_epoch: u64::MAX,
            lights_dirty: false,
            light_changes: Vec::new(),
            pt_lights: None,
            gb_pipes: if rt_compiled { rt::gb_pipelines(gpu, &shader) } else { None },
            // chiacraft (far-ground-draw): also for the rastered world's prepass (`core:prepass_cubes`).
            // chiacraft (prepass-warm, 12-07): rastered, warmed behind and made once in (`pre_warm`); drawn
            // without the prepass meanwhile.
            pre_pipes: if rt_compiled || (crate::settings::prepass_cubes() > 0 && !pre_raster_warm()) {
                rt::pre_pipelines(gpu, &shader)
            } else {
                None
            },
            pre_warm: None,
            prepass_now: false,
            gb_draws: Vec::new(),
            gb_draws_slot: 0,
            gb_images: None,
            pt_images: None,
            pt_light_image: None,
            rt_reload: false,
            ground_compiled,
            pre_raster: crate::settings::prepass_cubes() > 0,
            bake_compiled,
            calm_sets: {
                log::info!("world shader ready in {:.1} s", started.elapsed().as_secs_f32());
                [None, None]
            },
            calm_pending: [None, None],
            calm_since: std::time::Instant::now(),
            calm_ticket: 0,
            reload_pending: None,
            skip_warm: false,
            calm_compose: false,
            composing: None,
            calm_composing: None,
            prewarm: None,
            prewarm_started: false,
            calm_level: 0,
            lod_drawn: 0,
            lod_drawn_level: [0; 8],
            lod_drawn_kind: [0; 3],
            lod_giveup_kind: [0; 3],
            lod_horizon_quads: 0,
            lod_horizon_time: std::cell::Cell::new((0.0, 0.0, 0, 0, 0)),
            lod_hidden: None,
            lod_job: None,
            lod_occ_epoch: 0,
            lod_occ: FxHashMap::default(),
            lod_mask_level: [0; 8],
            lod_coverable_level: [0; 8],
        };
        // The calm sets only speed a calm scene up (the plain ones draw it the same meanwhile):
        // compiled behind, the world opens without them (the 3060 laptop: 34 of the 56
        // pipelines, about 58% of a cold compile).
        renderer.warm_calm(gpu, calm);
        // chiacraft (prepass-warm, 12-07): the rastered prepass warmed behind, made in `finish_reload`
        // once in: made here on the main thread it held the opening ~5 s a pipeline cold (3060 laptop).
        if !rt_compiled && crate::settings::prepass_cubes() > 0 && pre_raster_warm() {
            let descs = rt::pre_descs(&shader);
            if !descs.is_empty() {
                let shaders = crate::packs::shader_pack_in_use()
                    .and_then(|p| {
                        p.file_name()
                            .map(|n| format!("pack {}", n.to_string_lossy()))
                    })
                    .unwrap_or_else(|| "engine".into());
                weft_render::crumb::tag_next(vec![weft_render::crumb::WarmTag { set: weft_render::crumb::SET_PLAIN, shaders }]);
                let ticket = gpu.warm_pipelines_behind(&descs);
                drop(descs);
                renderer.pre_warm = Some((ticket, shader));
            }
        }
        Ok(renderer)
    }

    /// The colour pipelines from the world shader with `CALM` true (`packs::compose_calm`), when
    /// the pack uses it: the same draws, the shader without the paths that do nothing in a calm
    /// scene. Shadows and depth-only passes keep the plain ones.
    /// `dry`: with `DRY` true as well (`gpu_layout::DRY_OFF`).
    fn calm_pipes(gpu: &mut dyn Backend, s: Option<&Shader>) -> Option<ColorPipes> {
        let s = s?;
        let (face, quad, lod) = Self::pipelines(gpu, s)
            .map_err(|e| log::error!("calm world pipelines: {e}"))
            .ok()?;
        Some(ColorPipes {
            face,
            quad,
            lod,
            water: Self::water_pipeline(gpu, s),
            lod_mesh: Self::lod_mesh_pipelines(gpu, s),
            lod_open: Self::lod_open_pipeline(gpu, s, "fs_lod_open"),
            lod_end: Self::lod_open_pipeline(gpu, s, "fs_lod_end"),
            lod_on_depth: Self::lod_depth_pipelines(gpu, s, true),
            cutout_split: Self::cutout_split_pipelines(gpu, s),
            fade: Self::fade_pipelines(gpu, s),
        })
    }

    /// The world shader with `CALM` true, then with `CALM` and `DRY` (`packs::compose_calm`), where
    /// the pack uses them: what `calm_pipes` makes its sets from.
    fn calm_shaders(assets: &crate::assets::Assets) -> [Option<Shader>; 2] {
        let snippets = crate::shaders::snippets(assets, &HOOK);
        [false, true].map(|dry| crate::packs::compose_calm(assets, "world.wgsl", &[(&HOOK, &snippets)], dry))
    }

    /// Compiles every pipeline the world shader and its calm sets get (`pipelines`,
    /// `lod_open_pipeline`, `fade_pipelines`, `shadow_pipelines`, `lod_shadow_pipeline`,
    /// `calm_pipes`) in one batch, in parallel where the backend can (`Backend::warm_pipelines`),
    /// before they are made one by one from the warm cache. A shader pack's on Metal (MoltenVK):
    /// 40 s and more one at a time, the first time its source is seen. Only a speed-up: a pipeline
    /// left out here, or made differently, is compiled when it is made, as before.
    /// `sets`: the shaders whose colour pipelines to compile; `shadows`: the one whose shadow and
    /// depth-only pipelines to compile too. `behind`: on other threads, `finish_calm` taking them
    /// once done (`Backend::warm_pipelines_behind`).
    #[allow(clippy::too_many_arguments)]
    fn warm(
        gpu: &mut dyn Backend,
        sets: &[&Shader],
        shadows: Option<&Shader>,
        traced: bool,
        pt: Option<&Shader>,
        others: Vec<PipelineDesc>,
        behind: bool,
        prepass: bool,
    ) -> u64 {
        let depth_write = Some(DepthState { write: true, compare: Compare::GreaterEqual });
        let depth_read = Some(DepthState { write: crate::packs::translucent_depth(), compare: Compare::GreaterEqual });
        let layer_depth = Some(DepthState { write: false, compare: Compare::GreaterEqual });
        let cutout = if std::env::var_os("WEFT_NO_ALPHA_TEST").is_some() { "fs_opaque" } else { "fs_cutout" };
        let desc = |shader, vertex, fragment: Option<&'static str>, color: bool, depth, blend, cull_back| PipelineDesc {
            label: "world (warming)",
            shader,
            vertex,
            fragment,
            color: color.then(crate::post::world_format),
            depth,
            blend,
            cull_back,
            topology: Topology::Triangles,
            motion: color && crate::post::motion(),
        };
        let mut descs = Vec::new();
        for &s in sets {
            let layers = if s.module.entry_points.iter().any(|e| e.name == "fs_layers") { "fs_layers" } else { "fs_translucent" };
            for vs in ["vs_face", "vs_quad"] {
                let opaque = if vs == "vs_face" { opaque_face_entry(s) } else { "fs_opaque" };
                descs.push(desc(s, vs, Some(opaque), true, depth_write, Blend::None, true));
                descs.push(desc(s, vs, Some(cutout), true, depth_write, Blend::None, true));
                // As `cutout_split_pipelines` makes them (chiacraft, phone cutout split 12-06).
                if cutout_split_entries(s) {
                    descs.push(desc(s, vs, Some("fs_cutout_depth"), true, depth_write, Blend::NoColor, true));
                    let equal = Some(DepthState { write: false, compare: Compare::Equal });
                    descs.push(desc(s, vs, Some("fs_cutout_shade"), true, equal, Blend::None, true));
                }
                descs.push(desc(s, vs, Some("fs_translucent"), true, depth_read, Blend::Alpha, true));
                descs.push(desc(s, vs, Some(layers), true, layer_depth, Blend::Alpha, true));
            }
            descs.push(desc(s, "vs_lod", Some("fs_lod"), true, depth_write, Blend::None, true));
            if s.module.entry_points.iter().any(|e| e.name == "fs_water_quads") {
                descs.push(desc(s, "vs_quad", Some("fs_water_quads"), true, depth_read, Blend::Alpha, true));
            }
            for entry in ["fs_lod_open", "fs_lod_end"] {
                if lod_open_entry(s, entry) && !(entry == "fs_lod_end" && cfg!(target_os = "android")) {
                    descs.push(desc(s, "vs_lod", Some(entry), true, depth_write, Blend::None, true));
                }
            }
            // As `lod_depth_pipelines` makes them (chiacraft, farcost): the colour ones on the laid depth.
            if lod_split() {
                let equal = Some(DepthState { write: false, compare: Compare::Equal });
                for entry in ["fs_lod", "fs_lod_open", "fs_lod_end"] {
                    let vs = if entry == "fs_lod" { fade_entry(s, "vs_lod_cut", "vs_lod") } else { "vs_lod" };
                    descs.push(desc(s, vs, Some(entry), true, equal, Blend::None, true));
                }
            }
            // As `fade_pipelines` makes them: from the pack's shader or the engine's own (shaders
            // off), whichever has the entries. Asking the pack alone left them out with no pack,
            // and the translucent two were made on the main thread at the join, ~14 s each on a
            // Mali-G57 (12-04); first-compile-5 found the same on a 3060 laptop (its 6 made cold
            // in `new`, 3.9 s of the join).
            // chiacraft (pack-swap-warm, 12-05): asked as `fade_pipelines` asks, by `fs_opaque_fade`
            // alone. Asking for all three left our pack's out (it has `fs_opaque_fade` only), and
            // "faces opaque fading" was made cold on the main thread at every swap: 4-5 s frozen on
            // the 3060 laptop, at the pack's swap and twice more for the calm sets. Without their
            // fade entries the cutout and translucent ones are the plain ones, already listed above.
            let has = |e: &str| s.module.entry_points.iter().any(|p| p.name == e);
            if has("fs_opaque_fade") {
                for vs in ["vs_face", "vs_quad"] {
                    descs.push(desc(s, vs, Some("fs_opaque_fade"), true, depth_write, Blend::None, true));
                    if has("fs_cutout_fade") {
                        descs.push(desc(s, vs, Some("fs_cutout_fade"), true, depth_write, Blend::None, true));
                    }
                    if has("fs_translucent_fade") {
                        descs.push(desc(s, vs, Some("fs_translucent_fade"), true, depth_read, Blend::Alpha, true));
                    }
                }
            }
        }
        // chiacraft: the distant terrain's pipelines `finish_reload_now` makes from the world shader
        // itself (a pack with every entry; else from the engine's own, `lod_engine_shader`): made
        // one at a time on the main thread they froze the held pack's swap (32 s on an M3 Max with
        // the shrunk pack, ~160 s on the 5090, 11-29).
        if let Some(&s) = sets.first() {
            let has = |name: &str| s.module.entry_points.iter().any(|e| e.name == name);
            let depth_read_only = Some(DepthState { write: false, compare: Compare::GreaterEqual });
            if ["vs_forest", "fs_forest", "fs_lod_surface", "vs_lod_far", "fs_lod_far", "fs_lod_far_water"]
                .iter()
                .all(|n| has(n))
            {
                descs.push(desc(s, "vs_forest", Some("fs_forest"), true, depth_write, Blend::None, false));
                descs.push(desc(s, "vs_lod", Some("fs_lod_surface"), true, depth_read_only, Blend::Alpha, true));
                if !crate::app::api::launch_options().contains_key("legacy-lod") {
                    descs.push(desc(s, "vs_lod_far", Some("fs_lod_far"), true, depth_write, Blend::None, true));
                    descs.push(desc(s, "vs_lod_far", Some("fs_lod_far_water"), true, depth_read_only, Blend::Alpha, true));
                }
            }
        }
        // Shadows and depth-only passes come from the plain shader alone.
        if let Some(shader) = shadows
            && crate::packs::sun_shadows()
        {
            // chiacraft: the distant trees' shadow and the see-through layer's tint maps, as
            // `forest_shadow_pipeline` and `shadow_tint_pipelines` make them.
            if crate::packs::pack_uses("world.wgsl", "vs_forest_shadow") && crate::packs::pack_uses("world.wgsl", "fs_forest_shadow") {
                descs.push(desc(shader, "vs_forest_shadow", Some("fs_forest_shadow"), false, depth_write, Blend::None, false));
            }
            if crate::packs::pack_uses("world.wgsl", "fs_shadow_tint") {
                for vs in ["vs_face", "vs_quad"] {
                    descs.push(PipelineDesc {
                        label: "world (warming)",
                        shader,
                        vertex: vs,
                        fragment: Some("fs_shadow_tint"),
                        color: Some(Format::Rgba8Unorm),
                        depth: depth_write,
                        blend: Blend::None,
                        cull_back: false,
                        topology: Topology::Triangles,
                        motion: false,
                    });
                }
            }
            for vs in ["vs_face", "vs_quad"] {
                descs.push(desc(shader, vs, None, false, depth_write, Blend::None, false));
                descs.push(desc(shader, vs, Some("fs_shadow"), false, depth_write, Blend::None, false));
            }
            // And distant terrain's depth alone (`lod_depth_pipelines`, chiacraft farcost).
            if lod_split() {
                for (slot, fragment) in [Some("fs_lod_depth"), None, Some("fs_lod_end_depth")].into_iter().enumerate() {
                    let vertex = lod_ground_vertex(shader, slot, false);
                    descs.push(desc(shader, vertex, fragment, false, depth_write, Blend::None, true));
                }
            }
            if crate::packs::pack_uses("world.wgsl", "fs_lod_shadow") {
                let vertex = lod_ground_vertex(shader, 2, false);
                descs.push(desc(shader, vertex, Some("fs_lod_shadow"), false, depth_write, Blend::None, false));
            }
        }
        // Traced: what `finish_reload_now` makes after these for the path tracer and the depth
        // prepass, in the same batch. Made one at a time on the main thread they took 139 s past
        // the 99 s batch on the 5090 (mm7, 11-27), the game standing still even when behind;
        // warmed together the switch waits for the slowest one alone. The path tracer's computes
        // compile on threads of their own (`precompile`), which `finish_reload` waits for too.
        // chiacraft: each pipeline's set for the crash breadcrumb (`weft_render::crumb`): the world
        // sets as composed (traced while the prelude is), then the traced and path traced extras.
        use weft_render::crumb::{SET_PATH, SET_PLAIN, SET_TRACED, WarmTag};
        let shaders = crate::packs::shader_pack_in_use()
            .and_then(|p| {
                p.file_name()
                    .map(|n| format!("pack {}", n.to_string_lossy()))
            })
            .unwrap_or_else(|| "engine".into());
        let tag = |set: &'static str| WarmTag { set, shaders: shaders.clone() };
        let world_set = if crate::gpu_layout::rt_prelude() { SET_TRACED } else { SET_PLAIN };
        let mut tags = vec![tag(world_set); descs.len()];
        let mut extras: Vec<&[Format]> = vec![&[]; descs.len()];
        if let (true, Some(&world)) = (traced, sets.first()) {
            for (d, extra) in rt::gb_descs(world) {
                descs.push(d);
                extras.push(extra);
                tags.push(tag(SET_TRACED));
            }
            for d in rt::pre_descs(world) {
                descs.push(d);
                extras.push(&[]);
                tags.push(tag(SET_TRACED));
            }
            if let Some(pt) = pt {
                for (d, extra) in rt::pt_descs(pt) {
                    descs.push(d);
                    extras.push(extra);
                    tags.push(tag(SET_PATH));
                }
                for (label, entry) in rt::PT_COMPUTES {
                    weft_render::crumb::tag_next(vec![tag(SET_PATH)]);
                    gpu.precompile(&ComputeDesc { label, shader: pt, entry });
                }
            }
        }
        // chiacraft (prepass-warm, 12-07): rastered, the cubes' depth prepass (`core:prepass_cubes`) in
        // the same batch, as the traced set has it above: made one at a time on the main thread at the
        // swap they took ~5 s each cold on the 3060 laptop (lodall la1, "faces opaque on depth").
        if !traced
            && prepass
            && let Some(&world) = sets.first()
        {
            for d in rt::pre_descs(world) {
                descs.push(d);
                extras.push(&[]);
                tags.push(tag(world_set));
            }
        }
        // chiacraft: the other renderers' pipelines a reload makes with these (`warm_ahead`).
        for d in others {
            descs.push(d);
            extras.push(&[]);
            tags.push(tag(SET_PLAIN));
        }
        // chiacraft: compiled in `warm_order`'s order (the backend's threads take them in turn),
        // each with its breadcrumb tag.
        let order = warm_order(descs.iter());
        let mut slots: Vec<_> = descs.into_iter().zip(extras).zip(tags).map(Some).collect();
        let ((descs, extras), tags): ((Vec<PipelineDesc>, Vec<&[Format]>), Vec<_>) =
            order.into_iter().filter_map(|i| slots[i].take()).unzip();
        weft_render::crumb::tag_next(tags);
        gpu.warm_pipelines_with(&descs, &extras, behind)
    }

    /// chiacraft: the world shader `new` will make, warmed behind into the kept pipeline cache while
    /// no world is open (the title, or a world still opening before its client is made), so `new`
    /// finds it compiled. A shader pack's world shader cold on MoltenVK took minutes (350 s on an
    /// M3 Max), made in `new` on the main thread: the window stood still on the menu while the
    /// server had already let the player in (Ronald's first start of a CI build, 11-29). The
    /// opening world waits for the ticket (`Backend::warming`) with frames still drawn.
    /// The plain shader only: `new` opens with it, the traced one compiling behind after.
    pub fn warm_ahead(
        gpu: &mut dyn Backend,
        assets: &crate::assets::Assets,
        in_world: bool,
    ) -> Option<(u64, crate::gpu_layout::Bake)> {
        let rt = false;
        crate::gpu_layout::set_rt_prelude(rt);
        crate::gpu_layout::set_ground_prelude(crate::settings::ground_map());
        let bake = crate::packs::bake_wanted();
        crate::gpu_layout::set_bake_prelude(bake.clone());
        // chiacraft (joinclient, 12-05): the shaders below parsed at once, each on a thread of its
        // own (the preludes they read are set above, process-wide). One after another they were
        // most of a join's reload on the main thread: jc_e (laptop) ~0.40 s for a pack's and ~0.25 s
        // for the engine's again when the cold pack was held, in a 1.5 s reload. Fresh threads,
        // not the shared pools: a pool thread may be inside a server's job (`server::Scope::with`)
        // and would read that world's settings and content, not the game's.
        let (world, models, entities, particles, weather, sky, post) = std::thread::scope(|s| {
            let world = s.spawn(|| world_shader(assets));
            let models = s.spawn(|| super::entity_render::warm_shader(assets));
            let entities = s.spawn(|| super::entity_render::warm_entity_shader(assets));
            let particles = s.spawn(|| super::particles::warm_shader(assets));
            let weather = s.spawn(|| super::weather::warm_shader(assets));
            let sky = s.spawn(|| super::sky::warm_shader(assets));
            // The live world may still use the fallback pack. Warm post
            // with this incoming world's HDR and grading switches.
            let post = crate::post::warm_shader(assets, crate::gpu_layout::PostBake {
                bake: Some(bake.clone()),
                low_only: crate::settings::post_low(),
            });
            let join = |h: std::thread::ScopedJoinHandle<'_, Option<Shader>>| h.join().ok().flatten();
            (world.join(), join(models), join(entities), join(particles), join(weather), join(sky), post)
        });
        let Ok(world) = world else {
            log::warn!("world shader warmed ahead: its parse panicked");
            return None;
        };
        let shader = match world {
            Ok((s, _)) => s,
            Err(e) => {
                log::warn!("world shader warmed ahead: {}", e.0);
                return None;
            }
        };
        let pt = (rt && rt::pt_setting())
            .then(|| rt::pt_shader(assets))
            .flatten();
        // chiacraft: with it, what the other renderers make from the same pack at the reload
        // (models, particles, weather, the sky and its passes): a held pack's swap made them one
        // at a time on the main thread, 27 s on an M3 Max and ~51 s on the 5090 cold (11-29).
        let mut others = Vec::new();
        others.extend(
            models
                .as_ref()
                .map(super::entity_render::warm_descs)
                .unwrap_or_default(),
        );
        others.extend(
            particles
                .as_ref()
                .map(super::particles::warm_descs)
                .unwrap_or_default(),
        );
        others.extend(
            weather
                .as_ref()
                .map(super::weather::warm_descs)
                .unwrap_or_default(),
        );
        others.extend(sky.as_ref().map(super::sky::warm_descs).unwrap_or_default());
        // chiacraft (first-compile-5): and the screen effects' (`Post::reload`).
        others.extend(
            post.as_ref()
                .map(crate::post::warm_descs)
                .unwrap_or_default(),
        );
        others.extend(
            entities
                .as_ref()
                .map(super::entity_render::warm_entity_descs)
                .unwrap_or_default(),
        );
        // A new world can defer the cube prepass until after join. An
        // in-game pack switch installs it immediately in finish_reload_now,
        // so include both depth-tested face pipelines in the same ticket.
        let prepass = in_world && pre_raster_warm();
        let ticket = Self::warm(gpu, &[&shader], Some(&shader), rt, pt.as_ref(), others, true, prepass);
        Some((ticket, bake))
    }

    /// The calm shaders' pipelines warmed behind (`calm_pending`, `warm`) made into their sets
    /// once the backend is done; until then the plain ones serve every calm level (`set_calm`).
    /// Call each frame, before `set_calm`.
    pub fn finish_calm(&mut self, gpu: &mut dyn Backend) {
        if self.calm_pending.iter().all(Option::is_none) || gpu.warming(self.calm_ticket) {
            return;
        }
        let calm = std::mem::take(&mut self.calm_pending);
        let started = std::time::Instant::now();
        let _ = gpu.take_make_stats();
        self.calm_sets = [Self::calm_pipes(gpu, calm[0].as_ref()), Self::calm_pipes(gpu, calm[1].as_ref())];
        let (n, modules, driver) = gpu.take_make_stats();
        log::info!(
            "calm world pipelines ready, {:.1} s after the world shader ({:.1} s to make: {n} pipelines, shader modules {:.0} ms, driver {:.0} ms)",
            self.calm_since.elapsed().as_secs_f32(),
            started.elapsed().as_secs_f32(),
            modules * 1000.0,
            driver * 1000.0
        );
    }

    /// `core:rt_prewarm` (chiacraft; pt-compile step 3): with the world shader not traced on a GPU
    /// that can trace, the traced one and the path tracer are compiled behind once the calm
    /// variants are in, into the kept pipeline cache and nothing else, so switching tracing on
    /// later makes its pipelines from the cache (0.8 s cached against 133.5 s cold on the 5090,
    /// ptc1) instead of compiling. Costs CPU at start (about 1300 s of compiling across the
    /// threads on the 5090 the first time, little once cached), no frame time. Call each frame.
    pub fn prewarm(&mut self, gpu: &mut dyn Backend, assets: &crate::assets::Assets) {
        if let Some((ticket, started)) = self.prewarm {
            if !gpu.warming(ticket) && !gpu.compiling() {
                log::info!("traced world shader prewarmed in {:.1} s", started.elapsed().as_secs_f32());
                self.prewarm = None;
            }
            return;
        }
        let on = crate::config::by_name("core:rt_prewarm").is_some_and(|id| crate::config::get(id) > 0.5);
        if self.prewarm_started
            || !on
            || self.rt_compiled
            || self.rt_expand.is_none()
            || !crate::packs::pack_uses("world.wgsl", "rt_sun")
            || self.reload_pending.is_some()
            || self.composing.is_some()
            || self.calm_pending.iter().any(Option::is_some)
            || self.calm_composing.is_some()
            || self.calm_compose
        {
            return;
        }
        self.prewarm_started = true;
        let started = std::time::Instant::now();
        // Composed as `reload_with` composes it for a switch to tracing, then the prelude put back.
        crate::gpu_layout::set_rt_prelude(true);
        let made = world_shader(assets).map(|(s, _)| {
            let pt = rt::pt_shader(assets);
            Self::warm(gpu, &[&s], Some(&s), true, pt.as_ref(), Vec::new(), true, false)
        });
        crate::gpu_layout::set_rt_prelude(self.rt_compiled);
        match made {
            Ok(ticket) => {
                log::info!("traced world shader prewarming behind (core:rt_prewarm)");
                self.prewarm = Some((ticket, started));
            }
            Err(e) => log::warn!("traced world shader prewarm: {}", e.0),
        }
    }

    /// chiacraft: the calm variants of a reloaded world shader composed and warmed behind, a frame
    /// after it went in (`calm_compose`). Call each frame.
    /// chiacraft (first-compile-4): composed on a thread (`calm_composing`), with their SPIR-V
    /// (`Backend::warm_prep`), and warmed on the frame after it is done: two composes on the frame
    /// after a switch's swap were most of its 145-250 ms (fc3ct, 12-04).
    pub fn compose_calm(&mut self, gpu: &mut dyn Backend, assets: &crate::assets::Assets) {
        if let Some(job) = self.calm_composing.take_if(|j| j.is_finished()) {
            match job.join() {
                Ok(calm) => self.warm_calm(gpu, calm),
                Err(_) => log::error!("calm world shaders: their compose thread failed"),
            }
            return;
        }
        if !self.calm_compose || self.reload_pending.is_some() || self.composing.is_some() || self.calm_composing.is_some() {
            return;
        }
        self.calm_compose = false;
        let srcs = [false, true].map(|dry| crate::packs::compose_calm_src(assets, "world.wgsl", dry));
        let snippets = crate::shaders::snippets(assets, &HOOK);
        let prep = gpu.warm_prep();
        let job = std::thread::Builder::new()
            .name("calm world shaders".into())
            .spawn(move || {
                let calm = srcs.map(|s| s.and_then(|s| s.compose_calm(&[(&HOOK, &snippets)])));
                if let Some(prep) = prep {
                    for (i, s) in calm.iter().enumerate() {
                        if let Some(s) = s {
                            prep.prep(s, CALM_ENTRIES);
                            if i == 0 {
                                prep.prep(s, CALM_FIRST_ENTRIES);
                            }
                        }
                    }
                }
                calm
            });
        match job {
            Ok(job) => self.calm_composing = Some(job),
            Err(e) => {
                log::warn!("calm world shaders composed on the main thread: {e}");
                let calm = Self::calm_shaders(assets);
                self.warm_calm(gpu, calm);
            }
        }
    }

    /// The calm shaders' pipelines compiled behind (`warm`), for `finish_calm`.
    fn warm_calm(&mut self, gpu: &mut dyn Backend, calm: [Option<Shader>; 2]) {
        let sets: Vec<&Shader> = calm.iter().flatten().collect();
        if !sets.is_empty() {
            // chiacraft: quiet (`Backend::set_warm_quiet`): a world is being played meanwhile.
            gpu.set_warm_quiet(Some(crate::lower_priority));
            self.calm_ticket = Self::warm(gpu, &sets, None, false, None, Vec::new(), true, false);
            gpu.set_warm_quiet(None);
        }
        self.calm_pending = calm;
        self.calm_since = std::time::Instant::now();
    }

    /// Trades the colour pipelines in use with `set`'s.
    fn swap_pipes(&mut self, set: &mut ColorPipes) {
        std::mem::swap(&mut self.face_pipes, &mut set.face);
        std::mem::swap(&mut self.quad_pipes, &mut set.quad);
        std::mem::swap(&mut self.lod_pipe, &mut set.lod);
        std::mem::swap(&mut self.water_pipe, &mut set.water);
        std::mem::swap(&mut self.lod_mesh, &mut set.lod_mesh);
        std::mem::swap(&mut self.lod_open_pipe, &mut set.lod_open);
        std::mem::swap(&mut self.lod_end_pipe, &mut set.lod_end);
        std::mem::swap(&mut self.lod_on_depth, &mut set.lod_on_depth);
        std::mem::swap(&mut self.cutout_split, &mut set.cutout_split);
        std::mem::swap(&mut self.fade_pipes, &mut set.fade);
    }

    /// Draws with the calm pipelines (`gpu_layout::CALM_OFF`) at `level` 1, the calm-and-dry ones
    /// (`DRY_OFF`) at 2, the plain ones at 0; a level the pack has no set for takes the one below.
    /// Call before the frame's draws.
    pub fn set_calm(&mut self, level: u8) {
        let want = (1..=level.min(2))
            .rev()
            .find(|&l| self.calm_sets[l as usize - 1].is_some())
            .unwrap_or(0);
        if want == self.calm_level {
            return;
        }
        for l in [self.calm_level, want] {
            if l > 0
                && let Some(mut set) = self.calm_sets[l as usize - 1].take()
            {
                self.swap_pipes(&mut set);
                self.calm_sets[l as usize - 1] = Some(set);
            }
        }
        self.calm_level = want;
    }

    /// Puts the plain pipelines back in use and destroys the calm ones (before a reload or drop).
    fn drop_calm(&mut self, gpu: &mut dyn Backend) {
        self.set_calm(0);
        for set in self
            .calm_sets
            .iter_mut()
            .filter_map(Option::take)
            .collect::<Vec<_>>()
        {
            for p in set
                .face
                .into_iter()
                .chain(set.quad)
                .chain([set.lod])
                .chain(set.water)
                .chain(set.lod_mesh.into_iter().flatten())
                .chain(set.lod_open)
                .chain(set.lod_end)
                .chain(set.lod_on_depth.into_iter().flatten())
                .chain(set.cutout_split.into_iter().flatten())
                .chain(set.fade.into_iter().flatten())
            {
                gpu.destroy_pipeline(p);
            }
        }
    }

    /// The block texture tables (`GameTextures::world_tables`) on the GPU.
    fn texture_info(gpu: &mut dyn Backend, textures: &GameTextures) -> (BufferId, BufferId, u32) {
        let (info, mut frames) = textures.world_tables();
        // Upstream's overlays became face layers, so there is no overlay table any more. Chiacraft's
        // shader pack still reads one at `g.extra.x`: a table of zeros (no overlay) after the frames.
        // SYNC: drop this once the pack draws grass sides through the upper face layer.
        let overlays = frames.len() as u32;
        frames.extend(std::iter::repeat_n(0, info.len() / 4));
        let tex_info = gpu.create_buffer((info.len().max(1) * 4) as u64, usage::STORAGE, "texture info");
        gpu.write_buffer(tex_info, 0, bytemuck::cast_slice(&info));
        let anim = gpu.create_buffer((frames.len() * 4) as u64, usage::STORAGE, "texture frames");
        gpu.write_buffer(anim, 0, bytemuck::cast_slice(&frames));
        (tex_info, anim, overlays)
    }

    /// Builds the texture tables again when textures were loaded since (cheap: a few words per
    /// block texture).
    pub fn set_textures(&mut self, gpu: &mut dyn Backend, textures: &GameTextures) {
        self.glow = textures.glow_buffer();
        self.mat = textures.mat_buffer();
        textures.release_retired(gpu);
        if self.tex_generation == textures.generation() {
            return;
        }
        gpu.destroy_buffer(self.tex_info);
        gpu.destroy_buffer(self.anim);
        (self.tex_info, self.anim, self.overlays) = Self::texture_info(gpu, textures);
        self.tex_generation = textures.generation();
    }

    fn pipelines(gpu: &mut dyn Backend, shader: &Shader) -> Result<([PipelineId; 4], [PipelineId; 4], PipelineId), String> {
        let depth_write = Some(DepthState { write: true, compare: Compare::GreaterEqual });
        // See-through blocks only test depth, unless the shader pack wants their surface in it.
        let depth_read = Some(DepthState { write: crate::packs::translucent_depth(), compare: Compare::GreaterEqual });
        // A face's layers over its first: depth tested, never written.
        let layer_depth = Some(DepthState { write: false, compare: Compare::GreaterEqual });
        let layers = if shader
            .module
            .entry_points
            .iter()
            .any(|entry| entry.name == "fs_layers")
        {
            "fs_layers"
        } else {
            "fs_translucent"
        };
        let mut make = |label: &str, vs: &str, fs: &str, depth, blend, cull| {
            gpu.create_pipeline(&PipelineDesc {
                label,
                shader,
                vertex: vs,
                fragment: Some(fs),
                color: Some(crate::post::world_format()),
                depth,
                blend,
                cull_back: cull,
                topology: Topology::Triangles,
                motion: crate::post::motion(),
            })
            .map_err(|e| e.0)
        };
        // `WEFT_NO_ALPHA_TEST=1`: cutout (leaves, plants) drawn as opaque, no discard, to measure
        // what alpha testing costs (a Mac row; leaves then show as solid boxes).
        let cutout = if std::env::var_os("WEFT_NO_ALPHA_TEST").is_some() { "fs_opaque" } else { "fs_cutout" };
        let faces = [
            make("faces opaque", "vs_face", opaque_face_entry(shader), depth_write, Blend::None, true)?,
            make("faces cutout", "vs_face", cutout, depth_write, Blend::None, true)?,
            make("faces translucent", "vs_face", "fs_translucent", depth_read, Blend::Alpha, true)?,
            // A face's layers over its first, on the very same corners: no depth of their own.
            make("faces layers", "vs_face", layers, layer_depth, Blend::Alpha, true)?,
        ];
        let quads = [
            make("quads opaque", "vs_quad", "fs_opaque", depth_write, Blend::None, true)?,
            make("quads cutout", "vs_quad", cutout, depth_write, Blend::None, true)?,
            make("quads translucent", "vs_quad", "fs_translucent", depth_read, Blend::Alpha, true)?,
            make("quads layers", "vs_quad", layers, layer_depth, Blend::Alpha, true)?,
        ];
        let lod = make("distant terrain", "vs_lod", "fs_lod", depth_write, Blend::None, true)?;
        Ok((faces, quads, lod))
    }

    /// The engine's world shader when `shader` (a pack's) lacks upstream Weft's distant forest,
    /// surface or far-tile entries; None when it has them all.
    fn lod_engine_shader(shader: &Shader, assets: &crate::assets::Assets) -> Option<Shader> {
        let has = |name: &str| shader.module.entry_points.iter().any(|e| e.name == name);
        if ["vs_forest", "fs_forest", "fs_lod_surface", "vs_lod_far", "fs_lod_far", "fs_lod_far_water"]
            .iter()
            .all(|n| has(n))
        {
            return None;
        }
        crate::packs::compose_engine(assets, "world.wgsl", &[(&HOOK, &[])])
            .map_err(|e| log::error!("engine world shader for distant terrain: {}", e.0))
            .ok()
            .map(|s| s.0)
    }

    /// `lod_extra`: distant forests, then see-through distant surfaces (upstream Weft).
    fn lod_extra_pipelines(gpu: &mut dyn Backend, shader: &Shader) -> Option<[PipelineId; 2]> {
        let mut make = |label, vs, fs, depth, blend, cull| {
            gpu.create_pipeline(&PipelineDesc {
                label,
                shader,
                vertex: vs,
                fragment: Some(fs),
                color: Some(crate::post::world_format()),
                depth,
                blend,
                cull_back: cull,
                topology: Topology::Triangles,
                motion: crate::post::motion(),
            })
            .map_err(|e| log::error!("distant terrain {label}: {}", e.0))
            .ok()
        };
        let forest = make(
            "distant forest",
            "vs_forest",
            "fs_forest",
            Some(DepthState { write: true, compare: Compare::GreaterEqual }),
            Blend::None,
            false,
        )?;
        let surfaces = make(
            "distant surfaces",
            "vs_lod",
            "fs_lod_surface",
            Some(DepthState { write: false, compare: Compare::GreaterEqual }),
            Blend::Alpha,
            true,
        )?;
        Some([forest, surfaces])
    }

    /// Optional pack entry for world quads whose entire draw has water tint.
    /// Match the ordinary translucent pipeline's attachments and depth exactly.
    fn water_pipeline(gpu: &mut dyn Backend, shader: &Shader) -> Option<PipelineId> {
        if !shader.module.entry_points.iter().any(|e| e.name == "fs_water_quads") {
            return None;
        }
        gpu.create_pipeline(&PipelineDesc {
            label: "water quads",
            shader,
            vertex: "vs_quad",
            fragment: Some("fs_water_quads"),
            color: Some(crate::post::world_format()),
            depth: Some(DepthState { write: crate::packs::translucent_depth(), compare: Compare::GreaterEqual }),
            blend: Blend::Alpha,
            cull_back: true,
            topology: Topology::Triangles,
            motion: crate::post::motion(),
        })
        .map_err(|e| log::warn!("water quads using mixed shader: {}", e.0))
        .ok()
    }

    /// `lod_open_pipe` (`entry` "fs_lod_open") or `lod_end_pipe` ("fs_lod_end"): None when the
    /// pack lacks the entry, or it fails.
    fn lod_open_pipeline(gpu: &mut dyn Backend, shader: &Shader, entry: &str) -> Option<PipelineId> {
        if !lod_open_entry(shader, entry) {
            return None;
        }
        // Not on a phone until measured there: its `discard` costs a tiled GPU's hidden-surface
        // removal (the Pixel 10: a third of the world pass for `fs_lod`'s).
        if entry == "fs_lod_end" && cfg!(target_os = "android") {
            return None;
        }
        gpu.create_pipeline(&PipelineDesc {
            label: if entry == "fs_lod_end" { "distant terrain end" } else { "distant terrain open" },
            shader,
            vertex: "vs_lod",
            fragment: Some(entry),
            color: Some(crate::post::world_format()),
            depth: Some(DepthState { write: true, compare: Compare::GreaterEqual }),
            blend: Blend::None,
            cull_back: true,
            topology: Topology::Triangles,
            motion: crate::post::motion(),
        })
        .map_err(|e| log::error!("world shader {entry}: {}", e.0))
        .ok()
    }

    fn lod_mesh_pipelines(gpu: &mut dyn Backend, shader: &Shader) -> [Option<PipelineId>; 2] {
        let Some(shader) = shader.mesh_variant.as_deref().filter(|_| gpu.mesh_draw_count()) else {
            return [None; 2];
        };
        [false, true].map(|equal| {
            let desc = PipelineDesc {
                label: "open terrain meshlets",
                shader,
                vertex: "ms_lod_open",
                fragment: Some("fs_lod_open"),
                color: Some(crate::post::world_format()),
                depth: Some(DepthState {
                    write: !equal, compare: if equal { Compare::Equal } else { Compare::GreaterEqual },
                }),
                blend: Blend::None,
                cull_back: true,
                topology: Topology::Triangles,
                motion: crate::post::motion(),
            };
            gpu.create_pipeline(&desc).map_err(|e| log::warn!("mesh pipeline unavailable: {e:?}")).ok()
        })
    }

    /// chiacraft (farcost): `lod_depth_pipes` (`on_depth` false: depth alone, laid) or `lod_on_depth`
    /// (true: the colour entries where the depth equals theirs, writing none), for kinds 3, 6, 7.
    /// None on a phone, or when the pack lacks one of the entries, or one fails.
    fn lod_depth_pipelines(gpu: &mut dyn Backend, shader: &Shader, on_depth: bool) -> Option<[PipelineId; 3]> {
        if !lod_split() {
            return None;
        }
        let (fragments, depth, label) = if on_depth {
            (
                [Some("fs_lod"), Some("fs_lod_open"), Some("fs_lod_end")],
                DepthState { write: false, compare: Compare::Equal },
                "distant terrain on its depth",
            )
        } else {
            (
                [Some("fs_lod_depth"), None, Some("fs_lod_end_depth")],
                DepthState { write: true, compare: Compare::GreaterEqual },
                "distant terrain depth",
            )
        };
        let mut made = Vec::with_capacity(3);
        // chiacraft (prepass-cost, 12-05): the tiles in the cubes' mask (slot 0) with the pack's
        // `vs_lod_cut` where it has one: their faces the cubes stand in for whole get no triangle.
        for (slot, fragment) in fragments.into_iter().enumerate() {
            let desc = PipelineDesc {
                label,
                shader,
                vertex: lod_ground_vertex(shader, slot, on_depth),
                fragment,
                color: on_depth.then(crate::post::world_format),
                depth: Some(depth),
                blend: Blend::None,
                cull_back: true,
                topology: Topology::Triangles,
                motion: on_depth && crate::post::motion(),
            };
            match gpu.create_pipeline(&desc) {
                Ok(p) => made.push(p),
                Err(e) => {
                    log::error!("{label}: {}", e.0);
                    for p in made {
                        gpu.destroy_pipeline(p);
                    }
                    return None;
                }
            }
        }
        made.try_into().ok()
    }

    /// chiacraft (farcost): with this frame's distant terrain depth (`lod_pre_now`), the pipeline of a
    /// distant terrain ground run of `kind` (3, 6, 7): its colour entry where the depth is its own.
    fn lod_equal_pipe(&self, kind: u8, layer: u8) -> Option<PipelineId> {
        let p = self
            .lod_on_depth
            .filter(|_| self.lod_pre_now && layer == 0)?;
        lod_depth_slot(kind)
            .filter(|&k| self.lod_pre_kinds & (1 << k) != 0)
            .map(|k| p[k])
    }

    /// `cutout_split`: None when `cutout_prepass()` is off, the shader lacks `fs_cutout_depth` or
    /// `fs_cutout_shade`, or one fails.
    // chiacraft (phone cutout split, 12-06): back with `Blend::NoColor` (gone with our Android backend
    // at the Weft sync 11-22), and the engine's own world shader has the two entries (phones draw
    // with no pack).
    fn cutout_split_pipelines(gpu: &mut dyn Backend, shader: &Shader) -> Option<[PipelineId; 4]> {
        if !cutout_split_entries(shader) {
            return None;
        }
        let lay = DepthState { write: true, compare: Compare::GreaterEqual };
        let equal = DepthState { write: false, compare: Compare::Equal };
        let mut made = Vec::new();
        for (label, vs, fs, depth, blend) in [
            ("faces cutout depth", "vs_face", "fs_cutout_depth", lay, Blend::NoColor),
            ("faces cutout shade", "vs_face", "fs_cutout_shade", equal, Blend::None),
            ("quads cutout depth", "vs_quad", "fs_cutout_depth", lay, Blend::NoColor),
            ("quads cutout shade", "vs_quad", "fs_cutout_shade", equal, Blend::None),
        ] {
            match gpu.create_pipeline(&PipelineDesc {
                label,
                shader,
                vertex: vs,
                fragment: Some(fs),
                color: Some(crate::post::world_format()),
                depth: Some(depth),
                blend,
                cull_back: true,
                topology: Topology::Triangles,
                motion: crate::post::motion(),
            }) {
                Ok(p) => made.push(p),
                Err(e) => {
                    log::error!("world shader {fs}: {}", e.0);
                    for p in made {
                        gpu.destroy_pipeline(p);
                    }
                    return None;
                }
            }
        }
        made.try_into().ok()
    }

    /// With this frame's depth prepass (`prepass_now`), the pipeline of a run of `kind` (0 faces, 1
    /// quads) and `layer` (0 opaque, 1 cutout): the world's own entry, where the depth equals its own.
    fn equal_pipe(&self, kind: u8, layer: u8) -> Option<PipelineId> {
        let p = self.pre_pipes.filter(|_| self.prepass_now)?;
        (kind < 2 && layer < 2).then(|| p[4 + kind as usize * 2 + layer as usize])
    }

    /// The two passes of a run of `kind` (0 faces, 1 quads) and `layer` (1 cutout) when cutout
    /// blocks are split (`cutout_split`): depth, then shade.
    fn split_of(&self, kind: u8, layer: u8) -> Option<(PipelineId, PipelineId)> {
        // The cube prepass already covers both faces and quads. Keep
        // the Equal draw in that case, including the coplanar alpha test.
        if self.prepass_now {
            return None;
        }
        let s = self.cutout_split?;
        (layer == 1 && kind < 2).then(|| (s[kind as usize * 2], s[kind as usize * 2 + 1]))
    }

    /// `fade_pipes`: None when the pack lacks `fs_opaque_fade`, or one fails. Cutout and
    /// translucent draw with `fs_cutout_fade` and `fs_translucent_fade` where the shader has them,
    /// else with their plain fragments, which then fade by themselves (`fade_entry`).
    fn fade_pipelines(gpu: &mut dyn Backend, shader: &Shader) -> Option<[PipelineId; 6]> {
        // chiacraft (lod-ab, 11-29): the engine's own `world.wgsl` has them too (shaders off).
        let pack = crate::packs::pack_source("world.wgsl").is_some();
        if pack && !crate::packs::pack_uses("world.wgsl", "fs_opaque_fade") {
            return None;
        }
        let cutout = fade_entry(shader, "fs_cutout_fade", "fs_cutout");
        let translucent = fade_entry(shader, "fs_translucent_fade", "fs_translucent");
        let solid = Some(DepthState { write: true, compare: Compare::GreaterEqual });
        let see_through = Some(DepthState { write: crate::packs::translucent_depth(), compare: Compare::GreaterEqual });
        let mut made = Vec::new();
        for (label, vs, fs, depth, blend) in [
            ("faces opaque fading", "vs_face", "fs_opaque_fade", solid, Blend::None),
            ("faces cutout fading", "vs_face", cutout, solid, Blend::None),
            ("faces translucent fading", "vs_face", translucent, see_through, Blend::Alpha),
            ("quads opaque fading", "vs_quad", "fs_opaque_fade", solid, Blend::None),
            ("quads cutout fading", "vs_quad", cutout, solid, Blend::None),
            ("quads translucent fading", "vs_quad", translucent, see_through, Blend::Alpha),
        ] {
            match gpu.create_pipeline(&PipelineDesc {
                label,
                shader,
                vertex: vs,
                fragment: Some(fs),
                color: Some(crate::post::world_format()),
                depth,
                blend,
                cull_back: true,
                topology: Topology::Triangles,
                motion: crate::post::motion(),
            }) {
                Ok(p) => made.push(p),
                Err(e) => {
                    log::error!("world shader {fs}: {}", e.0);
                    for p in made {
                        gpu.destroy_pipeline(p);
                    }
                    return None;
                }
            }
        }
        made.try_into().ok()
    }

    /// The shadow pass's pipelines when the shader pack asks for sun shadows: depth only, the
    /// pack's `fs_shadow` leaving out the see-through texels of cutout blocks (leaves cast dappled
    /// shadows). Both sides drawn: what faces away from the sun casts as well.
    fn shadow_pipelines(gpu: &mut dyn Backend, shader: &Shader) -> Option<[PipelineId; 4]> {
        if !crate::packs::sun_shadows() {
            return None;
        }
        let depth = Some(DepthState { write: true, compare: Compare::GreaterEqual });
        let mut made: Vec<PipelineId> = Vec::new();
        for (label, vs, fs) in [
            ("faces shadow", "vs_face", None),
            ("faces shadow cutout", "vs_face", Some("fs_shadow")),
            ("quads shadow", "vs_quad", None),
            ("quads shadow cutout", "vs_quad", Some("fs_shadow")),
        ] {
            match gpu.create_pipeline(&PipelineDesc {
                label,
                shader,
                vertex: vs,
                fragment: fs,
                color: None,
                depth,
                blend: Blend::None,
                cull_back: false,
                topology: Topology::Triangles,
                motion: false,
            }) {
                Ok(p) => made.push(p),
                Err(e) => {
                    log::error!("sun shadows: {}", e.0);
                    for p in made {
                        gpu.destroy_pipeline(p);
                    }
                    return None;
                }
            }
        }
        Some([made[0], made[1], made[2], made[3]])
    }

    /// The far cascade's pipeline for distant terrain (`lod_shadow_pipe`): depth only, the pack's
    /// `fs_lod_shadow` dropping the columns cubes show. None without sun shadows or that entry.
    fn lod_shadow_pipeline(gpu: &mut dyn Backend, shader: &Shader, shadows: bool) -> Option<PipelineId> {
        if !shadows || !crate::packs::pack_uses("world.wgsl", "fs_lod_shadow") {
            return None;
        }
        gpu.create_pipeline(&PipelineDesc {
            label: "distant terrain shadow",
            shader,
            vertex: lod_ground_vertex(shader, 2, false),
            fragment: Some("fs_lod_shadow"),
            color: None,
            depth: Some(DepthState { write: true, compare: Compare::GreaterEqual }),
            blend: Blend::None,
            cull_back: false,
            topology: Topology::Triangles,
            motion: false,
        })
        .map_err(|e| log::error!("distant terrain shadows: {}", e.0))
        .ok()
    }

    /// chiacraft (lod-ab, 11-28): `forest_shadow_pipe`, None without sun shadows or the pack's
    /// `vs_forest_shadow` and `fs_forest_shadow`.
    fn forest_shadow_pipeline(gpu: &mut dyn Backend, shader: &Shader, shadows: bool) -> Option<PipelineId> {
        if !shadows
            || !crate::packs::pack_uses("world.wgsl", "vs_forest_shadow")
            || !crate::packs::pack_uses("world.wgsl", "fs_forest_shadow")
        {
            return None;
        }
        gpu.create_pipeline(&PipelineDesc {
            label: "distant trees shadow",
            shader,
            vertex: "vs_forest_shadow",
            fragment: Some("fs_forest_shadow"),
            color: None,
            depth: Some(DepthState { write: true, compare: Compare::GreaterEqual }),
            blend: Blend::None,
            cull_back: false,
            topology: Topology::Triangles,
            motion: false,
        })
        .map_err(|e| log::error!("distant trees shadows: {}", e.0))
        .ok()
    }

    /// chiacraft (lod-ab, 11-28): whether the far cascade holds the distant trees: asked for
    /// (`core:shadow_far_trees`) and the pack can draw them (`forest_shadow_pipe`).
    pub fn forest_shadows(&self) -> bool {
        self.forest_shadow_pipe.is_some() && crate::config::by_name("core:shadow_far_trees").is_some_and(|e| crate::config::get(e) > 0.5)
    }

    /// Whether the shader pack's sun shadows can be drawn (`draw_shadow`).
    pub fn has_shadows(&self) -> bool {
        self.shadow_pipes.is_some()
    }

    /// Whether the pack colours the sun through see-through blocks (`draw_shadow` with `tint`).
    pub fn has_shadow_tint(&self) -> bool {
        self.shadow_tint_pipes.is_some()
    }

    /// The see-through layer's pipelines for the near cascade's tint maps (Bliss's coloured
    /// translucent shadows, method only; gap table #20, 11-26): the pack's `fs_shadow_tint` writes
    /// the light a pane lets through, and its depth is kept for the nearest pane. None without sun
    /// shadows or that entry.
    fn shadow_tint_pipelines(gpu: &mut dyn Backend, shader: &Shader, shadows: bool) -> Option<[PipelineId; 2]> {
        if !shadows || !crate::packs::pack_uses("world.wgsl", "fs_shadow_tint") {
            return None;
        }
        let mut made: Vec<PipelineId> = Vec::new();
        for (label, vs) in [("faces shadow tint", "vs_face"), ("quads shadow tint", "vs_quad")] {
            match gpu.create_pipeline(&PipelineDesc {
                label,
                shader,
                vertex: vs,
                fragment: Some("fs_shadow_tint"),
                color: Some(Format::Rgba8Unorm),
                depth: Some(DepthState { write: true, compare: Compare::GreaterEqual }),
                blend: Blend::None,
                cull_back: false,
                topology: Topology::Triangles,
                motion: false,
            }) {
                Ok(p) => made.push(p),
                Err(e) => {
                    log::error!("shadow tint: {}", e.0);
                    for p in made {
                        gpu.destroy_pipeline(p);
                    }
                    return None;
                }
            }
        }
        Some([made[0], made[1]])
    }

    /// The terrain's solid and cutout blocks within the shadow box `light` (camera-relative to its
    /// clip space, an orthographic box along the light) into the bound depth target: the world's
    /// cubes only (structures and distant terrain cast none), with `scene` the shadow pass's.
    /// `leaning`: structures that lean (chiacraft, a falling tree), their block (0, 0, 0)'s place
    /// in the world, pivot and rotation: they cast shadows, turned; other structures cast none.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_shadow(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        frame: &FrameInfo,
        cam: &Camera,
        light: Mat4,
        scene: BufferId,
        cascade: usize,
        leaning: &[(u64, DVec3, Lean)],
        tint: bool,
        part: (u32, u32),
    ) {
        let Some(pipes) = self.shadow_pipes else { return };
        let tint_pipes = self.shadow_tint_pipes;
        if tint && tint_pipes.is_none() {
            return;
        }
        let cam_block = cam.pos.floor();
        let cam_cube: IVec3 = cam_block.as_ivec3() >> 4i32;
        let cam_frac = (cam.pos - (cam_cube * 16).as_dvec3()).as_vec3();
        let globals = Globals {
            cam_frac: [cam_frac.x, cam_frac.y, cam_frac.z, 0.0],
            ids: [0, 0, (self.biome_table.len() / crate::content::content().tint_kinds.len()) as u32, self.tint_tiles],
            cam_cube: cam_cube.extend(0).to_array(),
            extra: [self.overlays, 0, crate::content::content().tint_kinds.len() as u32, self.lod_half],
        };
        let gbuf = self.shadow_globals[frame.slot];
        gpu.mapped(gbuf)[..size_of::<Globals>()].copy_from_slice(bytemuck::bytes_of(&globals));
        // The light's box on all six sides: along the light too, so what lies beyond its depth (the
        // ground far behind, caves deep under) is not drawn into the map for nothing.
        let planes = box_planes(light);
        // The faces the light falls on: the same for every mesh (it comes from one direction), not
        // the ones the camera sees. Its depth row points toward it (reverse depth). Faces nearly
        // edge-on to it are kept either way.
        let to_light = light.row(2).truncate().normalize_or_zero();
        let sides = [to_light.x > -0.05, to_light.y > -0.05, to_light.z > -0.05, to_light.x < 0.05, to_light.y < 0.05, to_light.z < 0.05];
        let side = (16 << REGION) as f32;
        // chiacraft (frame-passes, 12-07): each cascade's list in the `update split` line.
        let list_part = crate::diag::part(match (cascade, tint) {
            (_, true) => "rec: shadow tint list",
            (0, _) => "rec: shadow near list",
            (1, _) => "rec: shadow far list",
            _ => "rec: shadow mid list",
        });
        let mut batches = std::mem::take(&mut self.shadow_batches);
        batches.reset(self.faces.pages.len().max(self.quads.pages.len()));
        let mut translucent = std::mem::take(&mut self.shadow_tint_draws);
        self.shadow_calls += 1;
        let light_bits = light.to_cols_array().map(f32::to_bits);
        let share = self.shadow_share.take().filter(|s| {
            tint && cascade != 1
                && part == (0, 1)
                && s.0 + 1 == self.shadow_calls
                && s.1 == light_bits
                && s.2 == cam_cube
                && s.3 == leaning.len()
        });
        let walked = share.is_none();
        if walked {
            translucent.clear();
        }
        let share_tint = cascade == 0 && !tint && tint_pipes.is_some() && part == (0, 1) && shadow_list_share();
        let layers = if tint { 2..3 } else if share_tint { 0..3 } else { 0..2 };
        if walked {
            // Keep the original region order, including table-only casters. Helpers
            // never access the GPU or the shared command buffers.
            enum Casters<'a> {
                Mixed(&'a [(MeshKey, GpuMesh)]),
                Opaque(&'a [(IVec3, GpuMesh)]),
            }
            let mut work = Vec::new();
            let mut count = 0;
            let mut visit = |r: IVec3, group, n: usize| {
                if !in_part(r.x, r.y, r.z, part) {
                    return;
                }
                let center = ((r << REGION) - cam_cube).as_vec3() * 16.0 - cam_frac + Vec3::splat(side / 2.0);
                let mut inside = true;
                for pl in &planes {
                    let d = pl.dot(center.extend(1.0));
                    if d <= -side * 0.8661 {
                        return;
                    }
                    inside &= d > side * 0.8661;
                }
                work.push((inside, group));
                count += n;
            };
            for (&(f, r), meshes) in &self.regions {
                if f == 0 {
                    visit(r, Casters::Mixed(meshes), meshes.len());
                }
            }
            if !tint {
                for (&r, cubes) in &self.table_only_regions {
                    visit(r, Casters::Opaque(cubes), cubes.len());
                }
            }
            let collect = |groups: &[(bool, Casters<'_>)], out: &mut ShadowBatches, glass: &mut Vec<DrawRecord>| {
                for (inside, group) in groups {
                    let mut add = |key: MeshKey, m: &GpuMesh| {
                        let c = (key.1 - cam_cube).as_vec3() * 16.0 - cam_frac + Vec3::splat(8.0);
                        if *inside || planes.iter().all(|pl| pl.dot(c.extend(1.0)) > -13.86) {
                            mesh_draws(m, key, c, 0, cam_cube, sides, layers.clone(), |d| {
                                if d.1 == 2 {
                                    glass.push(d);
                                } else {
                                    out.push(d.0, d.1, d.2, d.3, d.4);
                                }
                            });
                        }
                    };
                    match group {
                        Casters::Mixed(meshes) => {
                            for (key, m) in *meshes {
                                if key.0 == 0 {
                                    add(*key, m);
                                }
                            }
                        }
                        Casters::Opaque(cubes) => {
                            for (pos, m) in *cubes {
                                add((0, *pos), m);
                            }
                        }
                    }
                }
            };
            if count >= 4096 && work.len() >= 16 && near_frame_helpers() {
                // Bound scratch ownership and retain per-page capacities across
                // cascades. Merge in index order, including the shared tint list.
                let chunk = work.len().div_ceil(16);
                let n = work.len().div_ceil(chunk);
                let stride = batches.stride;
                if self.shadow_chunks.len() < n {
                    self.shadow_chunks.resize_with(n, Default::default);
                }
                let chunks = &mut self.shadow_chunks[..n];
                crate::frame_par_mut(chunks, &|i, (out, glass)| {
                    out.reset(stride);
                    glass.clear();
                    collect(&work[i * chunk..((i + 1) * chunk).min(work.len())], out, glass);
                });
                for (out, glass) in chunks {
                    if batches.pages.len() < out.pages.len() {
                        batches.pages.resize_with(out.pages.len(), Vec::new);
                    }
                    for (dst, src) in batches.pages.iter_mut().zip(&mut out.pages) {
                        dst.append(src);
                    }
                    batches.len += out.len;
                    translucent.append(glass);
                }
            } else {
                collect(&work, &mut batches, &mut translucent);
            }
        }
        let mut emit = |d: DrawRecord| {
            if d.1 == 2 {
                translucent.push(d);
            } else {
                batches.push(d.0, d.1, d.2, d.3, d.4);
            }
        };
        // Leaning structures (a falling tree), every face (the light's side turns with them).
        for (i, &(id, origin, _)) in leaning.iter().enumerate().filter(|_| part.0 == 0 && walked) {
            let at = (origin - (cam_cube * 16).as_dvec3()).as_vec3();
            for (&(f, _), meshes) in &self.regions {
                if f != id {
                    continue;
                }
                for &(key, m) in meshes {
                    if key.0 == id {
                        let lo = at + key.1.as_vec3() * 16.0 - cam_frac;
                        mesh_draws(&m, key, lo + Vec3::splat(8.0), i as i32 + 1, cam_cube, [true; 6], layers.clone(), &mut emit);
                    }
                }
            }
        }
        // chiacraft (frame-passes): the near cascade keeps its see-through records for the tint pass
        // drawn next with the same light (`mod.rs` `draw_shadows`): it was a second walk of every
        // region for them (`shadow_share`, checked above).
        if share_tint {
            self.shadow_share = Some((self.shadow_calls, light_bits, cam_cube, leaning.len()));
        }
        // The far cascade: the distant terrain's tiles shown (`lod_draw`) within the light's box,
        // behind the camera too (their shadows fall into view), as `draw` makes their records.
        if cascade == 1 && self.lod_shadow_pipe.is_some() {
            use super::lod::{ALWAYS, BESIDE_CUBES, FOREST, PLANTS, SURFACE};
            let trees = self.forest_shadows();
            // The diagnostic is read at the start of the next refresh.
            // Count every share of this map, including the first after a restart.
            if part.0 == 0 {
                self.far_forest_quads = 0;
            }
            // chiacraft (masked parent, `core:lod_masked_parent`): the parents drawn over part of themselves cast
            // over that part (`lod_masked`; the pack's `fs_lod_shadow` cuts the rest), their crowns left out.
            let tiles = self
                .lod_draw
                .iter()
                .map(|&(key, _)| (key, 0u8))
                .chain(self.lod_masked.iter().map(|&(key, quads, _)| (key, quads)));
            for (key, quads) in tiles {
                let o = key.origin();
                if !in_part(o.x, key.level as i32, o.y, part) {
                    continue;
                }
                let Some(&(a, counts, (y0, y1), spill)) = self.lod.get(&key) else { continue };
                let half = Vec3::new(key.size() as f32, (y1 - y0) as f32, key.size() as f32) / 2.0;
                let center = Vec3::new(o.x as f32, y0 as f32, o.y as f32) + half - (cam_cube * 16).as_vec3() - cam_frac;
                if !planes
                    .iter()
                    .all(|pl| pl.dot(center.extend(1.0)) > -(half + Vec3::new(spill as f32, 0.0, spill as f32)).length())
                {
                    continue;
                }
                // The ground and its walls (upstream Weft's first two parts), every side.
                let count: u32 = counts[ALWAYS].iter().chain(&counts[BESIDE_CUBES]).sum();
                let pad = if key.level == 0 { crate::gpu_layout::lod_face::DETAIL_PAD as i32 / 16 } else { 0 };
                let origin = [
                    o.x / 16 - cam_cube.x - pad,
                    -cam_cube.y,
                    o.y / 16 - cam_cube.z - pad,
                    if quads != 0 {
                        crate::gpu_layout::lod_masked_data(key.level, 1.0, quads)
                    } else {
                        crate::gpu_layout::lod_draw_data(key.level, 1.0)
                    },
                ];
                let args = |start: u32, n: u32| DrawIndexedArgs {
                    indices: n * 6,
                    instances: 1,
                    first_index: 0,
                    vertex_offset: (start * 4) as i32,
                    first_instance: 0,
                };
                if count > 0 {
                    batches.push(3, 0, a.page, args(a.offset, count), origin);
                }
                // chiacraft (lod-ab, 11-28): its trees (`core:shadow_far_trees`), after its ground,
                // walls, surfaces and plants, as `draw` finds them.
                if trees && quads == 0 && counts[FOREST][0] > 0 {
                    let at = a.offset + count + counts[SURFACE].iter().sum::<u32>() + counts[PLANTS][0];
                    batches.push(8, 0, a.page, args(at, counts[FOREST][0]), origin);
                    self.far_forest_quads += counts[FOREST][0] as u64;
                }
            }
        }
        if tint {
            // Preserve the old order for blended casters, including ties.
            translucent.sort_unstable_by_key(|d| (d.0, d.1, d.2));
            for d in &translucent {
                batches.push(d.0, d.1, d.2, d.3, d.4);
            }
        }
        self.shadow_tint_draws = translucent;
        self.shadow_batches = batches;
        let batches = &self.shadow_batches;
        let n = batches.len;
        drop(list_part);
        if n == 0 {
            return;
        }
        let obuf =
            crate::gpu_layout::frame_buffer(gpu, &mut self.shadow_origins[cascade], frame.slot, n, 16, usage::STORAGE, "shadow origins");
        let ibuf =
            crate::gpu_layout::frame_buffer(gpu, &mut self.shadow_indirect[cascade], frame.slot, n, 20, usage::INDIRECT, "shadow indirect");
        // As `draw`'s: three vec4 a structure (offset and light, rotation, pivot and 1 for leaning).
        let entries = (leaning.len() as u32 + 1) * 3;
        // After them, at the 256-byte boundaries a bound range needs, upstream's per-body rotations
        // (none: a leaning one turns by its own in `offsets`) and an empty list of dry volumes.
        let rot_at = (entries as u64 * 16).next_multiple_of(256);
        let rot_bytes = (leaning.len() as u64 + 1) * 16;
        let dry_at = (rot_at + rot_bytes).next_multiple_of(256);
        let dry_bytes = size_of::<crate::gpu_layout::GpuDryVolume>() as u64;
        let fbuf = crate::gpu_layout::frame_buffer(
            gpu,
            &mut self.shadow_offsets[cascade],
            frame.slot,
            ((dry_at + dry_bytes) / 16) as u32,
            16,
            usage::STORAGE,
            "shadow offsets",
        );
        {
            let offs = gpu.mapped(fbuf);
            offs[..48].fill(0);
            for (i, &(_, origin, (pivot, rot))) in leaning.iter().enumerate() {
                let at = (i + 1) * 48;
                let o = (origin - (cam_cube * 16).as_dvec3()).as_vec3();
                offs[at..at + 12].copy_from_slice(bytemuck::cast_slice(&o.to_array()));
                offs[at + 12..at + 16].copy_from_slice(&(crate::world::light::SKY_FULL as u32).to_le_bytes());
                offs[at + 16..at + 32].copy_from_slice(bytemuck::cast_slice(&rot.to_array()));
                offs[at + 32..at + 44].copy_from_slice(bytemuck::cast_slice(&pivot.to_array()));
                offs[at + 44..at + 48].copy_from_slice(&1.0f32.to_le_bytes());
            }
            for k in 0..=leaning.len() {
                let at = rot_at as usize + k * 16;
                offs[at..at + 16].copy_from_slice(bytemuck::bytes_of(&glam::Quat::IDENTITY.to_array()));
            }
            offs[dry_at as usize..(dry_at + dry_bytes) as usize].fill(0);
        }
        {
            let origins = gpu.mapped(obuf);
            for (k, d) in batches.pages.iter().flatten().enumerate() {
                origins[k * 16..k * 16 + 16].copy_from_slice(bytemuck::bytes_of(&d.1));
            }
        }
        {
            let indirect = gpu.mapped(ibuf);
            for (k, d) in batches.pages.iter().flatten().enumerate() {
                let mut a = d.0;
                a.first_instance = k as u32;
                indirect[k * 20..k * 20 + 20].copy_from_slice(bytemuck::bytes_of(&a));
            }
        }
        list.push(Cmd::IndexBuffer(self.quad_index));
        let mut start = 0usize;
        for (i, bucket) in batches.pages.iter().enumerate() {
            if bucket.is_empty() {
                continue;
            }
            let kind = i / batches.stride / 3;
            let layer = i / batches.stride % 3;
            let page = (i % batches.stride) as u32;
            let end = start + bucket.len();
            let cutout = layer as usize;
            let (pipe, buf) = if let (true, Some(t)) = (tint, tint_pipes) {
                if kind == 0 { (t[0], self.faces.buffer(page)) } else { (t[1], self.quads.buffer(page)) }
            } else if kind == 3 {
                // Only pushed with the pipeline there (above).
                (self.lod_shadow_pipe.unwrap_or(pipes[0]), self.faces.buffer(page))
            } else if kind == 8 {
                // The distant trees (above): only pushed with their pipeline.
                (self.forest_shadow_pipe.unwrap_or(pipes[0]), self.faces.buffer(page))
            } else if kind == 0 {
                (pipes[cutout], self.faces.buffer(page))
            } else {
                (pipes[2 + cutout], self.quads.buffer(page))
            };
            list.pipeline(pipe);
            use crate::gpu_layout::bind::world as b;
            list.bind(b::G, gbuf);
            list.bind(b::ORIGINS, obuf);
            list.bind(b::RECORDS, buf);
            list.bind(b::BIOMES, self.biomes);
            list.bind(b::TEX_INFO, self.tex_info);
            list.bind(b::FRAMES, self.anim);
            list.bind_range(b::OFFSETS, fbuf, 0, entries as u64 * 16);
            list.bind_range(b::BODY_ROTATIONS, fbuf, rot_at, rot_bytes);
            list.bind_range(b::DRY_VOLUMES, fbuf, dry_at, dry_bytes);
            list.bind(b::GLOW_MAP, self.glow);
            list.bind(b::TEX_SHADER, self.tex_shader);
            list.bind(b::SCENE, scene);
            list.bind(b::LOD_MASK, self.lod_mask.0);
            list.bind(b::SOLID, self.solid.buf);
            list.bind(b::MAT_MAP, self.mat);
            list.push(Cmd::DrawIndexedIndirect { buffer: ibuf, offset: start as u64 * 20, count: (end - start) as u32 });
            start = end;
        }
    }

    pub(super) fn far_promote_stats(&self) -> [u64; 4] {
        self.far_promote_stats
    }

    pub(super) fn far_upload_stats(&self) -> [u64; 4] {
        self.far_table.upload_stats
    }

    /// `core:ground_map` turned on or off since the world shader was composed (`reload_shaders`
    /// composes it again with or without it).
    /// chiacraft: whether a traced world shader is compiling behind, and whether one draws
    /// (`Running::rt_marker`).
    pub fn traced_state(&self) -> (bool, bool) {
        (self.reload_pending.as_ref().is_some_and(|p| p.rt), self.rt_compiled)
    }

    /// chiacraft: how many of this renderer's compiles go on behind the frames: the calm
    /// variants, a switched setting's world shader, the traced shader's prewarm.
    pub fn behind_jobs(&self) -> u32 {
        (self.calm_pending.iter().any(Option::is_some) || self.calm_composing.is_some()) as u32
            + (self.reload_pending.is_some() || self.composing.is_some()) as u32
            + self.prewarm.is_some() as u32
    }

    /// chiacraft: whether a traced world shader compiles behind now (a switch, or the prewarm):
    /// blamed for a device in trouble meanwhile (`Running::warm_trouble`).
    pub fn traced_warming(&self) -> bool {
        self.reload_pending.as_ref().is_some_and(|p| p.rt) || self.prewarm.is_some()
    }

    /// chiacraft: the traced compiles behind stopped (their set failed, `Running::warm_trouble`):
    /// no more of their pipelines start, and the plain shader in use stays.
    pub fn drop_traced_warms(&mut self, gpu: &mut dyn Backend) {
        if let Some(p) = self.reload_pending.take_if(|p| p.rt) {
            gpu.cancel_warm(p.ticket);
        }
        if let Some((ticket, _)) = self.prewarm.take() {
            gpu.cancel_warm(ticket);
        }
    }

    pub fn ground_switch(&self) -> bool {
        crate::settings::ground_map() != self.ground_compiled
    }

    /// chiacraft: a look switch the world shader bakes (`packs::bake_slots`) changed since it was
    /// composed: `reload_shaders_behind` composes it anew, the pipelines in use drawing on (and
    /// `Scene::options` held at their values) until the new ones are compiled.
    /// chiacraft (far-ground-draw): `core:prepass_cubes` turned on or off since the world shader was
    /// asked for: composed again (its cube prepass pipelines made or not).
    pub fn prepass_switch(&self) -> bool {
        (crate::settings::prepass_cubes() > 0) != self.pre_raster
    }

    pub fn bake_switch(&self) -> bool {
        !crate::packs::bake_matches(&self.bake_compiled.opts)
    }

    /// Recompiles the world shader; keeps the old pipelines when the new source has errors.
    pub fn reload_shaders(&mut self, gpu: &mut dyn Backend, textures: &GameTextures, assets: &crate::assets::Assets) {
        self.reload_with(gpu, textures, assets, false, false);
    }

    /// chiacraft: `reload_shaders` for a shader pack whose world set was just warmed behind
    /// (`Running::swap_held_pack`): its pipelines made from the kept cache without warming them
    /// all again first (0.4 s on the main thread at an M3 Max's swap).
    pub fn reload_shaders_warmed(&mut self, gpu: &mut dyn Backend, textures: &GameTextures, assets: &crate::assets::Assets) {
        self.skip_warm = true;
        self.reload_with(gpu, textures, assets, false, false);
        self.skip_warm = false;
    }

    /// `reload_shaders` for a setting switched in a world (`core:rt_shadows`, `core:path_traced`,
    /// `core:ground_map`): the new pipelines compile behind (`Backend::warm_pipelines_behind`)
    /// while the ones in use draw on, and `finish_reload` puts them in once compiled. A cold
    /// world shader took minutes on the 3060 laptop (path tracing's: 376 s), the game standing
    /// still. Scripted runs (`config::automated`) wait for it as before, so a shot after the
    /// switch shows it, unless `WEFT_COMPILE_BEHIND` is set.
    pub fn reload_shaders_behind(&mut self, gpu: &mut dyn Backend, textures: &GameTextures, assets: &crate::assets::Assets) {
        let behind = !crate::config::automated() || std::env::var_os("WEFT_COMPILE_BEHIND").is_some();
        self.reload_with(gpu, textures, assets, behind, true);
    }

    /// `switch`: asked by `rt_switch` (or the ground map), which may make a traced shader; an
    /// asset reload never makes one that is not in use already.
    fn reload_with(&mut self, gpu: &mut dyn Backend, textures: &GameTextures, assets: &crate::assets::Assets, behind: bool, switch: bool) {
        // Traced only with the scene there to bind (`set_rt` makes it first).
        self.rt_pack = crate::packs::pack_uses("world.wgsl", "rt_sun");
        self.uses_radiance = crate::packs::pack_uses("world.wgsl", "scene.radiance_cascades");
        // chiacraft: an asset reload (the held shader pack put in) never makes a traced shader not
        // in use already: `set_rt` asks for it next frame (`rt_switch`), compiled behind, or here
        // on the main thread for a scripted run without `WEFT_COMPILE_BEHIND` (it waits, as
        // before). Leaving the switch out too looped: each frame asked again and got the plain
        // shader (RTX parity d135, 11-29: 227 reloads in 213 s, the memory churning).
        let rt = self.rt_wanted && self.rt.is_some() && self.rt_pack && (behind || switch || self.rt_compiled);
        // chiacraft: the path tracer only with `core:path_traced` on (its own switch, off by
        // default): with RT shadows alone its `cs_trace` (~5 GB of driver memory) and radiance cache
        // compiled for nothing (3060 laptop, 11-29).
        let pt = rt && rt::pt_setting();
        let ground = crate::settings::ground_map();
        let bake = crate::packs::bake_wanted();
        // Already compiling for the same: `rt_switch` asks each frame until it is in.
        if behind
            && (self
                .reload_pending
                .as_ref()
                .is_some_and(|p| (p.rt, p.pt, p.ground, &p.bake) == (rt, pt, ground, &bake))
                || self
                    .composing
                    .as_ref()
                    .is_some_and(|c| (c.rt, c.pt, c.ground, &c.bake) == (rt, pt, ground, &bake)))
        {
            // chiacraft: asked and answered by the reload in flight. Left set (`set_rt` sets it each
            // frame until the traced shader is in), it reloaded the same traced set again right
            // after the swap: the 3060 laptop's second traced warm began 0.4 s after the first
            // went in (rtx3, 11-29).
            self.rt_reload = false;
            return;
        }
        let occ = std::time::Instant::now();
        self.occlusion.reload(gpu, assets);
        // chiacraft (first-compile-4): what it costs the switch's frame.
        let occ_ms = occ.elapsed().as_secs_f32() * 1000.0;
        if occ_ms > 5.0 {
            log::info!("occlusion shaders reloaded in {occ_ms:.0} ms");
        }
        crate::gpu_layout::set_rt_prelude(rt);
        self.rt_reload = false;
        self.ground_compiled = ground;
        self.pre_raster = crate::settings::prepass_cubes() > 0;
        crate::gpu_layout::set_ground_prelude(ground);
        self.bake_compiled = bake.clone();
        crate::gpu_layout::set_bake_prelude(bake.clone());
        let started = std::time::Instant::now();
        // chiacraft (first-compile-4): calm variants composing for the shader being replaced are let go.
        self.calm_composing = None;
        // chiacraft (first-compile-4): behind and not traced, composed on a thread (`Composing`);
        // the sources made here, with the prelude just set.
        if behind && !rt {
            let src = crate::packs::compose_src(assets, "world.wgsl");
            let snippets = crate::shaders::snippets(assets, &HOOK);
            let prep = gpu.warm_prep();
            let job = std::thread::Builder::new()
                .name("world shader".into())
                .spawn(move || {
                    let t = std::time::Instant::now();
                    let made = src
                        .compose(&[(&HOOK, &snippets)])
                        .map(|(s, mut slots)| (s, slots.pop().unwrap_or_default()));
                    let compose_ms = t.elapsed().as_secs_f32() * 1000.0;
                    if let (Ok((s, _)), Some(prep)) = (&made, prep) {
                        prep.prep(s, WORLD_ENTRIES);
                    }
                    (made, compose_ms, t.elapsed().as_secs_f32() * 1000.0)
                });
            if let Ok(job) = job {
                if let Some((ticket, _)) = self.prewarm {
                    gpu.cancel_warm(ticket);
                }
                if self.calm_pending.iter().any(Option::is_some) {
                    gpu.cancel_warm(self.calm_ticket);
                    self.calm_pending = [None, None];
                }
                if let Some(old) = self.reload_pending.take() {
                    gpu.cancel_warm(old.ticket);
                }
                log::info!(
                    "world shader composing on a thread (ground map {ground}), the one in use drawing meanwhile ({:.0} ms here)",
                    started.elapsed().as_secs_f32() * 1000.0
                );
                self.composing = Some(Composing { job, rt, pt, ground, bake, started });
                return;
            }
        }
        // A composing one (a switch before) is let go.
        self.composing = None;
        let composed = match world_shader(assets) {
            Ok(s) => s,
            Err(e) => {
                log::error!("world shader: {}", e.0);
                return;
            }
        };
        let (shader, slots) = composed;
        let compose_ms = started.elapsed().as_secs_f32() * 1000.0;
        // The calm variants still warming are the shader being replaced's: stopped, so they don't
        // take the threads from this one (mm7: two such batches ran on through the traced switch).
        // Not made later either (`finish_calm` would compile what was left on the main thread):
        // the plain pipelines serve every calm level until this shader's own calm variants are in
        // (or, should this one be dropped as switched back, from then on).
        if let Some((ticket, _)) = self.prewarm {
            gpu.cancel_warm(ticket);
        }
        if self.calm_pending.iter().any(Option::is_some) {
            gpu.cancel_warm(self.calm_ticket);
            self.calm_pending = [None, None];
        }
        let pt_shader = pt.then(|| rt::pt_shader(assets)).flatten();
        log::info!(
            "world shader composed in {compose_ms:.0} ms, the path tracer {:.0} ms",
            started.elapsed().as_secs_f32() * 1000.0 - compose_ms
        );
        let ticket = if self.skip_warm && !behind && !rt {
            0
        } else {
            Self::warm(gpu, &[&shader], Some(&shader), rt, pt_shader.as_ref(), Vec::new(), behind, !rt && pre_raster_warm())
        };
        let p = PendingReload { shader, slots, rt, pt, ground, bake, ticket, started };
        // chiacraft: one compiling behind for what was asked before (a switch flipped back and
        // forth) is let go, its threads to this one.
        if let Some(old) = self.reload_pending.take() {
            gpu.cancel_warm(old.ticket);
        }
        if behind {
            log::info!(
                "world shader compiling behind (traced {rt}, path traced {pt}, ground map {ground}), the one in use drawing meanwhile"
            );
            self.reload_pending = Some(p);
        } else {
            self.reload_pending = None;
            wait_compiled(gpu);
            self.finish_reload_now(gpu, textures, assets, p);
        }
    }

    /// The world shader `reload_shaders_behind` compiled put in use once its pipelines are
    /// compiled; dropped when what it was for was switched back meanwhile. Call each frame.
    pub fn finish_reload(&mut self, gpu: &mut dyn Backend, textures: &GameTextures, assets: &crate::assets::Assets) {
        // chiacraft (prepass-warm, 12-07): the rastered prepass warmed since the world opened, made once
        // in (from the warm's own pipelines, at once); until then the cubes are drawn without it. A
        // reload since makes its own (`finish_reload_now`).
        if let Some((ticket, _)) = &self.pre_warm
            && !gpu.warming(*ticket)
        {
            let (_, shader) = self.pre_warm.take().expect("checked");
            if self.pre_pipes.is_none()
                && !self.rt_compiled
                && crate::settings::prepass_cubes() > 0
                && self.reload_pending.is_none()
                && self.composing.is_none()
            {
                let t = std::time::Instant::now();
                self.pre_pipes = rt::pre_pipelines(gpu, &shader);
                log::info!("cube depth prepass in after warming behind: made in {:.0} ms", t.elapsed().as_secs_f32() * 1000.0);
            }
        }
        // chiacraft (first-compile-4): composed on its thread: warmed behind from here.
        if let Some(c) = self.composing.take_if(|c| c.job.is_finished()) {
            let Composing { job, rt, pt, ground, bake, started } = c;
            match job.join() {
                Ok((Ok((shader, slots)), compose_ms, total_ms)) => {
                    let t = std::time::Instant::now();
                    let ticket = Self::warm(gpu, &[&shader], Some(&shader), false, None, Vec::new(), true, pre_raster_warm());
                    log::info!(
                        "world shader composed on a thread in {compose_ms:.0} ms ({total_ms:.0} ms with its SPIR-V); compiling behind (ground map {ground}), {:.0} ms here to start",
                        t.elapsed().as_secs_f32() * 1000.0
                    );
                    self.reload_pending = Some(PendingReload { shader, slots, rt, pt, ground, bake, ticket, started });
                }
                Ok((Err(e), ..)) => log::error!("world shader: {}", e.0),
                Err(_) => log::error!("world shader: its compose thread failed"),
            }
            return;
        }
        let Some(p) = &self.reload_pending else { return };
        if gpu.warming(p.ticket) || (p.rt && gpu.compiling()) {
            return;
        }
        let p = self.reload_pending.take().unwrap();
        let rt = self.rt_wanted && self.rt.is_some() && self.rt_pack;
        if (rt, crate::settings::ground_map()) != (p.rt, p.ground) || crate::packs::bake_options() != p.bake.opts {
            log::info!("world shader compiled behind dropped: switched back meanwhile");
            return;
        }
        // As composed: making the pipelines composes the world shader again (`world_shader`).
        crate::gpu_layout::set_rt_prelude(p.rt);
        crate::gpu_layout::set_ground_prelude(p.ground);
        crate::gpu_layout::set_bake_prelude(p.bake.clone());
        let swap = std::time::Instant::now();
        let _ = gpu.take_make_stats();
        self.finish_reload_now(gpu, textures, assets, p);
        let (n, modules, driver) = gpu.take_make_stats();
        log::info!(
            "world shader swapped in {:.0} ms on the main thread: {n} pipelines made (shader modules {:.0} ms, driver {:.0} ms)",
            swap.elapsed().as_secs_f32() * 1000.0,
            modules * 1000.0,
            driver * 1000.0
        );
    }

    fn finish_reload_now(&mut self, gpu: &mut dyn Backend, textures: &GameTextures, assets: &crate::assets::Assets, p: PendingReload) {
        let PendingReload { shader, slots, rt, pt, bake, started, .. } = p;
        // chiacraft (prepass-warm): this swap makes the prepass itself.
        if let Some((ticket, _)) = self.pre_warm.take() {
            gpu.cancel_warm(ticket);
        }
        match Self::pipelines(gpu, &shader) {
            Ok((f, q, l)) => {
                self.drop_calm(gpu);
                for p in self
                    .face_pipes
                    .into_iter()
                    .chain(self.quad_pipes)
                    .chain([self.lod_pipe])
                {
                    gpu.destroy_pipeline(p);
                }
                self.face_pipes = f;
                self.quad_pipes = q;
                self.lod_pipe = l;
                self.rt_compiled = rt;
                for p in self.pt_pipes.take().into_iter().flatten() {
                    gpu.destroy_pipeline(p);
                }
                for p in self.gb_pipes.take().into_iter().flatten() {
                    gpu.destroy_pipeline(p);
                }
                for p in self.pre_pipes.take().into_iter().flatten() {
                    gpu.destroy_pipeline(p);
                }
                self.pt_compiled = rt && pt;
                if rt {
                    if pt {
                        self.pt_pipes = rt::pt_pipelines(gpu, assets);
                    }
                    // chiacraft: the shader just made the pipelines from (composing it again
                    // gives the same; each compose of a pack's world shader is a big naga parse).
                    self.gb_pipes = rt::gb_pipelines(gpu, &shader);
                    self.pre_pipes = rt::pre_pipelines(gpu, &shader);
                } else if crate::settings::prepass_cubes() > 0 {
                    // chiacraft (far-ground-draw): the rastered world's cube prepass.
                    self.pre_pipes = rt::pre_pipelines(gpu, &shader);
                }
                for p in self
                    .shadow_pipes
                    .take()
                    .into_iter()
                    .flatten()
                    .chain(self.lod_shadow_pipe.take())
                    .chain(self.forest_shadow_pipe.take())
                    .chain(self.shadow_tint_pipes.take().into_iter().flatten())
                    .chain(self.water_pipe.take())
                    .chain(std::mem::take(&mut self.lod_mesh).into_iter().flatten())
                    .chain(self.lod_open_pipe.take())
                    .chain(self.lod_end_pipe.take())
                    .chain(self.lod_depth_pipes.take().into_iter().flatten())
                    .chain(self.lod_on_depth.take().into_iter().flatten())
                    .chain(self.cutout_split.take().into_iter().flatten())
                    .chain(self.fade_pipes.take().into_iter().flatten())
                {
                    gpu.destroy_pipeline(p);
                }
                {
                    let s = &shader;
                    self.fade_pipes = Self::fade_pipelines(gpu, s);
                    self.water_pipe = Self::water_pipeline(gpu, s);
                    self.lod_mesh = Self::lod_mesh_pipelines(gpu, s);
                    self.lod_open_pipe = Self::lod_open_pipeline(gpu, s, "fs_lod_open");
                    self.lod_end_pipe = Self::lod_open_pipeline(gpu, s, "fs_lod_end");
                    self.lod_depth_pipes = Self::lod_depth_pipelines(gpu, s, false);
                    self.lod_on_depth = Self::lod_depth_pipelines(gpu, s, true);
                    self.cutout_split = Self::cutout_split_pipelines(gpu, s);
                    self.shadow_pipes = Self::shadow_pipelines(gpu, s);
                    self.lod_shadow_pipe = Self::lod_shadow_pipeline(gpu, s, self.shadow_pipes.is_some());
                    self.forest_shadow_pipe = Self::forest_shadow_pipeline(gpu, s, self.shadow_pipes.is_some());
                    for p in self.lod_extra.take().into_iter().flatten() {
                        gpu.destroy_pipeline(p);
                    }
                    let engine = Self::lod_engine_shader(s, assets);
                    self.lod_extra = Self::lod_extra_pipelines(gpu, engine.as_ref().unwrap_or(s));
                    self.far_lod.reload(gpu, engine.as_ref().unwrap_or(s));
                    self.shadow_tint_pipes = Self::shadow_tint_pipelines(gpu, s, self.shadow_pipes.is_some());
                    self.terrain_epoch += 1;
                }
                gpu.destroy_buffer(self.tex_shader);
                self.tex_shader = shader_table(gpu, crate::content::content(), textures, &slots);
                self.solid
                    .set_on(gpu, crate::packs::pack_uses("world.wgsl", "solid_at"));
                self.calm_compose = true;
                crate::gpu_layout::set_bake_in_use(bake);
                log::info!("world shader reloaded in {:.1} s", started.elapsed().as_secs_f32());
            }
            Err(e) => log::error!("world shader: {e}"),
        }
    }

    /// Sizes the blended color area to `tiles` x `tiles` columns; true when it was reallocated
    /// and every column has to be uploaded again.
    pub fn set_tint_tiles(&mut self, gpu: &mut dyn Backend, tiles: u32) -> bool {
        if tiles == self.tint_tiles {
            return false;
        }
        gpu.destroy_buffer(self.biomes);
        // Keep the packs' offsets. Append each slot's column, change time and
        // preceding water colours (see column_tint in the engine shader).
        let words = 256 * crate::content::content().tint_kinds.len();
        self.water_tints = vec![None; (tiles * tiles) as usize];
        let entries = (4 * 1024 * 1024 / (words.max(1) * 4)).max(1);
        self.tint_cache = vec![None; entries.min(self.water_tints.len())];
        // Keep the existing water layout for shader packs. Append a pair of
        // words per slot (arrival and history address), then one previous
        // grass/leaf pair per cell of the bounded tint cache.
        let size = (self.biome_table.len() + self.water_tints.len() * (words + 259 + 2)
            + self.tint_cache.len() * 514) * 4;
        self.biomes = gpu.create_buffer(size as u64, usage::STORAGE, "biomes");
        gpu.write_buffer(self.biomes, 0, bytemuck::cast_slice(&self.biome_table));
        // Zero marks a block without blended colors yet.
        gpu.write_buffer(self.biomes, self.biome_table.len() as u64 * 4, &vec![0u8; size - self.biome_table.len() * 4]);
        self.tint_tiles = tiles;
        true
    }

    /// Every biome's tint colors from now on (`ClientWorld::biome_tints`), for blocks whose
    /// column has no blended colors yet and for distant terrain.
    pub fn set_biome_table(&mut self, gpu: &mut dyn Backend, table: Vec<u32>) {
        if table.len() != self.biome_table.len() || table == self.biome_table {
            return;
        }
        gpu.write_buffer(self.biomes, 0, bytemuck::cast_slice(&table));
        self.biome_table = table;
    }

    fn tint_slot(&self, col: IVec2) -> usize {
        let t = self.tint_tiles as i32;
        (col.x.rem_euclid(t) + col.y.rem_euclid(t) * t) as usize
    }

    // Clear before accepting blends, even when optional uploads are over budget.
    // None means the slot was zeroed at allocation or by a previous clear.
    // Zero colour words make old history inaccessible until the next blend
    // writes a fresh owner, clock and history, including for an all-zero water row.
    pub(super) fn clear_tints(&mut self, gpu: &mut dyn Backend, cols: Vec<IVec2>, stats: &mut super::streaming::Uploads) {
        stats.clear_columns += cols.len();
        let mut slots: Vec<_> = cols.into_iter().map(|col| self.tint_slot(col)).collect();
        slots.retain(|&slot| {
            if self.water_tints[slot].take().is_none() {
                stats.skipped += 1;
                return false;
            }
            let index = slot % self.tint_cache.len();
            self.tint_cache[index] = None;
            true
        });
        if slots.is_empty() {
            return;
        }
        slots.sort_unstable();
        let words = 256 * crate::content::content().tint_kinds.len();
        let mut zeros = Vec::<u32>::new();
        for run in slots.chunk_by(|a, b| *b == *a + 1) {
            let offset = (self.biome_table.len() + run[0] * words) * 4;
            // Bound temporary storage even after a teleport.
            let mut at = offset;
            for chunk in run.chunks(32) {
                zeros.resize(chunk.len() * words, 0);
                gpu.write_buffer(self.biomes, at as u64, bytemuck::cast_slice(&zeros));
                at += zeros.len() * 4;
                stats.clear_writes += 1;
            }
            stats.bytes += at - offset;
        }
    }

    pub(super) fn upload_tints(&mut self, gpu: &mut dyn Backend, col: IVec2, tints: Box<[u32]>, cache: bool) -> usize {
        let slot = self.tint_slot(col);
        let index = slot % self.tint_cache.len();
        let cached = &mut self.tint_cache[index];
        let previous = cached.as_ref().filter(|(owner, _)| cache && *owner == col).map(|(_, data)| &**data);
        let words = tints.len();
        let kinds = words / 256;
        let base = self.biome_table.len();
        let slots = self.water_tints.len();
        let water_base = base + slots * words;
        let vegetation = water_base + slots * 259;
        let now = self.tint_clock.elapsed().as_millis() as u32;
        let last = &mut self.water_tints[slot];
        let same = last.as_ref().is_some_and(|(owner, _)| *owner == col);
        let mut bytes = 0;
        let mut write = |offset: usize, data: &[u32]| {
            gpu.write_buffer(self.biomes, (offset * 4) as u64, bytemuck::cast_slice(data));
            bytes += data.len() * 4;
        };
        // Neighbour arrivals often affect only a border. Send one contiguous
        // span, never a set of small per-cell writes.
        let dst = base + slot * words;
        if let Some(old) = previous {
            let Some(first) = old.iter().zip(tints.iter()).position(|(a, b)| a != b) else { return 0 };
            let tail = old.iter().zip(tints.iter()).rev().take_while(|(a, b)| a == b).count();
            write(dst + first, &tints[first..words - tail]);
        } else {
            write(dst, &tints);
        }

        let header = vegetation + slot * 2;
        if !same {
            write(header, &[now, 0]);
        } else if let Some(old) = previous {
            // Water-only changes leave the foliage transition untouched.
            if kinds >= 2 && old.chunks_exact(kinds).zip(tints.chunks_exact(kinds)).any(|(a, b)| a[..2] != b[..2]) {
                let at = vegetation + slots * 2 + index * 514;
                let mut history = [0u32; 514];
                history[0] = slot as u32;
                history[1] = now;
                for (pair, cell) in history[2..].chunks_exact_mut(2).zip(old.chunks_exact(kinds)) {
                    pair.copy_from_slice(&cell[..2]);
                }
                write(at, &history);
                write(header + 1, &[at as u32]);
            }
        } else {
            // A direct-mapped cache eviction loses the previous colours.
            write(header + 1, &[0]);
        }

        let water = std::array::from_fn(|i| if kinds >= 3 { tints[i * kinds + 2] } else { 0 });
        if !same || last.as_ref().is_some_and(|(_, old)| *old != water) {
            let mut history = [0u32; 259];
            if let Some((owner, old)) = last && *owner == col {
                history[3..].copy_from_slice(old);
            }
            *last = Some((col, water));
            history[..3].copy_from_slice(&[col.x as u32, col.y as u32, now]);
            write(water_base + slot * 259, &history);
        }
        *cached = cache.then_some((col, tints));
        bytes
    }

    /// (chiacraft) The light-giving blocks of one drawn world cube, as its mesh lists them
    /// (`Mesh::lights`): where clients show far particles (`abi::comp::AMBIENT_FAR`).
    pub fn lit_blocks(&self, cube: IVec3) -> impl Iterator<Item = glam::IVec3> + '_ {
        self.cube_lights
            .get(&cube)
            .into_iter()
            .flatten()
            .map(move |&w| cube * 16 + glam::IVec3::new((w & 15) as i32, ((w >> 4) & 15) as i32, ((w >> 8) & 15) as i32))
    }

    /// chiacraft (act-cost): every drawn world cube with light-giving blocks.
    pub fn lit_cubes(&self) -> impl Iterator<Item = IVec3> + '_ {
        self.cube_lights.keys().copied()
    }

    /// chiacraft (act-cost): the world cubes whose light-giving blocks changed since the last call
    /// (`lit_blocks`), repeats included.
    pub fn take_light_changes(&mut self) -> Vec<IVec3> {
        std::mem::take(&mut self.light_changes)
    }

    fn mesh_of(&self, key: MeshKey) -> Option<&GpuMesh> {
        if let Some(&i) = self.table_only.get(&key) {
            return self.table_only_regions.get(&(key.1 >> REGION))?.get(i).map(|e| &e.1);
        }
        let i = *self.meshes.get(&key)?;
        self.regions
            .get(&region_of(key))
            .and_then(|l| l.get(i))
            .map(|e| &e.1)
    }

    /// chiacraft (lod-ab, 12-01, `core:pit_log`'s audit): a world cube's mesh, if it has one: its solid
    /// records (faces and quads of every layer but the see-through one), its see-through (water,
    /// glass: layer 2), its places in the cube table and whether it is listed for `draw` (`regions`:
    /// the see-through layer is drawn only from there; a mesh with none of it is `table_only`).
    pub fn cube_mesh(&self, pos: IVec3) -> Option<(u32, u32, u32, bool)> {
        let key = (0, pos);
        let listed = self.meshes.contains_key(&key);
        let m = self.mesh_of(key)?;
        let layer = |l: usize| m.face_counts[l].iter().sum::<u32>() + m.quad_counts[l];
        Some((layer(0) + layer(1) + layer(3), layer(2), m.slots.iter().filter(|s| **s != u32::MAX).count() as u32, listed))
    }

    pub fn remove(&mut self, key: MeshKey) {
        self.mesh_hashes.remove(&key);
        self.terrain_epoch += 1;
        if key.0 == 0 && self.cube_lights.remove(&key.1).is_some() {
            self.lights_dirty = true;
            self.light_changes.push(key.1);
        }
        if let Some(rt) = &mut self.rt {
            rt.mesh_changed(key);
        }
        let m = if let Some(i) = self.table_only.remove(&key) {
            let r = key.1 >> REGION;
            let list = self.table_only_regions.get_mut(&r).expect("opaque mesh region");
            let (pos, m) = list.swap_remove(i);
            debug_assert_eq!(pos, key.1);
            if let Some((moved, _)) = list.get(i) {
                *self.table_only.get_mut(&(0, *moved)).expect("opaque mesh index") = i;
            }
            if list.is_empty() {
                self.table_only_regions.remove(&r);
            }
            m
        } else {
            let Some(i) = self.meshes.remove(&key) else { return };
            self.sorted.remove(&key);
            if key.0 == 0 {
                self.trans_put.remove(&key.1);
            }
            let r = region_of(key);
            let list = self.regions.get_mut(&r).unwrap();
            let (_, m) = list.swap_remove(i);
            if let Some(&(moved, _)) = list.get(i) {
                self.meshes.insert(moved, i);
            }
            if list.is_empty() {
                self.regions.remove(&r);
            }
            m
        };
        self.table.remove(m.slots);
        if let Some(a) = m.faces {
            self.faces.free(a);
        }
        if let Some(a) = m.quads {
            self.quads.free(a);
        }
    }

    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        if let Some(rt) = self.rt.take() {
            rt.destroy(gpu);
        }
        if let Some(p) = self.rt_expand.take() {
            gpu.destroy_pipeline(p);
        }
        for p in self.pt_pipes.take().into_iter().flatten() {
            gpu.destroy_pipeline(p);
        }
        for (b, _) in self.pt_out.drain(..) {
            gpu.destroy_buffer(b);
        }
        if let Some(b) = self.pt_cache.take() {
            gpu.destroy_buffer(b);
        }
        if let Some((r, _)) = self.pt_res.take() {
            r.into_iter().for_each(|b| gpu.destroy_buffer(b));
        }
        if let Some(l) = self.pt_lights.take() {
            l.destroy(gpu);
        }
        for p in self.gb_pipes.take().into_iter().flatten() {
            gpu.destroy_pipeline(p);
        }
        for p in self.pre_pipes.take().into_iter().flatten() {
            gpu.destroy_pipeline(p);
        }
        if let Some((a, b, c, _)) = self.gb_images.take() {
            for t in [a, b, c] {
                gpu.destroy_texture(t);
            }
        }
        if let Some((t, _)) = self.pt_light_image.take() {
            gpu.destroy_texture(t);
        }
        if let Some((a, b, _)) = self.pt_images.take() {
            gpu.destroy_texture(a);
            gpu.destroy_texture(b);
        }
        self.drop_calm(gpu);
        self.meshes.clear();
        self.mesh_hashes.clear();
        self.regions.clear();
        self.table_only.clear();
        self.table_only_regions.clear();
        self.table.destroy(gpu);
        self.far_table.destroy(gpu);
        self.clear_forest(gpu);
        // chiacraft (farsig): every far tile goes (`FarSignals::changed`).
        self.lod_far_changed.extend(self.lod.keys().copied());
        self.lod.clear();
        self.lod_clusters.clear();
        self.far_lod.destroy(gpu);
        self.lod_quads = 0;
        for p in self.lod_extra.take().into_iter().flatten() {
            gpu.destroy_pipeline(p);
        }
        for (b, _) in self
            .faces
            .pages
            .drain(..)
            .chain(self.quads.pages.drain(..))
            .flatten()
        {
            gpu.destroy_buffer(b);
        }
        let shadow_globals: Vec<BufferId> = self.shadow_globals.drain(..).collect();
        for b in self.globals.drain(..).chain(shadow_globals).chain([
            self.biomes,
            self.tex_info,
            self.anim,
            self.quad_index,
            self.tex_shader,
            self.lod_mask.0,
            self.solid.buf,
        ]) {
            gpu.destroy_buffer(b);
        }
        for (b, _) in self
            .origins
            .drain(..)
            .chain(self.indirect.drain(..))
            .chain(self.offsets.drain(..))
            .chain(self.shadow_origins.iter_mut().flat_map(|v| v.drain(..)))
            .chain(self.shadow_indirect.iter_mut().flat_map(|v| v.drain(..)))
            .chain(self.shadow_offsets.iter_mut().flat_map(|v| v.drain(..)))
            .chain(self.rotations.drain(..))
            .chain(self.dry_volumes.drain(..))
        {
            gpu.destroy_buffer(b);
        }
        self.occlusion.destroy(gpu);
        for p in self
            .face_pipes
            .into_iter()
            .chain(self.quad_pipes)
            .chain([self.lod_pipe])
            .chain(self.shadow_pipes.take().into_iter().flatten())
            .chain(self.lod_shadow_pipe.take())
            .chain(self.forest_shadow_pipe.take())
            .chain(self.water_pipe.take())
            .chain(std::mem::take(&mut self.lod_mesh).into_iter().flatten())
            .chain(self.lod_open_pipe.take())
            .chain(self.lod_end_pipe.take())
            .chain(self.lod_depth_pipes.take().into_iter().flatten())
            .chain(self.lod_on_depth.take().into_iter().flatten())
            .chain(self.cutout_split.take().into_iter().flatten())
            .chain(self.fade_pipes.take().into_iter().flatten())
        {
            gpu.destroy_pipeline(p);
        }
    }

    /// Brings `Solid` up to date for the cubes within 7 of `center` (their slots are distinct).
    pub fn update_solid(&mut self, gpu: &mut dyn Backend, world: &super::world::ClientWorld, center: IVec3) {
        let s = &mut self.solid;
        if !s.on {
            return;
        }
        let now_seen = (center, world.revision());
        if s.done == Some(now_seen) {
            return;
        }
        s.done = Some(now_seen);
        let mut rebuilt = 0;
        let mut bits = [0u32; 128];
        // Nearest first, so a frame out of budget has fixed what is close.
        'shells: for r in 0i32..=7 {
            for dy in -r..=r {
                for dz in -r..=r {
                    for dx in -r..=r {
                        if dx.abs().max(dy.abs()).max(dz.abs()) != r {
                            continue;
                        }
                        let p = center + IVec3::new(dx, dy, dz);
                        let slot = ((p.y & 15) * 256 + (p.z & 15) * 16 + (p.x & 15)) as usize;
                        let now = world.cube_rev(p);
                        let key = now.map(|(_, v)| (p, v));
                        if s.held[slot] == key {
                            continue;
                        }
                        if rebuilt >= SOLID_PER_FRAME {
                            // More next frame.
                            s.done = None;
                            break 'shells;
                        }
                        rebuilt += 1;
                        s.held[slot] = key;
                        let Some((cube, _)) = now else {
                            s.tags[slot] = [0; 4];
                            continue;
                        };
                        let casts = |st: u32| s.casts.get(st as usize).copied().unwrap_or(false);
                        match cube.uniform_state() {
                            Some(st) => bits.fill(if casts(st) { !0 } else { 0 }),
                            None => {
                                bits.fill(0);
                                for i in 0..crate::world::cube::VOLUME {
                                    if casts(cube.get(i)) {
                                        bits[i / 32] |= 1 << (i % 32);
                                    }
                                }
                            }
                        }
                        gpu.write_buffer(s.buf, ((SOLID_SLOTS * 4 + slot * 128) * 4) as u64, bytemuck::cast_slice(&bits));
                        s.tags[slot] = [p.x as u32, p.y as u32, p.z as u32, 1];
                    }
                }
            }
        }
        if rebuilt > 0 {
            gpu.write_buffer(s.buf, 0, bytemuck::cast_slice(&s.tags));
        }
    }

    pub(super) fn clear_forest(&mut self, gpu: &mut dyn Backend) {
        if let Some(upload) = self.forest_upload.take() {
            for (tex, _) in upload.textures {
                gpu.destroy_texture(tex);
            }
        }
        for (tex, _) in self.forest_textures.drain(..) {
            gpu.destroy_texture(tex);
        }
        self.far_lod.invalidate_description(gpu);
    }

    /// Start with the bake result, then advance on subsequent frames. Limit
    /// both CPU recording time and bytes queued for submission. The caller
    /// keeps completed terrain tiles waiting until all atlas indices are ready.
    pub(super) fn upload_forest(&mut self, gpu: &mut dyn Backend, images: Option<Vec<Vec<Vec<u8>>>>) -> bool {
        if let Some(images) = images {
            self.clear_forest(gpu);
            self.forest_upload = Some(ForestUpload {
                textures: Vec::with_capacity(images.len()),
                remaining: images.into_iter(),
            });
        }
        let Some(upload) = &mut self.forest_upload else { return false };
        let _part = crate::diag::span("forest upload");
        let start = std::time::Instant::now();
        // Up to 32 atlases (roughly 9 MiB with the 32-pixel views).
        for mips in upload.remaining.by_ref().take(32) {
            let size = crate::gpu_layout::forest::VIEWS * crate::gpu_layout::forest::FRAME;
            let tex = gpu.create_texture(
                &TextureDesc {
                    width: size,
                    height: crate::gpu_layout::forest::ELEVATIONS * crate::gpu_layout::forest::FRAME,
                    mips: mips.len() as u32,
                    format: Format::Rgba8Srgb,
                    render_target: false,
                },
                "distant forest",
            );
            for (level, pixels) in mips.iter().enumerate() {
                gpu.write_texture(tex, level as u32, pixels);
            }
            upload.textures.push((tex, gpu.texture_index(tex)));
            if start.elapsed() >= std::time::Duration::from_micros(1500) {
                break;
            }
        }
        if !upload.remaining.as_slice().is_empty() {
            return false;
        }
        self.forest_textures = std::mem::take(&mut upload.textures);
        self.forest_upload = None;
        self.far_lod.invalidate_description(gpu);
        true
    }

    /// chiacraft (far-tree-cover #9, 12-07): each forest atlas's texture index, by model, for the
    /// coarse tiles' tree layer (`lod::far_description`).
    pub(super) fn forest_texture_indices(&self) -> Vec<u32> {
        self.forest_textures.iter().map(|t| t.1).collect()
    }

    /// chiacraft (lod-ab, 11-28): forest atlas `i` baked again (the biome colours changed), written
    /// into its texture in place, so the tiles' records keep their texture index.
    pub(super) fn refill_forest(&mut self, gpu: &mut dyn Backend, i: usize, mips: &[Vec<u8>]) {
        let Some(&(tex, _)) = self.forest_textures.get(i) else { return };
        for (level, pixels) in mips.iter().enumerate() {
            gpu.write_texture(tex, level as u32, pixels);
        }
    }

    /// A distant terrain tile's quads (`lod::mesh`), spanning heights `y` (upstream Weft).
    pub fn upload_lod(
        &mut self,
        gpu: &mut dyn Backend,
        textures: &GameTextures,
        key: super::lod::TileKey,
        quads: &[[u32; 4]],
        counts: super::lod::Counts,
        y: (i32, i32),
    ) -> bool {
        if quads.is_empty() {
            self.remove_lod(key);
            return true;
        }
        if self.lod_bytes_except(key) + quads.len() * (FACE_WORDS as usize * 4) > lod_face_bytes() {
            return false;
        }
        let Some(a) = self.faces.try_alloc(gpu, quads.len() as u32) else { return false };
        self.remove_lod(key);
        let n = quads.len() - counts[super::lod::FOREST][0] as usize;
        let (land, forest) = quads.split_at(n);
        textures.ensure_blocks(
            gpu,
            land.iter()
                .flat_map(|q| std::iter::once(q[1] & crate::gpu_layout::face::TEX_MASK).chain(crate::gpu_layout::lod_cover_pattern(q))),
        );
        let indirect = INDIRECT_COUNT && gpu.draw_count();
        let ordered = if indirect && crate::config::try_by_name("core:far_spatial").is_some_and(|id| crate::config::get(id) > 0.5) {
            super::far_table::spatial_land(key, land, &counts[super::lod::ALWAYS])
        } else {
            None
        };
        let uploaded = ordered.as_deref().unwrap_or(land);
        let buf = self.faces.buffer(a.page);
        if !land.is_empty() {
            gpu.write_buffer(buf, a.offset as u64 * 16, bytemuck::cast_slice(uploaded));
        }
        if !forest.is_empty() {
            // Disk tiles store stable prototype numbers. Bindless handles belong to this device.
            // chiacraft (terrain-wins): the high 16 bits are the tree's biome + 1, kept (`instance_atlas`).
            let records: Vec<_> = forest
                .iter()
                .map(|&[xz, y, radius, id]| {
                    let tex = self
                        .forest_textures
                        .get((id & 0xffff) as usize)
                        .map_or(0, |t| t.1);
                    [xz, y, radius, tex & 0xffff | id & 0xffff_0000]
                })
                .collect();
            gpu.write_buffer(buf, (a.offset as u64 + n as u64) * 16, bytemuck::cast_slice(&records));
        }
        use crate::gpu_layout::lod_face as l;
        let fine_spill = if key.level == 0 {
            land.iter()
                .flat_map(|q| [q[0], q[0] >> l::Z_SHIFT])
                .map(|v| (v & l::POS_MASK) as i32 - l::DETAIL_PAD as i32)
                .map(|v| (-v).max(v + 1 - key.size()))
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        let spill = forest
            .iter()
            .map(|r| (2.0 * f32::from_bits(r[2])).ceil() as i32)
            .max()
            .unwrap_or(0)
            .max(fine_spill);
        let always = counts[super::lod::ALWAYS].iter().sum::<u32>() as usize;
        let old = match horizon::Occluder::of(key, &land[..always.min(land.len())]) {
            Some(occ) => self.lod_occ.insert(key, std::sync::Arc::new(occ)),
            None => self.lod_occ.remove(&key),
        };
        // The tile's box may have grown (no longer known hidden); ground it had may be lower now.
        if old.is_some() {
            self.drop_hidden();
            self.lod_occ_epoch += 1;
        } else {
            // chiacraft (farsig): no `lod_hidden_gen` move for one tile: it is in `FarSignals::changed` already.
            if let Some(c) = &mut self.lod_hidden {
                c.hidden.remove(&key);
            }
            if let Some(j) = &mut self.lod_job {
                j.touched.push(key);
            }
        }
        if indirect && always <= uploaded.len() {
            let mut clusters = super::far_table::clusters(key, &uploaded[..always]);
            if let Some(bounds) = super::far_table::forest_bounds(key, forest) {
                clusters.get_or_insert_with(Default::default).forest_bounds = bounds;
            }
            if let Some(clusters) = clusters {
                self.lod_clusters.insert(key, clusters);
            } else {
                self.lod_clusters.remove(&key);
            }
        }
        self.lod.insert(key, (a, counts, y, spill));
        self.lod_far_changed.push(key);
        self.lod_quads += quads.len();
        self.terrain_epoch += 1;
        if let Some(rt) = &mut self.rt {
            rt.lod_changed(key);
        }
        true
    }

    /// upstream Weft frees empty pages here. chiacraft (memory-leaks, 12-06): ours gives back empty
    /// pages past `core:mesh_spare_pages` (2) a pool, one a call (`Pool::release_empty`); -1 keeps
    /// every page, as before (A/B).
    pub(super) fn release_empty_pages(&mut self, gpu: &mut dyn Backend) {
        let spare = crate::config::try_by_name("core:mesh_spare_pages").map_or(2.0, crate::config::get);
        if spare < 0.0 {
            return;
        }
        let spare = spare as usize;
        if !self.faces.release_empty(gpu, spare) {
            self.quads.release_empty(gpu, spare);
        }
    }

    /// Mesh pool pages held (faces, quads) and how many of them are empty, for the memory lines.
    pub fn mesh_pages(&self) -> ((usize, usize), (usize, usize)) {
        (self.faces.page_counts(), self.quads.page_counts())
    }

    /// upstream Weft's cached sun map; our packs' cascades redraw on `terrain_epoch`.
    pub(super) fn invalidate_lod_sun(&mut self) {
        self.terrain_epoch += 1;
    }

    /// The columns shown by cubes (`Lod::mask`).
    pub fn set_lod_mask(&mut self, gpu: &mut dyn Backend, mask: &[u32]) {
        if self.lod_mask.1 < mask.len() {
            gpu.destroy_buffer(self.lod_mask.0);
            self.lod_mask = (gpu.create_buffer((mask.len() * 4) as u64, usage::STORAGE, "lod mask"), mask.len());
        }
        gpu.write_buffer(self.lod_mask.0, 0, bytemuck::cast_slice(mask));
    }

    /// chiacraft (lod-ab N3): rewrites the mask from word `from` on (its columns' fades), the
    /// rest as last uploaded by `set_lod_mask`.
    pub fn set_lod_mask_from(&mut self, gpu: &mut dyn Backend, from: usize, words: &[u32]) {
        if from + words.len() <= self.lod_mask.1 {
            gpu.write_buffer(self.lod_mask.0, (from * 4) as u64, bytemuck::cast_slice(words));
        }
    }

    /// Leave room for the first view and its replacements as the camera turns.
    /// Cap the hint, never the tile count. Avoid resizing live maps on later picks.
    pub(super) fn reserve_lod(&mut self, wanted: usize) {
        if wanted == 0 || self.lod.capacity() != 0 {
            return;
        }
        let slots = (2 * wanted.min(8192)).next_power_of_two();
        self.lod.reserve(slots);
        if super::far_table::far_gpu_table() || super::far_table::far_gpu_table_check() {
            self.far_table.reserve_initial(slots);
        }
    }

    /// Distant terrain tiles held and their quads.
    pub fn lod_counts(&self) -> (usize, usize) {
        (self.lod.len() + self.far_lod.len(), self.lod_quads)
    }

    fn lod_bytes_except(&self, key: super::lod::TileKey) -> usize {
        let old = self.lod.get(&key).map_or(0, |(a, _, _, _)| a.len as usize);
        (self.lod_quads - old) * (FACE_WORDS as usize * 4) + self.far_lod.bytes_except(key)
    }

    /// chiacraft (lod-ab): the share of the far-tile budget in use; lod.rs lowers its memory
    /// floor again only while it is under half.
    pub(super) fn lod_budget_used(&self) -> f64 {
        (self.lod_quads * (FACE_WORDS as usize * 4) + self.far_lod.bytes()) as f64 / lod_face_bytes() as f64
    }

    /// chiacraft (lod-ab fast flight, 11-29): the share of the far-tile budget a tile of
    /// `quads` (a GPU-made far tile when `far`) would take, replacing what `key` holds now.
    pub(super) fn lod_share_after(&self, key: super::lod::TileKey, quads: usize, far: bool) -> f64 {
        let add = if far { far_lod::TILE_BYTES as usize } else { quads * (FACE_WORDS as usize * 4) };
        (self.lod_bytes_except(key) + add) as f64 / lod_face_bytes() as f64
    }

    pub(super) fn upload_far_lod(&mut self, gpu: &mut dyn Backend, key: super::lod::TileKey, custom: Vec<i32>, cpu_trees: bool) -> bool {
        self.add_far_lod(gpu, key, custom, cpu_trees, None)
    }

    fn add_far_lod(
        &mut self,
        gpu: &mut dyn Backend,
        key: super::lod::TileKey,
        custom: Vec<i32>,
        cpu_trees: bool,
        trees: Option<Vec<[u32; 4]>>,
    ) -> bool {
        // chiacraft (far-tree-cover, 12-07): groves from the CPU need the atlases; before them, the GPU's.
        let cpu_trees = cpu_trees && !self.forest_textures.is_empty();
        if self.lod_bytes_except(key) + far_lod::TILE_BYTES as usize > lod_face_bytes() || !self.far_lod.add(gpu, key, custom, cpu_trees, trees) {
            return false;
        }
        self.remove_cpu_lod(key);
        true
    }

    /// chiacraft (far-tree-cover, 12-07): a GPU-made far tile's groves from the CPU (`lod::far_groves`):
    /// models to their atlases' texture indices (as `upload_lod`'s forest records), into the tile.
    pub(super) fn set_far_trees(&mut self, gpu: &mut dyn Backend, key: super::lod::TileKey, mut trees: Vec<[u32; 4]>) {
        if self.forest_textures.is_empty() {
            return;
        }
        for r in &mut trees {
            let tex = self
                .forest_textures
                .get((r[3] & 0xffff) as usize)
                .map_or(0, |t| t.1);
            r[3] = tex & 0xffff | r[3] & 0xffff_0000;
        }
        self.far_lod.set_trees(gpu, key, trees);
    }

    /// chiacraft (TP1 remake swap, 12-11): a far tile made again, uploaded with its groves in the same `add`, so the
    /// new slot replaces the shown one with ground and groves from the same frame. False: not uploaded, the old
    /// slot still shown.
    pub(super) fn upload_far_lod_with_trees(
        &mut self,
        gpu: &mut dyn Backend,
        key: super::lod::TileKey,
        custom: Vec<i32>,
        mut trees: Vec<[u32; 4]>,
    ) -> bool {
        if !self.forest_textures.is_empty() {
            for r in &mut trees {
                let tex = self
                    .forest_textures
                    .get((r[3] & 0xffff) as usize)
                    .map_or(0, |t| t.1);
                r[3] = tex & 0xffff | r[3] & 0xffff_0000;
            }
        }
        self.add_far_lod(gpu, key, custom, true, Some(trees))
    }

    pub fn remove_lod(&mut self, key: super::lod::TileKey) {
        self.far_lod.remove(key);
        self.remove_cpu_lod(key);
    }

    /// chiacraft (farsig): `lod_hidden` dropped, its generation moved if there was one (`FarSignals::hidden_gen`).
    fn drop_hidden(&mut self) {
        if self.lod_hidden.take().is_some() {
            self.lod_hidden_gen += 1;
        }
    }

    fn remove_cpu_lod(&mut self, key: super::lod::TileKey) {
        if self.lod_occ.remove(&key).is_some() {
            self.drop_hidden();
            self.lod_occ_epoch += 1;
        }
        self.lod_clusters.remove(&key);
        if let Some((a, _, _, _)) = self.lod.remove(&key) {
            self.lod_far_changed.push(key);
            self.lod_quads -= a.len as usize;
            self.faces.free(a);
            self.terrain_epoch += 1;
            if let Some(rt) = &mut self.rt {
                rt.lod_changed(key);
            }
        }
    }

    /// Every cube of structure `frame` goes (it left).
    pub fn remove_frame(&mut self, frame: u64) {
        let keys: Vec<MeshKey> = self
            .regions
            .iter()
            .filter(|(r, _)| r.0 == frame)
            .flat_map(|(_, l)| l.iter().map(|e| e.0))
            .collect();
        for k in keys {
            self.remove(k);
        }
    }

    /// Translucent quads near the camera go far to near again when it has come into another block
    /// of their cube, as vanilla does. `frames`: where the structures drawn are.
    fn sort_translucent(&mut self, gpu: &mut dyn Backend, cam: DVec3, frames: &[(u64, crate::physics::Transform)]) {
        let at = cam.floor().as_ivec3();
        if self.sorted_from == Some(at) && frames.is_empty() {
            return;
        }
        self.sorted_from = Some(at);
        let began = std::time::Instant::now();
        let far_step = sort_far_step();
        // Which cubes to redo, picked here (a distance each), then sorted.
        let mut work: Vec<(&mut SortedQuads, IVec3)> = self
            .sorted
            .iter_mut()
            .filter_map(|(key, s)| {
                let eye = if key.0 == 0 { cam } else { frames.iter().find(|f| f.0 == key.0)?.1.to_local(cam) };
                let here = eye - (key.1 * 16).as_dvec3();
                let distance = (here - DVec3::splat(8.0)).length();
                if distance > SORT_REACH + 14.0 {
                    return None;
                }
                let block = here.floor().as_ivec3();
                if s.seen_from == Some(block) {
                    return None;
                }
                // chiacraft (frame-passes, 12-07): past `SORT_NEAR` blocks, sorted again only once
                // the eye has moved `core:sort_far_step` blocks since (at 20x every cube in reach
                // crossed a block a frame and was sorted and written again each frame).
                if far_step > 0
                    && distance > SORT_NEAR
                    && s.seen_from
                        .is_some_and(|f| (block - f).abs().max_element() < far_step)
                {
                    return None;
                }
                s.seen_from = Some(block);
                // Upload already copied this order to the GPU. Preserve equal-distance
                // ties exactly as the stable sort does, and stop at the first inversion.
                let eye = (here * f64::from(crate::gpu_layout::quad::POS_SCALE) * 2.0).as_ivec3();
                if s.quads.iter().map(|q| depth_key(q, eye)).is_sorted() {
                    return None;
                }
                Some((s, eye))
            })
            .collect();
        fn depth_key(q: &[u32; 8], eye: IVec3) -> std::cmp::Reverse<i64> {
            let m = crate::gpu_layout::quad_middle(q);
            let d = [m[0] - eye.x, m[1] - eye.y, m[2] - eye.z].map(|v| v as i64);
            std::cmp::Reverse(d[0] * d[0] + d[1] * d[1] + d[2] * d[2])
        }
        let sort = |(s, eye): &mut (&mut SortedQuads, IVec3)| {
            s.quads.sort_by_cached_key(|q| depth_key(q, *eye));
        };
        // A few thousand quads (a lake, a window) sort here in a fraction of a millisecond; handed
        // to the pool they waited for a worker to wake and get a core, up to 15 ms on a busy Mac
        // (the lag runs, 11-04). Only a sea's worth goes to every core.
        if work.is_empty() {
            return;
        }
        let cubes = work.len();
        let quads = work.iter().map(|(s, _)| s.quads.len()).sum::<usize>();
        // Avoid waiting for the shared meshing pool during world streaming.
        let parallel = quads >= PARALLEL_SORT && cubes > 1 && !trans_sort_frame();
        if parallel {
            work.par_iter_mut().for_each(sort);
        } else {
            work.iter_mut().for_each(sort);
        }
        let sorted = began.elapsed();
        // Keep the selected slices through submission. No second key vector
        // or hash-table lookup, and identical stable order for every cube.
        for (s, _) in work {
            gpu.write_buffer(self.quads.buffer(s.page), s.offset as u64 * 32, bytemuck::cast_slice(&s.quads));
        }
        let elapsed = began.elapsed();
        if crate::settings::gpu_probes() {
            log::info!(target: "frame", "TRANSWORK1 cubes={cubes} quads={quads} parallel={parallel} prepare_us={} upload_us={}",
                sorted.as_micros(), (elapsed - sorted).as_micros());
        }
        log::debug!(target: "frame", "translucent: {cubes} cubes, {quads} quads sorted in {:.2} ms", elapsed.as_secs_f64() * 1000.0);
    }

    /// Takes lights that are not the meshes' blocks into the path tracer's light table when they
    /// changed (`epoch`): the cells bodies light (`World::body_glow`) and the entities' (`Glow`'s
    /// sources: torches, which are block entities, and lights in hand).
    /// chiacraft (living fire): the flames nearest the camera at `cam` for the pack
    /// (`Scene::flames`, `client::flames::near`).
    pub fn flames_near(&self, cam: glam::DVec3) -> super::flames::Nearby {
        super::flames::near([&self.cube_lights, &self.body_lights], cam)
    }

    pub fn set_body_lights<'a>(&mut self, cells: impl Iterator<Item = (&'a IVec3, &'a [u8; 3])>, epoch: u64) {
        if epoch == self.body_epoch {
            return;
        }
        self.body_epoch = epoch;
        self.body_lights.clear();
        for (&p, &[r, g, b]) in cells {
            let l = p & 15;
            // Bit 24: a small light (a torch's flame, a light in hand), not a whole glowing block;
            // strength 1 (4 quarters, `Mesh::lights`).
            let w = l.x as u32
                | (l.y as u32) << 4
                | (l.z as u32) << 8
                | u32::from(r.min(15)) << 12
                | u32::from(g.min(15)) << 16
                | u32::from(b.min(15)) << 20
                | 1 << 24
                | 4 << 25
                // (chiacraft, living fire) A warm light (a torch in hand, a burning body) is a
                // flame's: it flickers (`client::flames`); a cold glow (a glowing mob) stays still.
                | u32::from(r > b) << 29;
            // No texture (the high 32 bits 0): the light keeps the lightmap's colour.
            self.body_lights
                .entry(p >> 4)
                .or_default()
                .push(u64::from(w));
        }
        self.lights_dirty = true;
    }

    /// chiacraft (NU1, 12-11): a cube's finished mesh, counted against the one drawn by its hash
    /// (`core:remesh_same` 1) and, at 2, not uploaded again when it is the same.
    pub fn upload_cube(&mut self, gpu: &mut dyn Backend, textures: &GameTextures, r: &super::world::MeshResult) {
        use std::sync::atomic::Ordering::Relaxed;
        let key = (0, r.pos);
        if r.hash != 0 {
            super::world::SAME[0].fetch_add(1, Relaxed);
            // Only against what is drawn: an empty mesh is drawn as nothing.
            let drawn = r.mesh.is_empty() || self.meshes.contains_key(&key) || self.table_only.contains_key(&key);
            if drawn && self.mesh_hashes.get(&key) == Some(&r.hash) {
                super::world::SAME[1].fetch_add(1, Relaxed);
                if super::world::remesh_same() >= 2 {
                    super::world::SAME[2].fetch_add(1, Relaxed);
                    return;
                }
            }
        }
        self.upload_prepared(gpu, textures, key, &r.mesh, r.upload.as_deref());
        if r.hash != 0 {
            self.mesh_hashes.insert(key, r.hash);
        }
    }

    pub fn upload(&mut self, gpu: &mut dyn Backend, textures: &GameTextures, key: MeshKey, mesh: &Mesh) {
        self.upload_prepared(gpu, textures, key, mesh, None);
    }

    fn upload_prepared(
        &mut self,
        gpu: &mut dyn Backend,
        textures: &GameTextures,
        key: MeshKey,
        mesh: &Mesh,
        prepared: Option<&super::world::MeshUpload>,
    ) {
        let part = crate::diag::part("upload: remove old");
        self.remove(key);
        drop(part);
        if mesh.is_empty() {
            return;
        }
        // chiacraft (n3-glass, 12-09, `core:trans_fresh`): a cube with see-through draws just put.
        if key.0 == 0 && (!mesh.faces[2].is_empty() || !mesh.quads[2].is_empty()) && trans_fresh() && !fresh_for().is_zero() {
            self.trans_put.insert(key.1, std::time::Instant::now());
        }
        if key.0 == 0 && !mesh.lights.is_empty() {
            self.cube_lights.insert(key.1, mesh.lights.clone());
            self.lights_dirty = true;
            self.light_changes.push(key.1);
        }
        self.terrain_epoch += 1;
        let began = std::time::Instant::now();
        // Synchronous meshes (for example leaning structures) have no worker.
        let fallback;
        let prepared = match prepared {
            Some(data) => data,
            None => {
                fallback = super::world::MeshUpload::prepare(mesh);
                &fallback
            }
        };
        let part = crate::diag::part("upload: textures");
        textures.ensure_blocks(gpu, prepared.textures.iter().copied());
        drop(part);
        let part = crate::diag::part("upload: alloc and write");
        let face_counts = prepared.counts;
        let quad_counts = mesh.quads.each_ref().map(|v| v.len() as u32);
        let total_f: u32 = face_counts.iter().flatten().sum();
        let total_q: u32 = quad_counts.iter().sum();
        let faces = (total_f > 0).then(|| self.faces.upload_layers(gpu, total_f, &mesh.faces));
        let quads = (total_q > 0).then(|| {
            let a = self.quads.upload_layers(gpu, total_q, &mesh.quads);
            if !mesh.quads[2].is_empty() {
                self.sorted.insert(
                    key,
                    SortedQuads {
                        // Same four tint bits as vs_quad. Sorting cannot change this predicate.
                        water_only: mesh.quads[2].iter().all(|q| {
                            use crate::gpu_layout::{quad, tint};
                            (q[5] >> quad::TINT_SHIFT) & tint::MASK == 3
                        }),
                        page: a.page,
                        offset: a.offset + quad_counts[0] + quad_counts[1],
                        quads: mesh.quads[2].clone(),
                        seen_from: None,
                    },
                );
                self.sorted_from = None;
            }
            a
        });
        drop(part);
        let _part = crate::diag::part("upload: table");
        let slots = if key.0 == 0 {
            self.table
                .add(key.1, faces, &face_counts, quads, &quad_counts, &mesh.bounds)
        } else {
            [u32::MAX; 6]
        };
        let mesh = GpuMesh { slots, faces, face_counts, quads, quad_counts, bounds: mesh.bounds };
        crate::diag::UPLOADS.add(1);
        crate::diag::UPLOAD_NS.add(began.elapsed().as_nanos() as u64);
        if key.0 == 0 && face_counts[2].iter().sum::<u32>() + quad_counts[2] == 0 {
            // (`remove` above took any old one out of its region's list.)
            let list = self.table_only_regions.entry(key.1 >> REGION).or_default();
            self.table_only.insert(key, list.len());
            list.push((key.1, mesh));
            return;
        }
        let list = self.regions.entry(region_of(key)).or_default();
        self.meshes.insert(key, list.len());
        list.push((key, mesh));
    }

    /// `frames`: structures to draw and where their block (0, 0, 0) is in the world; `leans`:
    /// those that lean (chiacraft, a falling tree), their pivot (own coordinates) and rotation.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        early: &mut CommandList,
        frame: &FrameInfo,
        cam: &Camera,
        scene: BufferId,
        frames: &[(u64, crate::physics::Transform)],
        lights: &FxHashMap<MeshKey, u32>,
        leans: &FxHashMap<u64, (Vec3, glam::Quat)>,
        dry: &[(crate::physics::Transform, &[(IVec3, IVec3)])],
    ) {
        // chiacraft (recspans, 12-07): the world draw's own time, its parts below (`diag::span`).
        let _whole = crate::diag::span("world/draw");
        // chiacraft (frame-passes, 12-07): each pass's share of the record in the `update split` line.
        let _draw_part = crate::diag::part("rec: world draw");
        let span = crate::diag::span("world/sort translucent");
        let p = crate::diag::part("rec: translucent sort");
        self.sort_translucent(gpu, cam.pos, frames);
        drop(p);
        drop(span);
        let aspect = frame.width as f32 / frame.height.max(1) as f32;
        let view_proj = cam.proj(aspect) * cam.view();
        let last_frame = self.occlusion.next_frame(view_proj, cam.pos);
        let cam_block = cam.pos.floor();
        let cam_cube: IVec3 = cam_block.as_ivec3() >> 4i32;
        let cam_frac = (cam.pos - (cam_cube * 16).as_dvec3()).as_vec3();
        let band = fade_band();
        let fade = if self.fade_pipes.is_some() && band > 0 { self.lod_fade.min(65535) } else { 0 };
        let globals = Globals {
            cam_frac: [cam_frac.x, cam_frac.y, cam_frac.z, 0.0],
            ids: [
                0,
                self.tint_clock.elapsed().as_millis() as u32,
                (self.biome_table.len() / crate::content::content().tint_kinds.len()) as u32,
                self.tint_tiles,
            ],
            cam_cube: cam_cube.extend(0).to_array(),
            extra: [
                self.overlays,
                // Where the cubes end (blocks across from the camera) and, from bit 16, the band they
                // fade over before it (`faded` in `world.wgsl`; chiacraft).
                fade | if fade > 0 { band << 16 } else { 0 },
                crate::content::content().tint_kinds.len() as u32,
                // chiacraft: bit 23 while leaves' smaller mips darken as Minecraft's
                // (`core:mc_leaves` or the Minecraft look), so far tiles can take their opaque texels' colour back.
                self.lod_half
                    | (crate::app::api::mc_leaves() as u32) << 23
                    | (crate::config::by_name("core:far_look").map_or(1, |id| crate::config::get(id) as u32) & 255) << 24,
            ],
        };
        let gbuf = self.globals[frame.slot];
        gpu.mapped(gbuf)[..size_of::<Globals>()].copy_from_slice(bytemuck::bytes_of(&globals));
        let dry_buf = self.upload_dry_volumes(gpu, frame.slot, cam.pos, dry);

        let planes = frustum_planes(view_proj);
        // Camera-relative offset of each structure drawn (k + 1 its index; 0 the world).
        let frame_offsets: Vec<Vec3> = frames
            .iter()
            .map(|f| (f.1.origin() - (cam_cube * 16).as_dvec3()).as_vec3())
            .collect();
        // What a structure's meshes pick: its place and the world's light on that cube of it,
        // full sky until it is known.
        // And how it leans (chiacraft): its pivot and rotation, upright for most.
        let lean_of = |k: usize| leans.get(&frames[k].0).copied();
        // (Its frame's index too, for where it was last frame: `structures_before`.)
        let mut picks: Vec<(Vec3, u32, Option<Lean>, usize)> = frame_offsets
            .iter()
            .enumerate()
            .map(|(k, o)| (*o, crate::world::light::SKY_FULL as u32, lean_of(k), k))
            .collect();
        let mut cube_pick: FxHashMap<MeshKey, i32> = FxHashMap::default();
        for (&key, &light) in lights {
            if let Some(k) = frames.iter().position(|f| f.0 == key.0) {
                // A leaning one's cubes are elsewhere than where the world's light on them was
                // sampled (a falling trunk's lowest cube is centred in the ground): its own light.
                let light = if lean_of(k).is_some() { crate::world::light::SKY_FULL as u32 } else { light };
                picks.push((frame_offsets[k], light, lean_of(k), k));
                cube_pick.insert(key, picks.len() as i32);
            }
        }
        // Regions in view, nearest first: what is drawn first then hides what is behind it.
        let side = (16 << REGION) as f32;
        let mut seen: Vec<(f32, &Vec<(MeshKey, GpuMesh)>)> = self
            .regions
            .iter()
            .filter_map(|(&(f, r), list)| {
                if f != 0 {
                    return Some((0.0, list));
                }
                let center = ((r << REGION) - cam_cube).as_vec3() * 16.0 - cam_frac + Vec3::splat(side / 2.0);
                planes
                    .iter()
                    .all(|pl| pl.dot(center.extend(1.0)) > -side * 0.8661)
                    .then(|| (center.length_squared(), list))
            })
            .collect();
        seen.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

        // A list per region seen, kept between frames: allocating them anew on every core each
        // frame cost more than the culling.
        let mut parts = std::mem::take(&mut self.parts);
        parts.resize_with(seen.len().max(parts.len()), Vec::new);
        // The frame thread culls and writes the draws itself up to `SERIAL_CULL` meshes (about a
        // millisecond): handed to the pool, it waited for all of its parts, and a worker put
        // aside for loading's threads held it for 20-70 ms (Ronald's window, standing while
        // distant terrain came in, 11-04). Every region a thread of its own past that.
        let meshes: usize = seen.iter().map(|s| s.1.len()).sum();
        let split = if meshes <= SERIAL_CULL { usize::MAX } else { 1 };
        // chiacraft (cube-fade-in, 12-08): a world cube's translucent layer (water, glass), drawn from this
        // list, takes the fade pipelines while its column fades it in, as `CubeTable`'s `FADE_IN` does for
        // the rest: near water dithers in as the far sea top's complement with the pack off too.
        let fade_in_mask = (self.fade_pipes.is_some() && super::lod::cube_fade_in()).then_some(&self.lod_mask_cpu);
        let span = crate::diag::span("world/cull");
        let cull_part = crate::diag::part("rec: near cull");
        let cull_one = |i: usize, out: &mut Vec<DrawRecord>| -> u64 {
            let list = &seen[i].1;
            out.clear();
            let mut faces = 0u64;
            for &(key, m) in list.iter() {
                let (lo, center, k) = if key.0 == 0 {
                    let lo = (key.1 - cam_cube).as_vec3() * 16.0 - cam_frac;
                    (lo, lo + Vec3::splat(8.0), 0)
                } else {
                    let Some(k) = frames.iter().position(|f| f.0 == key.0) else { continue };
                    let place = frames[k].1;
                    let at = (key.1 * 16).as_dvec3();
                    let center = (place.to_world(at + DVec3::splat(8.0)) - cam.pos).as_vec3();
                    let pick = cube_pick.get(&key).copied().unwrap_or(k as i32 + 1);
                    // A leaning structure's cubes are elsewhere than their place: drawn
                    // whole, every face (chiacraft).
                    if leans.contains_key(&key.0) {
                        faces += mesh_draws(&m, key, center, pick, cam_cube, [true; 6], 0..4, |d| out.push(d));
                        continue;
                    }
                    ((at - place.to_local(cam.pos)).as_vec3(), center, pick)
                };
                // Near where the cubes end (`lod_fade`): past it left to distant terrain, in
                // the band before it drawn fading.
                // SYNC: the world's opaque and cutout layers are `CubeTable`'s now (drawn by
                // `cull` on the GPU), so only their translucent layer passes here: the cull must
                // also skip cubes past `lod_fade` and send the fading band's draws to the fade
                // pipelines (kinds 4 and 5), or the solid cubes draw past the end and don't fade
                // (Distant terrain's fade, chiacraft).
                let mut fading = false;
                if fade > 0 && key.0 == 0 {
                    let (a, b) = (glam::Vec2::new(lo.x, lo.z), glam::Vec2::new(lo.x + 16.0, lo.z + 16.0));
                    let near = glam::Vec2::ZERO.clamp(a, b).length();
                    let far = a.abs().max(b.abs()).length();
                    if near > fade as f32 {
                        continue;
                    }
                    fading = far > fade as f32 - band as f32;
                }
                if !fading
                    && key.0 == 0
                    && let Some(mask) = fade_in_mask
                {
                    fading =
                        super::lod::cube_fade_state(&mask.0, mask.1.0, mask.1.1, key.1).is_some_and(|(_, byte, new)| byte != 255 && new);
                }
                if planes.iter().all(|pl| pl.dot(center.extend(1.0)) > -13.86) {
                    let from = out.len();
                    faces += mesh_draws(&m, key, center, k, cam_cube, camera_sides(lo), if k == 0 { 2..3 } else { 0..4 }, |d| out.push(d));
                    if fading {
                        for d in out[from..].iter_mut() {
                            d.0 |= 2;
                        }
                    }
                }
            }
            faces
        };
        // chiacraft (prehelp): with `core:near_frame_helpers`, the frame thread culls beside its helpers, never asleep.
        let helpers = split != usize::MAX && near_frame_helpers();
        let faces_drawn: u64 = if helpers {
            crate::frame_par_mut(&mut parts[..seen.len()], &cull_one)
                .into_iter()
                .sum()
        } else if split == usize::MAX {
            parts[..seen.len()].iter_mut().enumerate().map(|(i, out)| cull_one(i, out)).sum()
        } else {
            parts[..seen.len()]
                .par_iter_mut()
                .enumerate()
                .with_min_len(split)
                .map(|(i, out)| cull_one(i, out))
                .sum()
        };
        drop(span);
        drop(cull_part);
        // Into runs of one pipeline and page (layer, kind, page; translucent last), written
        // straight into the mapped buffers from every core: each region knows where its draws
        // of each run go, so the near-to-far order holds inside runs without a sort.
        let seen_parts = &parts[..seen.len()];
        let pages = self.faces.pages.len().max(self.quads.pages.len()).max(1);
        // Opaque, cutout and upper layers' runs (a structure's: the world's are `CubeTable`'s),
        // then the same fading (kind 2 and 3, `fade_pipes`); translucent ones are sorted far to
        // near over all of them.
        // CubeTable owns ordinary opaque world draws. Only structures can
        // add non-translucent records to these lists. When none are visible,
        // avoid building, prefixing and writing a zero histogram per region.
        let span = crate::diag::span("world/near runs");
        let structures = !frames.is_empty() && seen_parts.iter().any(|p| p.iter().any(|d| d.1 != 2));
        let nb = if structures { 16 * pages } else { 0 };
        let bucket = |d: &DrawRecord| ((d.0 as usize >> 1) * 8 + d.1 as usize * 2 + (d.0 & 1) as usize) * pages + d.2 as usize;
        let count = |p: &Vec<DrawRecord>| {
            let mut c = vec![0u32; nb];
            for d in p.iter().filter(|d| d.1 != 2) {
                c[bucket(d)] += 1;
            }
            c
        };
        let mut starts: Vec<Vec<u32>> = if !structures {
            Vec::new()
        } else if helpers {
            crate::frame_par(seen_parts.len(), &|i| count(&seen_parts[i]))
        } else if split == usize::MAX {
            seen_parts.iter().map(count).collect()
        } else {
            seen_parts
                .par_iter()
                .with_min_len(split)
                .map(count)
                .collect()
        };
        let mut totals = vec![0u32; nb];
        for c in &starts {
            for (t, v) in totals.iter_mut().zip(c) {
                *t += v;
            }
        }
        let mut next = Vec::with_capacity(nb);
        let mut opaque = 0u32;
        for t in &totals {
            next.push(opaque);
            opaque += t;
        }
        // Reuse each count row for its exclusive offsets, in region order.
        for row in &mut starts {
            for (n, v) in next.iter_mut().zip(row) {
                let count = *v;
                *v = *n;
                *n += count;
            }
        }
        let mut trans = std::mem::take(&mut self.trans);
        trans.clear();
        for p in seen_parts {
            if structures {
                trans.extend(p.iter().filter(|d| d.1 == 2));
            } else {
                trans.extend_from_slice(p);
            }
        }
        drop(span);
        // Far first; distances are positive, so their bits order like them. Inside a cube
        // `sort_translucent` has seen to it.
        // chiacraft (lod-redesign, 12-10): on the frame thread with `core:trans_sort_frame` (on). Past 2000
        // records rayon's sort joins, and a join from the frame thread waits on the global pool, which
        // loading holds: one 41 ms record (HCCac t 540.8) sat in `world/draw` outside its named parts.
        let span = crate::diag::span("world/trans sort");
        if trans_sort_frame() {
            trans.sort_unstable_by_key(|d| std::cmp::Reverse(d.5.length_squared().to_bits()));
        } else {
            trans.par_sort_unstable_by_key(|d| std::cmp::Reverse(d.5.length_squared().to_bits()));
        }
        drop(span);

        // Distant terrain after the cubes (nearer, they hide most of it), a run per page: the tiles
        // that reach into the cubes' mask first (kind 3), then the rest without its discard (kind 6,
        // `lod_open_pipe`), and last those reaching toward its end, faded there (kind 7, `lod_end_pipe`). A column a tile's edge walls stand on may be the next one: a column's
        // margin.
        let open = self.lod_open_pipe.is_some();
        let end = self.lod_end_pipe.is_some();
        let end_from = END_FADE * crate::client::lod::Lod::distance() as f32;
        let mask_half = self.lod_half as i32 + 1;
        let cam_col = IVec2::new(cam_cube.x, cam_cube.z);
        // Each with its box, from the camera's cube in blocks, for the occlusion test to go by
        // (upstream a80a4e07f).
        // upstream Weft's: of a tile only its sides that may face the camera, and what is beside a
        // neighbor as high only where the neighbor's pixels may give way to cubes (`lod_mask`).
        // Layer 0 its ground (kind 3, 6 or 7 as above), 1 its forest, 2 its see-through surfaces.
        let lod_span = crate::diag::span("world/lod horizon");
        self.lod_drawn = 0;
        self.lod_drawn_level = [0; 8];
        self.lod_drawn_kind = [0; 3];
        self.lod_giveup_kind = [0; 3];
        self.lod_horizon_quads = 0;
        self.lod_mask_level = [0; 8];
        self.lod_coverable_level = [0; 8];
        let split_probe = crate::settings::gpu_probe_split();
        let skip_kinds = crate::settings::lod_skip_kinds();
        // chiacraft (far ground cull, 12-06): see `covered` below.
        let cull_covered = crate::settings::lod_cull_covered();
        let mask_cpu = &self.lod_mask_cpu;
        let cubes_end = (fade > 0).then_some(fade as f64);
        let fade_from = cubes_end.map(|e| e - band as f64);
        // As `occlusion.wgsl`'s `hidden` (the box grown by how far the camera moved, its corners through
        // the last frame's matrix): whether it gives up on a box, judged here for the probe.
        // chiacraft (farkept, `core:far_giveup_probe`): only the `lod` log line reads it.
        let giveup_of = last_frame
            .filter(|_| far_giveup_probe() || split_probe)
            .map(|l| {
                let moved = (cam.pos - l.1).as_vec3();
                let grow = Vec3::splat(moved.length() + 0.5);
                move |b: &[i32; 6]| {
                    let lo = Vec3::new(b[0] as f32, b[1] as f32, b[2] as f32) - cam_frac + moved - grow;
                    let hi = Vec3::new(b[3] as f32, b[4] as f32, b[5] as f32) - cam_frac + moved + grow;
                    (0..8).any(|c| {
                        let p = Vec3::new(
                            if c & 1 != 0 { hi.x } else { lo.x },
                            if c & 2 != 0 { hi.y } else { lo.y },
                            if c & 4 != 0 { hi.z } else { lo.z },
                        );
                        let clip = l.0 * p.extend(1.0);
                        clip.w < 0.05 || {
                            let ndc = clip.truncate() / clip.w;
                            ndc.x.abs() > 1.0 || ndc.y.abs() > 1.0
                        }
                    })
                }
            });
        let masked = [-(self.lod_half as i32) * 16, (self.lod_half as i32 + 1) * 16];
        // chiacraft (horizon cull, 12-06): the tiles nearer far land hides, all of them taken as
        // occluders whether in view or not (`horizon`).
        let horizon_mode = crate::settings::lod_horizon();
        if horizon_mode == 0 {
            if self.lod_hidden.take().is_some() {
                self.lod_hidden_gen += 1;
            }
            // A run going finishes on its own; its result is dropped.
            self.lod_job = None;
        } else {
            let at = std::time::Instant::now();
            let (mut ms, mut worker_ms, mut runs, frames, mut uncut) = self.lod_horizon_time.get();
            // A finished run: its tiles, less those uploaded since, unless ground changed under it.
            let done = self.lod_job.as_mut().and_then(|j| j.run.take_done());
            if let Some(sent) = done {
                let j = self.lod_job.take().expect("checked");
                let result = match (sent, j.run) {
                    (Some(v), _) => Some(v),
                    (None, HorizonRun::Join(h)) => h.join().ok().flatten(),
                    (None, HorizonRun::Chan(_)) => None,
                };
                if let Some((mut c, took)) = result {
                    worker_ms += took;
                    runs += 1;
                    if j.epoch == self.lod_occ_epoch {
                        for k in &j.touched {
                            c.hidden.remove(k);
                        }
                        self.lod_hidden = Some(c);
                        self.lod_hidden_gen += 1;
                    }
                }
            }
            let t_result = at.elapsed();
            // Only for an eye within `horizon::EYE` of where it was found; farther, nothing is cut
            // until a run from nearer lands (the picture never changes, only the saving waits).
            if self
                .lod_hidden
                .as_ref()
                .is_some_and(|c| c.eye.distance(cam.pos) > horizon::EYE)
            {
                self.lod_hidden = None;
                self.lod_hidden_gen += 1;
            }
            // The drawn tiles changed: still good while every tile whose ground it used is drawn.
            // A job already in flight with no usable result needs no signature.
            let sum = if self.lod_hidden.is_some() || self.lod_job.is_none() {
                self.lod_draw.iter().fold(0u64, |s, &(k, _)| s.wrapping_add(tile_hash(k)))
            } else {
                0
            };
            if let Some(c) = &mut self.lod_hidden
                && c.drawn != sum
            {
                let drawn: FxHashSet<_> = self.lod_draw.iter().map(|&(k, _)| k).collect();
                if c.used.iter().all(|k| drawn.contains(k)) {
                    c.drawn = sum;
                } else {
                    if self.lod_hidden.take().is_some() {
                        self.lod_hidden_gen += 1;
                    }
                }
            }
            if self.lod_hidden.is_none() {
                uncut += 1;
            }
            let near = self
                .lod_hidden
                .as_ref()
                .is_some_and(|c| c.eye.distance(cam.pos) <= horizon::EYE / 2.0);
            let t_check = at.elapsed();
            let spawned = !near && self.lod_job.is_none();
            if spawned {
                // chiacraft (lod-redesign, 12-09, part F `core:ho_fades`): a tile mid-fade (dithered, see-through)
                // hides nothing: it may be hidden but is no occluder, or the sky showed through its dither
                // where the land behind it was left out.
                let fades = super::lod::ho_fades();
                let boxes: Vec<_> = self
                    .lod_draw
                    .iter()
                    .map(|&(key, fade)| {
                        let (y1, spill) = self.lod.get(&key).map_or((i32::MAX, 0), |e| (e.2.1, e.3));
                        (
                            key,
                            (y1, spill),
                            self.lod_occ
                                .get(&key)
                                .filter(|_| !fades || fade > 1.0)
                                .cloned(),
                        )
                    })
                    .collect();
                let eye = cam.pos;
                // chiacraft (rf2, 12-11, `core:horizon_worker`): on the one long-lived horizon thread, the
                // result always over a channel.
                let use_worker = horizon_worker_on();
                let chan = (use_worker || horizon_no_join()).then(std::sync::mpsc::channel);
                let (tx, rx) = chan.map_or((None, None), |(tx, rx)| (Some(tx), Some(rx)));
                let work = move || {
                        let at = std::time::Instant::now();
                        let refs: Vec<_> = boxes
                            .iter()
                            // Snapshot only mutable mesh metadata on the render thread.
                            // Expand each tile to its padded bounds on the horizon worker.
                            .map(|&(key, (y1, spill), ref occ)| {
                                let o = key.origin().as_dvec2();
                                let reach = f64::from(spill) + 1.0;
                                let tile = horizon::TileBox {
                                    lo: o - reach,
                                    hi: o + f64::from(key.size()) + reach,
                                    top: f64::from(y1),
                                };
                                (key, tile, occ.as_deref())
                            })
                            .collect();
                        // Two blocks: drawn an eighth lower, walls a quarter back, a plant's height over its ground.
                        let hidden = horizon::hidden(eye, &refs, 2.0);
                        let used = boxes
                            .iter()
                            .filter(|b| b.2.is_some())
                            .map(|b| b.0)
                            .collect();
                        let hidden = boxes
                            .iter()
                            .zip(hidden)
                            .filter(|(_, h)| *h)
                            .map(|(b, _)| b.0)
                            .collect();
                        let out = (HorizonCache { eye, drawn: sum, used, hidden }, at.elapsed().as_secs_f64() * 1000.0);
                        match tx {
                            // A job dropped meanwhile (`core:lod_horizon` 0) has no receiver: the result goes.
                            Some(tx) => {
                                let _ = tx.send(out);
                                None
                            }
                            None => Some(out),
                        }
                    };
                // The worker thread is made only once the setting is on.
                let run = match use_worker.then(horizon_worker).flatten() {
                    Some(w) => w
                        .send(Box::new(move || drop(work())))
                        .ok()
                        .and(rx)
                        .map(HorizonRun::Chan),
                    None => {
                        HORIZON_SPAWNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        std::thread::Builder::new()
                            .name("horizon".into())
                            .spawn(work)
                            .ok()
                            .map(|run| match rx {
                                Some(rx) => HorizonRun::Chan(rx),
                                None => HorizonRun::Join(run),
                            })
                    }
                };
                if let Some(run) = run {
                    HORIZON_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.lod_job = Some(HorizonJob { run, epoch: self.lod_occ_epoch, touched: Vec::new() });
                }
                horizon_runs_line();
            }
            let took = at.elapsed();
            // chiacraft (horizon-nojoin, 12-08): which part of a slow pass held the frame.
            if took.as_secs_f64() > 0.005 {
                let ms_of = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
                log::debug!(
                    target: "frame",
                    "horizon slow: {:.1} ms: result {:.1}, checks {:.1}, gather+spawn {:.1} (spawned {spawned}, no_join {}, tiles {})",
                    ms_of(took),
                    ms_of(t_result),
                    ms_of(t_check - t_result),
                    ms_of(took - t_check),
                    horizon_no_join(),
                    self.lod_draw.len()
                );
            }
            ms += took.as_secs_f64() * 1000.0;
            self.lod_horizon_time
                .set((ms, worker_ms, runs, frames + 1, uncut));
        }
        drop(lod_span);
        // chiacraft (farrec, 12-07, R1 of reports/cpu-offload-status-2026-12-07.md): each far tile's draw
        // records, made by `tile` into a `FarChunk`; with `core:far_records_parallel` in chunks on their own
        // small pool (`crate::far_records`), not the shared one (a loading worker held the frame 20-70 ms,
        // 11-04), then joined per run (kind, layer, page) without the global sort: the same records in the
        // same order as before (each run near to far, ties in `lod_draw`'s order).
        // chiacraft (farrec2): tiles over the mask columns changed since last frame ask their cover again.
        let cover_cache = far_cover_cache();
        let cover_check = cover_cache && far_cover_check();
        {
            let _span = crate::diag::span("world/cover invalidation");
            let dirty = &mut self.lod_mask_dirty.0;
            let all = std::mem::take(&mut self.lod_mask_dirty.1);
            let c = &mut self.lod_cover;
            let sig = &mut self.far_signals;
            sig.changed.clear();
            std::mem::swap(&mut sig.changed, &mut self.lod_far_changed);
            sig.cover_dropped.clear();
            sig.hidden_gen = self.lod_hidden_gen;
            // Tiles gone and columns not asked about again leave entries behind: start over past a bound.
            if !cover_cache || all || c.entries.len() > 2 * self.lod.len() + 4096 || c.listed > 64 * (c.entries.len() + 1024) {
                // A vertical mask shift invalidates every cover, but distant slots without a
                // cover have no dependency on it. Every GPU cover comes from this cache.
                sig.cover_dropped.extend(c.entries.keys().copied());
                c.clear();
            } else {
                c.forget(dirty, &mut sig.cover_dropped);
            }
            dirty.clear();
        }
        // chiacraft (farkept): records kept per tile, while the settings they were made under hold.
        let kept = far_records_kept() && !split_probe;
        {
            let globals: KeptGlobals = (self.lod_extra.is_some(), horizon_mode as i32, skip_kinds as u32, cull_covered, open, end);
            self.far_signals.globals_changed = self.lod_far_globals.replace(globals) != Some(globals);
            if !kept || self.lod_kept_globals != Some(globals) || self.lod_kept.len() > 2 * self.lod.len() + 4096 {
                self.lod_kept.clear();
            }
            self.lod_kept_globals = kept.then_some(globals);
        }
        // chiacraft (far-gpu-table, R4, `core:far_gpu_table`): the settled tiles the table holds are drawn
        // from it (`far_cull.wgsl`, dispatched after the cubes' cull); the loop below walks only the rest
        // (`far_walk`: fading, morphing, new or changed tiles), in `lod_draw`'s order. Not with the explicit
        // split or the cover check (they want every tile walked), nor without the cover cache (the table's
        // covers are its entries). `core:far_gpu_table_check`: the held tiles walked too, into a chunk of
        // their own whose per-bucket counts the GPU's are compared with; only the CPU's are drawn.
        let gpu_count = INDIRECT_COUNT && gpu.draw_count() && !debug_no_draw_count();
        let table_check = super::far_table::far_gpu_table_check();
        let table_on = (super::far_table::far_gpu_table() || table_check)
            && cover_cache
            && !split_probe
            && !cover_check
            && self.occlusion.far_cull_pipe().is_some();
        // A fully covered tile must fit inside the mask even before spill and margin.
        // Keep the bounds in blocks relative to the mask centre to include negative coordinates.
        // Unscanned slots carry no cover bit. Revisit them when the moving window reaches them.
        let may_cover = |key: super::lod::TileKey| {
            if !cull_covered || mask_cpu.0.is_empty() {
                return false;
            }
            let (center, half) = mask_cpu.1;
            let size = key.size();
            let lo = key.origin().as_i64vec2() - center.as_i64vec2() * 16;
            lo.min_element() >= -i64::from(half) * 16
                && lo.max_element() + i64::from(size) <= (i64::from(half) + 1) * 16
        };
        let mut far_walk = std::mem::take(&mut self.far_walk);
        far_walk.clear();
        let mut held_walk: Vec<(super::lod::TileKey, f32)> = Vec::new();
        let mut far_params = None;
        if table_on {
            let span = crate::diag::span("world/far table");
            let sig = &self.far_signals;
            let table = &mut self.far_table;
            // chiacraft (rf2, 12-11): its parts timed, for a slow record's line (208.5 s, 33 ms off the CPU).
            let part = crate::diag::span("far table/forget");
            if sig.globals_changed {
                table.clear();
                self.far_table_behind.clear();
            } else {
                for &k in sig.changed.iter().chain(&sig.cover_dropped) {
                    table.remove(k);
                }
            }
            drop(part);
            let part = crate::diag::span("far table/behind");
            if self.far_table_hidden_gen != sig.hidden_gen {
                self.far_table_hidden_gen = sig.hidden_gen;
                for k in self.far_table_behind.drain(..) {
                    table.set_behind(k, false);
                }
                if let Some(c) = &self.lod_hidden {
                    for &k in &c.hidden {
                        if table.slot(k).is_some() {
                            table.set_behind(k, true);
                            self.far_table_behind.push(k);
                        }
                    }
                }
            }
            drop(part);
            let part = crate::diag::span("far table/held");
            let held = &mut self.far_held;
            held.clear();
            for &(key, fade) in &self.lod_draw {
                if fade >= 2.0 && may_cover(key) && !self.lod_cover.entries.contains_key(&key) {
                    table.remove(key);
                    far_walk.push((key, fade));
                    continue;
                }
                match table.slot(key).filter(|_| fade >= 2.0) {
                    Some(slot) => {
                        held.push(slot);
                        if table_check {
                            held_walk.push((key, fade));
                        }
                    }
                    None => far_walk.push((key, fade)),
                }
            }
            drop(part);
            let part = crate::diag::span("far table/active");
            table.swap_active(held, !gpu_count);
            drop(part);
            let mut flags = 0;
            for (on, flag) in [
                (open, crate::gpu_layout::FAR_OPEN),
                (end, crate::gpu_layout::FAR_END),
                (cull_covered, crate::gpu_layout::FAR_CULL_COVERED),
                (!mask_cpu.0.is_empty() && mask_cpu.1.0 == cam_col, crate::gpu_layout::FAR_MASK_OK),
                (self.lod_extra.is_some(), crate::gpu_layout::FAR_FOREST),
                (horizon_mode == 1, crate::gpu_layout::FAR_HORIZON_DROP),
                (table_check, crate::gpu_layout::FAR_CHECK),
                (crate::config::try_by_name("core:far_hiz_refine").is_some_and(|id| crate::config::get(id) > 0.5), crate::gpu_layout::FAR_REFINE),
                (fade_from.is_some(), crate::gpu_layout::FAR_FADE_FROM),
            ] {
                if on {
                    flags |= flag;
                }
            }
            far_params = Some(crate::gpu_layout::FarParams {
                cam_col: cam_col.to_array(),
                mask_half,
                window: mask_cpu.1.1,
                masked,
                cubes_end: cubes_end.map_or(-1.0, |e| e as f32),
                fade_from: fade_from.unwrap_or(0.0) as f32,
                end_from,
                flags,
                skip_kinds: skip_kinds as u32,
                ..bytemuck::Zeroable::zeroed()
            });
            drop(span);
        } else if !self.far_table.is_empty() {
            self.far_table.clear();
            self.far_table_behind.clear();
        }
        self.lod_table_tiles = if table_on && !table_check { self.far_table.active_len() } else { 0 };
        let walk: &[(super::lod::TileKey, f32)] = if table_on { &far_walk } else { &self.lod_draw };
        // The far loop's tiles (with the table on, not the held ones), for the `far kept` line.
        let walked_tiles = walk.len();
        let kept_tiles = &self.lod_kept;
        let cover_entries = &self.lod_cover.entries;
        let tiles = &self.lod;
        let hidden_set = self.lod_hidden.as_ref();
        let morph_grids = &self.lod_morph;
        let forest = self.lod_extra.is_some();
        // Only settled, unslotted tiles are candidates. Select a deterministic prefix
        // so work stealing never changes which tiles enter the table first.
        let promote_end = if !table_on {
            0
        } else if walk.len() <= FAR_TABLE_PUTS {
            walk.len()
        } else {
            walk.iter()
                .enumerate()
                .filter_map(|(i, &(key, fade))| (fade >= 2.0 && tiles.contains_key(&key)).then_some(i + 1))
                .nth(FAR_TABLE_PUTS - 1)
                .unwrap_or(walk.len())
        };
        let clusters = &self.lod_clusters;
        let resolve_cover = |key: super::lod::TileKey, tile: (i32, i32, i32), out: &mut FarChunk| {
            use super::lod::Cover;
            if let Some(e) = cover_entries.get(&key).filter(|e| e.tile == tile) {
                return (e.cover, e.settled);
            }
            let (y0, y1, spill) = tile;
            let cover = super::lod::cover_scan(&mask_cpu.0, mask_cpu.1.1, key, (y0, y1), spill);
            let settled = matches!(cover, Cover::Covered(f, l, _) if fades_settled(&mask_cpu.0, mask_cpu.1.1, f, l));
            out.sums.cover_scans += 1;
            out.cover_new.push((key, CoverEntry { tile, cover, settled }));
            (cover, settled)
        };
        // `quads`: a masked parent's quadrants it draws (`lod_masked`), 0 for every other tile.
        let tile = |key: super::lod::TileKey, fade: f32, quads: u8, promote: bool, out: &mut FarChunk| {
            let part_only = quads != 0;
            // chiacraft (farsig): the camera-free part, shared with R4's `FarTable` (`far_static`).
            let Some(st) = far_static(tiles, hidden_set, key) else { return };
            let ((page, offset), counts, (y0, y1, spill), behind_hill) = (st.alloc, st.counts, st.ys, st.behind);
            let o = key.origin();
            // Prepare off-screen tiles too. The table culls against the next camera.
            let scanned = (promote && may_cover(key)).then(|| resolve_cover(key, st.ys, out));
            if promote {
                let cover = match scanned {
                    Some((super::lod::Cover::Covered(f, l, m), true)) => Some((f.to_array(), l.to_array(), m as i32)),
                    _ => None,
                };
                out.promotions.push((key, super::far_table::FarFacts {
                    org: [o.x, o.y, y0, y1],
                    size: key.size(),
                    spill,
                    level: key.level,
                    page,
                    offset,
                    behind: behind_hill,
                    cover,
                    counts,
                    clusters: clusters.get(&key).copied().unwrap_or_default(),
                    data: crate::gpu_layout::lod_draw_data(key.level, 2.0),
                }));
            }
            let half = Vec3::new(key.size() as f32, (y1 - y0) as f32, key.size() as f32) / 2.0;
            let center = Vec3::new(o.x as f32, y0 as f32, o.y as f32) + half - (cam_cube * 16).as_vec3() - cam_frac;
            if !planes
                .iter()
                .all(|pl| pl.dot(center.extend(1.0)) > -(half + Vec3::new(spill as f32, 0.0, spill as f32)).length())
            {
                return;
            }
            let lo = [o.x - cam_cube.x * 16, y0 - cam_cube.y * 16, o.y - cam_cube.z * 16];
            let size = key.size();
            let bounds = [lo[0] - spill, lo[1], lo[2] - spill, lo[0] + size + spill, lo[1] + (y1 - y0), lo[2] + size + spill];
            let near_cubes = [0, 2]
                .iter()
                .all(|&k| bounds[k] < masked[1] && bounds[k + 3] > masked[0]);
            let cols =
                (o.div_euclid(IVec2::splat(16)) - cam_col, (o + IVec2::splat(key.size() - 1)).div_euclid(IVec2::splat(16)) - cam_col);
            let in_mask = cols.0.x <= mask_half && cols.1.x >= -mask_half && cols.0.y <= mask_half && cols.1.y >= -mask_half;
            let far = glam::Vec2::new(center.x.abs() + half.x, center.z.abs() + half.z).length();
            // chiacraft (far ground cull, 12-06): an in-mask tile lying wholly past where the cubes end
            // (`cubes_end`, plus a margin for its walls, spill and plants) is never left to them, `cube_faded`
            // being true at every pixel of it, so it takes the open pipe as the tiles outside the mask do,
            // keeping a tiled GPU's hidden-surface removal; only once done fading between detail levels (its
            // `fade` past 1: `fs_lod_open` draws a tile whole).
            let past_cubes = cull_covered
                && fade > 1.5
                && cubes_end.is_some_and(|end| {
                    let reach = (spill + 2 * (key.size() / super::lod::CELLS) + 2) as f64;
                    let lo = glam::DVec2::new(o.x as f64 - reach, o.y as f64 - reach);
                    let hi = lo + glam::DVec2::splat(key.size() as f64 + 2.0 * reach);
                    let c = glam::DVec2::new(cam.pos.x, cam.pos.z);
                    (c.clamp(lo, hi) - c).length() >= end + 1.0
                });
            // chiacraft (lod-redesign, 12-09, part F `core:ho_fades`): a tile mid-fade (a level change,
            // a first fade) goes to `fs_lod`, which dithers it; `fs_lod_open` and `fs_lod_end` draw it
            // whole, so parent and children both stood whole for the fade, then one went in a frame.
            let fading = fade <= 1.0 && super::lod::ho_fades();
            // chiacraft (masked parent): `fs_lod`, which leaves out the quadrants its children draw (`lod_quad_cut`).
            let ground_kind = if in_mask && !past_cubes || !open || fading || part_only {
                3
            } else if end && far > end_from {
                7
            } else {
                6
            };
            // chiacraft (far ground cull, 12-06): an in-mask tile whose ground and plants `fs_lod` (and
            // the pack's) would discard at every pixel is left out: every column it can reach, its
            // walls' neighbours too, shown by cubes over its whole height (upstream's `ground_covered`),
            // each done fading in (its byte 255), and the whole tile nearer than where the cubes begin
            // to fade out (`fade - band`), so no pixel of it lies in their band. The same picture; on
            // the Infinix's tiled GPU those discarded fragments were ~10 ms of the world pass.
            let fresh = || {
                cull_covered
                    && ground_kind == 3
                    && near_cubes
                    && super::lod::covered_columns(&mask_cpu.0, mask_cpu.1.0, mask_cpu.1.1, key, (y0, y1), spill, cam_cube).is_some_and(
                        |(first, last, margin)| {
                            let reach = (spill as i64 + margin) as f64;
                            let lo = glam::DVec2::new(o.x as f64 - reach, o.y as f64 - reach);
                            let hi = lo + glam::DVec2::splat(key.size() as f64 + 2.0 * reach);
                            let c = glam::DVec2::new(cam.pos.x, cam.pos.z);
                            let far = (lo - c).abs().max((hi - c).abs()).length();
                            fade_from.is_none_or(|f| far + 1.0 <= f) && fades_settled(&mask_cpu.0, mask_cpu.1.1, first, last)
                        },
                    )
            };
            // chiacraft (farrec2, `core:far_cover_cache`): the same test, its column scans kept per tile
            // (`CoverCache`); only the window, the copy's centre and the fade distance asked each frame.
            let covered = if !cover_cache {
                fresh()
            } else if !(ground_kind == 3 && near_cubes && may_cover(key)) {
                false
            } else {
                use super::lod::Cover;
                let (cover, settled) = scanned.unwrap_or_else(|| resolve_cover(key, st.ys, out));
                let center = IVec2::new(cam_cube.x, cam_cube.z);
                let covered = match cover {
                    Cover::Covered(first, last, margin)
                        if settled
                            && !mask_cpu.0.is_empty()
                            && mask_cpu.1.0 == center
                            && (first - center)
                                .abs()
                                .max((last - center).abs())
                                .max_element()
                                <= mask_cpu.1.1 =>
                    {
                        let reach = (spill as i64 + margin) as f64;
                        let lo = glam::DVec2::new(o.x as f64 - reach, o.y as f64 - reach);
                        let hi = lo + glam::DVec2::splat(key.size() as f64 + 2.0 * reach);
                        let c = glam::DVec2::new(cam.pos.x, cam.pos.z);
                        let far = (lo - c).abs().max((hi - c).abs()).length();
                        fade_from.is_none_or(|f| far + 1.0 <= f)
                    }
                    _ => false,
                };
                if cover_check && covered != fresh() {
                    out.sums.cover_wrong += 1;
                }
                covered
            };
            // A block of margin: the tiles are drawn a little lower than their records say.
            let extent = half + Vec3::ONE + Vec3::new(spill as f32, 0.0, spill as f32);
            let seen = seen_sides(center - extent, center + extent);
            let pad = if key.level == 0 { crate::gpu_layout::lod_face::DETAIL_PAD as i32 / 16 } else { 0 };
            // chiacraft (farkept, `core:far_records_kept`): the same inputs as when last made, the same records
            // moved by the camera (a fading tile with a morph grid is made each frame: its fade changes anyway).
            let inputs = KeptInputs {
                alloc: st.alloc,
                ys: (y0, y1, spill),
                counts,
                fade: fade.to_bits(),
                ground_kind,
                covered,
                behind: behind_hill,
                seen,
                near_cubes,
            };
            // A masked parent is made each frame (its quadrants are not among the inputs; it may be drawn whole too).
            let keep = kept && !part_only && !(fade > 0.0 && fade < 1.0 && morph_grids.contains_key(&key));
            if keep && let Some(k) = kept_tiles.get(&key).filter(|k| k.inputs == inputs) {
                let level = (key.level as usize).min(7);
                out.sums.kept_hits += 1;
                out.sums.drawn += k.drawn;
                out.sums.drawn_level[level] += k.drawn;
                out.sums.horizon_quads += k.horizon;
                let gives_up = k.kind.iter().any(|&n| n > 0) && giveup_of.as_ref().is_some_and(|g| g(&bounds));
                for (slot, &n) in k.kind.iter().enumerate() {
                    out.sums.drawn_kind[slot] += n;
                    if gives_up {
                        out.sums.giveup_kind[slot] += n;
                    }
                }
                out.mark();
                for &(kind, layer, page, args, o) in &k.recs {
                    let origin = [o[0] - cam_cube.x, o[1] - cam_cube.y, o[2] - cam_cube.z, o[3]];
                    out.push(((kind, layer, page, args, origin, center, super::mesher::WHOLE_CUBE), bounds));
                }
                return;
            }
            let before = keep.then_some((out.sums.drawn, out.sums.drawn_kind, out.sums.horizon_quads));
            if split_probe && ground_kind == 3 && !covered {
                let quads: u32 = counts[ALWAYS]
                    .iter()
                    .chain(&counts[BESIDE_CUBES])
                    .sum::<u32>()
                    + counts[PLANTS][0];
                let first = o.div_euclid(IVec2::splat(16));
                let n = (key.size() / 16).max(1);
                let c = glam::DVec2::new(cam.pos.x, cam.pos.z);
                let held = (0..n * n)
                    .filter(|i| {
                        let col = first + IVec2::new(i % n, i / n);
                        let lo = (col * 16).as_dvec2();
                        let far = (lo - c).abs().max((lo + 16.0 - c).abs()).length();
                        fade_from.is_none_or(|f| far + 1.0 <= f) && column_held(&mask_cpu.0, mask_cpu.1, col, (y0 - 2, y1 + 2))
                    })
                    .count();
                let level = (key.level as usize).min(7);
                out.sums.mask_level[level] += quads as u64;
                out.sums.coverable_level[level] += (quads as u64 * held as u64) / (n * n) as u64;
            }
            let data = if part_only {
                crate::gpu_layout::lod_masked_data(key.level, fade, quads)
            } else {
                crate::gpu_layout::lod_draw_data(key.level, fade)
            };
            // chiacraft (farrec): a fading tile's grid takes its morph slot when the chunks are joined (`FarChunk::morphs`).
            let morph = if !part_only && fade > 0.0 && fade < 1.0 { morph_grids.get(&key) } else { None };
            let origin = [o.x / 16 - cam_cube.x - pad, -cam_cube.y, o.y / 16 - cam_cube.z - pad, data];
            use super::lod::{ALWAYS, BESIDE_CUBES, FOREST, PLANTS, SURFACE};
            let level = (key.level as usize).min(7);
            // `plants`: far plants, the cutouts with clear texels to leave out, stay on `fs_lod` (kind 3)
            // wherever the tile is: `fs_lod_open` has no discard (12-04).
            out.mark();
            let mut draw = |layer: u8, s: u32, len: u32, plants: bool| {
                out.sums.drawn += len as u64;
                out.sums.drawn_level[level] += len as u64;
                let args =
                    DrawIndexedArgs { indices: len * 6, instances: 1, first_index: 0, vertex_offset: (s * 4) as i32, first_instance: 0 };
                if layer == 0 && covered {
                    return;
                }
                // A tile behind nearer far land: its ground, see-through surfaces and plants (a
                // forest's crowns may stand over its tops, so they stay).
                if behind_hill && layer != 1 {
                    out.sums.horizon_quads += len as u64;
                    if horizon_mode == 1 {
                        return;
                    }
                }
                let kind = if layer == 0 && !plants { ground_kind } else { 3 };
                if let Some(k) = lod_depth_slot(kind).filter(|_| layer == 0) {
                    out.sums.drawn_kind[k] += len as u64;
                    if giveup_of.as_ref().is_none_or(|g| g(&bounds)) {
                        out.sums.giveup_kind[k] += len as u64;
                    }
                    if skip_kinds & (1 << k) != 0 {
                        return;
                    }
                }
                out.push(((kind, layer, page, args, origin, center, super::mesher::WHOLE_CUBE), bounds));
            };
            let groups = counts[ALWAYS].iter().zip(seen).chain(
                counts[BESIDE_CUBES]
                    .iter()
                    .zip(seen.map(|s| s && near_cubes)),
            );
            runs(offset, groups, |s, len| draw(0, s, len, false));
            let surface_at = offset
                + counts[ALWAYS]
                    .iter()
                    .chain(&counts[BESIDE_CUBES])
                    .sum::<u32>();
            runs(surface_at, counts[SURFACE].iter().zip(seen), |s, len| draw(2, s, len, false));
            let plants_at = surface_at + counts[SURFACE].iter().sum::<u32>();
            if counts[PLANTS][0] > 0 {
                draw(0, plants_at, counts[PLANTS][0], true);
            }
            // A masked parent's crowns are left out (`fs_forest` has no quadrant cut): its children's stand there.
            if counts[FOREST][0] > 0 && forest && !part_only {
                draw(1, plants_at + counts[PLANTS][0], counts[FOREST][0], false);
            }
            if let Some((drawn, kind, horizon)) = before {
                let recs = out
                    .cur
                    .iter()
                    .map(|&(b, i)| {
                        let r = &out.buckets[b as usize].1[i as usize].0;
                        let o = r.4;
                        (r.0, r.1, r.2, r.3, [o[0] + cam_cube.x, o[1] + cam_cube.y, o[2] + cam_cube.z, o[3]])
                    })
                    .collect();
                let kind = std::array::from_fn(|slot| out.sums.drawn_kind[slot] - kind[slot]);
                let k = KeptTile { inputs, recs, drawn: out.sums.drawn - drawn, kind, horizon: out.sums.horizon_quads - horizon };
                out.kept_new.push((key, k));
            }
            if let Some(grid) = morph {
                out.morphs
                    .push((std::mem::take(&mut out.cur), grid.clone()));
            }
        };
        let span = crate::diag::span("world/far records");
        let parallel = far_records_parallel() && walk.len() >= FAR_CHUNK;
        // chiacraft (lodall, 12-07, `frame` debug): sbX1's cold 20x had one frame of 26.6 ms here (0.1-0.5
        // usually). Each chunk's start, length and slowest tile tell a heavy tile from a stalled thread.
        let probe = crate::log::on(crate::log::Channel::Frame, log::Level::Debug);
        let began = std::time::Instant::now();
        let run = |index: usize, c: &[(super::lod::TileKey, f32)]| {
            let mut out = FarChunk::default();
            let start = began.elapsed().as_secs_f32() * 1000.0;
            let (mut slow, mut slow_key) = (0f32, None);
            for (j, &(key, fade)) in c.iter().enumerate() {
                let promote = index * FAR_CHUNK + j < promote_end && fade >= 2.0;
                if probe {
                    let t = std::time::Instant::now();
                    tile(key, fade, 0, promote, &mut out);
                    let ms = t.elapsed().as_secs_f32() * 1000.0;
                    if ms > slow {
                        (slow, slow_key) = (ms, Some(key));
                    }
                } else {
                    tile(key, fade, 0, promote, &mut out);
                }
            }
            if probe {
                out.probe = Some((start, began.elapsed().as_secs_f32() * 1000.0 - start, c.len(), slow, slow_key));
            }
            out
        };
        let mut chunks: Vec<FarChunk> = if parallel && far_frame_helpers() {
            crate::frame_par(walk.len().div_ceil(FAR_CHUNK), &|i| run(i, &walk[i * FAR_CHUNK..((i + 1) * FAR_CHUNK).min(walk.len())]))
        } else if parallel {
            crate::far_records().install(|| walk.par_chunks(FAR_CHUNK).enumerate().map(|(i, c)| run(i, c)).collect())
        } else {
            vec![run(0, walk)]
        };
        // chiacraft (masked parent): the parents drawn over part of themselves, beside the walk (never in the table).
        if !self.lod_masked.is_empty() {
            let mut out = FarChunk::default();
            for &(key, quads, fade) in &self.lod_masked {
                tile(key, fade, quads, false, &mut out);
            }
            chunks.push(out);
        }
        let records_ms = began.elapsed().as_secs_f32() * 1000.0;
        if probe && records_ms > 8.0 {
            let mut p: Vec<_> = chunks.iter().filter_map(|c| c.probe).collect();
            p.sort_by(|a, b| (b.0 + b.1).total_cmp(&(a.0 + a.1)));
            let busy: f32 = p.iter().map(|c| c.1).sum();
            log::debug!(
                target: "frame",
                "far records slow: {records_ms:.1} ms, {} tiles in {} chunks{}, chunk work {busy:.1} ms in all; latest chunks (start+ms, tiles, slowest tile): {}",
                walk.len(),
                p.len(),
                if parallel { "" } else { " (one thread)" },
                p.iter()
                    .take(4)
                    .map(|c| format!("{:.1}+{:.1} {} {:.2} {:?}", c.0, c.1, c.2, c.3, c.4.map(|k| (k.level, k.x, k.z))))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        // chiacraft (far-gpu-table check): the held tiles' records as the CPU makes them, counted per table
        // bucket (records, quads) for `FarTable::expect`, then drawn with the rest.
        let table_expect = (table_check && table_on).then(|| {
            let mut out = FarChunk::default();
            // Tiles whose frustum test is a near tie (within 0.05 blocks of `tile`'s bound): a float
            // difference between `far_cull.wgsl` and this loop may keep one and drop the other, unseen
            // either way (the bound is a sphere round the tile), so a differing check names how many.
            let mut edge = 0u32;
            for &(key, fade) in &held_walk {
                if let Some(&(_, _, (y0, y1), spill)) = tiles.get(&key) {
                    let o = key.origin();
                    let half = Vec3::new(key.size() as f32, (y1 - y0) as f32, key.size() as f32) / 2.0;
                    let center = Vec3::new(o.x as f32, y0 as f32, o.y as f32) + half - (cam_cube * 16).as_vec3() - cam_frac;
                    let reach = (half + Vec3::new(spill as f32, 0.0, spill as f32)).length();
                    if planes
                        .iter()
                        .any(|pl| (pl.dot(center.extend(1.0)) + reach).abs() < 0.05)
                    {
                        edge += 1;
                    }
                }
                tile(key, fade, 0, false, &mut out);
            }
            let mut per_bucket: Vec<(u32, u32)> = Vec::new();
            for ((_, kind, layer, page), recs) in &out.buckets {
                let Some(b) = super::far_table::FarTable::bucket(*page, *kind, *layer) else { continue };
                if per_bucket.len() <= b as usize {
                    per_bucket.resize(b as usize + 1, (0, 0));
                }
                for r in recs {
                    per_bucket[b as usize].0 += 1;
                    per_bucket[b as usize].1 += r.0.3.indices / 6;
                }
            }
            chunks.push(out);
            (per_bucket, held_walk.len() as u32, edge)
        });
        drop(span);
        let span = crate::diag::span("world/far sort");
        let cover_new: Vec<_> = chunks
            .iter_mut()
            .flat_map(|c| std::mem::take(&mut c.cover_new))
            .collect();
        let kept_new: Vec<_> = chunks
            .iter_mut()
            .flat_map(|c| std::mem::take(&mut c.kept_new))
            .collect();
        let promotions: Vec<_> = chunks
            .iter_mut()
            .filter(|c| !c.promotions.is_empty())
            .map(|c| std::mem::take(&mut c.promotions))
            .collect();
        let (buckets, morphs, sums) = FarChunk::join(chunks, parallel);
        drop(span);
        let span = crate::diag::span("world/far cover");
        let probe = (crate::diag::watchdog_on() && !cover_new.is_empty()).then(|| {
            (std::time::Instant::now(), cover_new.len(), self.lod_cover.listed,
                self.lod_cover.entries.capacity(), self.lod_cover.index.capacity())
        });
        for (key, e) in cover_new {
            self.lod_cover.insert(key, e);
        }
        if let Some((start, tiles, listed, entries, cols)) = probe
            && start.elapsed().as_millis() >= 4
        {
            log::info!(target: "load",
                "slow far cover: {:.2} ms, {tiles} tiles, {} links, capacities {entries} -> {}, {cols} -> {}",
                start.elapsed().as_secs_f64() * 1000.0, self.lod_cover.listed - listed,
                self.lod_cover.entries.capacity(), self.lod_cover.index.capacity());
        }
        drop(span);
        // Today's CPU records are complete. Commit only whole slots for next
        // frame, leaving deferred tiles on the CPU path with their cover cached.
        self.far_promote_stats = [0, 0, 0, (records_ms * 1000.0) as u64];
        if table_on {
            let _span = crate::diag::span("world/far table put");
            let start = std::time::Instant::now();
            let ready = promotions.iter().map(Vec::len).sum::<usize>();
            let mut committed = 0;
            for (key, facts) in promotions.into_iter().flatten() {
                if committed != 0 && start.elapsed() >= std::time::Duration::from_micros(300) {
                    break;
                }
                if facts.behind {
                    self.far_table_behind.push(key);
                }
                self.far_table.put(key, facts);
                committed += 1;
            }
            self.far_promote_stats[..3].copy_from_slice(&[start.elapsed().as_micros() as u64, ready as u64, committed]);
        }
        self.far_walk = far_walk;
        if kept {
            let span = crate::diag::span("world/far kept");
            for (key, k) in kept_new {
                self.lod_kept.insert(key, k);
            }
            drop(span);
            static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
            let mut last = LAST.lock().unwrap();
            if last.is_none_or(|t| t.elapsed().as_secs() >= 5) {
                *last = Some(std::time::Instant::now());
                log::debug!(
                    target: "frame",
                    "far kept: {} of {} tiles reused, {} kept",
                    sums.kept_hits,
                    walked_tiles,
                    self.lod_kept.len()
                );
            }
        }
        if cover_check {
            static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
            let mut last = LAST.lock().unwrap();
            if sums.cover_wrong > 0 || last.is_none_or(|t| t.elapsed().as_secs() >= 5) {
                *last = Some(std::time::Instant::now());
                log::info!(
                    "far cover check: {} wrong, {} scanned, {} cached tiles, {} listed",
                    sums.cover_wrong,
                    sums.cover_scans,
                    self.lod_cover.entries.len(),
                    self.lod_cover.listed
                );
            }
        }
        self.lod_drawn = sums.drawn;
        self.lod_drawn_level = sums.drawn_level;
        self.lod_drawn_kind = sums.drawn_kind;
        self.lod_giveup_kind = sums.giveup_kind;
        self.lod_horizon_quads = sums.horizon_quads;
        self.lod_mask_level = sums.mask_level;
        self.lod_coverable_level = sums.coverable_level;
        // chiacraft (far-gpu-table): what the table's tiles drew, as the GPU counted it (frames late).
        if table_on && !table_check {
            let t = &self.far_table;
            self.lod_drawn += t.drawn_level.iter().sum::<u64>();
            for k in 0..8 {
                self.lod_drawn_level[k] += t.drawn_level[k];
            }
            for k in 0..3 {
                self.lod_drawn_kind[k] += t.drawn_kind[k];
            }
            self.lod_horizon_quads += t.horizon_quads;
        }
        // What is opaque first; see-through surfaces after all of it, in `draw_translucent` (`FarChunk::join`).
        let lods = buckets.iter().map(|b| b.1.len()).sum::<usize>() as u32;
        let n = opaque + lods + trans.len() as u32;
        let (gpu_draws, gpu_faces) = self.table.drawn_last(gpu, frame.slot);
        // Read back from the GPU: garbage before it has written them.
        self.drawn = n.saturating_add(gpu_draws);
        self.faces_drawn = faces_drawn.saturating_add(gpu_faces);
        let mut runs = std::mem::take(&mut self.runs);
        runs.clear();
        // After the draws' origins, two more for each distant tile: the corners of its box.
        // chiacraft: then one for each translucent draw: the box its records take (`test`).
        // chiacraft (lod-morph): then the fading tiles' height grids (`lod_draw` MORPH), from `g.ids.x`.
        let morph_at = n + 2 * lods + trans.len() as u32;
        let morph_vec4s = morphs.len() as u32 * crate::gpu_layout::lod_draw::MORPH_VEC4S;
        let buffer_span = crate::diag::span("world/draw buffers");
        let obuf =
            crate::gpu_layout::frame_buffer(gpu, &mut self.origins, frame.slot, morph_at + morph_vec4s, 16, usage::STORAGE, "origins");
        {
            let grids = &mut gpu.mapped(obuf)[morph_at as usize * 16..(morph_at + morph_vec4s) as usize * 16];
            for (k, grid) in morphs.iter().enumerate() {
                let len = crate::gpu_layout::lod_draw::MORPH_VEC4S as usize * 16;
                grids[k * len..(k + 1) * len].copy_from_slice(bytemuck::cast_slice(grid));
            }
            let base = if morphs.is_empty() { 0 } else { morph_at };
            gpu.mapped(self.globals[frame.slot])[16..20].copy_from_slice(&base.to_le_bytes());
        }
        // Then, for temporal anti-aliasing's motion, two vec4 a structure after them all: where it
        // was last frame (camera relative as now) and how it was turned; their count in entry 0's
        // last slot, which the world's own cubes never read.
        let fbuf = crate::gpu_layout::frame_buffer(
            gpu,
            &mut self.offsets,
            frame.slot,
            (picks.len() as u32 + 1) * 5,
            16,
            usage::STORAGE,
            "frame offsets",
        );
        // Three vec4 a structure: its offset and light, its rotation (x, y, z, w) and its pivot
        // (chiacraft: `world.wgsl`'s `finish` turns a leaning one's vertices about it).
        let offs = gpu.mapped(fbuf);
        let put = |offs: &mut [u8], k: usize, o: Vec3, light: u32, lean: Option<Lean>| {
            let (pivot, rot) = lean.unwrap_or((Vec3::ZERO, glam::Quat::IDENTITY));
            let at = k * 48;
            offs[at..at + 12].copy_from_slice(bytemuck::cast_slice(&o.to_array()));
            offs[at + 12..at + 16].copy_from_slice(&light.to_le_bytes());
            offs[at + 16..at + 32].copy_from_slice(bytemuck::cast_slice(&rot.to_array()));
            offs[at + 32..at + 44].copy_from_slice(bytemuck::cast_slice(&pivot.to_array()));
            // 1 for a leaning one: lit as in the open (`on_body`).
            let leaning: f32 = if lean.is_some() { 1.0 } else { 0.0 };
            offs[at + 44..at + 48].copy_from_slice(&leaning.to_le_bytes());
        };
        put(offs, 0, Vec3::ZERO, 0, None);
        for (k, &(o, light, lean, _)) in picks.iter().enumerate() {
            put(offs, k + 1, o, light, lean);
        }
        offs[44..48].copy_from_slice(&(picks.len() as f32).to_le_bytes());
        // SYNC: the motion's turn is the lean's alone; upstream's turn of the whole body
        // (`body_rotations`) isn't in it yet.
        let base = (picks.len() + 1) * 48;
        offs[base..base + 32].copy_from_slice(bytemuck::cast_slice(&[0.0f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]));
        let origin = (cam_cube * 16).as_dvec3();
        for (k, &(o, _, lean, f)) in picks.iter().enumerate() {
            let (was, was_lean) = self
                .structures_before
                .get(&frames[f].0)
                .copied()
                .unwrap_or((frames[f].1.origin(), lean));
            let o = if self.structures_before.contains_key(&frames[f].0) { (was - origin).as_vec3() } else { o };
            let rot = was_lean.map_or(glam::Quat::IDENTITY, |l| l.1);
            let at = base + (k + 1) * 32;
            offs[at..at + 16].copy_from_slice(bytemuck::cast_slice(&o.extend(0.0).to_array()));
            offs[at + 16..at + 32].copy_from_slice(bytemuck::cast_slice(&rot.to_array()));
        }
        self.structures_before.clear();
        self.structures_before.extend(
            frames
                .iter()
                .enumerate()
                .map(|(k, f)| (f.0, (f.1.origin(), lean_of(k)))),
        );
        // Upstream's turn of each whole body (`world.wgsl`'s `finish`, after the lean).
        let rbuf = crate::gpu_layout::frame_buffer(
            gpu,
            &mut self.rotations,
            frame.slot,
            picks.len() as u32 + 1,
            16,
            usage::STORAGE,
            "body rotations",
        );
        let rotations = gpu.mapped(rbuf);
        rotations[..16].copy_from_slice(bytemuck::bytes_of(&glam::Quat::IDENTITY.to_array()));
        for (k, &(_, _, _, i)) in picks.iter().enumerate() {
            let rotation = frames[i].1.rotation().as_quat().to_array();
            rotations[(k + 1) * 16..(k + 2) * 16].copy_from_slice(bytemuck::bytes_of(&rotation));
        }
        let ibuf =
            crate::gpu_layout::frame_buffer(gpu, &mut self.indirect, frame.slot, n, 20, usage::INDIRECT | usage::STORAGE, "indirect");
        let origins = Mapped(gpu.mapped(obuf)[..n as usize * 16].as_mut_ptr());
        let indirect = Mapped(gpu.mapped(ibuf)[..n as usize * 20].as_mut_ptr());
        let put = |k: u32, d: &DrawRecord| {
            let mut a = d.3;
            a.first_instance = k;
            // SAFETY: both buffers hold `n` records and every k below `n` is written once.
            unsafe {
                std::ptr::copy_nonoverlapping(bytemuck::bytes_of(&d.4).as_ptr(), origins.at(k as usize * 16), 16);
                std::ptr::copy_nonoverlapping(bytemuck::bytes_of(&a).as_ptr(), indirect.at(k as usize * 20), 20);
            }
        };
        drop(buffer_span);
        let span = crate::diag::span("world/write");
        let write_one = |p: &Vec<DrawRecord>, at: &mut Vec<u32>| {
            for d in p.iter().filter(|d| d.1 != 2) {
                let b = bucket(d);
                put(at[b], d);
                at[b] += 1;
            }
        };
        if !structures || split == usize::MAX {
            for (p, at) in seen_parts.iter().zip(&mut starts) {
                write_one(p, at);
            }
        } else if helpers {
            crate::frame_par_mut(&mut starts, &|i, at| write_one(&seen_parts[i], at));
        } else {
            seen_parts
                .par_iter()
                .zip(starts.par_iter_mut())
                .with_min_len(split)
                .for_each(|(p, at)| write_one(p, at));
        }
        drop(span);
        // chiacraft (farrec): each run's records and boxes from where the runs before it end; the runs
        // written side by side on `far_records` when `core:far_records_parallel` is on.
        let span = crate::diag::span("world/far write");
        let mut far_starts = Vec::with_capacity(buckets.len());
        let mut at = 0u32;
        for b in &buckets {
            far_starts.push(at);
            at += b.1.len() as u32;
        }
        let boxes = Mapped(gpu.mapped(obuf)[n as usize * 16..(n + 2 * lods) as usize * 16].as_mut_ptr());
        let write = |(b, &from): (&FarBucket, &u32)| {
            for (i, (d, bx)) in b.1.iter().enumerate() {
                let j = (from as usize) + i;
                put(opaque + j as u32, d);
                // SAFETY: `boxes` holds 2 vec4s for each of the `lods` records, and every j below `lods` is written once.
                unsafe {
                    std::ptr::copy_nonoverlapping(bytemuck::cast_slice::<i32, u8>(&bx[..3]).as_ptr(), boxes.at(j * 32), 12);
                    std::ptr::copy_nonoverlapping(bytemuck::cast_slice::<i32, u8>(&bx[3..]).as_ptr(), boxes.at(j * 32 + 16), 12);
                }
            }
        };
        if parallel && far_frame_helpers() {
            crate::frame_par(buckets.len(), &|i| write((&buckets[i], &far_starts[i])));
        } else if parallel {
            crate::far_records().install(|| {
                buckets
                    .par_iter()
                    .zip(far_starts.par_iter())
                    .for_each(write)
            });
        } else {
            buckets.iter().zip(far_starts.iter()).for_each(write);
        }
        drop(span);
        for (j, d) in trans.iter().enumerate() {
            put(opaque + lods + j as u32, d);
        }
        let boxes = &mut gpu.mapped(obuf)[(n + 2 * lods) as usize * 16..(n + 2 * lods + trans.len() as u32) as usize * 16];
        // chiacraft (n3-glass, 12-09, `core:trans_fresh`): the box's third word set for a world cube put
        // lately: its see-through draws skip the last frame's depth (`occlusion.wgsl`'s `test`). The
        // opaque cubes had that since 11-29 (`FRESH`), these not: where a cube took over from a far
        // tile, the tile's depth over it hid a cathedral's rose window for a frame while its stone
        // showed (tfallFF f127).
        if !self.trans_put.is_empty() {
            let (now, keep) = (std::time::Instant::now(), fresh_for());
            self.trans_put
                .retain(|_, at| now.duration_since(*at) < keep);
        }
        let put = &self.trans_put;
        for (j, d) in trans.iter().enumerate() {
            let fresh = d.4[3] == 0 && !put.is_empty() && put.contains_key(&(cam_cube + IVec3::new(d.4[0], d.4[1], d.4[2])));
            let b = [crate::gpu_layout::pack_corner(&d.6[..3]), crate::gpu_layout::pack_corner(&d.6[3..]), fresh as u32, 0];
            boxes[j * 16..j * 16 + 16].copy_from_slice(bytemuck::cast_slice(&b));
        }
        let mut start = 0;
        for (b, &t) in totals.iter().enumerate() {
            if t > 0 {
                // Kinds 4 and 5: faces and quads fading.
                let fading = b / pages / 8;
                runs.push(((b / pages % 2 + 4 * fading) as u8, (b / pages / 2 % 4) as u8, (b % pages) as u32, start, t));
            }
            start += t;
        }
        // chiacraft (farrec): a run per bucket (they differ in kind, layer or page); see-through ones from
        // `self.translucent`, as the records' own order had it.
        let mut surfaces = None;
        for (b, &from) in buckets.iter().zip(&far_starts) {
            let (see_through, kind, layer, page) = b.0;
            if see_through && surfaces.is_none() {
                surfaces = Some(runs.len());
            }
            runs.push((kind, layer, page, opaque + from, b.1.len() as u32));
        }
        self.translucent = surfaces.unwrap_or(runs.len());
        let specialize = self.water_pipe.is_some()
            && crate::config::try_by_name("core:water_specialize").is_some_and(|id| crate::config::get(id) > 0.5);
        let mut water_draws = 0usize;
        for (j, d) in trans.iter().enumerate() {
            // Fading ones (kind 2 and 3) run as kinds 4 and 5, like the opaque ones.
            // Keep the sorted sequence and the indirect offsets. Fading,
            // moving and mixed batches always take their original pipeline.
            let kind = if d.0 & 2 != 0 {
                4 + (d.0 & 1)
            } else if specialize && d.0 == 1 && d.4[3] == 0
                && self.sorted.get(&(0, cam_cube + IVec3::new(d.4[0], d.4[1], d.4[2]))).is_some_and(|q| q.water_only)
            {
                water_draws += 1;
                8
            } else {
                d.0
            };
            match runs.last_mut() {
                Some(r) if r.1 == 2 && (r.0, r.1, r.2) == (kind, d.1, d.2) => r.4 += 1,
                _ => runs.push((kind, d.1, d.2, opaque + lods + j as u32, 1)),
            }
        }
        if specialize && crate::settings::gpu_probes() {
            log::debug!(target: "frame", "water pipeline: {water_draws} of {} near draws", trans.len());
        }
        (self.parts, self.trans, self.runs) = (parts, trans, runs);
        self.buffers = Some((gbuf, obuf, ibuf, fbuf, scene, rbuf, dry_buf));
        let moved = last_frame.map_or(Vec3::ZERO, |l| (cam.pos - l.1).as_vec3());
        let (size, levels) = self.occlusion.depth_size();
        let view = crate::gpu_layout::OcclusionView {
            prev: last_frame
                .map_or(Mat4::IDENTITY, |l| l.0)
                .to_cols_array_2d(),
            planes: planes.map(|p| p.to_array()),
            // What goes from there to here is bigger by how far it came, what it might have been behind.
            moved: moved.extend(moved.length() + 0.5).to_array(),
            cam_frac: cam_frac.extend(0.0).to_array(),
            cam_cube: cam_cube.extend(0).to_array(),
            size,
            skip: [opaque, opaque + lods],
            levels,
            hiz: last_frame.is_some() as u32,
            // chiacraft (lod-ab, 11-29): y the cubes' end and, from bit 16, their fade band, for `cull`
            // as for the CPU's draws above (0: none).
            pad: [occlusion_flags(), if fade > 0 { fade | band << 16 } else { 0 }],
        };
        let vbuf = crate::gpu_layout::frame_buffer(
            gpu,
            &mut self.table.views,
            frame.slot,
            1,
            size_of::<crate::gpu_layout::OcclusionView>() as u64,
            usage::STORAGE,
            "occlusion view",
        );
        gpu.mapped(vbuf)[..size_of::<crate::gpu_layout::OcclusionView>()].copy_from_slice(bytemuck::bytes_of(&view));
        let depths = self.occlusion.depths();
        if last_frame.is_some() && n > 0 {
            self.occlusion.test(early, vbuf, obuf, ibuf, n);
        }
        crate::diag::probe(early, "occlusion_test");
        if let Some(pipe) = self.occlusion.cull_pipe() {
            self.table.hold_fade_in(&self.lod_mask_cpu);
            self.table.cull(gpu, early, frame.slot, pipe, vbuf, depths);
        }
        // chiacraft (far-gpu-table): the held far tiles' draws, against the same view and depth.
        self.far_table_draw = false;
        self.far_table.upload_stats = [0; 4];
        if let Some(mut params) = far_params
            && let Some(pipe) = self.occlusion.far_cull_pipe()
        {
            if crate::settings::gpu_probes() {
                params.flags |= crate::gpu_layout::FAR_PROBE_LEVELS;
            }
            // Never split if the backend estimates counts from an older frame.
            if gpu_count && !table_check
                && crate::config::try_by_name("core:far_clusters").is_some_and(|id| crate::config::get(id) > 0.5)
            {
                params.flags |= crate::gpu_layout::FAR_CLUSTERS;
            }
            params.pad[1] = u32::from(gpu_count && !table_check
                && crate::config::try_by_name("core:far_forest_bounds").is_some_and(|id| crate::config::get(id) > 0.5));
            let span = crate::diag::span("world/far table cull");
            self.far_table
                .cull(gpu, early, frame.slot, pipe, vbuf, depths, params);
            if let Some((per_bucket, held, edge)) = table_expect {
                self.far_table.expect(frame.slot, per_bucket, held, edge);
            }
            self.far_table_draw = !table_check;
            self.far_table_slot = frame.slot;
            drop(span);
        }
        crate::diag::probe(early, "cull");
        let groups_part = crate::diag::part("rec: groups");
        let groups = self.table.groups();
        drop(groups_part);
        // The counts are two frames old: after a big turn or move since, they may be far too few,
        // so that frame draws every record (as without the cap).
        let now = (cam.forward(), cam.pos);
        let turned = self.table.looks[1].is_some_and(|(f, p)| f.dot(now.0) < 0.985 || p.distance(now.1) > 4.0);
        self.table.looks = [Some(now), self.table.looks[0]];
        // chiacraft (12-04): a backend that issues every record itself (`Backend::draw_count`)
        // draws about as many as the culling wrote: a Mali-G57 issued 6956 a frame for 323 written.
        let capped = !gpu_count && cap_draws() && !turned;
        self.far_table_capped = capped;
        // chiacraft (no-draw-count proof): what each far table bucket issues this frame, when capped, to set
        // against what its culling wrote once this slot comes round again (`CapMiss`).
        if self.far_table_draw {
            let issued = capped.then(|| {
                let mut v = Vec::new();
                for (.., bucket, _, room) in self.far_table.groups() {
                    if v.len() <= bucket as usize {
                        v.resize(bucket as usize + 1, u32::MAX);
                    }
                    v[bucket as usize] = self.far_table_max(bucket, room);
                }
                v
            });
            self.far_table.cap_miss.note(self.far_table_slot, issued);
        }
        // chiacraft (turn-stutter, 12-06): uncapped, a GPU that can't read the counts issued every
        // record: 435k at Ultra (view 32) on the Mac, mostly empty, the world's pass 7-11 -> 36-60 ms for
        // each turn's frame (two frames of 85-120 ms). Then each group issues at most what the cubes
        // in this frame's frustum could write (`frustum_bound`, a CPU pass over the table): never
        // fewer than the cull writes, so nothing goes missing.
        let bound = (!gpu_count && !capped && turn_bound()).then(|| self.table.frustum_bound(&planes, cam_cube, cam_frac));
        let mut issued = (0u64, 0u64);
        let mut issued_by_group: Vec<u32> = Vec::new();
        // Everything opaque that never discards first, then all that may (cutout, the fade band,
        // distant terrain): a discarding fragment can't hide what is drawn after it, so Apple's
        // hidden-surface removal stopped there, and other GPUs' early depth lost the occluders.
        // The table's groups are layer first, so its opaque ones lead; the CPU's plain opaque runs
        // (meshes with something translucent too) came after the table's cutout before (perf
        // review: the Mac's world pass is 77 % fragment work). `WEFT_OLD_ORDER=1` to compare.
        let plain = |r: &(u8, u8, u32, u32, u32)| r.1 == 0 && r.0 < 2;
        let firsts = if old_order() {
            0
        } else {
            self.runs[..self.translucent]
                .iter()
                .take_while(|r| plain(r))
                .count()
        };
        let mut cpu_opaque_drawn = old_order();
        // Each group's pipeline; split cutout groups (`cutout_split`) all lay their depth first,
        // then shade, so each pixel of leaves is shaded once.
        let mut steps: Vec<(PipelineId, BufferId, usize, bool)> = Vec::with_capacity(groups.len() + 4);
        let mut depth_laid = false;
        // With the depth prepass (`depth_prepass`), the opaque and cutout cubes shaded where their
        // depth is already laid: each pixel once.
        // chiacraft (far-ground-draw, 12-07): or while rastered with `core:prepass_cubes` 1, before the
        // far ground's depth (`depth_prepass`), which then fails early behind the near cubes.
        self.prepass_now =
            self.pre_pipes.is_some() && ((self.rt_traced() && crate::settings::depth_prepass()) || crate::settings::prepass_cubes() == 1);
        // chiacraft (farcost): distant terrain on its own depth, laid before the pass.
        // chiacraft (prepass-cost, 12-05): `core:lod_prepass` 2 lays the open and end tiles always and
        // tries only the tiles in the cubes' mask both ways (`LodPrepassAuto`): on the 5090 at Medium
        // (pp1) those were the one kind that lost (the spawn behind a wall: laid 0.26 ms, saved 0.11)
        // or won (the coast: 0.36 ms net) by the view; the open tiles always won (vista 0.86 ms).
        let mode = crate::settings::lod_prepass();
        self.lod_pre_now = self.lod_depth_pipes.is_some() && self.lod_on_depth.is_some() && mode != 0;
        let mask = !self.lod_pre_now || mode != 2 || self.lod_pre_auto.next();
        self.lod_pre_kinds = crate::settings::lod_prepass_kinds() & if self.lod_pre_enclosed || !mask { !1 } else { !0 };
        for (i, &(kind, layer, page, ..)) in groups.iter().enumerate() {
            let (pipe, buf) = self.pipe_of(kind, layer, page);
            let pipe = self.equal_pipe(kind, layer).unwrap_or(pipe);
            match self.split_of(kind, layer) {
                Some((_, shade)) => {
                    if !depth_laid {
                        depth_laid = true;
                        for (j, &(k, l, pg, ..)) in groups.iter().enumerate().skip(i) {
                            if let Some((depth, _)) = self.split_of(k, l) {
                                steps.push((depth, self.pipe_of(k, l, pg).1, j, false));
                            }
                        }
                    }
                    steps.push((shade, buf, i, true));
                }
                None => steps.push((pipe, buf, i, true)),
            }
        }
        // The path tracer's G-buffer replays the opaque and cutout terrain's draws (`draw_gbuffer`).
        self.gb_draws.clear();
        self.gb_draws_slot = frame.slot;
        for (pipe, buf, i, counted) in steps {
            let (_, layer, _, id, base, max) = groups[i];
            if layer > 0 && !cpu_opaque_drawn {
                self.emit(list, 0..firsts);
                // The table is layer-major. Split the expensive foreground
                // shading once at this boundary, never per page or mesh.
                crate::diag::probe(list, "cube_opaque");
                cpu_opaque_drawn = true;
            }
            self.bind_run(list, pipe, buf, self.table.out.as_ref().map_or(obuf, |o| o.origins));
            let Some(o) = self.table.out.as_ref() else { continue };
            let seen = self
                .table
                .seen
                .get(id as usize)
                .copied()
                .flatten()
                .map(|n| n.max(self.table.peak.get(id as usize).copied().unwrap_or(0)));
            let draws = match &bound {
                _ if capped => capped_draws(seen, max)
                    .saturating_add(self.table.growth(id))
                    .min(max),
                Some(b) => b.get(id as usize).copied().unwrap_or(max).min(max),
                None => max,
            };
            if counted {
                let (kind, layer, page, ..) = groups[i];
                if layer < 2 && matches!(kind, 0 | 1 | 4 | 5) {
                    self.gb_draws
                        .push((kind as u8, layer as u8, page as u32, id as u32, base as u32, draws as u32));
                }
            }
            if capped {
                if issued_by_group.len() <= id as usize {
                    issued_by_group.resize(id as usize + 1, u32::MAX);
                }
                issued_by_group[id as usize] = draws as u32;
            }
            if counted {
                issued = (issued.0 + draws as u64, issued.1 + max as u64);
            }
            list.push(Cmd::DrawIndexedIndirectCount {
                buffer: o.draws,
                offset: base as u64 * 20,
                count_buffer: self.table.buckets[frame.slot].0,
                count_offset: id as u64 * 8,
                max: draws,
            });
        }
        self.table.log_draws(gpu_count, capped, issued);
        self.table
            .cap_miss
            .note(frame.slot, capped.then_some(issued_by_group));
        self.table.cap_miss.log("cubes");
        self.far_table.cap_miss.log("far table");
        if !cpu_opaque_drawn {
            self.emit(list, 0..firsts);
            crate::diag::probe(list, "cube_opaque");
        } else if !old_order() {
            crate::diag::probe(list, "table_cutout");
        }
        self.emit(list, firsts..self.translucent);
        self.emit_far_table(list, false);
        // upstream Weft's GPU-made far tiles (`far_lod`); chiacraft (far-slab): those in view.
        self.far_cull = far_lod::slab_on().then(|| far_lod::FarCull { planes: frustum_planes(view_proj), cam_cube, cam_frac });
        if let Some((_, obuf, ..)) = self.buffers {
            let cull = self.far_cull.as_ref();
            self.far_lod
                .draw(list, &self.lod_draw, cam_cube, cull, false, |list, pipe, records| self.bind_run(list, pipe, records, obuf));
            // chiacraft (far-tree-cover #9): their groves.
            self.far_lod
                .draw_trees(list, &self.lod_draw, cam_cube, cull, |list, pipe, records| self.bind_run(list, pipe, records, obuf));
        }
    }

    /// The translucent part of the last `draw`, after everything that may stand behind it.
    pub(super) fn draw_translucent(&self, list: &mut CommandList, camera: &Camera, atmosphere: Option<&super::sky::AtmosphereFrame>) {
        if let Some((.., dry)) = self.buffers {
            // The shader needs a valid descriptor even when the grid stride is zero.
            list.bind(crate::gpu_layout::bind::world::CLOUD_CELLS, atmosphere.and_then(|a| a.density).unwrap_or(dry));
            list.bind(crate::gpu_layout::bind::world::RAIN_DEPTH, atmosphere.and_then(|a| a.rain).unwrap_or(dry));
            list.bind(crate::gpu_layout::bind::world::RAIN_COVER, atmosphere.and_then(|a| a.cover).unwrap_or(dry));
        }
        if let Some((_, origins, ..)) = self.buffers {
            let cam_cube = crate::world::cube_of(camera.pos.floor().as_ivec3());
            self.far_lod
                .draw(list, &self.lod_draw, cam_cube, self.far_cull.as_ref(), true, |list, pipe, records| {
                    self.bind_run(list, pipe, records, origins)
                });
        }
        // Fixed boundary, including on frames with no CPU-side LOD glass.
        crate::diag::probe(list, "late_slab");
        let n = self.runs.len();
        if self.buffers.is_some() && self.translucent < n {
            self.emit(list, self.translucent..n);
        }
        crate::diag::probe(list, "late_surfaces");
        self.emit_far_table(list, true);
    }

    /// chiacraft (far-gpu-table): the far table's buckets (`far_cull.wgsl`), opaque (ground and forest) or
    /// see-through, each a count draw of what the cull wrote, with the CPU's far runs' pipelines.
    fn emit_far_table(&self, list: &mut CommandList, see_through: bool) {
        if !self.far_table_draw || self.buffers.is_none() {
            return;
        }
        let Some((draws, origins, counts)) = self.far_table.out(self.far_table_slot) else { return };
        // Keep the page-major order. Splitting or sorting each page by material
        // changes the workload and can exhaust the timestamp pool.
        if !see_through {
            crate::diag::probe(list, "world_before_table");
        }
        // Both backends retain bindings across pipeline changes. Across these
        // buckets only the pipeline and the page of records can change.
        let mut last = None;
        let mut bind = |list: &mut CommandList, pipe: PipelineId, buf: BufferId| {
            if let Some((previous, records)) = last {
                if previous != pipe {
                    list.pipeline(pipe);
                }
                if records != buf {
                    list.bind(crate::gpu_layout::bind::world::RECORDS, buf);
                }
            } else {
                self.bind_run(list, pipe, buf, origins);
            }
            last = Some((pipe, buf));
        };
        for (kind, layer, page, bucket, base, room) in self.far_table.groups() {
            if (layer == 2) != see_through {
                continue;
            }
            let (pipe, buf) = self.pipe_of(kind, layer, page);
            let equal = self.lod_equal_pipe(kind, layer);
            if kind == 6 && layer == 0
                && let Some(mesh) = self.lod_mesh[usize::from(equal.is_some())]
                && let Some(capacity) = self.far_table.mesh_capacity()
            {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| log::info!("far terrain mesh draw active, 16 quads per group"));
                bind(list, mesh, buf);
                list.push_constants(&[capacity, 0, 0, 0, 0, base, 0, 0]);
                list.push(Cmd::DrawMeshIndirectCount {
                    buffer: draws,
                    offset: u64::from(capacity) * 20 + u64::from(base) * 12,
                    count_buffer: counts,
                    count_offset: u64::from(bucket) * 8,
                    max: room,
                });
                continue;
            }
            let pipe = equal.unwrap_or(pipe);
            bind(list, pipe, buf);
            list.push(Cmd::DrawIndexedIndirectCount {
                buffer: draws,
                offset: base as u64 * 20,
                count_buffer: counts,
                count_offset: bucket as u64 * 8,
                max: self.far_table_max(bucket, room),
            });
        }
        crate::diag::probe(list, if see_through { "table_glass" } else { "table_land" });
    }

    /// The draws a far table bucket issues: all its room, or capped (`far_table_capped`) to what its slot's
    /// cull wrote last time and room. A GPU with draw counts reads the count itself.
    fn far_table_max(&self, bucket: u32, room: u32) -> u32 {
        if !self.far_table_capped {
            return room;
        }
        // Plus every run of the places that became drawable since that count (newly held, unhidden): a burst
        // of them (a horizon set dropped, a ring of tiles settling) outgrew last time's count by up to 1.8k
        // records a frame on the 5090 forced to the cap (fgt capF).
        capped_draws(self.far_table.seen.get(bucket as usize).copied().flatten(), room)
            .saturating_add(self.far_table.growth(bucket))
            .min(room)
    }

    /// Runs `range` of the last `draw`.
    fn emit(&self, list: &mut CommandList, range: std::ops::Range<usize>) {
        let Some((_, obuf, ibuf, _, _, _, _)) = self.buffers else { return };
        // chiacraft (prepass-cost, 12-05): with `core:gpu_probes`, distant terrain's ground runs
        // timed by kind (`WORLD_LOD_PROBES`); what is drawn before the first of them, "world_cubes".
        let probes = crate::settings::gpu_probes();
        let mut at: Option<Option<usize>> = None;
        for &(kind, layer, page, start, count) in &self.runs[range] {
            if probes {
                // chiacraft (far-ground-draw, 12-07): a far run's forest (layer 1) and see-through
                // surfaces (2) timed apart from its ground (`world_lod_forest`, `world_lod_glass`).
                let class = lod_depth_slot(kind).map(|k| if layer == 0 { k } else { 2 + layer.min(2) as usize });
                if at != Some(class) && (class.is_some() || at.flatten().is_some()) {
                    crate::diag::probe(list, at.flatten().map_or("world_cubes", |k| WORLD_LOD_PROBES[k]));
                }
                at = Some(class);
            }
            let (pipe, buf) = self.pipe_of(kind, layer, page);
            if let Some((depth, _)) = self.split_of(kind, layer) {
                self.bind_run(list, depth, buf, obuf);
                list.push(Cmd::DrawIndexedIndirect { buffer: ibuf, offset: start as u64 * 20, count });
            }
            let pipe = self.split_of(kind, layer).map_or(pipe, |s| s.1);
            let pipe = self.equal_pipe(kind, layer).unwrap_or(pipe);
            let pipe = self.lod_equal_pipe(kind, layer).unwrap_or(pipe);
            self.bind_run(list, pipe, buf, obuf);
            list.push(Cmd::DrawIndexedIndirect { buffer: ibuf, offset: start as u64 * 20, count });
        }
        if let Some(Some(k)) = at {
            crate::diag::probe(list, WORLD_LOD_PROBES[k]);
        }
    }

    /// The pipeline and records of a run: kind 0 faces, 1 quads, 3 distant terrain; chiacraft's 4 and
    /// 5 faces and quads fading where the cubes end (`fade_pipes`, the plain ones without them).
    fn pipe_of(&self, kind: u8, layer: u8, page: u32) -> (PipelineId, BufferId) {
        match (kind, self.fade_pipes) {
            (8, _) => (self.water_pipe.unwrap_or(self.quad_pipes[2]), self.quads.buffer(page)),
            (0, _) => (self.face_pipes[layer as usize], self.faces.buffer(page)),
            // upstream Weft's distant forest (1) and see-through surfaces (2).
            (3 | 6 | 7, _) if layer > 0 => (
                self.lod_extra
                    .map_or(self.lod_pipe, |e| e[layer as usize - 1]),
                self.faces.buffer(page),
            ),
            (3, _) => (self.lod_pipe, self.faces.buffer(page)),
            (6, _) => (self.lod_open_pipe.unwrap_or(self.lod_pipe), self.faces.buffer(page)),
            (7, _) => (
                self.lod_end_pipe
                    .or(self.lod_open_pipe)
                    .unwrap_or(self.lod_pipe),
                self.faces.buffer(page),
            ),
            // Upper layers (3) have no fading pipelines: the plain ones.
            // SYNC: upstream's upper face layers (grass sides) don't fade into distant terrain yet.
            (4, Some(f)) if layer < 3 => (f[layer as usize], self.faces.buffer(page)),
            (5, Some(f)) if layer < 3 => (f[3 + layer as usize], self.quads.buffer(page)),
            (4, _) => (self.face_pipes[layer as usize], self.faces.buffer(page)),
            _ => (self.quad_pipes[layer as usize], self.quads.buffer(page)),
        }
    }

    fn bind_run(&self, list: &mut CommandList, pipe: PipelineId, records: BufferId, origins: BufferId) {
        let Some((gbuf, _, _, fbuf, scene, rbuf, dry)) = self.buffers else { return };
        list.push(Cmd::IndexBuffer(self.quad_index));
        list.pipeline(pipe);
        use crate::gpu_layout::bind::world as b;
        list.bind(b::G, gbuf);
        list.bind(b::ORIGINS, origins);
        list.bind(b::RECORDS, records);
        list.bind(b::BIOMES, self.biomes);
        list.bind(b::TEX_INFO, self.tex_info);
        list.bind(b::FRAMES, self.anim);
        list.bind(b::OFFSETS, fbuf);
        list.bind(b::BODY_ROTATIONS, rbuf);
        list.bind(b::DRY_VOLUMES, dry);
        list.bind(b::GLOW_MAP, self.glow);
        list.bind(b::TEX_SHADER, self.tex_shader);
        list.bind(b::SCENE, scene);
        list.bind(b::LOD_MASK, self.lod_mask.0);
        list.bind(b::SOLID, self.solid.buf);
        list.bind(b::MAT_MAP, self.mat);
        if self.rt_compiled
            && let Some(rt) = &self.rt
        {
            use crate::gpu_layout::rt_bind as r;
            list.push(Cmd::BindAccel { binding: r::TLAS, accel: rt.tlas() });
            if let Some((records, table)) = rt.tables() {
                list.bind(r::INSTANCES, table);
                list.bind(r::RECORDS, records);
            }
        }
    }

    fn upload_dry_volumes(
        &mut self,
        gpu: &mut dyn Backend,
        slot: usize,
        camera: DVec3,
        dry: &[(crate::physics::Transform, &[(IVec3, IVec3)])],
    ) -> BufferId {
        use crate::gpu_layout::GpuDryVolume;
        use bytemuck::Zeroable;
        let mut data = vec![GpuDryVolume::zeroed(); 1 + dry.len()];
        data[0].origin[0] = dry.len() as f32;
        for (i, &(place, boxes)) in dry.iter().enumerate() {
            let start = data.len();
            let (mut lo, mut hi) = boxes[0];
            for &(a, b) in boxes {
                lo = lo.min(a);
                hi = hi.max(b);
                data.push(GpuDryVolume {
                    lo: a.as_vec3().extend(0.0).to_array(),
                    hi: b.as_vec3().extend(0.0).to_array(),
                    ..GpuDryVolume::zeroed()
                });
            }
            data[1 + i] = GpuDryVolume {
                origin: (place.origin() - camera)
                    .as_vec3()
                    .extend(start as f32)
                    .to_array(),
                inverse: place.rotation().conjugate().as_quat().to_array(),
                lo: lo.as_vec3().extend(data.len() as f32).to_array(),
                hi: hi.as_vec3().extend(0.0).to_array(),
            };
        }
        let buffer = crate::gpu_layout::frame_buffer(
            gpu,
            &mut self.dry_volumes,
            slot,
            data.len() as u32,
            size_of::<GpuDryVolume>() as u64,
            usage::STORAGE,
            "dry hull volumes",
        );
        let bytes = bytemuck::cast_slice(&data);
        gpu.mapped(buffer)[..bytes.len()].copy_from_slice(bytes);
        buffer
    }
}

/// chiacraft (lod-ab, 11-29): `CubeEntry::bucket`'s bit for a place put lately (`CubeTable::fresh`), not
/// tested against the last frame's depth; `occlusion.wgsl`'s `FRESH`.
const FRESH: u32 = 1 << 30;
/// chiacraft (cube-fade-in, 12-08): with `core:lod_cube_fade_in`, a place put lately (set and cleared with
/// `FRESH`) draws in its bucket's fading twin, whose pipelines dither a cube new to its column in as the
/// far tile's complement (`world.wgsl`'s `cube_fading_in`); a cube not new there draws whole. Only cubes
/// put lately pay for the fade pipelines' lost early depth. `occlusion.wgsl`'s `FADE_IN`.
const FADE_IN: u32 = 1 << 29;
/// chiacraft (lod-ab, 11-29): a bucket's fading twin, `bucket | FADING`: `cull` sends the draws of
/// cubes in the band before where they end (`lod_fade`, `fade_band`) there, drawn with the fade
/// pipelines (`pipe_of` kinds 4 and 5) that dither them into distant terrain; the rest keep early
/// depth. `occlusion.wgsl`'s `FADING`.
const FADING: u32 = 8;
/// How long a place stays fresh (`core:cube_fresh_ms`, 500): past distant terrain's fade
/// (`core:lod_fade_ms`, 250) and a few frames more, so the far tile it replaces has left the depth.
/// 0: never fresh (tested at once, as upstream).
fn fresh_for() -> std::time::Duration {
    std::time::Duration::from_millis(crate::config::by_name("core:cube_fresh_ms").map_or(500, |id| crate::config::get(id).max(0.0) as u64))
}

/// chiacraft (n3-glass, 12-09): `core:trans_fresh` (on; 0 = as before): a world cube's see-through
/// draws skip the last frame's depth test for `core:cube_fresh_ms` after it is put. Read once.
fn trans_fresh() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::try_by_name("core:trans_fresh").is_none_or(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (turn-stutter, 12-06): `core:turn_bound`, whether a frame drawn without the cap (a turn or
/// a jump) issues only what its frustum's cubes could write (`CubeTable::frustum_bound`), live.
fn turn_bound() -> bool {
    crate::config::by_name("core:turn_bound").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// Every cube of the world with something opaque or cutout to draw, kept on the GPU and changed only
/// when meshes do: a compute shader makes each frame's draws from it, so the CPU's cost doesn't grow
/// with how many cubes are in view.
struct CubeTable {
    entries: Vec<crate::gpu_layout::CubeEntry>,
    free: Vec<u32>,
    /// Places changed since the last upload.
    dirty: Vec<u32>,
    /// chiacraft (lod-ab, 11-29): places put lately (`FRESH` set on the GPU's copy), oldest first, with
    /// when. The cull tests cubes against the last frame's depth, and where a cube column has just
    /// taken over from distant terrain that depth is the far tile's, often over the blocks (a coarse
    /// tile's surface is its highest): the new cubes were culled for a frame and the sky showed
    /// through (Ronald's "blue flash"). A fresh place skips that test until `fresh_for` has passed.
    fresh: std::collections::VecDeque<(u32, std::time::Instant)>,
    /// Per place when it was last put (for `fresh`).
    put_at: Vec<std::time::Instant>,
    /// chiacraft (cube-fade-in, 12-08): places with `FADE_IN`, oldest first, with when put: each keeps it
    /// until its column has taken it and finished fading (`hold_fade_in`), so a take that comes late
    /// (a column waits for its whole ground, `core:lod_cube_ground`) still fades it all the way. With
    /// `FRESH`'s 500 ms the fade was cut off part way: a palm's crown went from half faded to whole in
    /// one frame (cfiA2 frame 207's flick).
    fade_in: std::collections::VecDeque<(u32, std::time::Instant)>,
    /// On the GPU, and how many places it has.
    buffer: BufferId,
    capacity: u32,
    /// How many places each bucket (`CubeEntry::bucket`) has.
    per_bucket: Vec<u32>,
    /// Per frame: per bucket how many draws were written and where they start, then the faces.
    buckets: Vec<(BufferId, u32)>,
    views: Vec<(BufferId, u32)>,
    out: Option<TableOut>,
    /// Without `drawIndirectCount` (`Backend::indirect_count`): per bucket how many draws the
    /// culling wrote the last time this frame slot ran, read back before it is reset; `None`
    /// while unknown (a slot's buffer just made). A draw then issues about that many, not all.
    seen: Vec<Option<u32>>,
    /// Per bucket the most `seen` has been lately, falling by 1/64 a frame (about a second to
    /// halve): a count drawn from two frames back was too few after staring into the ground and
    /// looking up, and cubes went missing for a frame or two, the world black behind them (Ronald,
    /// 11-06).
    peak: Vec<u32>,
    /// What capped draws left out (`core:debug_no_draw_count`'s reading).
    cap_miss: CapMiss,
    /// chiacraft (no-draw-count cap, 12-08): per bucket the places put this frame and in the last few
    /// (`grown`, as many as are in flight): a capped group gets room for all their draws, since its last-time
    /// count can't know them (`growth`). Forced to the cap on the 5090 the cubes missed up to 441 records a
    /// frame without it (fgt capF/capC).
    grow_now: Vec<u32>,
    grown: std::collections::VecDeque<Vec<u32>>,
    /// The camera's look and place the last two frames: a big change since the counts were made
    /// draws every record that frame.
    looks: [Option<(Vec3, DVec3)>; 2],
    /// What the last frame issued and the culling had written: (draws issued, all records,
    /// written), for the once-a-second log line.
    issued: (u64, u64, u64, u32),
    logged: Option<std::time::Instant>,
}

/// What `cull` writes: draws and where each one's cube is. One of each serves all frames in flight,
/// they run in order on the GPU.
struct TableOut {
    draws: BufferId,
    origins: BufferId,
    capacity: u32,
}

/// A `CubeTable` place's size on the GPU (48 bytes since it carries its box, chiacraft).
const ENTRY_BYTES: u64 = size_of::<crate::gpu_layout::CubeEntry>() as u64;

/// chiacraft: `OcclusionView::pad[0]` from `core:tight_cull` and `core:hiz_finer` (both on by default).
fn occlusion_flags() -> u32 {
    let on = |name: &str| crate::config::by_name(name).is_none_or(|id| crate::config::get(id) != 0.0);
    let mut f = 0;
    if on("core:tight_cull") {
        f |= crate::gpu_layout::OCCLUSION_TIGHT;
    }
    if on("core:hiz_finer") {
        f |= crate::gpu_layout::OCCLUSION_FINER;
    }
    f
}

/// Direction runs of a cube: as many sides as face a camera outside it, in order.
const DRAWS_PER_FACES: u32 = 3;

/// Where the faces' counter is in the buckets' buffer, in 32-bit words: after the `buckets`
/// buckets' 8 bytes each, at a 256-byte boundary. It is bound on its own, and a storage buffer's
/// offset must be a multiple of the GPU's `minStorageBufferOffsetAlignment` (at most 256): right
/// after the buckets it was only when their count happened to suit (a validation error otherwise).
fn faces_word(buckets: usize) -> usize {
    (buckets * 8).next_multiple_of(256) / 4
}

/// How many draw records `cull` may write for buckets with `per_bucket` places: what `TableOut`
/// holds (at least 1).
fn records_of(per_bucket: &[u32]) -> u32 {
    per_bucket
        .iter()
        .enumerate()
        .map(|(id, &n)| n * if id & 4 == 0 { DRAWS_PER_FACES } else { 1 })
        .sum::<u32>()
        .max(1)
}

/// The draw groups of buckets with `per_bucket` places: (kind, layer, page, bucket, first record,
/// most records), in drawing order. Each one's records are the bucket's share of `records_of`.
fn groups_of(per_bucket: &[u32]) -> Vec<(u8, u8, u32, u32, u32, u32)> {
    let mut base = 0;
    let mut out = Vec::new();
    for (id, &n) in per_bucket.iter().enumerate() {
        let id = id as u32;
        // chiacraft (lod-ab, 11-29): `page * 16 + fading * 8 + kind * 4 + layer`; a fading bucket's
        // runs are kinds 4 and 5 (`pipe_of`: the fade pipelines).
        let (page, kind, layer) = (id / 16, ((id >> 2 & 1) + (id >> 3 & 1) * 4) as u8, (id & 3) as u8);
        // Faces by the id's kind bit, as `records_of`, the bases in `cull` and the shader's
        // `put_draw` go: a fading faces bucket (kind 4) holds up to `DRAWS_PER_FACES` per place too.
        // Going by `kind == 0` cut its share short and shifted every later group onto another
        // bucket's records (11-30: cubes from the wrong page floating in the sky on a sprint back).
        let max = n * if id & 4 == 0 { DRAWS_PER_FACES } else { 1 };
        if n > 0 {
            out.push((kind, layer, page, id, base, max));
        }
        base += max;
    }
    out.sort_by_key(|g| (g.1, g.0, g.2));
    out
}

/// Whether a GPU without `drawIndirectCount` draws about as many records as the culling wrote
/// last time (`capped_draws`), not all of them: on by default, off with `--no-indirect-cap`
/// (`WEFT_NO_INDIRECT_CAP`), to compare.
fn cap_draws() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("WEFT_NO_INDIRECT_CAP").is_none())
}

/// How many of a group's `max` records to draw when the GPU can't read the count: what the
/// culling wrote the last time this frame slot ran, `seen`, with room for half again as many and
/// up to 256 more (turning, or coming nearer to more), all while it isn't known. A record past the
/// count is zeroed and draws nothing, so drawing more is only slower; drawing fewer would leave
/// cubes out for a frame, so the room is generous. A small group's room is a sixteenth of it and 32
/// (chiacraft, 12-04: a phone's many small groups each kept 256 empty draws).
/// chiacraft (no-draw-count proof, 12-08): `core:debug_no_draw_count` (debug, off), live.
fn debug_no_draw_count() -> bool {
    crate::config::try_by_name("core:debug_no_draw_count").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (no-draw-count proof, 12-08): what capped draws (`capped_draws`) left out. Each frame slot keeps
/// what its groups issued when capped (`note`); when the slot comes round again its culling's counts are read
/// back (`check`) and every record written past what was issued is one not drawn: a hole for that frame.
/// Logged once a second while any frame was capped (`--log frame=debug`).
#[derive(Default)]
pub(crate) struct CapMiss {
    issued: Vec<Option<Vec<u32>>>,
    capped: u64,
    missed_frames: u64,
    missed: u64,
    worst: u64,
    logged: Option<std::time::Instant>,
}

impl CapMiss {
    /// This frame slot's draws per group (`u32::MAX`: not capped), or `None` when not capped.
    pub(crate) fn note(&mut self, slot: usize, issued: Option<Vec<u32>>) {
        if self.issued.len() <= slot {
            self.issued.resize_with(slot + 1, || None);
        }
        self.issued[slot] = issued;
    }

    /// What `slot`'s culling wrote per group the frame it was noted (`None`: not read back).
    pub(crate) fn check(&mut self, slot: usize, written: Option<impl Iterator<Item = u32>>) {
        let Some(issued) = self.issued.get_mut(slot).and_then(Option::take) else { return };
        let Some(written) = written else { return };
        self.capped += 1;
        let missed: u64 = written
            .enumerate()
            .map(|(id, w)| w.saturating_sub(issued.get(id).copied().unwrap_or(u32::MAX)) as u64)
            .sum();
        if missed > 0 {
            self.missed_frames += 1;
            self.missed += missed;
            self.worst = self.worst.max(missed);
        }
    }

    pub(crate) fn log(&mut self, what: &str) {
        let now = std::time::Instant::now();
        let since = *self.logged.get_or_insert(now);
        if self.capped == 0 || now - since < std::time::Duration::from_secs(1) {
            return;
        }
        log::debug!(
            target: "frame",
            "capped draws missed ({what}): {} records in {} of {} capped frames (worst {} in a frame)",
            self.missed, self.missed_frames, self.capped, self.worst
        );
        (self.capped, self.missed_frames, self.missed, self.worst) = (0, 0, 0, 0);
        self.logged = Some(now);
    }
}

fn capped_draws(seen: Option<u32>, max: u32) -> u32 {
    let room = (32 + max / 16).min(256);
    seen.map_or(max, |n| n.saturating_add(n / 2).saturating_add(room).min(max))
}

impl CubeTable {
    fn new(gpu: &mut dyn Backend) -> CubeTable {
        CubeTable {
            entries: Vec::new(),
            free: Vec::new(),
            dirty: Vec::new(),
            fresh: Default::default(),
            put_at: Vec::new(),
            buffer: gpu.create_buffer(ENTRY_BYTES * 1024, usage::STORAGE, "cube table"),
            fade_in: std::collections::VecDeque::new(),
            capacity: 1024,
            per_bucket: Vec::new(),
            buckets: Vec::new(),
            views: Vec::new(),
            out: None,
            seen: Vec::new(),
            peak: Vec::new(),
            cap_miss: CapMiss::default(),
            grow_now: Vec::new(),
            grown: std::collections::VecDeque::new(),
            looks: [None; 2],
            issued: (0, 0, 0, 0),
            logged: None,
        }
    }

    fn put(&mut self, cube: IVec3, bucket: u32, start: u32, counts: [u32; 3], b: &super::mesher::Bounds) -> u32 {
        let (lo, hi) = (crate::gpu_layout::pack_corner(&b[..3]), crate::gpu_layout::pack_corner(&b[3..]));
        let fresh = !fresh_for().is_zero();
        let e = crate::gpu_layout::CubeEntry {
            cube: cube.to_array(),
            bucket: if fresh { bucket | FRESH | if super::lod::cube_fade_in() { FADE_IN } else { 0 } } else { bucket },
            start,
            counts,
            lo,
            hi,
            pad: [0; 2],
        };
        let slot = self.free.pop().unwrap_or_else(|| {
            self.entries.push(e);
            self.entries.len() as u32 - 1
        });
        self.entries[slot as usize] = e;
        self.dirty.push(slot);
        let now = std::time::Instant::now();
        if self.put_at.len() <= slot as usize {
            self.put_at.resize(slot as usize + 1, now);
        }
        self.put_at[slot as usize] = now;
        if fresh {
            self.fresh.push_back((slot, now));
            if e.bucket & FADE_IN != 0 {
                self.fade_in.push_back((slot, now));
            }
        }
        // Its fading twin (`FADING`) gets room for it too: any cube may stand in the band.
        if self.per_bucket.len() <= (bucket | FADING) as usize {
            self.per_bucket.resize((bucket | FADING) as usize + 1, 0);
        }
        self.per_bucket[bucket as usize] += 1;
        self.per_bucket[(bucket | FADING) as usize] += 1;
        if self.grow_now.len() < self.per_bucket.len() {
            self.grow_now.resize(self.per_bucket.len(), 0);
        }
        self.grow_now[bucket as usize] += 1;
        self.grow_now[(bucket | FADING) as usize] += 1;
        slot
    }

    /// The most draws group `id` can have gained since its slot's count was written: each place put in
    /// its bucket over the frames in flight, as many draws as a place may write there (`groups_of`).
    fn growth(&self, id: u32) -> u32 {
        let places: u32 = self
            .grown
            .iter()
            .map(|g| g.get(id as usize).copied().unwrap_or(0))
            .sum();
        places.saturating_mul(if id & 4 == 0 { DRAWS_PER_FACES } else { 1 })
    }

    /// A mesh's opaque, cutout and upper layers (all but what is translucent): their places.
    fn add(
        &mut self,
        cube: IVec3,
        faces: Option<Alloc>,
        face_counts: &[[u32; 6]; 4],
        quads: Option<Alloc>,
        quad_counts: &[u32; 4],
        bounds: &[super::mesher::Bounds; 4],
    ) -> [u32; 6] {
        let mut slots = [u32::MAX; 6];
        let mut slot = 0;
        if let Some(a) = faces {
            let mut start = a.offset;
            for layer in 0..4 {
                let c = face_counts[layer];
                let total: u32 = c.iter().sum();
                if total > 0 && layer != 2 {
                    let counts = [c[0] | c[1] << 16, c[2] | c[3] << 16, c[4] | c[5] << 16];
                    slots[slot] = self.put(cube, a.page * 16 + layer as u32, start, counts, &bounds[layer]);
                    slot += 1;
                }
                start += total;
            }
        }
        if let Some(a) = quads {
            let mut start = a.offset;
            for layer in 0..4 {
                let n = quad_counts[layer];
                if n > 0 && layer != 2 {
                    slots[slot] = self.put(cube, a.page * 16 + 4 + layer as u32, start, [n, 0, 0], &bounds[layer]);
                    slot += 1;
                }
                start += n;
            }
        }
        slots
    }

    fn remove(&mut self, slots: [u32; 6]) {
        for slot in slots.into_iter().filter(|s| *s != u32::MAX) {
            let e = &mut self.entries[slot as usize];
            self.per_bucket[(e.bucket & !(FRESH | FADE_IN)) as usize] -= 1;
            self.per_bucket[(e.bucket & !(FRESH | FADE_IN) | FADING) as usize] -= 1;
            e.bucket = u32::MAX;
            self.free.push(slot);
            self.dirty.push(slot);
        }
    }

    /// chiacraft (cube-fade-in, 12-08): clears `FADE_IN` from places whose column has taken them and
    /// finished fading in (by the copy of the far mask, `mask`), or that are out of the mask's window
    /// or older than `FADE_IN_MAX`; the rest keep drawing with the fade pipelines.
    fn hold_fade_in(&mut self, mask: &(Vec<u32>, (IVec2, i32))) {
        const FADE_IN_MAX: std::time::Duration = std::time::Duration::from_secs(4);
        if self.fade_in.is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        let (entries, put_at, dirty) = (&mut self.entries, &self.put_at, &mut self.dirty);
        self.fade_in.retain(|&(slot, at)| {
            let e = &mut entries[slot as usize];
            if e.bucket == u32::MAX || e.bucket & FADE_IN == 0 || put_at[slot as usize] != at {
                return false;
            }
            let done = now.duration_since(at) >= FADE_IN_MAX
                || match super::lod::cube_fade_state(&mask.0, mask.1.0, mask.1.1, IVec3::from_array(e.cube)) {
                    // Taken, and its column's fade over (or it is not one of the cubes the fade is for).
                    Some((set, byte, new)) => set && (byte == 255 || !new),
                    None => now.duration_since(at) >= std::time::Duration::from_millis(500),
                };
            if done {
                e.bucket &= !FADE_IN;
                dirty.push(slot);
            }
            !done
        });
    }

    /// Brings the GPU's copy up to date, in runs of neighbours.
    fn upload(&mut self, gpu: &mut dyn Backend) {
        // Fresh places grown old: tested again. A place freed or put again since is left as it is
        // (a newer put has its own record; a free place is EMPTY).
        let (now, fresh_for) = (std::time::Instant::now(), fresh_for());
        while let Some(&(slot, at)) = self.fresh.front() {
            if now.duration_since(at) < fresh_for {
                break;
            }
            self.fresh.pop_front();
            let e = &mut self.entries[slot as usize];
            if e.bucket != u32::MAX && e.bucket & FRESH != 0 && self.put_at[slot as usize] == at {
                e.bucket &= !FRESH;
                self.dirty.push(slot);
            }
        }
        let n = self.entries.len() as u32;
        if n > self.capacity {
            gpu.destroy_buffer(self.buffer);
            self.capacity = n.next_power_of_two();
            self.buffer = gpu.create_buffer(self.capacity as u64 * ENTRY_BYTES, usage::STORAGE, "cube table");
            gpu.write_buffer(self.buffer, 0, bytemuck::cast_slice(&self.entries));
            self.dirty.clear();
            return;
        }
        self.dirty.sort_unstable();
        self.dirty.dedup();
        let mut i = 0;
        while i < self.dirty.len() {
            let first = self.dirty[i];
            let mut end = i + 1;
            while end < self.dirty.len() && self.dirty[end] == first + (end - i) as u32 {
                end += 1;
            }
            let run = &self.entries[first as usize..first as usize + (end - i)];
            gpu.write_buffer(self.buffer, first as u64 * ENTRY_BYTES, bytemuck::cast_slice(run));
            i = end;
        }
        self.dirty.clear();
    }

    /// What this frame slot's last use drew, for showing: draws and faces.
    fn drawn_last(&mut self, gpu: &mut dyn Backend, slot: usize) -> (u32, u64) {
        let Some(&(b, _)) = self.buckets.get(slot) else { return (0, 0) };
        let words: &[u32] = bytemuck::cast_slice(gpu.mapped(b));
        let n = self.per_bucket.len().min(words.len() / 2);
        // The GPU's counts, read back: a frame's worth may be stale or half written.
        let draws = words[..n * 2]
            .chunks_exact(2)
            .fold(0u32, |sum, c| sum.saturating_add(c[0]));
        (
            draws,
            words
                .get(faces_word(self.per_bucket.len()))
                .copied()
                .unwrap_or(0) as u64,
        )
    }

    /// Makes this frame's draws. Before the world's pass.
    fn cull(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        slot: usize,
        pipe: PipelineId,
        view: BufferId,
        depths: Option<BufferId>,
    ) {
        self.upload(gpu);
        self.grown.push_back(std::mem::take(&mut self.grow_now));
        while self.grown.len() > gpu.frames_in_flight() + 1 {
            self.grown.pop_front();
        }
        let needed = records_of(&self.per_bucket);
        if self.out.as_ref().is_none_or(|o| o.capacity < needed) {
            if let Some(o) = self.out.take() {
                gpu.destroy_buffer(o.draws);
                gpu.destroy_buffer(o.origins);
            }
            let capacity = needed.next_power_of_two().max(4096);
            self.out = Some(TableOut {
                draws: gpu.create_buffer(capacity as u64 * 20, usage::INDIRECT | usage::STORAGE, "table draws"),
                origins: gpu.create_buffer(capacity as u64 * 16, usage::STORAGE, "table origins"),
                capacity,
            });
        }
        let Some(o) = &self.out else { return };
        let before = self.buckets.get(slot).map(|b| b.0);
        let buckets = crate::gpu_layout::frame_buffer(
            gpu,
            &mut self.buckets,
            slot,
            faces_word(self.per_bucket.len()) as u32 / 2 + 1,
            8,
            usage::STORAGE | usage::INDIRECT,
            "table buckets",
        );
        {
            let words: &mut [u32] = bytemuck::cast_slice_mut(gpu.mapped(buckets));
            // What this slot's culling wrote last time (its frame is done on the GPU by now): a
            // buffer made just now holds nothing yet.
            let same = before == Some(buckets);
            self.seen.resize(self.per_bucket.len(), None);
            self.peak.resize(self.per_bucket.len(), 0);
            self.cap_miss
                .check(slot, same.then(|| (0..self.per_bucket.len()).map(|id| words[id * 2])));
            for (id, (seen, peak)) in self.seen.iter_mut().zip(self.peak.iter_mut()).enumerate() {
                *seen = same.then(|| words[id * 2]);
                *peak = (*peak - *peak / 64).max(seen.unwrap_or(0));
            }
            let mut base = 0;
            for (id, &n) in self.per_bucket.iter().enumerate() {
                words[id * 2] = 0;
                words[id * 2 + 1] = base;
                base += n * if id & 4 == 0 { DRAWS_PER_FACES } else { 1 };
            }
            words[faces_word(self.per_bucket.len())] = 0;
        }
        use crate::gpu_layout::bind::occlusion as b;
        if !INDIRECT_COUNT {
            // Its draws then draw every record (`Backend::indirect_count`): the ones the culling
            // doesn't write this frame have to draw nothing, so all start zeroed. After the last
            // frame's draws read them.
            list.push(Cmd::Barrier);
            list.push(Cmd::FillBuffer { buffer: o.draws, offset: 0, size: o.capacity as u64 * 20, value: 0 });
        }
        list.push(Cmd::Barrier);
        list.pipeline(pipe);
        list.bind(b::VIEW, view);
        list.bind(b::TABLE, self.buffer);
        list.bind(b::BUCKETS, buckets);
        list.bind(b::OUT_DRAWS, o.draws);
        list.bind(b::OUT_ORIGINS, o.origins);
        // The faces' counter is the one after the last bucket.
        list.bind_range(b::FACES_DRAWN, buckets, faces_word(self.per_bucket.len()) as u64 * 4, 8);
        // Its use is decided in the shader, but all a shader mentions has to be bound: by one it
        // writes anyway, as a buffer read in one binding can't be written in another.
        list.bind(b::DEPTHS, depths.unwrap_or(buckets));
        let count = self.entries.len() as u32;
        list.push_constants(&crate::gpu_layout::OcclusionArgs { size: [0; 2], src: 0, dst: 0, count, pad: 0 });
        list.push(Cmd::Dispatch { x: count.div_ceil(256), y: 1, z: 1 });
        list.push(Cmd::Barrier);
    }

    /// chiacraft (turn-stutter, 12-06): per bucket the most records `cull` can write this frame: each
    /// place whose whole cube is in the frustum (`planes`, relative to the camera as `cull`'s) counts as
    /// many runs as it has sides with faces that face the camera (at most `DRAWS_PER_FACES`), quads one,
    /// in its bucket and its fading twin. The whole cube holds the tight box `cull` tests and sees at
    /// least its sides, so this is never under what the GPU writes.
    fn frustum_bound(&self, planes: &[Vec4; 4], cam_cube: IVec3, cam_frac: Vec3) -> Vec<u32> {
        // chiacraft (lod-flight, 12-07, review #8): its own part of a slow frame's update (every fast-flight
        // frame on a GPU without drawIndirectCount counts as turned).
        let _p = crate::diag::part("frustum bound");
        let mut out = vec![0u32; self.per_bucket.len()];
        for e in &self.entries {
            if e.bucket == u32::MAX {
                continue;
            }
            let bucket = (e.bucket & !(FRESH | FADE_IN)) as usize;
            let lo = (IVec3::from_array(e.cube) - cam_cube).as_vec3() * 16.0 - cam_frac;
            let hi = lo + Vec3::splat(16.0);
            let center = ((lo + hi) * 0.5).extend(1.0);
            if planes.iter().any(|p| p.dot(center) <= -13.86) {
                continue;
            }
            let n = if bucket & 4 != 0 {
                1
            } else {
                let seen = [lo.x < 0.0, lo.y < 0.0, lo.z < 0.0, hi.x > 0.0, hi.y > 0.0, hi.z > 0.0];
                let sides = (0..6)
                    .filter(|&r| seen[r] && (e.counts[r / 2] >> ((r % 2) * 16)) & 0xffff != 0)
                    .count() as u32;
                sides.min(DRAWS_PER_FACES)
            };
            for b in [bucket, bucket | FADING as usize] {
                if let Some(o) = out.get_mut(b) {
                    *o += n;
                }
            }
        }
        out
    }

    /// The buckets with anything in them, in drawing order, opaque before cutout before upper
    /// layers: kind, layer, page, bucket, where its draws start and how many it may have.
    fn groups(&self) -> Vec<(u8, u8, u32, u32, u32, u32)> {
        groups_of(&self.per_bucket)
    }

    /// Adds a frame's indirect draws, and once a second (`--log frame=debug`) says how many
    /// records the terrain's draws issued, of all there are and of what the culling wrote.
    fn log_draws(&mut self, count: bool, capped: bool, (issued, all): (u64, u64)) {
        let written: u64 = self.seen.iter().map(|s| s.unwrap_or(0) as u64).sum();
        let t = &mut self.issued;
        (t.0, t.1, t.2, t.3) = (t.0 + issued, t.1 + all, t.2 + written, t.3 + 1);
        let now = std::time::Instant::now();
        let since = *self.logged.get_or_insert(now);
        if now - since < std::time::Duration::from_secs(1) {
            return;
        }
        let (i, a, w, n) = std::mem::take(&mut self.issued);
        let n = n.max(1) as u64;
        let how = if count {
            "count from the GPU"
        } else if capped {
            "capped at last time's"
        } else {
            "every record"
        };
        log::debug!(target: "frame", "terrain draws: {} records issued a frame of {}, {} written ({how})", i / n, a / n, w / n);
        self.logged = Some(now);
    }

    fn destroy(&mut self, gpu: &mut dyn Backend) {
        gpu.destroy_buffer(self.buffer);
        for (b, _) in self.buckets.drain(..).chain(self.views.drain(..)) {
            gpu.destroy_buffer(b);
        }
        if let Some(o) = self.out.take() {
            gpu.destroy_buffer(o.draws);
            gpu.destroy_buffer(o.origins);
        }
    }
}

/// How far the camera may go in a frame for what the last one saw to still say anything.
/// chiacraft (lod-flight, 12-07, review #8): `core:occlusion_move` (32; upstream 8). The test grows each
/// box by the move (`OcclusionView::moved`), so a longer move only tests more loosely. At 8, 20x flight
/// (218-432 blocks/s) at 30-40 fps passed it every frame: occlusion off, everything in view drawn, the
/// frame slower and the next move longer.
fn occlusion_move() -> f64 {
    crate::config::try_by_name("core:occlusion_move").map_or(32.0, crate::config::get)
}

/// Occlusion culling on the GPU, by the depth of the frame before: the cubes it shows to be behind
/// something get no draw. A cube wrongly left out is back the frame after, since it then isn't in
/// that depth and nothing there hides it any longer.
pub struct Occlusion {
    /// The setting.
    pub on: bool,
    pipes: Option<[PipelineId; 3]>,
    /// chiacraft (no-bindless-phones): the side of `pipes[0]`'s tile: 32 (`down`), or 16
    /// (`down16`) on GPUs whose workgroups stop under 1024 invocations.
    side: u32,
    /// chiacraft (lod-ab N4): `feedback`'s pipeline, apart: without it only the feedback is missing.
    feedback_pipe: Option<PipelineId>,
    /// chiacraft (lod-ab N4): per frame in flight a read-back copy of a small pyramid level, its size,
    /// and the camera it was drawn from (`view_proj`, place); the next index to use.
    feedback: Vec<Option<(BufferId, [u32; 2], Mat4, DVec3)>>,
    feedback_next: usize,
    /// chiacraft (lod-ab, testkit): the in-flight measure's copy pipeline and read-back ring, as
    /// `feedback`'s (`read_flight`).
    flight_pipe: Option<PipelineId>,
    flight: Vec<Option<(BufferId, [u32; 2], Mat4, DVec3)>>,
    flight_next: usize,
    /// chiacraft (far-gpu-table): `far_cull.wgsl`'s pipeline for the far table (`FarTable::cull`); None
    /// (logged) if it fails, and the far loop draws every tile itself.
    far_pipe: Option<PipelineId>,
    /// Depth and its smaller copies; its size; how many levels.
    depths: Option<(BufferId, [u32; 2], u32)>,
    /// This frame's camera, and the last one's if `depths` has its depth.
    now: Option<(Mat4, DVec3)>,
    last: Option<(Mat4, DVec3)>,
    /// The whole depth for upstream's atmosphere (`capture_buffer`), and its size.
    atmosphere_depth: Option<(BufferId, [u32; 2])>,
    /// chiacraft: `depths` and `atmosphere_depth` replaced at a new size, destroyed `RETIRE_FRAMES`
    /// frames on (`release_retired`): this frame's list already bound the old `depths` (`test`, the
    /// table's `cull`), and destroyed at once its id was freed under a recorded pipeline (stale render
    /// handle "depth levels", RTX parity d105a, 11-28; before the handle guard its slot went to the
    /// new buffer at once and the old binding read that by luck).
    retired: Vec<(BufferId, u8)>,
}

/// chiacraft (lod-ab N4): the widest pyramid level read back for distant terrain (Call of Duty's
/// feedback buffer is 240 x 136).
const FEEDBACK_WIDTH: u32 = 256;

/// chiacraft (entity-cull, 12-06): the last pyramid level `read_feedback` read back, kept for
/// entities (`entity_render`): a reverse-Z depth per texel, the farthest under it (0 for sky), and
/// the camera that frame was drawn from (its camera-relative `view_proj`, its place).
pub mod hiz_cpu {
    use glam::{DVec3, Mat4, Vec3};
    use std::sync::{Arc, Mutex};

    pub struct Level {
        pub texels: Vec<f32>,
        pub size: [u32; 2],
        pub view_proj: Mat4,
        pub pos: DVec3,
    }

    static LAST: Mutex<Option<Arc<Level>>> = Mutex::new(None);

    pub fn set(level: Option<Level>) {
        *LAST.lock().unwrap() = level.map(Arc::new);
    }

    pub fn get() -> Option<Arc<Level>> {
        LAST.lock().unwrap().clone()
    }

    /// Texels a box may cover before the test gives up (it is near and large, so seldom hidden).
    const MOST_TEXELS: u32 = 2048;

    impl Level {
        /// Whether the box from `min` to `max` lies behind what every texel under it showed. False
        /// (seen) when it reaches off that frame's screen or behind its camera.
        pub fn hides(&self, min: DVec3, max: DVec3) -> bool {
            let (mut lo, mut hi, mut nearest) = (glam::Vec2::splat(f32::MAX), glam::Vec2::splat(f32::MIN), 0.0f32);
            for i in 0..8 {
                let corner = DVec3::new(
                    if i & 1 == 0 { min.x } else { max.x },
                    if i & 2 == 0 { min.y } else { max.y },
                    if i & 4 == 0 { min.z } else { max.z },
                );
                let clip = self.view_proj * (corner - self.pos).as_vec3().extend(1.0);
                if clip.w <= 1e-4 {
                    return false;
                }
                let ndc: Vec3 = clip.truncate() / clip.w;
                lo = lo.min(ndc.truncate());
                hi = hi.max(ndc.truncate());
                nearest = nearest.max(ndc.z);
            }
            if lo.x < -1.0 || lo.y < -1.0 || hi.x > 1.0 || hi.y > 1.0 {
                return false;
            }
            let [w, h] = self.size;
            let tx = |v: f32| (((v + 1.0) * 0.5 * w as f32) as u32).min(w - 1);
            let ty = |v: f32| (((1.0 - v) * 0.5 * h as f32) as u32).min(h - 1);
            let (x0, x1, y0, y1) = (tx(lo.x), tx(hi.x), ty(hi.y), ty(lo.y));
            if (x1 - x0 + 1) * (y1 - y0 + 1) > MOST_TEXELS {
                return false;
            }
            (y0..=y1).all(|y| (x0..=x1).all(|x| self.texels[(y * w + x) as usize] > nearest))
        }
    }
}

/// Frames a replaced occlusion buffer lives on (`Occlusion::retired`): past the frame whose list
/// bound it.
const RETIRE_FRAMES: u8 = 3;

impl Occlusion {
    /// Without its shader nothing opaque would get drawn, so it is a reason not to start.
    fn new(gpu: &mut dyn Backend, assets: &crate::assets::Assets) -> Result<Occlusion, String> {
        let (pipes, side) = Self::pipes(gpu, assets)?;
        Ok(Occlusion {
            on: true,
            pipes: Some(pipes),
            side,
            feedback_pipe: Self::feedback_pipe(gpu, assets),
            feedback: Vec::new(),
            feedback_next: 0,
            flight_pipe: Self::named_pipe(gpu, assets, "flight_copy"),
            flight: Vec::new(),
            flight_next: 0,
            far_pipe: Self::far_pipe(gpu, assets),
            depths: None,
            now: None,
            last: None,
            atmosphere_depth: None,
            retired: Vec::new(),
        })
    }

    fn feedback_pipe(gpu: &mut dyn Backend, assets: &crate::assets::Assets) -> Option<PipelineId> {
        let s = crate::packs::engine_shader(assets, "occlusion.wgsl", &crate::gpu_layout::occlusion_prelude()).ok()?;
        gpu.create_compute(&ComputeDesc { label: "lod feedback", shader: &s, entry: "feedback" })
            .map_err(|e| log::error!("lod feedback shader: {}", e.0))
            .ok()
    }

    fn pipes(gpu: &mut dyn Backend, assets: &crate::assets::Assets) -> Result<([PipelineId; 3], u32), String> {
        // Not a shader packs may replace: it decides what is drawn, not how it looks.
        let s = crate::packs::engine_shader(assets, "occlusion.wgsl", &crate::gpu_layout::occlusion_prelude());
        s.map_err(|e| e.0).and_then(|s| {
            let mut pipe = |entry| {
                gpu.create_compute(&ComputeDesc { label: "occlusion", shader: &s, entry })
                    .map_err(|e| e.0)
            };
            // chiacraft (no-bindless-phones): `down`'s 1024 invocations are over some phones'
            // limit (the backend refuses it there): the 16 x 16 tile then.
            let (down, side) = match pipe("down") {
                Ok(p) => (p, 32),
                Err(e) => {
                    log::info!("occlusion: {e}; 16 x 16 tiles");
                    (pipe("down16")?, 16)
                }
            };
            Ok(([down, pipe("test")?, pipe("cull")?], side))
        })
    }

    /// chiacraft (lod-ab, testkit): one more entry of `occlusion.wgsl`, None (logged) if it fails.
    fn named_pipe(gpu: &mut dyn Backend, assets: &crate::assets::Assets, entry: &'static str) -> Option<PipelineId> {
        let s = crate::packs::engine_shader(assets, "occlusion.wgsl", &crate::gpu_layout::occlusion_prelude()).ok()?;
        gpu.create_compute(&ComputeDesc { label: entry, shader: &s, entry })
            .map_err(|e| log::error!("occlusion {entry}: {}", e.0))
            .ok()
    }

    /// chiacraft (far-gpu-table): `far_cull.wgsl`'s `far_cull`, None (logged) if it fails.
    fn far_pipe(gpu: &mut dyn Backend, assets: &crate::assets::Assets) -> Option<PipelineId> {
        let s = crate::packs::engine_shader(assets, "far_cull.wgsl", &crate::gpu_layout::far_cull_prelude())
            .map_err(|e| log::error!("far cull shader: {}", e.0))
            .ok()?;
        gpu.create_compute(&ComputeDesc { label: "far cull", shader: &s, entry: "far_cull" })
            .map_err(|e| log::error!("far cull shader: {}", e.0))
            .ok()
    }

    fn reload(&mut self, gpu: &mut dyn Backend, assets: &crate::assets::Assets) {
        for p in std::mem::replace(&mut self.flight_pipe, Self::named_pipe(gpu, assets, "flight_copy")) {
            gpu.destroy_pipeline(p);
        }
        for p in std::mem::replace(&mut self.far_pipe, Self::far_pipe(gpu, assets)) {
            gpu.destroy_pipeline(p);
        }
        match Self::pipes(gpu, assets) {
            Ok((new, side)) => {
                self.side = side;
                for p in self.pipes.replace(new).into_iter().flatten() {
                    gpu.destroy_pipeline(p);
                }
            }
            Err(e) => log::error!("occlusion shader: {e}"),
        }
        for p in std::mem::replace(&mut self.feedback_pipe, Self::feedback_pipe(gpu, assets)) {
            gpu.destroy_pipeline(p);
        }
    }

    fn destroy(&mut self, gpu: &mut dyn Backend) {
        for p in self
            .pipes
            .take()
            .into_iter()
            .flatten()
            .chain(self.feedback_pipe.take())
        {
            gpu.destroy_pipeline(p);
        }
        if let Some((b, ..)) = self.depths.take() {
            gpu.destroy_buffer(b);
        }
        for p in self
            .flight_pipe
            .take()
            .into_iter()
            .chain(self.far_pipe.take())
        {
            gpu.destroy_pipeline(p);
        }
        for (b, ..) in self.flight.drain(..).flatten() {
            gpu.destroy_buffer(b);
        }
        if let Some((b, _)) = self.atmosphere_depth.take() {
            gpu.destroy_buffer(b);
        }
        for (b, ..) in self.feedback.drain(..).flatten() {
            gpu.destroy_buffer(b);
        }
        for (b, _) in self.retired.drain(..) {
            gpu.destroy_buffer(b);
        }
    }

    /// Destroys the buffers replaced `RETIRE_FRAMES` frames ago (once a frame, `take_depth`).
    fn release_retired(&mut self, gpu: &mut dyn Backend) {
        self.retired.retain_mut(|(b, left)| {
            *left = left.saturating_sub(1);
            if *left == 0 {
                gpu.destroy_buffer(*b);
            }
            *left > 0
        });
    }

    /// What this frame may go by: the last frame's camera, unless it went too far since.
    fn next_frame(&mut self, view_proj: Mat4, pos: DVec3) -> Option<(Mat4, DVec3)> {
        self.now = Some((view_proj, pos));
        self.last
            .filter(|l| self.on && (l.1 - pos).length() < occlusion_move())
    }

    /// The size of the depth kept and how many levels it has.
    fn depth_size(&self) -> ([u32; 2], u32) {
        self.depths.map_or(([1; 2], 1), |d| (d.1, d.2))
    }

    fn depths(&self) -> Option<BufferId> {
        self.depths.map(|d| d.0)
    }

    /// Whether the atmosphere may read pyramid levels after the depth's copy. Not with
    /// chiacraft's pyramid, which lies apart from that copy and starts a level under it.
    /// SYNC: upstream's atmosphere could read our pyramid's levels with their own offsets.
    pub fn has_pyramid(&self) -> bool {
        false
    }

    fn cull_pipe(&self) -> Option<PipelineId> {
        self.pipes.map(|p| p[2])
    }

    /// chiacraft (far-gpu-table): the far table's cull, with its Hi-Z (`depths`, as `cull_pipe`).
    fn far_cull_pipe(&self) -> Option<PipelineId> {
        self.far_pipe
    }

    /// Takes what the last frame shows to be hidden out of the draws the CPU made.
    fn test(&self, list: &mut CommandList, view: BufferId, origins: BufferId, draws: BufferId, count: u32) {
        let (Some([_, pipe, ..]), Some((depths, ..))) = (self.pipes, self.depths) else { return };
        use crate::gpu_layout::bind::occlusion as b;
        list.push(Cmd::Barrier);
        list.pipeline(pipe);
        list.bind(b::VIEW, view);
        list.bind(b::DEPTHS, depths);
        list.bind(b::ORIGINS, origins);
        list.bind(b::DRAWS, draws);
        list.push_constants(&crate::gpu_layout::OcclusionArgs { size: [0; 2], src: 0, dst: 0, count, pad: 0 });
        list.push(Cmd::Dispatch { x: count.div_ceil(256), y: 1, z: 1 });
        list.push(Cmd::Barrier);
    }

    /// The copy of the world's depth upstream's atmosphere reads (`take_depth` with `atmosphere`):
    /// its first level only, as chiacraft's pyramid keeps the levels under the depth apart
    /// (`has_pyramid` is false for it).
    pub fn capture_buffer(&mut self, gpu: &mut dyn Backend, size: [u32; 2]) -> BufferId {
        if let Some((buffer, _)) = self.atmosphere_depth.filter(|d| d.1 == size) {
            return buffer;
        }
        if let Some((old, _)) = self.atmosphere_depth.take() {
            self.retired.push((old, RETIRE_FRAMES));
        }
        let buffer = gpu.create_buffer((size[0] as u64 * size[1] as u64).max(1) * 4, usage::STORAGE, "atmosphere depth");
        self.atmosphere_depth = Some((buffer, size));
        buffer
    }

    /// chiacraft (lod-ab, testkit, 11-29): while `core:flight_measure` is set, reads back what the
    /// frame that last used this slot showed (the pyramid's first level no wider than 256, each texel
    /// the farthest depth under it) as places seen and sky below the horizon (`lod::flight`), and copies
    /// this frame's for a later one. Below the horizon means 5 degrees under it: from 200 up the far
    /// tiles' end (4096 at lod 256) lies 3 degrees under, and is no hole.
    fn read_flight(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, depths: BufferId, size: [u32; 2]) {
        let Some(pipe) = self.flight_pipe else { return };
        if crate::client::lod::flight::leg() == 0 {
            for (b, ..) in self.flight.drain(..).flatten() {
                self.retired.push((b, RETIRE_FRAMES));
            }
            return;
        }
        let frames = gpu.frames_in_flight().max(1);
        if self.flight.len() != frames {
            for (b, ..) in self.flight.drain(..).flatten() {
                self.retired.push((b, RETIRE_FRAMES));
            }
            self.flight.resize(frames, None);
            self.flight_next = 0;
        }
        let i = self.flight_next % frames;
        self.flight_next = self.flight_next.wrapping_add(1);
        if let Some((buffer, at, view_proj, pos)) = self.flight[i] {
            let texels: &[f32] = bytemuck::cast_slice(&gpu.mapped(buffer)[..(at[0] * at[1]) as usize * 4]);
            let inv = view_proj.inverse();
            let mut seen =
                crate::client::lod::flight::Seen { places: Vec::with_capacity(texels.len()), holes: 0, texels: texels.len() as u32 };
            for y in 0..at[1] {
                for x in 0..at[0] {
                    let d = texels[(y * at[0] + x) as usize];
                    let ndc =
                        Vec3::new((x as f32 + 0.5) / at[0] as f32 * 2.0 - 1.0, 1.0 - (y as f32 + 0.5) / at[1] as f32 * 2.0, d.max(0.0));
                    if d > 0.0 {
                        let rel = inv.project_point3(ndc);
                        seen.places
                            .push((glam::DVec2::new(pos.x + rel.x as f64, pos.z + rel.z as f64), rel.length()));
                    } else {
                        let dir = (inv.project_point3(ndc.with_z(1e-4)) - inv.project_point3(ndc.with_z(1.0))).normalize_or_zero();
                        seen.holes += (dir.y < -0.087) as u32;
                    }
                }
            }
            crate::client::lod::flight::set(seen);
        }
        let (mut s, mut at) = (size.map(|v| v.div_ceil(2)), 0u32);
        while s[0] > 256 && (s[0] > 1 || s[1] > 1) {
            at += s[0] * s[1];
            s = s.map(|v| v.div_ceil(2));
        }
        let Some((view_proj, pos)) = self.now else {
            self.flight[i] = None;
            return;
        };
        let buffer = match self.flight[i] {
            Some((b, old, ..)) if old == s => b,
            other => {
                if let Some((b, ..)) = other {
                    self.retired.push((b, RETIRE_FRAMES));
                }
                gpu.create_buffer((s[0] * s[1]).max(1) as u64 * 4, usage::STORAGE | usage::READBACK, "flight measure")
            }
        };
        use crate::gpu_layout::bind::occlusion as b;
        list.pipeline(pipe);
        list.bind(b::DEPTHS, depths);
        list.bind(b::DRAWS, buffer);
        list.push_constants(&crate::gpu_layout::OcclusionArgs { size: s, src: at, dst: 0, count: 1, pad: 0 });
        list.push(Cmd::Dispatch { x: (s[0] * s[1]).div_ceil(256), y: 1, z: 1 });
        list.push(Cmd::Barrier);
        self.flight[i] = Some((buffer, s, view_proj, pos));
    }

    /// Takes this frame's depth for the next frame to go by. After the world's pass.
    pub fn take_depth(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, depth: TextureId, size: [u32; 2], atmosphere: bool) {
        self.release_retired(gpu);
        // Upstream's atmosphere reads the world's depth this frame: a whole copy of it, apart from
        // the pyramid (whose levels start under the depth, see below).
        if atmosphere {
            let buffer = self.capture_buffer(gpu, size);
            list.push(Cmd::CopyDepthToBuffer { depth, buffer, offset: 0 });
            list.push(Cmd::Barrier);
        }
        let Some([down, ..]) = self.pipes.filter(|_| self.on) else {
            self.last = None;
            return;
        };
        // The levels under the depth (level 0, the depth texture, is read where it is: copying it,
        // 31 MB at 3456 x 2234, and a dispatch behind a full barrier per level were a dozen Metal
        // encoders a frame on the Mac; perf review #14).
        let (texels, levels) = pyramid(size);
        let buffer = match self.depths.filter(|d| d.1 == size) {
            Some(d) => d.0,
            None => {
                if let Some((old, ..)) = self.depths.take() {
                    self.retired.push((old, RETIRE_FRAMES));
                }
                let b = gpu.create_buffer(texels.max(1) * 4, usage::STORAGE, "depth levels");
                self.depths = Some((b, size, levels));
                b
            }
        };
        list.push(Cmd::Barrier);
        list.pipeline(down);
        list.bind(crate::gpu_layout::bind::occlusion::DEPTHS, buffer);
        // Each dispatch makes up to `per_dispatch` levels from the last one made (the depth for the
        // first), a `side` x `side` tile halving in workgroup memory.
        let side = self.side;
        let per_dispatch = side.ilog2() + 1;
        let (mut s, mut src, mut from_texture, mut made) = (size, 0u32, true, 1u32);
        while made < levels {
            let count = per_dispatch.min(levels - made);
            let d = s.map(|v| v.div_ceil(2));
            let dst = if from_texture { 0 } else { src + s[0] * s[1] };
            let pad = if from_texture { gpu.texture_index(depth) + 1 } else { 0 };
            list.push_constants(&crate::gpu_layout::OcclusionArgs { size: s, src, dst, count, pad });
            list.push(Cmd::Dispatch { x: d[0].div_ceil(side), y: d[1].div_ceil(side), z: 1 });
            list.push(Cmd::Barrier);
            // The last level this one made, and where it is.
            let (mut at, mut ls) = (dst, d);
            for _ in 1..count {
                at += ls[0] * ls[1];
                ls = ls.map(|v| v.div_ceil(2));
            }
            (s, src, from_texture, made) = (ls, at, false, made + count);
        }
        self.read_flight(gpu, list, buffer, size);
        self.read_feedback(gpu, list, buffer, size);
        self.last = self.now.take();
    }

    /// chiacraft (lod-ab N4, 11-29): reads back what the frame that last used this slot showed (its
    /// pyramid level about `FEEDBACK_WIDTH` wide) and hands the cells it stood on to distant
    /// terrain (`lod::feedback`), then copies this frame's for a later one. A texel is the farthest
    /// depth under it: a place seen there. Sky below the horizon goes on the sea (63), so a hole in
    /// the terrain asks for what belongs there. `core:lod_feedback` off: nothing read or copied.
    fn read_feedback(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, depths: BufferId, size: [u32; 2]) {
        let Some(pipe) = self.feedback_pipe else { return };
        if !crate::client::lod::feedback::on() {
            for (b, ..) in self.feedback.drain(..).flatten() {
                self.retired.push((b, RETIRE_FRAMES));
            }
            hiz_cpu::set(None);
            return;
        }
        let frames = gpu.frames_in_flight().max(1);
        if self.feedback.len() != frames {
            for (b, ..) in self.feedback.drain(..).flatten() {
                self.retired.push((b, RETIRE_FRAMES));
            }
            self.feedback.resize(frames, None);
            self.feedback_next = 0;
        }
        let i = self.feedback_next % frames;
        self.feedback_next = self.feedback_next.wrapping_add(1);
        if let Some((buffer, at, view_proj, pos)) = self.feedback[i] {
            let texels: &[f32] = bytemuck::cast_slice(&gpu.mapped(buffer)[..(at[0] * at[1]) as usize * 4]);
            let inv = view_proj.inverse();
            let mut cells = rustc_hash::FxHashSet::default();
            for y in 0..at[1] {
                for x in 0..at[0] {
                    let d = texels[(y * at[0] + x) as usize];
                    let ndc =
                        Vec3::new((x as f32 + 0.5) / at[0] as f32 * 2.0 - 1.0, 1.0 - (y as f32 + 0.5) / at[1] as f32 * 2.0, d.max(0.0));
                    let place = if d > 0.0 {
                        pos + inv.project_point3(ndc).as_dvec3()
                    } else {
                        // Sky: the ray toward this texel, onto the sea if it goes down to it.
                        let dir = (inv.project_point3(ndc.with_z(1e-4)) - inv.project_point3(ndc.with_z(1.0))).as_dvec3();
                        if dir.y > -1e-3 || pos.y <= 63.0 {
                            continue;
                        }
                        let t = (63.0 - pos.y) / dir.y;
                        pos + dir * t
                    };
                    let cell = (glam::DVec2::new(place.x, place.z) / crate::client::lod::CELLS as f64).floor();
                    if cell.x.abs() < 1e9 && cell.y.abs() < 1e9 {
                        cells.insert(cell.as_ivec2());
                    }
                }
            }
            crate::client::lod::feedback::set(cells);
            hiz_cpu::set(Some(hiz_cpu::Level { texels: texels.to_vec(), size: at, view_proj, pos }));
        }
        // This frame's: the first level no wider than `FEEDBACK_WIDTH` (levels from 1 on, half size first).
        let (mut s, mut at) = (size.map(|v| v.div_ceil(2)), 0u32);
        while s[0] > FEEDBACK_WIDTH && (s[0] > 1 || s[1] > 1) {
            at += s[0] * s[1];
            s = s.map(|v| v.div_ceil(2));
        }
        let Some((view_proj, pos)) = self.now else {
            self.feedback[i] = None;
            return;
        };
        let bytes = (s[0] * s[1]).max(1) as u64 * 4;
        let buffer = match self.feedback[i] {
            Some((b, old, ..)) if old == s => b,
            other => {
                if let Some((b, ..)) = other {
                    self.retired.push((b, RETIRE_FRAMES));
                }
                gpu.create_buffer(bytes, usage::STORAGE | usage::READBACK, "lod feedback")
            }
        };
        use crate::gpu_layout::bind::occlusion as b;
        list.pipeline(pipe);
        list.bind(b::DEPTHS, depths);
        list.bind(b::DRAWS, buffer);
        list.push_constants(&crate::gpu_layout::OcclusionArgs { size: s, src: at, dst: 0, count: 1, pad: 0 });
        list.push(Cmd::Dispatch { x: (s[0] * s[1]).div_ceil(256), y: 1, z: 1 });
        list.push(Cmd::Barrier);
        self.feedback[i] = Some((buffer, s, view_proj, pos));
    }
}

/// `WEFT_OLD_ORDER=1`: the world pass in the order before opaque-first (the table's groups, then
/// the CPU's runs), to compare.
/// chiacraft: upstream's backends draw with a count everywhere (with no `drawIndirectCount`
/// they compact the records themselves), so `Backend::indirect_count` is gone; our capped draws
/// and the zeroing for draws without a count stay for a backend that lacks it.
const INDIRECT_COUNT: bool = true;

/// chiacraft (farcost, 12-04): `core:lod_prepass` 2, the far land's depth prepass on while it makes the
/// world pass faster (since prepass-cost 12-05 only for the tiles in the cubes' mask; the others are
/// always laid). The picture is the same either way, so it may switch at any frame: it draws
/// `TRY` frames the other way and keeps whichever way's world pass took less (by `MARGIN`), the
/// first `SETTLE` of each run left out (the GPU's times come a few frames late). It tries `FIRST`
/// frames in, and after that only when the scene has changed: the world pass's recent time
/// (`recent`, about the last 10 frames) `CHANGE` off from the time it decided on, and at least
/// `GAP << backoff` frames since the last try, a lost try doubling that (up to `MAX_BACKOFF`).
/// A still scene never tries, so its 1% lows keep: the laptop's lfd_a tried every 4 s or so (a
/// try without the prepass costs its 3060 up to 10 ms a frame in the open), and the coast's p99
/// went from 49 to 81 ms. The laptop's 3060 at Medium: on saved 5-12 ms in the open; in a cave off
/// saved 3.6 ms once (lfc_a), on 4.9 ms the next run (lfd_a).
#[derive(Default)]
pub struct LodPrepassAuto {
    /// The way in use (false: on, true: off; so the default starts with it on).
    off: bool,
    /// Frames since the last try ended, and the frames of the try so far (0: not trying).
    since: u32,
    trying: u32,
    /// Tries lost in a row (the gap is `GAP << backoff`).
    backoff: u32,
    /// The world pass's milliseconds the last try decided on (none before the first; NaN when a try
    /// had no GPU times: it never tries again), and its recent time in the way in use.
    decided: Option<f32>,
    recent: Option<f32>,
    /// The tried way's milliseconds summed over the frames counted.
    tried: (f32, u32),
}

impl LodPrepassAuto {
    const FIRST: u32 = 60;
    const GAP: u32 = 300;
    const MAX_BACKOFF: u32 = 4;
    const TRY: u32 = 6;
    const SETTLE: u32 = 3;
    const MARGIN: f32 = 0.95;
    const CHANGE: f32 = 0.25;

    /// Whether this frame draws with the prepass. The frames lead: without GPU times (`feed` never
    /// called) the first try ends with nothing tried and the way in use stays for good.
    fn next(&mut self) -> bool {
        if self.trying > 0 {
            self.trying += 1;
            if self.trying > Self::TRY {
                let tried = (self.tried.1 > 0).then(|| self.tried.0 / self.tried.1 as f32);
                match (tried, self.recent) {
                    (Some(t), Some(k)) if t < k * Self::MARGIN => (self.off, self.backoff, self.decided) = (!self.off, 0, Some(t)),
                    (Some(_), Some(k)) => (self.backoff, self.decided) = ((self.backoff + 1).min(Self::MAX_BACKOFF), Some(k)),
                    _ => self.decided = Some(f32::NAN),
                }
                (self.trying, self.since, self.recent, self.tried) = (0, 0, None, (0.0, 0));
            }
        } else {
            self.since += 1;
            let changed = match (self.decided, self.recent) {
                (None, _) => self.since >= Self::FIRST,
                (Some(d), Some(r)) => self.since >= Self::GAP << self.backoff && (r - d).abs() > d * Self::CHANGE,
                _ => false,
            };
            if changed {
                self.trying = 1;
            }
        }
        let off = if self.trying > 0 { !self.off } else { self.off };
        !off
    }

    /// The world pass's GPU milliseconds of the last finished frame: for the tried way past the
    /// try's first `SETTLE`, else for the way in use past the `SETTLE` frames after a try.
    pub fn feed(&mut self, world_ms: f32) {
        if world_ms.is_nan() || world_ms <= 0.0 {
            return;
        }
        if self.trying > Self::SETTLE {
            self.tried = (self.tried.0 + world_ms, self.tried.1 + 1);
        } else if self.trying == 0 && self.since > Self::SETTLE {
            self.recent = Some(self.recent.map_or(world_ms, |r| r * 0.9 + world_ms * 0.1));
        }
    }
}

/// chiacraft (farcost): whether distant terrain can lay its depth first (`lod_depth_pipelines`): the
/// pack has the entries, and not on a phone.
fn lod_split() -> bool {
    let entries = ["fs_lod_depth", "fs_lod_end_depth", "fs_lod_open", "fs_lod_end"];
    !cfg!(target_os = "android")
        && entries
            .iter()
            .all(|e| crate::packs::pack_uses("world.wgsl", e))
}

/// chiacraft (farcost): a distant terrain ground kind's place in `lod_depth_pipes` and `lod_on_depth`.
/// chiacraft (prepass-cost, 12-05): the world pass's probes for distant terrain's ground kinds
/// (`lod_depth_slot`), as `rt.rs`'s `PRE_LOD_PROBES` for the depth prepass.
const WORLD_LOD_PROBES: [&str; 5] = ["world_lod_mask", "world_lod_open", "world_lod_end", "world_lod_forest", "world_lod_glass"];

fn lod_depth_slot(kind: u8) -> Option<usize> {
    match kind {
        3 => Some(0),
        6 => Some(1),
        7 => Some(2),
        _ => None,
    }
}

/// chiacraft (phone cutout split, 12-06): whether cutout blocks are split for `shader`
/// (`cutout_prepass()` and both entries there). The engine's own shader only (phones draw with no
/// pack): the pack's two entries date from 11-06 and have not been kept beside its `fs_cutout` since.
fn cutout_split_entries(shader: &Shader) -> bool {
    cutout_prepass()
        && crate::packs::pack_source("world.wgsl").is_none()
        && ["fs_cutout_depth", "fs_cutout_shade"]
            .iter()
            .all(|e| shader.module.entry_points.iter().any(|p| p.name == *e))
}

/// Cutout blocks drawn depth first, then shaded with no discard (`cutout_split`): on Android, where
/// GPUs are tiled (`WEFT_CUTOUT_PREPASS=0/1` to compare or to try it elsewhere).
fn cutout_prepass() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("WEFT_CUTOUT_PREPASS").as_deref() {
        Ok("0") => false,
        Ok(_) => true,
        // chiacraft (12-06): `--no-cutout-split` for a phone A/B.
        Err(_) => cfg!(target_os = "android") && !crate::app::api::launch_options().contains_key("no-cutout-split"),
    })
}

fn old_order() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("WEFT_OLD_ORDER").is_some())
}

/// The depth pyramid of a depth of `size`: the texels of levels 1 and on (what `depths` holds), and
/// how many levels there are with level 0 (down to 1 x 1).
fn pyramid(size: [u32; 2]) -> (u64, u32) {
    let (mut s, mut texels, mut levels) = (size, 0u64, 1u32);
    while s[0] > 1 || s[1] > 1 {
        s = s.map(|v| v.div_ceil(2));
        texels += s[0] as u64 * s[1] as u64;
        levels += 1;
    }
    (texels, levels)
}

/// Left, right, bottom, top planes; the reverse-Z infinite projection has no useful far plane.
/// With `core:frustum_culling` off, planes nothing is behind: everything is drawn.
pub fn frustum_planes(m: Mat4) -> [Vec4; 4] {
    if !crate::settings::frustum_culling() {
        return [Vec4::W; 4];
    }
    projection_planes(m)
}

pub fn projection_planes(m: Mat4) -> [Vec4; 4] {
    let r = |i: usize| m.row(i);
    let norm = |p: Vec4| p / p.truncate().length();
    [norm(r(3) + r(0)), norm(r(3) - r(0)), norm(r(3) + r(1)), norm(r(3) - r(1))]
}

/// `frustum_planes` and the depth range's two (reversed depth, 0 to 1): a closed box, for the
/// shadow maps' orthographic light.
fn box_planes(m: Mat4) -> [Vec4; 6] {
    let r = |i: usize| m.row(i);
    let norm = |p: Vec4| p / p.truncate().length();
    let [a, b, c, d] = frustum_planes(m);
    [a, b, c, d, norm(r(2)), norm(r(3) - r(2))]
}

#[cfg(test)]
mod indirect_count_tests {
    use super::*;

    #[test]
    fn the_faces_counter_is_aligned_after_the_buckets() {
        for n in [0, 1, 4, 9, 31, 32, 33, 100] {
            let at = faces_word(n) * 4;
            assert_eq!(at % 256, 0, "{n} buckets");
            assert!(at >= n * 8, "{n} buckets: it would overlap them");
        }
    }

    #[test]
    fn the_pyramid_has_every_level_but_the_depth() {
        // 4 x 4: levels 2 x 2 and 1 x 1 kept, three levels with the depth.
        assert_eq!(pyramid([4, 4]), (5, 3));
        assert_eq!(pyramid([1, 1]), (0, 1));
        // Odd sizes round up, as the shader's (s + 1) / 2.
        assert_eq!(pyramid([5, 3]), (3 * 2 + 2 + 1, 4));
        let (_, levels) = pyramid([3456, 2234]);
        assert_eq!(levels, 13);
    }

    #[test]
    fn capped_draws_keep_room_and_stay_in_the_group() {
        assert_eq!(capped_draws(None, 5000), 5000, "unknown: all");
        assert_eq!(capped_draws(Some(0), 5000), 256);
        assert_eq!(capped_draws(Some(1000), 5000), 1756);
        assert_eq!(capped_draws(Some(4000), 5000), 5000, "never past the group");
        assert_eq!(capped_draws(Some(u32::MAX), 7), 7);
        assert_eq!(capped_draws(Some(10), 300), 65, "a small group: a small room");
    }

    /// Without `drawIndirectCount` every group draws all its records, so each must lie in the
    /// zeroed `TableOut` (`records_of`) and no two may overlap.
    #[test]
    fn every_drawn_record_is_in_the_zeroed_buffer() {
        for per_bucket in [vec![0], vec![5], vec![3, 0, 7, 2, 0, 0, 9, 1], vec![1; 13]] {
            let all = records_of(&per_bucket);
            let mut groups = groups_of(&per_bucket);
            groups.sort_by_key(|g| g.4);
            let mut end = 0;
            for &(.., base, max) in &groups {
                assert!(base >= end, "{per_bucket:?}: groups overlap");
                end = base + max;
                assert!(end <= all, "{per_bucket:?}: a group draws past the buffer ({end} > {all})");
            }
        }
    }

    /// chiacraft (lod-ab, 11-30): each group draws exactly the range `cull` gives its bucket (the
    /// bases it writes for the shader's `put_draw`), fading twins (ids 8..15 of a page) included.
    #[test]
    fn groups_draw_the_ranges_the_cull_writes() {
        let per_bucket: Vec<u32> = (0..40).map(|i| (i * 7 % 5) as u32).collect();
        let mut base = 0;
        let mut want = Vec::new();
        for (id, &n) in per_bucket.iter().enumerate() {
            let max = n * if id & 4 == 0 { DRAWS_PER_FACES } else { 1 };
            if n > 0 {
                want.push((id as u32, base, max));
            }
            base += max;
        }
        let mut got: Vec<_> = groups_of(&per_bucket)
            .into_iter()
            .map(|g| (g.3, g.4, g.5))
            .collect();
        got.sort();
        assert_eq!(got, want);
        assert_eq!(records_of(&per_bucket), base);
    }
}

/// chiacraft: the order a warm's pipelines compile in, as indices into `descs`: each fragment's
/// first pipeline before any other pipeline with the same fragment (same shader, same entry), the
/// slowest kinds first (`warm_rank`), then those others. A driver compiles a fragment shader once
/// and a second pipeline with it waits for that compile, holding one of the warm's threads (the
/// 5090 and the Mac alike: each vs_face/vs_quad pair ended at the same instant, 11-29). In the
/// order they were asked for, half the threads waited on the first wave and the slowest fragment
/// started late: the pack's world set took 333 s on the 5090's 8 threads, ~220 s in this order
/// (modelled from that run's times); its calm sets 586 s, ~342 s; the Mac's (7 threads) 28.9 s,
/// 23.7 s, the slowest pipeline's own time. The same pipelines, only compiled in another order.
fn warm_order<'a>(descs: impl Iterator<Item = &'a PipelineDesc<'a>>) -> Vec<usize> {
    let mut seen = std::collections::HashSet::new();
    let (mut first, mut again) = (Vec::new(), Vec::new());
    for (i, d) in descs.enumerate() {
        let entry = d.fragment.map_or((false, d.vertex), |f| (true, f));
        if seen.insert((d.shader as *const Shader, entry)) {
            first.push((warm_rank(d.fragment), i));
        } else {
            again.push(i);
        }
    }
    first.sort_by_key(|&(rank, _)| rank);
    first.into_iter().map(|(_, i)| i).chain(again).collect()
}

/// Keep warm-up and draw pipelines identical. Masked depth needs the same
/// face culling as colour. Edge and shadow depth both need uncut positions.
/// Older packs keep the original vertex entry for each pass.
fn lod_ground_vertex(shader: &Shader, slot: usize, color: bool) -> &'static str {
    match slot {
        0 if !color => fade_entry(shader, "vs_lod_depth_mask", fade_entry(shader, "vs_lod_cut", "vs_lod")),
        0 => fade_entry(shader, "vs_lod_cut", "vs_lod"),
        1 if !color => fade_entry(shader, "vs_lod_depth_open", "vs_lod"),
        2 if !color => fade_entry(shader, "vs_lod_depth_edge", "vs_lod"),
        _ => "vs_lod",
    }
}

/// chiacraft: whether `shader` has distant terrain's `entry` without a discard (`fs_lod_open`) or
/// faded at its end (`fs_lod_end`). Asked of the shader itself: the engine's own has `fs_lod_open`
/// too since 12-04 (shaders off took `fs_lod`'s discard everywhere: ~23 ms on a Mali-G57), where
/// asking the pack (`pack_uses`) left it out with no pack. `--lod-discard` leaves both out, every
/// tile on `fs_lod` as before (a measuring aid).
fn lod_open_entry(shader: &Shader, entry: &str) -> bool {
    shader.module.entry_points.iter().any(|e| e.name == entry) && !crate::app::api::launch_options().contains_key("lod-discard")
}

/// chiacraft: how early a world pipeline is compiled in a warm (`warm_order`), slowest kinds
/// first, by its fragment entry. From the pack's cold compiles (11-29): on the 5090 the
/// translucent ones ~190-200 s, the glass layers ~145 s, opaque and cutout ~120-130 s, the
/// distant terrain ~75 s; on the Mac the translucent ones ~23 s and everything else 1.5-4.5 s.
/// Shadows and depth-only ones are small. Other renderers' and traced pipelines go in between.
fn warm_rank(fragment: Option<&str>) -> u8 {
    match fragment {
        Some("fs_translucent" | "fs_translucent_fade" | "fs_water_quads") => 0,
        Some("fs_layers") => 1,
        Some("fs_opaque" | "fs_opaque_face" | "fs_opaque_fade") => 2,
        Some("fs_cutout" | "fs_cutout_fade") => 3,
        Some("fs_forest") => 4,
        Some(f) if f.contains("shadow") => 7,
        Some(f) if f.starts_with("fs_lod") => 5,
        Some(_) => 6,
        None => 8,
    }
}

/// chiacraft (first-compile-2, 12-04): the fragment the fading pipelines draw cutout or
/// translucent blocks with: `fade` where the shader has it, else `plain`, which then leaves the
/// pixels where the cubes end to distant terrain by itself (the pack's `fs_cutout` and
/// `fs_translucent` ask `faded`; outside the band it never discards). One compile instead of
/// two of the pack's biggest (`fs_translucent` and its fading twin, ~100 s each on a 3060
/// laptop's first start).
fn fade_entry(shader: &Shader, fade: &'static str, plain: &'static str) -> &'static str {
    if shader.module.entry_points.iter().any(|e| e.name == fade) { fade } else { plain }
}
