//! Every texture the game world draws: the content's one list (blocks, items, particles) and the
//! connected texture tiles after it, each animation
//! frame and glow mask its own image in the bindless table, at its own size. A texture loads the
//! first time something asks for it (the world's before a mesh using them is drawn, the rest one
//! frame later); a reload reads again only the files that changed.

use std::cell::RefCell;

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use weft_render::*;

use crate::assets::{self, Anim, Assets, LoadedTexture};
use crate::content::Content;

#[derive(Clone, PartialEq)]
enum Source {
    File,
    /// Quarters of four other entries (connected textures' compact form).
    Composite([u32; 4]),
    /// A stack's look (`abi::comp::LOOK`), its text the entry's name, composed from its layers.
    Look,
    /// Pictures one over the other, each tinted (a stack's `layers`).
    Layers(Vec<(String, u32)>),
    /// Another entry, every frame multiplied by a color (`0xRRGGBB`): a block face's layer of a
    /// fixed tint, or a connected tile of one.
    Tinted(u32, u32),
}

struct Entry {
    name: String,
    source: Source,
    /// Bindless index per frame and of its glow mask (`u32::MAX` none); empty until loaded.
    frames: Vec<u32>,
    glow: Vec<u32>,
    /// Per frame the bindless indexes of its material maps (specular, normal, Remix's subsurface
    /// colour), `u32::MAX` none.
    mat: Vec<[u32; 3]>,
    anim: Option<Anim>,
    images: Vec<TextureId>,
    stamp: u64,
    requested: bool,
    size: u32,
    /// A look's composed pixels at their own size, for held items' texel boxes.
    pixels: Option<(u32, Vec<u8>)>,
    /// chiacraft (sound-index, 12-08): the first frame's mips of `SMALL` px and less, kept at
    /// upload for `impostor_texels` (far palettes, cover, forest bakes), which re-read and
    /// decoded the picture from disk on the frame's thread for each new texture.
    small: Vec<Vec<u8>>,
}

/// The widest mip `Entry::small` keeps (the impostors ask for 1, 4 and 16).
const SMALL: u32 = 16;

struct Inner {
    entries: Vec<Entry>,
    /// Entry per texture id: the content's, then connected texture tiles and composites, then
    /// looks as they are first drawn.
    ids: Vec<u32>,
    requests: Vec<u32>,
    /// Glow mask index per bindless color index (`u32::MAX` none), on the GPU too.
    glow_map: Vec<u32>,
    glow_buffer: BufferId,
    glow_capacity: usize,
    glow_dirty: bool,
    /// Material maps per bindless color index (chiacraft): three words each, the specular map's
    /// index, the normal map's and the `_sss` map's (`u32::MAX` none), on the GPU too.
    mat_map: Vec<u32>,
    mat_buffer: BufferId,
    mat_capacity: usize,
    /// Material map buffers replaced (grown, or a reload's), kept this many more frames before
    /// they are destroyed (`release_retired`): a pass recorded with the old one (the world's,
    /// the models') still bound it, and destroyed at once it was a freed buffer under a pipeline
    /// (stale render handle on the 5090, material-maps seamC8_warmB, 11-28).
    mat_retired: Vec<(BufferId, u8)>,
    generation: u64,
    assets: Assets,
    /// Texture id per look text, made at runtime after the fixed ones.
    looks: FxHashMap<String, u32>,
    looks_full: bool,
    /// Texture id of each stack's `layers` made so far, by its text.
    layered: FxHashMap<String, u32>,
    /// chiacraft (cover-batch, 12-10): an entry's side and its first frame's mips of `SMALL` px and
    /// less, decoded for `impostor_texels` before it is uploaded (`impostor_prefetch`).
    prefetched: FxHashMap<u32, (u32, Vec<Vec<u8>>)>,
    /// chiacraft (cover-batch): `load_all` has run.
    preloaded: bool,
    /// chiacraft (join-textures, 12-10, `core:join_textures_async`): a batch read and decoded on a
    /// thread of its own while the world opens, uploaded when it is in (`load_requested`).
    background: Option<Background>,
    /// What such a batch reads from: the entries' names and sources (as many as there were) and the
    /// assets, copied once per opening, not per batch.
    background_from: Option<(usize, BackgroundFrom)>,
    /// chiacraft (join-textures): `load_all`'s textures asked for and not loaded yet: `preloaded`
    /// waits for them (the distant terrain waits for `preloaded`, cover-batch).
    preload_waiting: bool,
    /// chiacraft (join-textures, 12-11): a batch read off the main thread that came in after the
    /// opening, uploaded a slice a frame (`UPLOAD_SLICE`), and whether it holds `load_all`'s
    /// (`preloaded` once its last is up).
    upload_queue: std::collections::VecDeque<Loaded>,
    upload_preload: bool,
}

/// chiacraft (join-textures, 12-11): the threads a batch read off the main thread is decoded on.
/// On the shared pool (`init_workers`: the frame's own culling and terrain work, which the frame
/// waits for) the join's preload (1958 textures) held the frame it came in on 330-430 ms on the
/// laptop with only ~15 ms of it in any part (tlJT21ac/bc, 12-11): the frame's own work queued
/// behind it. Its own pool, at normal priority (below the frame's), half the cores.
fn join_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        rayon::ThreadPoolBuilder::new()
            .num_threads((cores / 2).max(1))
            .thread_name(|i| format!("join textures {i}"))
            .build()
            .expect("join textures pool")
    })
}

/// chiacraft (join-textures, 12-11): the time a frame gives to uploading a batch that came after
/// the opening (`upload_queue`).
const UPLOAD_SLICE: std::time::Duration = std::time::Duration::from_millis(3);

/// chiacraft (join-textures, 12-10): the entries' names and sources and the assets a background
/// batch reads.
type BackgroundFrom = std::sync::Arc<(Vec<Entry>, Assets)>;

/// chiacraft (join-textures, 12-10): a batch of textures read and decoded off the main thread.
struct Background {
    ids: Vec<u32>,
    /// It holds `load_all`'s textures (`preload_waiting`).
    preload: bool,
    started: std::time::Instant,
    rx: std::sync::mpsc::Receiver<Vec<Loaded>>,
}

/// chiacraft (join-textures, 12-10): `core:join_textures_async` (on): while a world opens (the
/// loading screen, `join_timeline::active`), the textures asked for are read and decoded on a
/// thread of their own and uploaded when in; the frame goes on meanwhile. Read and decoded on the
/// main thread, one frame of the opening took 3.3 s ("textures: load", kX3 on the 5090, 12-10). In
/// the world they load as before, at once, so nothing is drawn blank. 0: as before.
fn join_textures_async() -> bool {
    crate::config::try_by_name("core:join_textures_async").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (join-textures): an entry's name and source only, for a background batch (`load`
/// reads nothing else).
fn entry_source(e: &Entry) -> Entry {
    Entry {
        name: e.name.clone(),
        source: e.source.clone(),
        frames: Vec::new(),
        glow: Vec::new(),
        mat: Vec::new(),
        anim: None,
        images: Vec::new(),
        stamp: 0,
        requested: false,
        size: 0,
        pixels: None,
        small: Vec::new(),
    }
}

/// chiacraft (cover-batch, 12-10): `impostor_texels` calls answered from kept mips (`HITS`) and
/// those that read and decoded the whole picture (`MISSES`), for the join's cover line.
static IMPOSTOR_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static IMPOSTOR_MISSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (cover-batch, 12-10): `impostor_texels`' (hits, misses) so far.
pub(super) fn impostor_counts() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (IMPOSTOR_HITS.load(Relaxed), IMPOSTOR_MISSES.load(Relaxed))
}

/// The mips of `SMALL` px and less of `mips`, a picture `size` wide (its first frame's chain).
fn small_mips(mips: &[Vec<u8>], size: u32) -> Vec<Vec<u8>> {
    mips.iter()
        .skip(size.max(1).ilog2().saturating_sub(SMALL.ilog2()) as usize)
        .cloned()
        .collect()
}

// Match Cover::new's alpha-weighted sRGB mean of the 4x4 mip.
// Plant records already include this colour. Use only resident mips so
// updating the texture table never decodes an image or allocates pixels.
fn cover_mean(size: u32, small: &[Vec<u8>]) -> u32 {
    let level = size.min(SMALL).max(1).ilog2().saturating_sub(2);
    let Some(mip) = small.get(level as usize) else { return 0 };
    let mut total = [0u32; 3];
    let mut weight = 0;
    for pixel in mip.chunks_exact(4) {
        let alpha = u32::from(pixel[3]);
        weight += alpha;
        for i in 0..3 {
            total[i] += u32::from(pixel[i]) * alpha;
        }
    }
    if weight == 0 {
        return 0;
    }
    total.into_iter().fold(0, |rgb, sum| rgb << 8 | ((sum + weight / 2) / weight))
}

pub struct GameTextures {
    inner: RefCell<Inner>,
    /// Fully transparent, drawn for a texture until it has loaded.
    blank: (TextureId, u32),
}

/// What a load produced for one entry, before it goes to the GPU.
struct Loaded {
    entry: u32,
    tex: LoadedTexture,
    stamp: u64,
    pixels: Option<(u32, Vec<u8>)>,
}

/// Looks composed at most: each is a texture of its own, and stacks come from other players.
const MAX_LOOKS: usize = 4096;

/// Generations count up across reloads, so a table built from an older set never looks current.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// chiacraft (pack-reload, 12-10): how many times the textures were built again for other assets
/// (`GameTextures::reload`: a resource pack turned on or off). The far terrain's description reads
/// the textures' colours, so it is made again when this moves (`client::lod`, `core:lod_pack_reload`).
static RELOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (pack-reload, 12-10): `RELOADS`.
pub(crate) fn reloads() -> u64 {
    RELOADS.load(std::sync::atomic::Ordering::Relaxed)
}

fn next_generation() -> u64 {
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

fn composite_name(parts: &[String; 4]) -> String {
    format!("composite:{}", parts.join("+"))
}

impl GameTextures {
    /// Also loads the resource packs' models and the connected texture rules, whose textures and
    /// tiles become block textures.
    pub fn new(gpu: &mut dyn Backend, c: &Content, assets: &Assets) -> GameTextures {
        let (looks, names) = super::looks::load(assets, c);
        let (ctm, extra) = super::ctm::load(assets, c, &looks, names);
        super::ctm::set(ctm);
        let mut entries: Vec<Entry> = Vec::new();
        let mut by_name: FxHashMap<String, u32> = FxHashMap::default();
        let mut add = |name: String, source: Source, entries: &mut Vec<Entry>| -> u32 {
            *by_name.entry(name.clone()).or_insert_with(|| {
                entries.push(Entry {
                    name,
                    source,
                    frames: Vec::new(),
                    glow: Vec::new(),
                    mat: Vec::new(),
                    anim: None,
                    images: Vec::new(),
                    stamp: 0,
                    requested: false,
                    size: 16,
                    pixels: None,
                    small: Vec::new(),
                });
                entries.len() as u32 - 1
            })
        };
        let mut ids: Vec<u32> = c
            .textures
            .iter()
            .chain(&extra.names)
            .map(|n| match crate::content::tinted_copy(n) {
                Some((of, rgb)) => {
                    let of = add(of.to_string(), Source::File, &mut entries);
                    add(n.clone(), Source::Tinted(of, rgb), &mut entries)
                }
                None => add(n.clone(), Source::File, &mut entries),
            })
            .collect();
        // A face of several layers, drawn one by one, is its first anywhere it is one picture.
        for (t, layers) in c.face_layers.iter().enumerate() {
            if let Some(first) = layers.first().filter(|l| l.tex as usize != t) {
                ids[t] = ids[first.tex as usize];
            }
        }
        for parts in &extra.composites {
            let parts = parts.map(|p| ids.get(p as usize).copied().unwrap_or(0));
            let name = composite_name(&parts.map(|i| entries[i as usize].name.clone()));
            ids.push(add(name, Source::Composite(parts), &mut entries));
        }
        for &(tile, rgb) in &extra.tinted {
            let of = ids.get(tile as usize).copied().unwrap_or(0);
            let name = format!("{}#{rgb:06X}", entries[of as usize].name);
            ids.push(add(name, Source::Tinted(of, rgb), &mut entries));
        }
        super::looks::set(looks);
        let blank = gpu.create_texture(
            &TextureDesc { width: 1, height: 1, mips: 1, format: Format::Rgba8Srgb, render_target: false },
            "blank texture",
        );
        gpu.write_texture(blank, 0, &[0, 0, 0, 0]);
        let blank = (blank, gpu.texture_index(blank));
        let glow_buffer = gpu.create_buffer(4096 * 4, usage::STORAGE, "glow map");
        let mat_buffer = gpu.create_buffer(8192 * 4, usage::STORAGE, "material map");
        log::info!("textures: {} known ({} of the content), loaded when first used", entries.len(), c.textures.len());
        let t = GameTextures {
            inner: RefCell::new(Inner {
                entries,
                ids,
                requests: Vec::new(),
                glow_map: Vec::new(),
                glow_buffer,
                glow_capacity: 4096,
                glow_dirty: true,
                mat_map: Vec::new(),
                mat_buffer,
                mat_capacity: 8192,
                mat_retired: Vec::new(),
                generation: next_generation(),
                assets: assets.clone(),
                looks: FxHashMap::default(),
                looks_full: false,
                layered: FxHashMap::default(),
                prefetched: FxHashMap::default(),
                background: None,
                background_from: None,
                preload_waiting: false,
                upload_queue: std::collections::VecDeque::new(),
                upload_preload: false,
                preloaded: false,
            }),
            blank,
        };
        t.flush_glow(gpu);
        t
    }

    /// Bindless index of an entry's frame `n` (wrapping), or the blank texture while it loads.
    fn frame(&self, entry: Option<u32>, n: u32) -> u32 {
        let Some(e) = entry else { return self.blank.1 };
        let mut i = self.inner.borrow_mut();
        let Some(en) = i.entries.get_mut(e as usize) else { return self.blank.1 };
        if en.frames.is_empty() {
            if !en.requested {
                en.requested = true;
                i.requests.push(e);
            }
            return self.blank.1;
        }
        en.frames[n as usize % en.frames.len()]
    }

    /// The texture id of a stack's `layers` text, made the first time it is asked for; loaded like
    /// any texture once drawn.
    pub fn layered(&self, spec: &str) -> u32 {
        // Chiacraft's look (shade maps and ramps) composes on its own.
        if crate::stack::is_look(spec)
            && let Some(id) = self.look(spec)
        {
            return id;
        }
        let mut i = self.inner.borrow_mut();
        if let Some(&id) = i.layered.get(spec) {
            return id;
        }
        let parts = crate::stack::parse_layers(spec)
            .into_iter()
            .map(|(n, t)| (n.to_string(), t))
            .collect();
        i.entries.push(Entry {
            name: format!("layers:{spec}"),
            source: Source::Layers(parts),
            frames: Vec::new(),
            glow: Vec::new(),
            mat: Vec::new(),
            anim: None,
            images: Vec::new(),
            stamp: 0,
            requested: false,
            size: 16,
            pixels: None,
            small: Vec::new(),
        });
        let entry = i.entries.len() as u32 - 1;
        i.ids.push(entry);
        let id = i.ids.len() as u32 - 1;
        i.layered.insert(spec.to_string(), id);
        id
    }

    /// First frame of texture `id` (a block's face, an item's icon, a particle's frame).
    pub fn texture(&self, id: u32) -> u32 {
        let e = self.inner.borrow().ids.get(id as usize).copied();
        self.frame(e, 0)
    }

    /// The frame of texture `id` at `ticks`, as its `.anim` plays it.
    pub fn frame_now(&self, id: u32, ticks: f32) -> u32 {
        let e = self.inner.borrow().ids.get(id as usize).copied();
        self.frame(e, self.strip_frame(id, ticks))
    }

    /// Which frame of its strip that is, for what draws the file's own picture. Nothing while it
    /// isn't loaded.
    pub fn strip_frame(&self, id: u32, ticks: f32) -> u32 {
        let i = self.inner.borrow();
        let en = i
            .ids
            .get(id as usize)
            .and_then(|&e| i.entries.get(e as usize));
        en.and_then(|en| en.anim.as_ref())
            .map_or(0, |a| a.frame_at(ticks).0)
    }

    /// The texture id of a stack's look, its entry made on first use and loaded like any other.
    /// `None` past `MAX_LOOKS`: the item's own icon shows instead.
    pub fn look(&self, look: &str) -> Option<u32> {
        let mut i = self.inner.borrow_mut();
        if let Some(&id) = i.looks.get(look) {
            return Some(id);
        }
        if i.looks.len() >= MAX_LOOKS {
            if !std::mem::replace(&mut i.looks_full, true) {
                log::warn!("more than {MAX_LOOKS} stack looks: the rest show their item's icon");
            }
            return None;
        }
        i.entries.push(Entry {
            name: look.to_string(),
            source: Source::Look,
            frames: Vec::new(),
            glow: Vec::new(),
            mat: Vec::new(),
            anim: None,
            images: Vec::new(),
            stamp: 0,
            requested: false,
            size: 16,
            pixels: None,
            small: Vec::new(),
        });
        let (entry, id) = (i.entries.len() as u32 - 1, i.ids.len() as u32);
        i.ids.push(entry);
        i.looks.insert(look.to_string(), id);
        // Tables sized by the ids are built again; the world's never point at a look anyway.
        i.generation = next_generation();
        Some(id)
    }

    /// A look's composed pixels (size, RGBA) once it has loaded.
    pub fn look_pixels(&self, id: u32) -> Option<(u32, Vec<u8>)> {
        let i = self.inner.borrow();
        let e = *i.ids.get(id as usize)?;
        i.entries[e as usize].pixels.clone()
    }

    /// Texture ids there are: the content's, the connected texture tiles and looks so far.
    pub fn count(&self) -> usize {
        self.inner.borrow().ids.len()
    }

    /// The glow map on the GPU, indexed by bindless color index.
    pub fn glow_buffer(&self) -> BufferId {
        self.inner.borrow().glow_buffer
    }

    /// The material map on the GPU (chiacraft): per bindless color index three words, its
    /// specular, normal and `_sss` maps' indexes, `u32::MAX` none.
    pub fn mat_buffer(&self) -> BufferId {
        self.inner.borrow().mat_buffer
    }

    /// Destroys the material map buffers replaced `MAT_RETIRE_FRAMES` frames ago (chiacraft; call
    /// once a frame: `WorldRenderer::set_textures`).
    pub fn release_retired(&self, gpu: &mut dyn Backend) {
        let mut i = self.inner.borrow_mut();
        i.mat_retired.retain_mut(|(b, left)| {
            *left = left.saturating_sub(1);
            if *left == 0 {
                gpu.destroy_buffer(*b);
            }
            *left > 0
        });
    }

    /// Material maps for a texture made outside the table (chiacraft: an entity skin's), by its
    /// bindless color index: its specular, normal and `_sss` maps' indexes, written with the next
    /// flush.
    pub fn set_extra_mat(&self, gpu: &mut dyn Backend, color: u32, mat: [u32; 3]) {
        let mut i = self.inner.borrow_mut();
        set_mat(&mut i.mat_map, color, mat);
        i.glow_dirty = true;
        drop(i);
        self.flush_glow(gpu);
    }

    /// Changes whenever textures were loaded, so tables built from them can be redone.
    pub fn generation(&self) -> u64 {
        self.inner.borrow().generation
    }

    /// Every texture not loaded yet (blocks, their overlays and connected tiles, items, entities,
    /// particles, the GUI), loaded now; how many. Joining does this once: loaded when first
    /// shown, they were decoded inside a mesh upload with the frame waiting, and drawn blank until
    /// then (perf review #9).
    pub fn load_all(&self, gpu: &mut dyn Backend) -> usize {
        let n = {
            let mut i = self.inner.borrow_mut();
            let todo: Vec<u32> = (0..i.entries.len() as u32)
                .filter(|&e| {
                    let en = &i.entries[e as usize];
                    // A face of several layers or one tinted by a kind is only a name: drawn as
                    // its layers (`ids` points at its first), never loaded as a picture of its own.
                    let only_a_name = en.source == Source::File && {
                        let mut layers = weft_abi::layers(&en.name);
                        let first = layers.next();
                        layers.next().is_some() || first.is_some_and(|l| l.kind.is_some())
                    };
                    en.frames.is_empty() && !en.requested && !only_a_name
                })
                .collect();
            for &e in &todo {
                i.entries[e as usize].requested = true;
            }
            i.requests.extend(&todo);
            // chiacraft (join-textures): `preloaded` once these are in (`load_requested`).
            i.preload_waiting = true;
            todo.len()
        };
        self.load_requested(gpu);
        n
    }

    /// chiacraft (cover-batch, 12-10): whether every texture was loaded once (`load_all`, the
    /// join's preload), so `impostor_texels` finds their small mips kept.
    pub(super) fn preloaded(&self) -> bool {
        self.inner.borrow().preloaded
    }

    /// A small face image for distant silhouettes, from the same resolved asset as the mesh.
    pub(super) fn impostor_texels(&self, id: u32, side: usize) -> Box<[[u8; 4]]> {
        let i = self.inner.borrow();
        let Some(&entry) = i.ids.get(id as usize) else { return vec![[255, 0, 255, 255]; side * side].into_boxed_slice() };
        // The mips kept at upload: the same pixels as a fresh load, without the disk.
        let en = &i.entries[entry as usize];
        // chiacraft (cover-batch): or the mips `impostor_prefetch` kept before the upload.
        let kept =
            if !en.small.is_empty() { Some((en.size, &en.small)) } else { i.prefetched.get(&entry).map(|(size, small)| (*size, small)) };
        if side.is_power_of_two()
            && side <= SMALL as usize
            && let Some((size, small)) = kept
            && !small.is_empty()
        {
            let level = size.ilog2().saturating_sub(side.ilog2());
            let skip = size.ilog2().saturating_sub(SMALL.ilog2());
            if let Some(mip) = small.get(level.saturating_sub(skip) as usize) {
                let width = (size >> level) as usize;
                IMPOSTOR_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return sample(mip, width, side);
            }
        }
        IMPOSTOR_MISSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (image, _) = load_one(&i.entries, &i.assets, entry);
        let level = image.size.ilog2().saturating_sub(side.ilog2());
        let width = (image.size >> level) as usize;
        sample(&image.frames[0][level as usize], width, side)
    }

    /// chiacraft (cover-batch, 12-10, `core:cover_texels_batch`): the small mips `impostor_texels`
    /// will want for `ids`, decoded at once for every one not yet uploaded: in parallel, each whole
    /// picture dropped as soon as its mips of `SMALL` px and less are kept. Read one at a time,
    /// each a whole read and decode thrown away, the far cover's join step took 92-376 ms, and
    /// 29-34 s on a 5090 short of memory (1.6M page faults). Returns how many were decoded.
    pub(super) fn impostor_prefetch(&self, ids: impl IntoIterator<Item = u32>) -> usize {
        let todo: Vec<u32> = {
            let i = self.inner.borrow();
            let mut todo: Vec<u32> = ids
                .into_iter()
                .filter_map(|id| i.ids.get(id as usize).copied())
                .filter(|&e| i.entries[e as usize].small.is_empty() && !i.prefetched.contains_key(&e))
                .collect();
            todo.sort_unstable();
            todo.dedup();
            todo
        };
        if todo.is_empty() {
            return 0;
        }
        let decoded: Vec<(u32, u32, Vec<Vec<u8>>)> = {
            let i = self.inner.borrow();
            let (entries, assets) = (&i.entries, &i.assets);
            todo.par_iter()
                .map(|&e| {
                    let (image, _) = load_one(entries, assets, e);
                    let small = image
                        .frames
                        .first()
                        .map_or_else(Vec::new, |mips| small_mips(mips, image.size));
                    (e, image.size, small)
                })
                .collect()
        };
        let n = decoded.len();
        let mut i = self.inner.borrow_mut();
        for (e, size, small) in decoded {
            i.prefetched.insert(e, (size, small));
        }
        n
    }

    /// Block textures `ids` loaded now: a mesh about to be drawn uses them.
    pub fn ensure_blocks(&self, gpu: &mut dyn Backend, ids: impl IntoIterator<Item = u32>) {
        {
            let mut i = self.inner.borrow_mut();
            for id in ids {
                let Some(&e) = i.ids.get(id as usize) else { continue };
                let en = &mut i.entries[e as usize];
                if en.frames.is_empty() && !en.requested {
                    en.requested = true;
                    i.requests.push(e);
                }
            }
        }
        self.load_requested(gpu);
    }

    /// Loads everything asked for since the last call: files read and decoded in parallel, then
    /// uploaded.
    pub fn load_requested(&self, gpu: &mut dyn Backend) {
        let mut i = self.inner.borrow_mut();
        // chiacraft (join-textures, 12-10, `core:join_textures_async`): while the world opens, read
        // and decoded off the main thread (`Background`).
        let opening = crate::chiacraft::join_timeline::active() && join_textures_async();
        let mut came: Option<(Vec<Loaded>, std::time::Instant)> = None;
        if let Some(bg) = &i.background {
            // 12-11: never waited for, in the opening or after it. Waited for once the world was
            // open, the join's preload (`load_all`, 1958 textures, out when the screens closed)
            // held the first frame in the world 179 and 515 ms on the laptop (tlJT1ac, tlJT1bc).
            // Its textures are those not drawn yet: until in, one drawn is blank, as any texture
            // before it has loaded.
            let got = match bg.rx.try_recv() {
                Ok(v) => Some(Some(v)),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(None),
            };
            if let Some(got) = got {
                let bg = i.background.take().expect("checked above");
                match got {
                    Some(v) if !opening => {
                        // After the opening: up a slice a frame (below).
                        log::info!(
                            "join textures: {} read off the main thread came {:.0} ms after it was asked, after the opening; up a slice a frame",
                            v.len(),
                            bg.started.elapsed().as_secs_f64() * 1e3
                        );
                        i.upload_queue.extend(v);
                        i.upload_preload |= bg.preload;
                    }
                    Some(v) => {
                        if bg.preload {
                            i.preloaded = true;
                        }
                        came = Some((v, bg.started));
                    }
                    // Its thread died: read here instead.
                    None => {
                        i.requests.extend(bg.ids);
                        i.preload_waiting |= bg.preload;
                    }
                }
            }
        }
        if opening && i.background.is_none() && !i.requests.is_empty() {
            let ids = std::mem::take(&mut i.requests);
            let n = i.entries.len();
            if i.background_from.as_ref().is_none_or(|(m, _)| *m != n) {
                let from = std::sync::Arc::new((i.entries.iter().map(entry_source).collect::<Vec<_>>(), i.assets.clone()));
                i.background_from = Some((n, from));
            }
            let from = i.background_from.as_ref().expect("set above").1.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            let job = ids.clone();
            let spawned = std::thread::Builder::new()
                .name("join textures".into())
                .spawn(move || {
                    let _ = tx.send(join_pool().install(|| load(&from.0, &from.1, &job)));
                });
            match spawned {
                Ok(_) => {
                    let preload = std::mem::take(&mut i.preload_waiting);
                    i.background = Some(Background { ids, preload, started: std::time::Instant::now(), rx });
                }
                Err(_) => i.requests = ids,
            }
        }
        if !opening && i.background_from.is_some() && i.background.is_none() {
            i.background_from = None;
        }
        // chiacraft (join-textures, 12-11): a slice of a batch that came after the opening.
        let mut sliced = 0;
        if !i.upload_queue.is_empty() {
            let _p = crate::diag::part("textures: upload a slice");
            let t = std::time::Instant::now();
            while let Some(l) = i.upload_queue.pop_front() {
                upload(gpu, &mut i, l);
                sliced += 1;
                if t.elapsed() >= UPLOAD_SLICE {
                    break;
                }
            }
            if i.upload_queue.is_empty() && std::mem::take(&mut i.upload_preload) {
                i.preloaded = true;
            }
        }
        // While a batch is out, the rest wait for the next (the opening's frame goes on).
        let now = if opening { Vec::new() } else { std::mem::take(&mut i.requests) };
        // `load_all`'s all read here, or it asked for none.
        if (!opening || i.requests.is_empty()) && std::mem::take(&mut i.preload_waiting) {
            i.preloaded = true;
        }
        if now.is_empty() && came.is_none() {
            if sliced > 0 {
                i.generation = next_generation();
                i.glow_dirty = true;
                drop(i);
                self.flush_glow(gpu);
            }
            return;
        }
        let t = std::time::Instant::now();
        let p = crate::diag::part("textures: load");
        let mut loaded = load(&i.entries, &i.assets, &now);
        if let Some((v, started)) = came {
            crate::chiacraft::join_timeline::mark(format_args!(
                "textures: {} read and decoded off the main thread in {:.0} ms",
                v.len(),
                started.elapsed().as_secs_f64() * 1e3
            ));
            loaded.extend(v);
        }
        let n = loaded.len();
        for l in loaded {
            upload(gpu, &mut i, l);
        }
        drop(p);
        i.generation = next_generation();
        i.glow_dirty = true;
        drop(i);
        let _p = crate::diag::part("textures: glow");
        self.flush_glow(gpu);
        log::debug!(target: "load", "loaded {n} textures in {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    }

    fn flush_glow(&self, gpu: &mut dyn Backend) {
        let mut i = self.inner.borrow_mut();
        if !std::mem::take(&mut i.glow_dirty) {
            return;
        }
        let need = i.glow_map.len().max(1);
        if need > i.glow_capacity {
            gpu.destroy_buffer(i.glow_buffer);
            i.glow_capacity = need.next_power_of_two();
            i.glow_buffer = gpu.create_buffer(i.glow_capacity as u64 * 4, usage::STORAGE, "glow map");
        }
        let mut words = i.glow_map.clone();
        words.resize(i.glow_capacity, u32::MAX);
        gpu.write_buffer(i.glow_buffer, 0, bytemuck::cast_slice(&words));
        let need = i.mat_map.len().max(3);
        if need > i.mat_capacity {
            let old = i.mat_buffer;
            i.mat_retired.push((old, MAT_RETIRE_FRAMES));
            i.mat_capacity = need.next_power_of_two();
            i.mat_buffer = gpu.create_buffer(i.mat_capacity as u64 * 4, usage::STORAGE, "material map");
        }
        let mut words = i.mat_map.clone();
        words.resize(i.mat_capacity, u32::MAX);
        gpu.write_buffer(i.mat_buffer, 0, bytemuck::cast_slice(&words));
    }

    /// The world shader's tables, per texture id. `info`: four words, nothing read past them or
    /// worked out from the table's length (on macOS, MoltenVK, `arrayLength` came back longer
    /// than it, and every block drew in one flat color): static -> (index, 0, size, mean), animated
    /// -> (offset into `frames`, count | total ticks << 16 | interpolate << 31, size, mean). The mean is RGB888 or zero when unavailable.
    /// `frames`: animation frames (index | ticks << 16).
    pub fn world_tables(&self) -> (Vec<u32>, Vec<u32>) {
        let i = self.inner.borrow();
        let mut info: Vec<u32> = Vec::with_capacity(i.ids.len() * 4);
        let mut frames: Vec<u32> = Vec::new();
        for &e in &i.ids {
            let en = &i.entries[e as usize];
            let size = if en.frames.is_empty() { 16 } else { en.size.max(1) };
            let mean = cover_mean(size, &en.small);
            match (&en.anim, en.frames.is_empty()) {
                (Some(a), false) if !a.frames.is_empty() => {
                    let total: u32 = a.frames.iter().map(|f| f.1).sum::<u32>().min(0x7FFF);
                    info.extend([frames.len() as u32, a.frames.len() as u32 | total << 16 | (a.interpolate as u32) << 31, size, mean]);
                    frames.extend(
                        a.frames
                            .iter()
                            .map(|&(f, ticks)| en.frames[f as usize % en.frames.len()] | ticks.min(0xFFFF) << 16),
                    );
                }
                (_, false) => info.extend([en.frames[0], 0, size, mean]),
                (_, true) => info.extend([self.blank.1, 0, size, 0]),
            }
        }
        // An empty storage buffer can't be bound.
        if frames.is_empty() {
            frames.push(0);
        }
        (info, frames)
    }

    /// Takes assets that may have changed on disk: block, item and particle lists and connected
    /// textures are built again, but a texture whose files did not change keeps its images, so
    /// even a huge pack reloads at once. Loaded ones stay loaded.
    pub fn reload(&mut self, gpu: &mut dyn Backend, c: &Content, assets: &Assets) {
        let next = GameTextures::new(gpu, c, assets);
        let old = std::mem::replace(self, next);
        let blank = old.blank.0;
        let mut old = old.inner.into_inner();
        let loaded: FxHashMap<String, u32> = old
            .entries
            .iter()
            .enumerate()
            // Looks are composed again when next drawn.
            .filter(|(_, e)| !e.frames.is_empty() && e.source != Source::Look)
            .map(|(k, e)| (e.name.clone(), k as u32))
            .collect();
        let (mut kept, mut redo) = (0, 0);
        {
            let mut n = self.inner.borrow_mut();
            // Only what was loaded is compared; the rest loads fresh when first used anyway.
            let unchanged = |name: &str| {
                loaded
                    .get(name)
                    .is_some_and(|&o| assets::texture_stamp(assets, name) == old.entries[o as usize].stamp)
            };
            let entries = &n.entries;
            let same: Vec<bool> = entries
                .par_iter()
                .map(|e| match &e.source {
                    Source::File => unchanged(&e.name),
                    Source::Composite(parts) => loaded
                        .get(&e.name)
                        .is_some_and(|&o| composite_stamp(assets, entries, *parts) == old.entries[o as usize].stamp),
                    Source::Look => false,
                    // Made again when next asked for.
                    Source::Layers(_) | Source::Tinted(..) => false,
                })
                .collect();
            for k in 0..n.entries.len() {
                let Some(&o) = loaded.get(&n.entries[k].name) else { continue };
                if same[k] {
                    let (oe, ne) = (&mut old.entries[o as usize], &mut n.entries[k]);
                    (ne.frames, ne.glow, ne.mat, ne.images, ne.anim, ne.stamp, ne.size) = (
                        std::mem::take(&mut oe.frames),
                        std::mem::take(&mut oe.glow),
                        std::mem::take(&mut oe.mat),
                        std::mem::take(&mut oe.images),
                        oe.anim.take(),
                        oe.stamp,
                        oe.size,
                    );
                    // Keep the CPU mips with the unchanged GPU images. The far
                    // terrain atlases can reuse them immediately after a reload.
                    ne.small = std::mem::take(&mut oe.small);
                    let pairs: Vec<(u32, u32)> = ne
                        .frames
                        .iter()
                        .copied()
                        .zip(ne.glow.iter().copied())
                        .collect();
                    let mats: Vec<(u32, [u32; 3])> = ne
                        .frames
                        .iter()
                        .copied()
                        .zip(ne.mat.iter().copied())
                        .collect();
                    for (f, g) in pairs {
                        set_glow(&mut n.glow_map, f, g);
                    }
                    for (f, m) in mats {
                        set_mat(&mut n.mat_map, f, m);
                    }
                    kept += 1;
                } else {
                    n.entries[k].requested = true;
                    n.requests.push(k as u32);
                    redo += 1;
                }
            }
            n.glow_dirty = true;
        }
        for e in &mut old.entries {
            for t in e.images.drain(..) {
                gpu.destroy_texture(t);
            }
        }
        gpu.destroy_buffer(old.glow_buffer);
        {
            let mut n = self.inner.borrow_mut();
            n.mat_retired.append(&mut old.mat_retired);
            n.mat_retired.push((old.mat_buffer, MAT_RETIRE_FRAMES));
        }
        gpu.destroy_texture(blank);
        self.load_requested(gpu);
        self.flush_glow(gpu);
        RELOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        log::info!("textures reloaded: {redo} changed, {kept} kept");
    }
}

/// Frames a replaced material map buffer lives on (`Inner::mat_retired`): more than the frames in
/// flight and the frame that replaced it.
const MAT_RETIRE_FRAMES: u8 = 8;

/// A composite changes when any of its parts does.
fn composite_stamp(assets: &Assets, entries: &[Entry], parts: [u32; 4]) -> u64 {
    parts
        .iter()
        .fold(weft_noise::FNV, |h, &p| weft_noise::fnv_step(h, assets::texture_stamp(assets, &entries[p as usize].name)))
}

/// A stack's `layers` from their files: the same picture for its icon, its sprite in the hand
/// and on the ground.
pub fn layered(assets: &Assets, parts: &[(String, u32)]) -> assets::LoadedTexture {
    let loaded: Vec<assets::LoadedTexture> = parts
        .iter()
        .map(|(n, _)| assets::load_texture(assets, n))
        .collect();
    let refs: Vec<(&assets::LoadedTexture, u32)> = loaded.iter().zip(parts).map(|(l, p)| (l, p.1)).collect();
    assets::layered_texture(&refs)
}

/// Set on a `mat_map` normal word whose height map has depth (`MatMips::relief`); bindless
/// indices stay far below it. The prelude's `mat_at` masks it off, `mat_relief` reads it.
const MAT_RELIEF: u32 = 1 << 31;
/// Set with it where the height is drawn in steps (`MatMips::stepped`), read by `mat_stepped`.
const MAT_STEPPED: u32 = 1 << 30;
/// Bits 28–29 of the normal word, decoded by `mat_grain` in the shader prelude.
const MAT_GRAIN_U: u32 = 1 << 28;
const MAT_GRAIN_V: u32 = 2 << 28;

fn set_mat(map: &mut Vec<u32>, color: u32, mat: [u32; 3]) {
    let at = color as usize * 3;
    if at + 3 > map.len() {
        map.resize(at + 3, u32::MAX);
    }
    map[at..at + 3].copy_from_slice(&mat);
}

fn set_glow(map: &mut Vec<u32>, color: u32, glow: u32) {
    if color as usize >= map.len() {
        map.resize(color as usize + 1, u32::MAX);
    }
    map[color as usize] = glow;
}

/// Reads and prepares entries in parallel (composites and tinted copies read their sources again).
fn load(entries: &[Entry], assets: &Assets, ids: &[u32]) -> Vec<Loaded> {
    ids.par_iter()
        .map(|&e| {
            let en = &entries[e as usize];
            // A stack's look keeps its composed pixels too, for held items' texel boxes (chiacraft).
            if en.source == Source::Look {
                let pixels = super::stack_look::compose(&en.name, |n| assets::read_image(assets, n));
                let tex = pixels
                    .as_ref()
                    .map_or_else(assets::missing_texture, |(size, rgba)| assets::image_texture(*size, rgba.clone()));
                return Loaded { entry: e, tex, stamp: 0, pixels };
            }
            let (tex, stamp) = load_one(entries, assets, e);
            Loaded { entry: e, tex, stamp, pixels: None }
        })
        .collect()
}

/// `side` x `side` texels picked from mip `mip`, `width` px wide.
fn sample(mip: &[u8], width: usize, side: usize) -> Box<[[u8; 4]]> {
    (0..side * side)
        .map(|k| {
            let at = ((k / side * width / side) * width + (k % side * width / side)) * 4;
            mip[at..at + 4].try_into().unwrap()
        })
        .collect()
}

fn load_one(entries: &[Entry], assets: &Assets, e: u32) -> (LoadedTexture, u64) {
    let en = &entries[e as usize];
    match &en.source {
        Source::File => (assets::load_texture(assets, &en.name), assets::texture_stamp(assets, &en.name)),
        Source::Layers(parts) => (layered(assets, parts), 0),
        Source::Look => {
            let pixels = super::stack_look::compose(&en.name, |n| assets::read_image(assets, n));
            (pixels.map_or_else(assets::missing_texture, |(size, rgba)| assets::image_texture(size, rgba)), 0)
        }
        &Source::Composite(ids) => {
            let parts = ids.map(|p| assets::load_texture(assets, &entries[p as usize].name));
            (assets::composite_texture([&parts[0], &parts[1], &parts[2], &parts[3]]), composite_stamp(assets, entries, ids))
        }
        &Source::Tinted(of, rgb) => {
            let (mut tex, stamp) = load_one(entries, assets, of);
            let t = [(rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255];
            for px in tex
                .frames
                .iter_mut()
                .flatten()
                .flat_map(|m| m.chunks_exact_mut(4))
            {
                for k in 0..3 {
                    px[k] = (px[k] as u32 * t[k] / 255) as u8;
                }
            }
            (tex, stamp)
        }
    }
}

fn upload(gpu: &mut dyn Backend, i: &mut Inner, l: Loaded) {
    let size = l.tex.size;
    let label = &i.entries[l.entry as usize].name;
    let mut images = Vec::new();
    let mut frames = Vec::new();
    let mut glows = Vec::new();
    let mut mats = Vec::new();
    for (k, (mips, glow)) in l.tex.frames.iter().zip(&l.tex.glow).enumerate() {
        let compressed = gpu.try_compressed_albedo(size, mips, label);
        let t = compressed.unwrap_or_else(|| {
            let t = gpu.create_texture(
                &TextureDesc { width: size, height: size, mips: mips.len() as u32, format: Format::Rgba8Srgb, render_target: false },
                label,
            );
            for (m, data) in mips.iter().enumerate() {
                gpu.write_texture(t, m as u32, data);
            }
            t
        });
        let index = gpu.texture_index(t);
        images.push(t);
        let g = glow.as_ref().map_or(u32::MAX, |mask| {
            // RGBA when the mask marks flames (`assets::flame_mask`, chiacraft), else one byte.
            let format = if mask.len() == (size * size * 4) as usize { Format::Rgba8Unorm } else { Format::R8Unorm };
            let g = gpu.create_texture(&TextureDesc { width: size, height: size, mips: 1, format, render_target: false }, label);
            gpu.write_texture(g, 0, mask);
            images.push(g);
            gpu.texture_index(g)
        });
        set_glow(&mut i.glow_map, index, g);
        // Material maps: linear, with their own mips (`assets::mat_mips`: normals renormalised,
        // their spread folded into the roughness, ids by majority). The normal map's word carries
        // `MAT_RELIEF` when its height has depth, so parallax skips flat textures for free. The third
        // word is RTX Remix's `_sss` colour (linear, mean mips), none without the file: a texture
        // with only `_sss` keeps its first two none, as it had before.
        let m = l
            .tex
            .mat
            .get(k)
            .and_then(Option::as_ref)
            .map_or([u32::MAX; 3], |m| {
                let mips = assets::mat_mips(m, size);
                let mut upload = |chain: &Vec<Vec<u8>>| {
                    let t = gpu.create_texture(
                        &TextureDesc {
                            width: size,
                            height: size,
                            mips: chain.len() as u32,
                            format: Format::Rgba8Unorm,
                            render_target: false,
                        },
                        label,
                    );
                    for (level, data) in chain.iter().enumerate() {
                        gpu.write_texture(t, level as u32, data);
                    }
                    images.push(t);
                    gpu.texture_index(t)
                };
                let sss = mips.sss.as_ref().map_or(u32::MAX, &mut upload);
                if !m.lab {
                    return [u32::MAX, u32::MAX, sss];
                }
                let (s, n) = (upload(&mips.spec), upload(&mips.normal));
                let grain = match m.grain {
                    Some(assets::Grain::U) => MAT_GRAIN_U,
                    Some(assets::Grain::V) => MAT_GRAIN_V,
                    None => 0,
                };
                let relief = if mips.relief { MAT_RELIEF | if mips.stepped { MAT_STEPPED } else { 0 } } else { 0 };
                [s, n | relief | grain, sss]
            });
        set_mat(&mut i.mat_map, index, m);
        frames.push(index);
        glows.push(g);
        mats.push(m);
    }
    let small = l
        .tex
        .frames
        .first()
        .map_or_else(Vec::new, |mips| small_mips(mips, size));
    i.prefetched.remove(&l.entry);
    let en = &mut i.entries[l.entry as usize];
    en.small = small;
    for t in std::mem::replace(&mut en.images, images) {
        gpu.destroy_texture(t);
    }
    (en.frames, en.glow, en.mat, en.anim, en.stamp, en.requested, en.size, en.pixels) =
        (frames, glows, mats, l.tex.anim, l.stamp, false, size, l.pixels);
}
