//! World saves.
//!
//! Only cubes that changed after generation are written: the generator is deterministic, so an
//! untouched cube is cheaper to regenerate than to read back. Cubes go into region files of 8^3
//! cubes: a 512-entry (offset, length) header followed by LZ4 blobs appended at the end.
//!
//! Block states are stored as world ids. `ids.txt` maps them to names, so adding or removing mods
//! never shifts what is stored on disk; runtime ids are remapped through the palette on load.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use glam::{IVec2, IVec3};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::app::{Ctx, Request};
use crate::content::{AIR, Content};
use crate::screens::{BuildCx, Screen, back_button, bound_button, button, frame, label, on_off};
use crate::ui::text::{self, Arg};
use crate::ui::{Kind, Style, Ui};
use crate::world::Cube;

const REGION: i32 = 8;
/// chiacraft (headers-ahead): a region's side in cubes, for the server's read-ahead order.
pub const REGION_CUBES: i32 = REGION;
const ENTRIES: usize = (REGION * REGION * REGION) as usize;
/// chiacraft (joinwelcome): region files kept open (`Storage::keep_region`). chiacraft
/// (region-lru, 12-09): with `core:region_lru` it is `regions_open()` instead.
const REGIONS_OPEN: usize = 128;

/// chiacraft (region-lru, 12-09, `core:region_lru`, on): the open regions are let go least
/// recently used first, up to `regions_open()`; 0: the oldest opened first, at most 128, as
/// before (R1 opened about 400 regions in a 20 s leg, regions still in view opened again).
fn region_lru() -> bool {
    crate::config::try_by_name("core:region_lru").is_none_or(|id| crate::config::get(id) > 0.5)
}

/// chiacraft (region-lru): how many region files stay open with `core:region_lru`: 1024 (256 on
/// Android, where a process often has 1024 files in all), fewer if the file limit is low. A
/// region open to read holds one handle, one opened for saves three. On Unix the soft limit of
/// open files is raised to the hard one first (macOS: at most 10240; its default soft limit is
/// 256, too few for 128 writable regions already).
fn regions_open() -> usize {
    static CAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        let want = if cfg!(target_os = "android") { 256 } else { 1024 };
        #[cfg(unix)]
        let want = {
            // SAFETY: plain calls on a struct we own.
            let mut lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } == 0 {
                let mut to = lim.rlim_max;
                if cfg!(target_os = "macos") {
                    to = to.min(10240);
                }
                if to > lim.rlim_cur {
                    let raised = libc::rlimit { rlim_cur: to, rlim_max: lim.rlim_max };
                    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raised) } == 0 {
                        lim.rlim_cur = to;
                    }
                }
                // Room for everything else (512), and two handles a region on average.
                #[allow(clippy::unnecessary_cast)] // rlim_t is not u64 on every target
                let fit = (lim.rlim_cur as u64).saturating_sub(512) / 2;
                (fit as usize).clamp(REGIONS_OPEN, want)
            } else {
                REGIONS_OPEN
            }
        };
        log::info!("region files kept open: at most {want}");
        want
    })
}

/// chiacraft (region-lru, 12-09): region files opened since the last `far readers` line, by kind:
/// for a header alone (`REGION_OPEN_HEADER`), to read, to write; and of all, those opened again
/// after being let go (`REGION_OPEN_REOPEN`).
pub static REGION_OPEN_KINDS: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];
pub const REGION_OPEN_HEADER: usize = 0;
pub const REGION_OPEN_READ: usize = 1;
pub const REGION_OPEN_WRITE: usize = 2;
pub const REGION_OPEN_REOPEN: usize = 3;

fn count_open(kind: usize) {
    REGION_OPEN_KINDS[kind].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// chiacraft (region-lru, 12-09, `core:region_header_handover`, on): the header threads open a
/// region to read its header as a reader would (`OpenedRegion::open_for_header`) and, if it has
/// saved cubes, put it in, so the far readers don't open it again; 0: the header read through a
/// handle of its own, closed after, as before.
pub fn region_header_handover() -> bool {
    crate::config::try_by_name("core:region_header_handover").is_none_or(|id| crate::config::get(id) > 0.5)
}

/// Save layout version: worlds of another one are not opened (no conversions before release).
pub const SAVE_FORMAT: u32 = 3;

/// chiacraft (cubesave): `world.txt` of the world in `dir` written whole (`WorldMeta::write_text`):
/// a crash in the middle must not leave half of it.
fn write_world_text(dir: &Path, s: String) {
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join("world.new");
    if let Err(e) = std::fs::write(&tmp, s).and_then(|_| std::fs::rename(&tmp, dir.join("world.txt"))) {
        log::error!("saving world info: {e}");
    }
}

#[derive(Clone, Debug)]
pub struct WorldMeta {
    pub dir: PathBuf,
    /// `SAVE_FORMAT` of the build that wrote it.
    pub format: u32,
    pub name: String,
    pub seed: u64,
    pub last_played: u64,
    pub times: Vec<(String, u64)>,
    /// What `/time` moved each dimension's time of day by.
    pub day_offsets: Vec<(String, i64)>,
    /// Each dimension's weather by name, and the tick it changes.
    pub weather: Vec<(String, String, u64)>,
    /// Timers on each dimension (`Host::timer`): when, the event, its value.
    pub timers: Vec<(String, u64, String, Vec<u8>)>,
    /// Players given a permission level: their key and the level.
    pub ops: Vec<(String, u32)>,
    /// Area edits per dimension (`server::area::AreaFill::spec`), in order.
    pub edits: Vec<(String, String)>,
    /// Cubes kept loaded per dimension (`server::forced`).
    pub forced: Vec<(String, String)>,
    pub next_entity: u64,
    /// The world's settings (`config_scope::WORLD`: game rules, `/rule`).
    pub configs: Vec<(String, f64)>,
    /// Mods (id, version) the world was last played with.
    pub mods: Vec<(String, String)>,
    /// Data packages (chiacraft): id and hash (hex) of the exact package it was last played with.
    pub packages: Vec<(String, String)>,
    /// The world's key (chiacraft, `world_address`): its random index (none until the world first
    /// needs its key) and generation, and when the world was made.
    pub key_index: Option<u32>,
    pub key_generation: u32,
    pub created: u64,
    /// What a player new to the world starts in.
    pub game_mode: crate::world::GameMode,
    /// Its owner may use commands (the player on this machine; a server's operators are `ops`).
    pub cheats: bool,
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl WorldMeta {
    pub fn load(dir: &Path) -> Option<WorldMeta> {
        let src = std::fs::read_to_string(dir.join("world.txt")).ok()?;
        let mut m = WorldMeta {
            dir: dir.to_path_buf(),
            format: 1,
            name: String::new(),
            seed: 0,
            last_played: 0,
            times: Vec::new(),
            day_offsets: Vec::new(),
            ops: Vec::new(),
            weather: Vec::new(),
            timers: Vec::new(),
            edits: Vec::new(),
            forced: Vec::new(),
            next_entity: 1,
            configs: Vec::new(),
            mods: Vec::new(),
            packages: Vec::new(),
            key_index: None,
            key_generation: 0,
            created: 0,
            game_mode: crate::world::GameMode::SURVIVAL,
            cheats: true,
        };
        for (_, k, v) in crate::kv::pairs(&src) {
            match k {
                "name" => m.name = v.to_string(),
                "format" => m.format = v.parse().unwrap_or(1),
                "seed" => m.seed = v.parse().unwrap_or(0),
                "last_played" => m.last_played = v.parse().unwrap_or(0),
                "next_entity" => m.next_entity = v.parse().unwrap_or(1),
                "key_index" => m.key_index = v.parse().ok(),
                "key_generation" => m.key_generation = v.parse().unwrap_or(0),
                "created" => m.created = v.parse().unwrap_or(0),
                "game_mode" => m.game_mode = crate::world::GameMode::parse(v).unwrap_or_default(),
                "cheats" => m.cheats = v != "false",
                _ => {
                    if let Some(d) = k.strip_prefix("weather.") {
                        let w: Vec<&str> = v.split_whitespace().collect();
                        match w[..] {
                            [name, until] => m
                                .weather
                                .push((d.to_string(), name.to_string(), until.parse().unwrap_or(0))),
                            // chiacraft's worlds from before weather by name: rain, thunder, until.
                            [rain, thunder, until] => {
                                let name = match (rain, thunder) {
                                    (_, "1") => "core:thunder",
                                    ("1", _) => "core:rain",
                                    _ => "core:clear",
                                };
                                m.weather
                                    .push((d.to_string(), name.to_string(), until.parse().unwrap_or(0)));
                            }
                            _ => {}
                        }
                    } else if let Some(d) = k.strip_prefix("timer.") {
                        let d = d.rsplit_once('.').map_or(d, |(d, _)| d);
                        let w: Vec<&str> = v.split_whitespace().collect();
                        if let [at, event, ref data @ ..] = w[..] {
                            let data = data.first().unwrap_or(&"");
                            let bytes = (0..data.len() / 2)
                                .filter_map(|i| u8::from_str_radix(&data[i * 2..i * 2 + 2], 16).ok())
                                .collect();
                            m.timers
                                .push((d.to_string(), at.parse().unwrap_or(0), event.to_string(), bytes));
                        }
                    } else if let Some(key) = k.strip_prefix("op.") {
                        m.ops.push((key.to_string(), v.parse().unwrap_or(0)));
                    } else if let Some(d) = k.strip_prefix("day_offset.") {
                        m.day_offsets.push((d.to_string(), v.parse().unwrap_or(0)));
                    } else if let Some(d) = k.strip_prefix("time.") {
                        m.times.push((d.to_string(), v.parse().unwrap_or(0)));
                    } else if let Some(d) = k.strip_prefix("edit.") {
                        // `edit.<dimension>.<n>`: the dimension's name has a colon, not a dot.
                        let d = d.rsplit_once('.').map_or(d, |(d, _)| d);
                        m.edits.push((d.to_string(), v.to_string()));
                    } else if let Some(d) = k.strip_prefix("forced.") {
                        let d = d.rsplit_once('.').map_or(d, |(d, _)| d);
                        m.forced.push((d.to_string(), v.to_string()));
                    } else if let Some(r) = k.strip_prefix("config.") {
                        m.configs.push((r.to_string(), v.parse().unwrap_or(0.0)));
                    } else if let Some(id) = k.strip_prefix("mod.") {
                        m.mods.push((id.to_string(), v.to_string()));
                    } else if let Some(id) = k.strip_prefix("package.") {
                        m.packages.push((id.to_string(), v.to_string()));
                    }
                }
            }
        }
        Some(m)
    }

    pub fn save(&self) {
        self.write_text(self.text());
    }

    /// chiacraft (cubesave, 12-08): `world.txt` as `save` writes it (`write_text`), made under the
    /// storage lock and written without it (`flush_shared`).
    pub fn text(&self) -> String {
        let mut s = format!(
            "format = {}\nname = {}\nseed = {}\nlast_played = {}\nnext_entity = {}\n",
            self.format, self.name, self.seed, self.last_played, self.next_entity
        );
        if let Some(i) = self.key_index {
            s.push_str(&format!("key_index = {i}\nkey_generation = {}\ncreated = {}\n", self.key_generation, self.created));
        }
        for (d, weather, until) in &self.weather {
            s.push_str(&format!("weather.{d} = {weather} {until}\n"));
        }
        for (i, (d, at, event, data)) in self.timers.iter().enumerate() {
            let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
            s.push_str(&format!(
                "timer.{d}.{i} = {at} {event} {hex}
"
            ));
        }
        for (key, level) in &self.ops {
            s.push_str(&format!("op.{key} = {level}\n"));
        }
        for (d, t) in &self.day_offsets {
            s.push_str(&format!("day_offset.{d} = {t}\n"));
        }
        for (d, t) in &self.times {
            s.push_str(&format!("time.{d} = {t}\n"));
        }
        for (i, (d, e)) in self.edits.iter().enumerate() {
            s.push_str(&format!("edit.{d}.{i} = {e}\n"));
        }
        for (i, (d, f)) in self.forced.iter().enumerate() {
            s.push_str(&format!("forced.{d}.{i} = {f}\n"));
        }
        for (r, v) in &self.configs {
            s.push_str(&format!("config.{r} = {v}\n"));
        }
        for (id, v) in &self.mods {
            s.push_str(&format!("mod.{id} = {v}\n"));
        }
        for (id, h) in &self.packages {
            s.push_str(&format!("package.{id} = {h}\n"));
        }
        s.push_str(&format!("game_mode = {}\ncheats = {}\n", self.game_mode.name(), self.cheats));
        s
    }

    /// `world.txt` written whole: a crash in the middle must not leave half of it.
    pub fn write_text(&self, s: String) {
        write_world_text(&self.dir, s);
    }

    /// Code mods the world was played with that are not loaded now, as "id version". Its data
    /// packages are `modloader::for_world`'s.
    pub fn missing_mods(&self, c: &Content) -> Vec<String> {
        let package = |id: &str| self.packages.iter().any(|(p, _)| p == id);
        self.mods
            .iter()
            .filter(|(id, _)| !package(id) && !c.mods.iter().any(|m| &m.id == id))
            .map(|(id, v)| format!("{id} {v}"))
            .collect()
    }
}

pub fn list(saves: &Path) -> Vec<WorldMeta> {
    let mut v: Vec<WorldMeta> = std::fs::read_dir(saves)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| WorldMeta::load(&e.path()))
        .collect();
    v.sort_by(|a, b| b.last_played.cmp(&a.last_played));
    v
}

pub fn create(saves: &Path, name: &str, seed: u64) -> WorldMeta {
    let base = folder_name(name);
    let mut dir = saves.join(&base);
    let mut n = 1;
    while dir.exists() {
        n += 1;
        dir = saves.join(format!("{base}_{n}"));
    }
    let m = WorldMeta {
        dir,
        format: SAVE_FORMAT,
        name: name.to_string(),
        seed,
        last_played: now_secs(),
        times: Vec::new(),
        day_offsets: Vec::new(),
        ops: Vec::new(),
        weather: Vec::new(),
        timers: Vec::new(),
        edits: Vec::new(),
        forced: Vec::new(),
        next_entity: 1,
        configs: Vec::new(),
        mods: Vec::new(),
        packages: Vec::new(),
        key_index: Some(crate::world_address::random_index()),
        key_generation: 0,
        created: now_secs(),
        game_mode: crate::world::GameMode::SURVIVAL,
        cheats: true,
    };
    m.save();
    m
}

/// The folder `create` gives a world called `name`, if it is free.
fn folder_name(name: &str) -> String {
    let base: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if base.is_empty() { "world".to_string() } else { base }
}

/// Whether this is the world a new one called the same would overwrite: one in the folder of its
/// own name. A folder somebody renamed or copied a world into still has the name inside, and
/// isn't to go because of it.
pub fn in_own_folder(w: &WorldMeta) -> bool {
    w.dir
        .file_name()
        .is_some_and(|f| f.to_string_lossy() == folder_name(&w.name))
}

/// Seed from user text: numbers are used as is, anything else is hashed.
/// A seed the way `parse_seed` takes it back.
pub fn shown_seed(seed: u64) -> String {
    (seed as i64).to_string()
}

pub fn parse_seed(s: &str) -> u64 {
    let s = s.trim();
    if s.is_empty() {
        return weft_noise::mix(now_secs() ^ (std::process::id() as u64) << 32);
    }
    s.parse::<i64>().map(|v| v as u64).unwrap_or_else(|_| {
        crate::world::mix(
            s.bytes()
                .fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64)),
        )
    })
}

// ---------------------------------------------------------------- id table

/// What a saved block shows as while its mod or package is missing (registered by the
/// `packages` mod; air without it). The save keeps the block's real name.
pub const UNKNOWN_BLOCK: &str = "packages:unknown";

pub struct IdTable {
    names: Vec<String>,
    to_runtime: Vec<u32>,
    to_world: FxHashMap<u32, u32>,
    /// World ids whose names no loaded content has.
    missing: FxHashSet<u32>,
    /// The runtime state they show as.
    unknown: u32,
    dirty: bool,
}

impl IdTable {
    pub fn load(dir: &Path, c: &Content) -> IdTable {
        let names: Vec<String> = std::fs::read_to_string(dir.join("ids.txt"))
            .map(|s| s.lines().map(str::to_string).collect())
            .unwrap_or_default();
        let unknown = c.state_by_name(UNKNOWN_BLOCK).unwrap_or(AIR);
        let mut missing = FxHashSet::default();
        let to_runtime: Vec<u32> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                // Earlier saves filled a large block's other cells with directional placeholders.
                // The owner's shape reconstructs those entries when its cube loads.
                if n == "core:covered" || n.starts_with("core:covered[") {
                    return AIR;
                }
                c.state_by_name(n).unwrap_or_else(|| {
                    missing.insert(i as u32);
                    unknown
                })
            })
            .collect();
        if !missing.is_empty() {
            let mut list: Vec<&str> = missing
                .iter()
                .map(|&w| names[w as usize].as_str())
                .collect();
            list.sort();
            let shown = if unknown == AIR { "air" } else { "unknown blocks, keeping their names" };
            log::warn!("world contains {} block states from missing mods or packages (shown as {shown}): {}", list.len(), list.join(", "));
        }
        let to_world = to_runtime
            .iter()
            .enumerate()
            .filter(|(i, r)| !missing.contains(&(*i as u32)) && (**r != AIR || names[*i] == "core:air"))
            .map(|(i, &r)| (r, i as u32))
            .collect();
        IdTable { names, to_runtime, to_world, missing, unknown, dirty: false }
    }

    pub fn world_id(&mut self, c: &Content, runtime: u32) -> u32 {
        if let Some(&w) = self.to_world.get(&runtime) {
            return w;
        }
        let w = self.names.len() as u32;
        self.names.push(c.state_name(runtime));
        self.to_runtime.push(runtime);
        self.to_world.insert(runtime, w);
        self.dirty = true;
        w
    }

    /// chiacraft: world ids to runtime ones as they are now (`DimTops::set_runtime`).
    pub fn runtime_table(&self) -> std::sync::Arc<Vec<u32>> {
        std::sync::Arc::new(self.to_runtime.clone())
    }

    /// chiacraft (lodstall, 12-05): this run's ids to world ids as they are now
    /// (`DimTops::set_world`).
    pub fn world_table(&self) -> std::sync::Arc<FxHashMap<u32, u32>> {
        std::sync::Arc::new(self.to_world.clone())
    }

    pub fn runtime_id(&self, world: u32) -> u32 {
        self.to_runtime.get(world as usize).copied().unwrap_or(AIR)
    }

    pub fn save(&mut self, dir: &Path) {
        if let Some((path, text)) = self.take_dirty(dir) {
            let _ = std::fs::write(path, text);
        }
    }

    /// chiacraft (cubesave): `ids.txt` to write, if it changed, marked written.
    fn take_dirty(&mut self, dir: &Path) -> Option<(PathBuf, String)> {
        std::mem::take(&mut self.dirty).then(|| (dir.join("ids.txt"), self.names.join("\n")))
    }
}

/// chiacraft (lod-ab, 11-28): biomes are stored as world ids too, by `biomes.txt`, as blocks by
/// `ids.txt`. Runtime biome ids go in name order and shift whenever a biome is added (four
/// import-only ones once turned every saved ocean after them into mangrove swamp: far water and
/// tints of the wrong biome). Only appended to; a world saved before it has none and takes the
/// biomes' order of the moment as its own (no old-save logic).
pub struct BiomeIds {
    names: Vec<String>,
    /// World id to runtime id, `NO_BIOME` where no loaded content has the name.
    to_runtime: Vec<u16>,
    /// Runtime id to world id.
    to_world: Vec<u16>,
    dirty: bool,
}

/// A saved biome no loaded content has: read as the first biome (cubes) or none (far columns).
pub const NO_BIOME: u16 = u16::MAX;

impl BiomeIds {
    pub fn load(dir: &Path, c: &Content) -> BiomeIds {
        let read = std::fs::read_to_string(dir.join("biomes.txt")).ok();
        let mut names: Vec<String> = read
            .as_deref()
            .map(|s| s.lines().map(str::to_string).collect())
            .unwrap_or_default();
        let mut dirty = read.is_none();
        let runtime: FxHashMap<&str, u16> = c
            .biomes
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.as_str(), i as u16))
            .collect();
        for b in &c.biomes {
            if !names.contains(&b.name) {
                names.push(b.name.clone());
                dirty = true;
            }
        }
        let to_runtime: Vec<u16> = names
            .iter()
            .map(|n| runtime.get(n.as_str()).copied().unwrap_or(NO_BIOME))
            .collect();
        let mut to_world = vec![0u16; c.biomes.len()];
        for (w, &r) in to_runtime.iter().enumerate() {
            if r != NO_BIOME {
                to_world[r as usize] = w as u16;
            }
        }
        let gone: Vec<&str> = names
            .iter()
            .zip(&to_runtime)
            .filter(|(_, r)| **r == NO_BIOME)
            .map(|(n, _)| n.as_str())
            .collect();
        if !gone.is_empty() {
            log::warn!("world contains {} biomes no loaded content has (read as none): {}", gone.len(), gone.join(", "));
        }
        BiomeIds { names, to_runtime, to_world, dirty }
    }

    /// World id to runtime id, for each world id (`NO_BIOME` for a missing one).
    pub fn runtime_table(&self) -> std::sync::Arc<Vec<u16>> {
        std::sync::Arc::new(self.to_runtime.clone())
    }

    /// Runtime id to world id, for each runtime id.
    pub fn world_table(&self) -> std::sync::Arc<Vec<u16>> {
        std::sync::Arc::new(self.to_world.clone())
    }

    pub fn save(&mut self, dir: &Path) {
        if let Some((path, text)) = self.take_dirty(dir) {
            let _ = std::fs::write(path, text);
        }
    }

    /// chiacraft (cubesave): `biomes.txt` to write, if it changed, marked written.
    fn take_dirty(&mut self, dir: &Path) -> Option<(PathBuf, String)> {
        std::mem::take(&mut self.dirty).then(|| (dir.join("biomes.txt"), self.names.join("\n")))
    }
}

// ---------------------------------------------------------------- region files

struct Region {
    /// chiacraft (region-ro, 12-08, `core:region_read_only`): None while the region is open only
    /// to read (`Region::open_read`); opened, with `writer`, at its first save (`writable`).
    file: Option<File>,
    /// chiacraft (joinwelcome, 12-05): a handle of its own for reads made without the storage
    /// lock (`PendingRead`), positional, so the writes' file position is never moved by them.
    reader: std::sync::Arc<File>,
    header: Vec<(u32, u32)>,
    /// chiacraft (cubesave, 12-08): a handle for writes made without the storage lock
    /// (`PendingWrite`), positional. None while open only to read (`file`).
    writer: Option<std::sync::Arc<File>>,
    /// chiacraft (cubesave): where the next cube goes: the file's end, and past it the places
    /// given to writes still being made.
    end: u64,
    /// chiacraft (region-lru): when it was last used (`Storage::region_tick`).
    used: u64,
}

/// chiacraft (joinwelcome, 12-05): a region file opened without the storage lock
/// (`Storage::plan_read`), put in with `Storage::install_region`.
pub struct OpenedRegion {
    region: Region,
    len: u64,
    path: PathBuf,
}

/// chiacraft (region-ro, 12-08): the steps of opening a region file, for the far readers' timing:
/// its folder made, the file opened to read and write, its header read, the handle for reads
/// without the lock, the one for writes without it; or, open only to read, its one handle.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OpenStep {
    Dir,
    OpenRw,
    Header,
    Reader,
    Writer,
    OpenRo,
}

/// chiacraft (region-ro, 12-08, `core:region_read_only`, on): a region opened to read a cube
/// (far readers, cube loads) opens one handle, read only: no folder made, no write access asked.
/// Its write handles open at its first save (`Storage::save_open_plan`, `install_region`). On
/// Windows every open with write access, and every close after one, is scanned by Defender: two
/// games opening hundreds of regions three handles each (two writable) waited seconds per open
/// with the disk idle (pair R, 12-08). 0: three handles, two writable, as before.
fn region_read_only() -> bool {
    crate::config::try_by_name("core:region_read_only").is_none_or(|id| crate::config::get(id) > 0.5)
}

impl OpenedRegion {
    /// Open to read and write, for a save.
    pub fn open(path: PathBuf) -> std::io::Result<OpenedRegion> {
        count_open(REGION_OPEN_WRITE);
        let (region, len) = Region::open_plain(&path, &mut |_| {})?;
        Ok(OpenedRegion { region, len, path })
    }

    /// Open to read a cube: read only with `core:region_read_only`, else as `open`. `step`: each
    /// step as it begins (`OpenStep`).
    pub fn open_to_read(path: PathBuf, step: &mut dyn FnMut(OpenStep)) -> std::io::Result<OpenedRegion> {
        count_open(REGION_OPEN_READ);
        Self::open_reading(path, step)
    }

    /// chiacraft (region-lru, `core:region_header_handover`): `open_to_read` for a header thread,
    /// which hands the region over (`Storage::install_region`) when it has saved cubes.
    pub fn open_for_header(path: PathBuf) -> std::io::Result<OpenedRegion> {
        count_open(REGION_OPEN_HEADER);
        Self::open_reading(path, &mut |_| {})
    }

    fn open_reading(path: PathBuf, step: &mut dyn FnMut(OpenStep)) -> std::io::Result<OpenedRegion> {
        let (region, len) = if region_read_only() { Region::open_read(&path, step)? } else { Region::open_plain(&path, step)? };
        Ok(OpenedRegion { region, len, path })
    }

    /// chiacraft (region-lru): its saved cubes, one bit each, from its header.
    pub fn mask(&self) -> SavedMask {
        mask_of(self.region.header.iter().map(|h| h.1))
    }
}

impl Region {
    fn open(path: &Path) -> std::io::Result<Region> {
        let (mut region, len) = Self::open_plain(path, &mut |_| {})?;
        region.compact(path, len)?;
        Ok(region)
    }

    /// `open` but for its compaction (which writes, so only under the storage lock).
    fn open_plain(path: &Path, step: &mut dyn FnMut(OpenStep)) -> std::io::Result<(Region, u64)> {
        step(OpenStep::Dir);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        step(OpenStep::OpenRw);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        let len = file.metadata()?.len();
        step(OpenStep::Header);
        let header = if len >= (ENTRIES * 8) as u64 {
            read_entries(&mut file)?
        } else {
            file.write_all(&vec![0u8; ENTRIES * 8])?;
            vec![(0u32, 0u32); ENTRIES]
        };
        step(OpenStep::Reader);
        let reader = std::sync::Arc::new(File::open(path)?);
        step(OpenStep::Writer);
        let writer = Some(std::sync::Arc::new(OpenOptions::new().write(true).open(path)?));
        let end = file.metadata()?.len();
        Ok((Region { file: Some(file), reader, header, writer, end, used: 0 }, len))
    }

    /// chiacraft (region-ro, 12-08): open only to read (`region_read_only`): one handle, read only,
    /// its header read through it; no folder made, no write access. A file shorter than its
    /// header has none saved (`writable` writes it).
    fn open_read(path: &Path, step: &mut dyn FnMut(OpenStep)) -> std::io::Result<(Region, u64)> {
        step(OpenStep::OpenRo);
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        step(OpenStep::Header);
        let header = if len >= (ENTRIES * 8) as u64 { read_entries(&mut file)? } else { vec![(0u32, 0u32); ENTRIES] };
        let reader = std::sync::Arc::new(file);
        Ok((Region { file: None, reader, header, writer: None, end: len, used: 0 }, len))
    }

    /// chiacraft (region-ro): open only to read?
    fn read_only(&self) -> bool {
        self.file.is_none()
    }

    /// chiacraft (region-ro): a region open only to read given its write handles (`path`, its
    /// file), under the storage lock: when its off-the-lock open for a save (`install_region`)
    /// kept failing, or saves without `core:save_io_off_lock`. Nothing written since it was
    /// opened (it couldn't be), so its header stands.
    fn writable(&mut self, path: &Path) -> std::io::Result<()> {
        if !self.read_only() {
            return Ok(());
        }
        count_open(REGION_OPEN_WRITE);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        if file.metadata()?.len() < (ENTRIES * 8) as u64 {
            file.write_all(&vec![0u8; ENTRIES * 8])?;
        }
        let writer = std::sync::Arc::new(OpenOptions::new().write(true).open(path)?);
        self.end = file.metadata()?.len();
        self.file = Some(file);
        self.writer = Some(writer);
        Ok(())
    }

    /// New versions of a cube go at the end, so old ones pile up: once more than half of a file
    /// is that, it is written again with what is in use. Whole or not at all.
    fn compact(&mut self, path: &Path, len: u64) -> std::io::Result<()> {
        // chiacraft (region-ro): open only to read, it asks no write access: compacted when
        // opened for a save.
        if self.read_only() {
            return Ok(());
        }
        let head = (ENTRIES * 8) as u64;
        let used: u64 = self.header.iter().map(|h| h.1 as u64).sum();
        if len <= (used + head) * 2 + (1 << 20) {
            return Ok(());
        }
        let tmp = path.with_extension("compact");
        let mut out = File::create(&tmp)?;
        out.write_all(&vec![0u8; ENTRIES * 8])?;
        let mut header = vec![(0u32, 0u32); ENTRIES];
        let mut at = head as u32;
        for i in 0..ENTRIES {
            if let Some(data) = self.read(i) {
                out.write_all(&data)?;
                header[i] = (at, data.len() as u32);
                at += data.len() as u32;
            }
        }
        out.seek(SeekFrom::Start(0))?;
        for (o, l) in &header {
            out.write_all(&o.to_le_bytes())?;
            out.write_all(&l.to_le_bytes())?;
        }
        drop(out);
        // Windows won't replace an open file: this one is reopened for it.
        let placeholder = File::open(&tmp)?;
        self.file = Some(placeholder);
        self.reader = std::sync::Arc::new(File::open(&tmp)?);
        if let Err(e) = std::fs::rename(&tmp, path) {
            // chiacraft (joinwelcome): still open somewhere (a read without the lock): the file
            // stays as it was, and so do the handles.
            self.file = Some(OpenOptions::new().read(true).write(true).open(path)?);
            self.reader = std::sync::Arc::new(File::open(path)?);
            self.writer = Some(std::sync::Arc::new(OpenOptions::new().write(true).open(path)?));
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        self.file = Some(OpenOptions::new().read(true).write(true).open(path)?);
        self.reader = std::sync::Arc::new(File::open(path)?);
        self.writer = Some(std::sync::Arc::new(OpenOptions::new().write(true).open(path)?));
        self.end = at as u64;
        self.header = header;
        log::info!("{}: {} KB of old versions dropped", path.display(), (len - at as u64) / 1024);
        Ok(())
    }

    fn read(&mut self, i: usize) -> Option<Vec<u8>> {
        let (o, l) = self.header[i];
        if l == 0 {
            return None;
        }
        let mut buf = vec![0u8; l as usize];
        // chiacraft (region-ro): through the read handle, positional (a region open only to read
        // has no other).
        read_at(&self.reader, &mut buf, o as u64).ok()?;
        Some(buf)
    }

    fn write(&mut self, i: usize, data: &[u8]) -> std::io::Result<()> {
        // chiacraft (cubesave): at `end`, past any place given to a write still being made.
        let end = self.end;
        if end + data.len() as u64 > u32::MAX as u64 {
            return Err(std::io::Error::other("region file over 4 GB until it is reopened and compacted"));
        }
        let Some(file) = self.file.as_mut() else {
            return Err(std::io::Error::other("region opened to read only"));
        };
        file.seek(SeekFrom::Start(end))?;
        file.write_all(data)?;
        self.end = end + data.len() as u64;
        file.seek(SeekFrom::Start((i * 8) as u64))?;
        file.write_all(&(end as u32).to_le_bytes())?;
        file.write_all(&(data.len() as u32).to_le_bytes())?;
        self.header[i] = (end as u32, data.len() as u32);
        Ok(())
    }
}

pub struct Storage {
    pub meta: WorldMeta,
    pub ids: IdTable,
    /// chiacraft: biomes' world ids (`biomes.txt`).
    pub biomes: BiomeIds,
    regions: FxHashMap<(u32, IVec3), Region>,
    /// chiacraft (joinwelcome): the open regions oldest first, the oldest let go past
    /// `REGIONS_OPEN` (all were dropped at 64: every load after that opened its file again).
    region_order: std::collections::VecDeque<(u32, IVec3)>,
    /// chiacraft (joinwelcome): writes per region, so a file opened without the lock is not put
    /// in once a save has changed it since (`install_region`).
    region_writes: FxHashMap<(u32, IVec3), u64>,
    dim_dirs: Vec<PathBuf>,
    /// Region files on disk, listed once: most cubes were never saved, and asking the file
    /// system about each of them costs far more than generating it.
    on_disk: FxHashSet<(u32, IVec3)>,
    /// The cubes saved, by region: what differs from generation (clients generate the rest
    /// themselves). chiacraft (join-speed, 12-03): a region's header is read the first time a
    /// view or a load touches it (`saved_mask`), not every region's at open: 48 s before the join
    /// on the 5090 at 22,844 region files (lc9), and every 10 ticks `send_far` walked all
    /// 8.7 million of them for the few in view. One bit per cube of the region (`region_of`).
    saved: FxHashMap<(u32, IVec3), [u64; ENTRIES / 64]>,
    /// chiacraft (headers-async, 12-07): regions whose headers are being read off the lock
    /// (`saved_in_known`, put in with `header_read`).
    headers_pending: FxHashSet<(u32, IVec3)>,
    /// chiacraft (headers-ahead, 12-09): dimensions whose region headers are all known or being
    /// read (`headers_ahead` found none left): not looked through again (files made later are made
    /// by a save, which knows them).
    ahead_done: FxHashSet<u32>,
    /// Blocks of missing mods or packages in loaded cubes: (dimension, cube) to (block index,
    /// world id), so saving the cube writes their real names back while they are untouched.
    unknown: FxHashMap<(u32, IVec3), Vec<(usize, u32)>>,
    /// What was last written for a cube this session: an unchanged one is not appended again.
    last_written: FxHashMap<(u32, IVec3), u64>,
    /// Per dimension, what distant terrain needs of the saved cubes (`lod_tops`).
    pub lod: Vec<crate::server::lod_tops::DimTops>,
    /// chiacraft (join-speed): the id tables `RawCube::decode` reads with (`decode_tables`).
    tables: Option<std::sync::Arc<DecodeTables>>,
    /// chiacraft, test only: per dimension, an imported world's far terrain (`far.bin`,
    /// `chiacraft_mcimport::far`), sent to clients as it is (`ToClient::LodFar`).
    pub far: Vec<Option<std::sync::Arc<Vec<u8>>>>,
    /// chiacraft (light-load, 12-05): saved cubes whose saved light may hold light that has gone
    /// since (light taken back reached them while they weren't loaded, `Lighter::missed`): lit
    /// afresh when loaded, until saved again. Kept in each dimension's `light_stale.bin`.
    light_stale: FxHashSet<(u32, IVec3)>,
    light_stale_dirty: bool,
    /// chiacraft (cubesave, 12-08): cubes whose bytes are being written without the lock
    /// (`PendingWrite`): what loads read meanwhile; and how many each region has (not let go).
    in_flight: FxHashMap<(u32, IVec3), std::sync::Arc<Vec<u8>>>,
    in_flight_regions: FxHashMap<(u32, IVec3), u32>,
    /// chiacraft (cubesave): regions to let go once their writes in flight are done (`drop_region`).
    drop_later: FxHashSet<(u32, IVec3)>,
    /// chiacraft (region-flight, 12-09): regions being opened without the lock by one reader
    /// (`plan_open`), the others waiting on them.
    opening: FxHashMap<(u32, IVec3), std::sync::Arc<OpeningRegion>>,
    /// chiacraft (region-lru, 12-09): the clock of regions' last use (`Region::used`), and the
    /// regions let go, to count those opened again (`REGION_OPEN_REOPEN`).
    region_tick: u64,
    evicted: FxHashSet<(u32, IVec3)>,
}

/// chiacraft (light-load): a dimension's `light_stale.bin`: a count, then x, y, z of each cube.
fn read_light_stale(dim: u32, dir: &Path, into: &mut FxHashSet<(u32, IVec3)>) {
    let Ok(raw) = std::fs::read(dir.join("light_stale.bin")) else { return };
    let Some(n) = raw
        .get(..4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
    else {
        return;
    };
    for e in raw[4..].chunks_exact(12).take(n) {
        let v = |k: usize| i32::from_le_bytes(e[k * 4..k * 4 + 4].try_into().unwrap());
        into.insert((dim, IVec3::new(v(0), v(1), v(2))));
    }
}

fn write_light_stale(dim: u32, dir: &Path, all: &FxHashSet<(u32, IVec3)>) {
    let mine: Vec<IVec3> = all
        .iter()
        .filter(|(d, _)| *d == dim)
        .map(|&(_, p)| p)
        .collect();
    let path = dir.join("light_stale.bin");
    if mine.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let mut out = Vec::with_capacity(4 + mine.len() * 12);
    out.extend_from_slice(&(mine.len() as u32).to_le_bytes());
    for p in mine {
        for v in [p.x, p.y, p.z] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(path, out);
}

/// chiacraft (join-speed): what reading a stored cube needs of the world's id tables, shared.
pub struct DecodeTables {
    key: (usize, usize),
    blocks: Vec<u32>,
    missing: FxHashSet<u32>,
    biomes: Vec<u16>,
}

/// A stored cube's bytes as read from its region (`Storage::load_raw`), decoded without the
/// storage (`decode`).
pub struct RawCube {
    pub dim: u32,
    pub pos: IVec3,
    /// chiacraft (light-load): its saved light may hold light gone since (`Storage::light_stale`).
    pub light_stale: bool,
    raw: Vec<u8>,
    tables: std::sync::Arc<DecodeTables>,
}

/// chiacraft (import-guards, 12-09): the dimensions of the open world that are an imported
/// world's (`far.bin` read, `Storage::imported`), one bit each.
static IMPORTED_DIMS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (import-guards): `Storage::imported` without the lock.
pub fn imported_dim(dim: u32) -> bool {
    dim < 64 && IMPORTED_DIMS.load(std::sync::atomic::Ordering::Relaxed) & (1 << dim) != 0
}

/// chiacraft (import-guards, 12-09): why a cube was not loaded (`Storage::miss_kind`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Miss {
    /// Its region has no file.
    NoFile,
    /// Its region's header has no entry for it.
    NotInHeader,
    /// Saved, but its region could not be opened or its bytes read.
    Unreadable,
}

/// chiacraft (joinwelcome): what `Storage::plan_read` leaves to do without the lock.
pub enum ReadPlan {
    /// Not saved: generated.
    None,
    Read(PendingRead),
    /// chiacraft (cubesave): its bytes are being written (`Storage::in_flight`): these.
    Ready(RawCube),
    /// Its region is to be opened first (`OpenedRegion::open`, `Storage::install_region`).
    /// chiacraft (region-flight, 12-09): by this reader alone, the region marked opening till it
    /// is put in (`install_region`) or given up (`open_failed`).
    Open {
        dim: u32,
        r: IVec3,
        path: PathBuf,
        writes: u64,
    },
    /// chiacraft (region-flight, 12-09, `core:region_single_flight`): its region is being opened
    /// by another reader: wait for it (`OpeningRegion::wait`), then plan again.
    Wait(std::sync::Arc<OpeningRegion>),
}

/// chiacraft (region-lru, 12-09): what a header thread does (`Storage::plan_open_header`).
pub enum HeaderPlan {
    /// Open already (or no file): its saved cubes.
    Known(SavedMask),
    /// To open as a reader would (`OpenedRegion::open_for_header`), marked opening: its path and
    /// writes (`Storage::install_region`).
    Open(PathBuf, u64),
    /// Being opened by another: the header read alone (`read_header`).
    Alone,
}

/// chiacraft (region-flight, 12-09): a region being opened without the lock by one reader
/// (`Storage::opening`); the others needing it wait here instead of opening it too. In the shared
/// pairs every reader whose cube was in a region not open opened the file itself, and one
/// install won (opens 4-12 ms each there, up to 3.8 s).
pub struct OpeningRegion {
    done: parking_lot::Mutex<bool>,
    cv: parking_lot::Condvar,
    since: std::time::Instant,
}

/// An opening region older than this is taken as given up (its reader gone): opened again.
const OPENING_STALE: std::time::Duration = std::time::Duration::from_secs(15);

impl OpeningRegion {
    fn new() -> OpeningRegion {
        OpeningRegion { done: parking_lot::Mutex::new(false), cv: parking_lot::Condvar::new(), since: std::time::Instant::now() }
    }

    /// Until its open is put in or given up, or till it is stale (`OPENING_STALE`).
    pub fn wait(&self) {
        let mut done = self.done.lock();
        let until = self.since + OPENING_STALE;
        while !*done && std::time::Instant::now() < until {
            self.cv.wait_until(&mut done, until);
        }
    }

    fn finish(&self) {
        *self.done.lock() = true;
        self.cv.notify_all();
    }
}

/// chiacraft (region-flight, 12-09, `core:region_single_flight`, on): a region not open is opened
/// by one reader, the others waiting on it (`ReadPlan::Wait`). 0: each opens it, as before.
fn region_single_flight() -> bool {
    crate::config::try_by_name("core:region_single_flight").is_none_or(|id| crate::config::get(id) > 0.5)
}

/// A stored cube's place in its region file, read without the storage lock.
pub struct PendingRead {
    dim: u32,
    pos: IVec3,
    reader: std::sync::Arc<File>,
    at: u64,
    len: usize,
    light_stale: bool,
    tables: std::sync::Arc<DecodeTables>,
}

impl PendingRead {
    pub fn read(self) -> Option<RawCube> {
        let mut raw = vec![0u8; self.len];
        read_at(&self.reader, &mut raw, self.at)
            .map_err(|e| log::error!("reading cube {} of dimension {}: {e}", self.pos, self.dim))
            .ok()?;
        Some(RawCube { dim: self.dim, pos: self.pos, light_stale: self.light_stale, raw, tables: self.tables })
    }
}

/// All of `buf` from `at`, without moving the file's position (Windows: its own handle's only).
fn read_at(f: &File, buf: &mut [u8], at: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        f.read_exact_at(buf, at)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            match f.seek_read(&mut buf[done..], at + done as u64) {
                Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => done += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// chiacraft (cubesave): all of `buf` at `at`, without moving the file's position (Windows: its
/// own handle's only).
fn write_at(f: &File, buf: &[u8], at: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        f.write_all_at(buf, at)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            match f.seek_write(&buf[done..], at + done as u64) {
                Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
                Ok(n) => done += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// chiacraft (cubesave, 12-08): a saved cube's bytes given their place in its region under the
/// storage lock (`Storage::save_begin`) and written without it (`write`), its header entry
/// after them; the region's header in memory then points at them (`Storage::save_end`). Till
/// then a load reads them from `Storage::in_flight`.
pub struct PendingWrite {
    dim: u32,
    pos: IVec3,
    i: usize,
    at: u64,
    bytes: std::sync::Arc<Vec<u8>>,
    writer: std::sync::Arc<File>,
}

impl PendingWrite {
    pub fn write(&self) -> std::io::Result<()> {
        write_at(&self.writer, &self.bytes, self.at)?;
        let mut entry = [0u8; 8];
        entry[..4].copy_from_slice(&(self.at as u32).to_le_bytes());
        entry[4..].copy_from_slice(&(self.bytes.len() as u32).to_le_bytes());
        write_at(&self.writer, &entry, (self.i * 8) as u64)
    }
}

/// chiacraft (joinwelcome): a stored cube's bytes as `save_cube` hashes them, so a cube read
/// and let go unchanged is not appended to its region again (`Storage::loaded`).
fn bytes_hash(buf: &Vec<u8>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    buf.hash(&mut h);
    h.finish()
}

/// chiacraft (joinwelcome): saves appended to a region, and saves left out because what is
/// there is the same (written this session, or read so: `Storage::loaded`).
pub static SAVES_WRITTEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static SAVES_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (joinwelcome, 12-05): a cube being saved, made ready without the storage lock: a
/// copy with its blocks of missing content standing in by world id, compacted, and the states
/// it holds (for `Storage::save_ids`).
struct SavePrep {
    cube: Cube,
    kept: FxHashMap<u32, u32>,
    cells: Option<Vec<(usize, u32)>>,
    states: Vec<u32>,
}

struct SaveIds {
    map: FxHashMap<u32, u32>,
    biomes: Vec<u16>,
    last: Option<u64>,
}

struct SaveDone {
    hash: u64,
    packed: Vec<u8>,
    /// With its runtime biomes, for the far columns.
    cube: Cube,
    cells: Option<Vec<(usize, u32)>>,
}

impl SavePrep {
    fn new(cube: &Cube, mut cells: Option<Vec<(usize, u32)>>, unknown: u32) -> SavePrep {
        let mut cube = cube.clone();
        // Blocks of missing content still in place get their real names back: each world id
        // stands in as a state no content has (from u32::MAX down) and maps back below.
        let mut kept: FxHashMap<u32, u32> = FxHashMap::default();
        if let Some(cells) = cells.as_mut() {
            cells.retain(|&(i, _)| cube.get(i) == unknown);
            for &(i, w) in cells.iter() {
                let n = kept.len() as u32;
                let stand_in = *kept
                    .iter()
                    .find(|(_, v)| **v == w)
                    .map(|(k, _)| k)
                    .unwrap_or(&(u32::MAX - n));
                kept.insert(stand_in, w);
                cube.set(i, stand_in);
            }
        }
        cube.compact();
        let mut states: Vec<u32> = cube
            .palette()
            .iter()
            .chain(cube.all_extras().flat_map(|(_, parts)| parts))
            .chain(
                cube.layouts()
                    .flat_map(|(_, layout)| layout.covers.iter().map(|p| &p.state)),
            )
            .copied()
            .collect();
        states.sort_unstable();
        states.dedup();
        SavePrep { cube, kept, cells, states }
    }

    /// The bytes as stored, hashed and packed; `None` when they are what was last written.
    fn encode(self, ids: &SaveIds, entities: &[u8]) -> Option<SaveDone> {
        let SavePrep { mut cube, cells, .. } = self;
        let mut buf = vec![0u8; 4];
        // Biomes by world id on disk; the far columns take the runtime ones.
        let runtime_biomes = cube.biomes.clone();
        if let Some(b) = cube.biomes.as_mut() {
            for b in std::sync::Arc::make_mut(b).iter_mut() {
                *b = ids.biomes.get(*b as usize).copied().unwrap_or(*b);
            }
        }
        cube.write(&mut buf, |s| ids.map[&s]);
        cube.biomes = runtime_biomes;
        let len = (buf.len() - 4) as u32;
        buf[..4].copy_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(entities);
        let hash = bytes_hash(&buf);
        if ids.last == Some(hash) {
            SAVES_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        Some(SaveDone { hash, packed: lz4_flex::compress_prepend_size(&buf), cube, cells })
    }
}

/// chiacraft (batch-unpack, 12-06): an imported chunk's cubes copied and compacted, with their
/// far runs worked out (`prepare_imported`), all without the storage lock: under it they made
/// the demo_world import's threads wait 370 s for 27 s of saving.
pub struct ImportPrep(Vec<(IVec3, SavePrep, crate::server::lod_tops::ImportedTops)>);

/// chiacraft (batch-unpack): their world ids (`Storage::imported_ids`).
pub struct ImportIds(Vec<SaveIds>);

/// chiacraft (batch-unpack): encoded (`ImportPrep::encode`), for `Storage::save_imported_done`.
pub struct ImportDone(Vec<(IVec3, Option<SaveDone>, crate::server::lod_tops::ImportedTops)>);

/// chiacraft (batch-unpack): `Storage::save_imported`'s work on a chunk's cubes that needs no
/// storage. `unknown` is `Storage::unknown_id`; a fresh import has no missing content's cells.
pub fn prepare_imported(c: &Content, dim: u32, cubes: &[(IVec3, Cube)], unknown: u32) -> ImportPrep {
    let saved = c.dims[dim as usize].saved;
    ImportPrep(
        cubes
            .iter()
            .filter(|_| saved)
            .map(|(pos, cube)| (*pos, SavePrep::new(cube, None, unknown), crate::server::lod_tops::imported_tops(c, cube)))
            .collect(),
    )
}

impl ImportPrep {
    /// Encoded with their world ids, without the lock.
    pub fn encode(self, ids: ImportIds) -> ImportDone {
        ImportDone(
            self.0
                .into_iter()
                .zip(ids.0)
                .map(|((pos, p, tops), ids)| (pos, p.encode(&ids, &[]), tops))
                .collect(),
        )
    }
}

/// chiacraft (joinwelcome, 12-05): `Storage::save` with its work done without the lock: copying,
/// compacting, encoding, hashing and packing the cube (under it, every save held all loads).
/// The lock is taken three times, briefly: for the missing content's cells, for the world ids,
/// and for the write.
pub fn save_shared(
    storage: &parking_lot::Mutex<Storage>,
    c: &Content,
    dim: u32,
    pos: IVec3,
    cube: &Cube,
    around: &crate::server::lod_tops::Around,
    entities: &[u8],
) {
    use crate::server::storage_lock::{Site, lock};
    if !c.dims[dim as usize].saved {
        return;
    }
    let (cells, unknown) = {
        let s = lock(storage, Site::CubeSave);
        (s.unknown.get(&(dim, pos)).cloned(), s.ids.unknown)
    };
    let prep = SavePrep::new(cube, cells, unknown);
    let ids = lock(storage, Site::CubeSave).save_ids(c, dim, pos, &prep);
    let Some(done) = prep.encode(&ids, entities) else { return };
    unshare_runs(storage, dim);
    if !save_io_off_lock() {
        let mut s = lock(storage, Site::CubeSave);
        let t = std::time::Instant::now();
        let mut parts = SaveParts::default();
        s.save_write_parts(c, dim, pos, done, Some(around), &mut parts);
        drop(s);
        parts.report(pos, t.elapsed(), "as before");
        return;
    }
    // chiacraft (cubesave, 12-08, `core:save_io_off_lock`): the cube's far runs worked out, its
    // run region read and its region file opened without the lock, each put in under it.
    let col = IVec2::new(pos.x, pos.z);
    let tops = crate::server::lod_tops::save_tops(c, &done.cube, around);
    for _ in 0..3 {
        let Some(plan) = lock(storage, Site::CubeSave).lod[dim as usize].runs_read_plan(col) else { break };
        let read = plan.read();
        if lock(storage, Site::CubeSave).lod[dim as usize].put_runs_read(plan, read) {
            break;
        }
    }
    for _ in 0..3 {
        let Some((r, path, writes)) = lock(storage, Site::CubeSave).save_open_plan(dim, pos) else { break };
        match OpenedRegion::open(path) {
            Ok(opened) => {
                lock(storage, Site::RegionOpen).install_region(dim, r, opened, writes);
            }
            Err(e) => {
                log::error!("opening the region of cube {pos} to save it: {e}");
                break;
            }
        }
    }
    // Its bytes given their place under the lock and written without it; a save of the same
    // cube still being written goes after it.
    let (mut done, mut tops) = (done, Some(tops));
    let write = loop {
        let mut s = lock(storage, Site::CubeSave);
        let t = std::time::Instant::now();
        let mut parts = SaveParts::default();
        match s.save_begin(dim, pos, done, tops, &mut parts) {
            Ok(w) => {
                drop(s);
                parts.report(pos, t.elapsed(), "off the lock");
                break w;
            }
            Err(back) => {
                drop(s);
                (done, tops) = *back;
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    };
    let Some(write) = write else { return };
    let t = std::time::Instant::now();
    let result = write.write();
    let took = t.elapsed();
    if took >= std::time::Duration::from_millis(100) {
        log::debug!(target: "load", "cube save: {pos} written without the storage lock in {:.0} ms", took.as_secs_f64() * 1000.0);
    }
    lock(storage, Site::CubeSave).save_end(write, result);
}

/// chiacraft (cubesave, 12-08): `core:save_io_off_lock`, on unless set off: a saved cube's region
/// write, its run region's read and its region file's opening made without the storage lock
/// (`save_shared`), and the world's small files written without it (`flush_shared`).
fn save_io_off_lock() -> bool {
    crate::config::try_by_name("core:save_io_off_lock").is_none_or(|id| crate::config::get(id) > 0.5)
}

/// chiacraft (cubesave, 12-08): what a cube save's hold of the storage lock went on, ms.
#[derive(Default)]
struct SaveParts {
    open: f64,
    write: f64,
    runs_read: f64,
    runs: f64,
    /// The far runs were shared (a rebuild's snapshot): `runs` copied them all.
    copied: bool,
}

impl SaveParts {
    fn time<R>(at: &mut f64, f: impl FnOnce() -> R) -> R {
        let t = std::time::Instant::now();
        let r = f();
        *at += t.elapsed().as_secs_f64() * 1000.0;
        r
    }

    /// A hold of 20 ms or more, at debug (`load`), by part.
    fn report(&self, pos: IVec3, held: std::time::Duration, how: &str) {
        let ms = held.as_secs_f64() * 1000.0;
        if ms < 20.0 {
            return;
        }
        log::debug!(
            target: "load",
            "cube save held the storage lock {ms:.1} ms ({how}, {pos}): region open {:.1}, write {:.1}, runs read {:.1}, runs {:.1}{}, other {:.1}",
            self.open,
            self.write,
            self.runs_read,
            self.runs,
            if self.copied { " (copied, shared)" } else { "" },
            ms - self.open - self.write - self.runs_read - self.runs
        );
    }
}

/// chiacraft (asyncsave, 12-08, `core:flush_off_lock`): `Storage::flush` with the far files (the
/// saved runs and index under `lod/`) built one region a hold of the storage lock, and packed and
/// written without it. Held for all of them, an autosave held every cube load, far read and the
/// tick's own look at the storage 160-310 ms on the 5090's imported world (lodall ahd: `world save`
/// max 309 ms; one index region's 262,144 columns built, packed and written in 130-180 ms). As
/// Minecraft's IO worker and Paper's region file IO thread: the data copied out by its owner, the
/// packing and the file elsewhere. A region being written stays in memory (`DimTops::writing`).
/// A whole index write (after a rebuild) and the index-fail test go at once, as before.
pub fn flush_shared(storage: &parking_lot::Mutex<Storage>) {
    use crate::server::lod_tops::{HOLD_BUDGET, REGION, REGION_BLOCKS, run_body_start, write_index_file, write_run_file};
    use crate::server::storage_lock::{Site, lock};
    let c = crate::content::content();
    let t = std::time::Instant::now();
    let (mut holds, mut held, mut longest, mut longest_at) = (0u32, 0.0f64, 0.0f64, "");
    // `at`: which part, named in the log line with the longest hold.
    let mut hold = |at: &'static str, f: &mut dyn FnMut(&mut Storage)| {
        let mut s = lock(storage, Site::WorldSave);
        let h = std::time::Instant::now();
        f(&mut s);
        let ms = h.elapsed().as_secs_f64() * 1000.0;
        (holds, held) = (holds + 1, held + ms);
        if ms > longest {
            (longest, longest_at) = (ms, at);
        }
    };
    let mut dims = 0;
    hold("light", &mut |s| {
        s.flush_light_stale();
        dims = s.lod.len();
    });
    let at_once = std::env::var_os("WEFT_TEST_INDEX_FAIL").is_some();
    for dim in 0..dims {
        let (mut dir, mut runs) = (PathBuf::new(), Vec::new());
        hold("runs to write", &mut |s| {
            dir = s.dim_dirs[dim].clone();
            runs = s.lod[dim].runs_to_write(&dir);
            s.lod[dim].writing.extend(runs.iter().copied());
        });
        let lod = dir.join("lod");
        for r in runs {
            // A chunk column at a time till `HOLD_BUDGET` a hold: the near cube loads wait on none for long.
            let mut body = run_body_start();
            let mut i = 0;
            while i < REGION * REGION {
                hold("run rows", &mut |s| {
                    let Storage { lod, ids, .. } = s;
                    let t = std::time::Instant::now();
                    loop {
                        lod[dim].run_body_cols(r, i..i + 1, &mut body, &mut |x| ids.world_id(c, x));
                        i += 1;
                        if i >= REGION * REGION || t.elapsed() >= HOLD_BUDGET {
                            break;
                        }
                    }
                });
            }
            let mut w = Some(write_run_file(&lod, r, std::mem::take(&mut body)));
            hold("run written", &mut |s| {
                if let Some(w) = w.take() {
                    s.lod[dim].run_written(r, w);
                }
            });
        }
        // The index key (171 ms for one dimension on the 5090, as2B) is worked out off the lock:
        // it needs only the content and the seed.
        let mut seed = None;
        let mut idle = false;
        hold("index key wanted", &mut |s| {
            let tops = &s.lod[dim];
            idle = tops.idle_pending_index();
            seed = tops.key_wanted().then_some(s.meta.seed);
        });
        // Decide under the same lock as the snapshot. Never enter index_begin
        // without a key if new work arrives after an idle snapshot.
        if idle {
            continue;
        }
        let key = seed.map(|seed| crate::server::lod_tops::index_key(c, dim as u32, seed));
        let mut plan = None;
        hold("index begin", &mut |s| {
            let Storage { lod, ids, .. } = s;
            let tops = &mut lod[dim];
            if let Some(key) = key.filter(|_| tops.key_wanted()) {
                tops.index_key = key;
                tops.index_key_pending = false;
            }
            plan = tops.index_begin(&dir);
            if plan.as_ref().is_some_and(|p| p.all || at_once) {
                let p = plan.take().unwrap();
                tops.index_write_at_once(&dir, p, &mut |x| ids.world_id(c, x));
            }
            // Kept in memory from now till each is written (`index_rows`, `index_region_written`).
            if let Some(p) = &plan {
                tops.index_writing.extend(p.dirty.iter().copied());
            }
        });
        let Some(mut plan) = plan else { continue };
        let regions: Vec<IVec2> = plan.dirty.iter().copied().collect();
        for r in regions {
            // A row (512 columns) at a time till `HOLD_BUDGET` a hold, as the runs.
            let (mut cols, mut n, mut z) = (Vec::new(), 0, 0);
            while z < REGION_BLOCKS {
                hold("index rows", &mut |s| {
                    let Storage { lod, ids, .. } = s;
                    let t = std::time::Instant::now();
                    loop {
                        n += lod[dim].index_rows(r, z..z + 1, &mut cols, &mut |x| ids.world_id(c, x));
                        z += 1;
                        if z >= REGION_BLOCKS || t.elapsed() >= HOLD_BUDGET {
                            break;
                        }
                    }
                });
            }
            let mut built = None;
            hold("index finish", &mut |s| built = s.lod[dim].index_region_finish(&dir, &mut plan, r, &cols, n));
            drop(cols);
            if let Some((path, b)) = built {
                let ok = write_index_file(&path, &b);
                drop(b);
                hold("index written", &mut |s| s.lod[dim].index_region_written(&mut plan, r, ok));
            }
        }
        let mut plan = Some(plan);
        hold("index end", &mut |s| {
            if let Some(p) = plan.take() {
                s.lod[dim].index_end(&dir, p);
            }
        });
    }
    // chiacraft (cubesave, `core:save_io_off_lock`): the world's small files made under the lock
    // and written without it; on the 5090's loaded slot this hold was 118 ms (tfallfade0).
    if save_io_off_lock() {
        let mut files = None;
        hold("rest", &mut |s| files = Some(s.rest_files()));
        if let Some((list, dir, text)) = files {
            for (path, text) in list {
                let _ = std::fs::write(path, text);
            }
            write_world_text(&dir, text);
        }
    } else {
        hold("rest", &mut |s| s.flush_rest());
    }
    log::debug!(
        target: "load",
        "world flush off the lock: {holds} holds, longest {longest:.1} ms ({longest_at}), {held:.1} ms held in {:.1} ms",
        t.elapsed().as_secs_f64() * 1000.0
    );
}

/// chiacraft (server-load, 12-07, `core:save_unshare`, on): while a LOD rebuild's snapshot shares
/// the dimension's saved runs, the first save after it copied them all under the storage lock
/// (`DimTops::saved`'s `Arc::make_mut`); on the 5090's imported world a save held it 6.4-10.3 s
/// and every cube load waited. The copy is made here without the lock, one saver at a time;
/// changed meanwhile, it is dropped and the save copies under the lock as before.
fn unshare_runs(storage: &parking_lot::Mutex<Storage>, dim: u32) {
    use crate::server::storage_lock::{Site, lock};
    static ONE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    if !save_unshare() {
        return;
    }
    let shared = |s: &Storage| s.lod.get(dim as usize).and_then(|l| l.shared_runs());
    if shared(&lock(storage, Site::CubeSave)).is_none() {
        return;
    }
    let _one = ONE.lock();
    let Some(held) = shared(&lock(storage, Site::CubeSave)) else { return };
    let t = std::time::Instant::now();
    let copy = held.copy();
    let took = t.elapsed();
    let put = lock(storage, Site::CubeSave)
        .lod
        .get_mut(dim as usize)
        .is_some_and(|l| l.unshare(held, copy));
    log::debug!(target: "load", "saved runs of dimension {dim} copied off the storage lock in {:.0} ms (put: {put})", took.as_secs_f64() * 1000.0);
}

/// chiacraft (server-load): `core:save_unshare`, on unless set off, read once.
fn save_unshare() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::try_by_name("core:save_unshare").is_none_or(|id| crate::config::get(id) != 0.0))
}

impl RawCube {
    /// The world has blocks of missing content: `Storage::loaded_unknown` is needed after
    /// `decode` (without, nothing of a loaded cube is kept in the storage).
    pub fn missing_content(&self) -> bool {
        !self.tables.missing.is_empty()
    }

    /// The cube (none if corrupt: generated again), its entities' bytes, and the cells of
    /// blocks of missing content (for `Storage::loaded_unknown`).
    pub fn decode(self) -> (Option<Cube>, Vec<u8>, Option<Vec<(usize, u32)>>) {
        let (cube, entities, unknown, _) = self.decode_hashed();
        (cube, entities, unknown)
    }

    /// `decode`, and the hash of the bytes as stored (`Storage::loaded`).
    #[allow(clippy::type_complexity)]
    pub fn decode_hashed(self) -> (Option<Cube>, Vec<u8>, Option<Vec<(usize, u32)>>, Option<u64>) {
        let Self { dim, pos, raw, tables, .. } = self;
        let corrupt = || {
            log::error!("corrupt cube {pos} in dimension {dim}, regenerating it");
            (None, Vec::new(), None, None)
        };
        let Ok(data) = lz4_flex::decompress_size_prepended(&raw) else { return corrupt() };
        let Some(len) = data
            .get(..4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
        else {
            return corrupt();
        };
        let Some(body) = data.get(4..4 + len) else { return corrupt() };
        let mut cube = Cube::read(&mut &body[..], |w| tables.blocks.get(w as usize).copied().unwrap_or(AIR));
        if let Some(b) = cube.as_mut().and_then(|c| c.biomes.as_mut()) {
            crate::world::cube::edit_biomes(b, |b| {
                for b in b.iter_mut() {
                    *b = match tables.biomes.get(*b as usize) {
                        Some(&r) if r != NO_BIOME => r,
                        _ => 0,
                    };
                }
            });
        }
        if cube.is_none() {
            log::error!("corrupt cube {pos} in dimension {dim}, regenerating it");
        }
        // Read again as world ids to remember which blocks were of missing content.
        let mut unknown = None;
        if !tables.missing.is_empty()
            && let Some(raw) = Cube::read(&mut &body[..], |w| w)
            && raw.palette().iter().any(|w| tables.missing.contains(w))
        {
            unknown = Some(
                (0..crate::world::cube::VOLUME)
                    .filter_map(|i| Some((i, raw.get(i))).filter(|(_, w)| tables.missing.contains(w)))
                    .collect(),
            );
        }
        let hash = cube.is_some().then(|| bytes_hash(&data));
        (cube, data[4 + len..].to_vec(), unknown, hash)
    }
}

/// The cube at index `i` of region `r` (`region_of` the other way).
fn cube_in_region(r: IVec3, i: usize) -> IVec3 {
    let i = i as i32;
    r * REGION + IVec3::new(i % REGION, i / (REGION * REGION), i / REGION % REGION)
}

/// A region file's position from its name (`r.<x>.<y>.<z>.bin`).
fn region_name(name: &str) -> Option<IVec3> {
    let parts: Vec<i32> = name
        .strip_prefix("r.")?
        .strip_suffix(".bin")?
        .split('.')
        .map(|v| v.parse().ok())
        .collect::<Option<_>>()?;
    match parts[..] {
        [x, y, z] => Some(IVec3::new(x, y, z)),
        _ => None,
    }
}

/// One bit per entry with a length (a saved cube), from a region header's lengths.
fn mask_of(lengths: impl Iterator<Item = u32>) -> [u64; ENTRIES / 64] {
    let mut mask = [0u64; ENTRIES / 64];
    for (i, l) in lengths.enumerate() {
        if l != 0 {
            mask[i / 64] |= 1 << (i % 64);
        }
    }
    mask
}

/// The saved-cube bits of the region file at `path`, from its header (none if it can't be read).
/// chiacraft (headers-async): which cubes of a region were saved, one bit each (`region_of`).
pub type SavedMask = [u64; ENTRIES / 64];

/// chiacraft (headers-async): the region holding cube `cube`.
pub fn region_at(cube: IVec3) -> IVec3 {
    cube.div_euclid(IVec3::splat(REGION))
}

/// chiacraft (headers-async): a region file's saved bits from its header, read without the
/// storage lock (`Storage::saved_in_known`); none if it cannot be read.
pub fn read_header(path: &Path) -> SavedMask {
    read_region_mask(path)
}

/// The cubes of region `r` set in `mask`, inside `lo..=hi` and kept by `keep`, onto `out`.
fn saved_of(r: IVec3, mask: &SavedMask, lo: IVec3, hi: IVec3, keep: &mut impl FnMut(IVec3) -> bool, out: &mut Vec<IVec3>) {
    for (w, &bits) in mask.iter().enumerate() {
        let mut bits = bits;
        while bits != 0 {
            let i = w * 64 + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let q = cube_in_region(r, i);
            if q.cmpge(lo).all() && q.cmple(hi).all() && keep(q) {
                out.push(q);
            }
        }
    }
}

/// A region file's header: each cube's place and length (the file at its start).
fn read_entries(file: &mut File) -> std::io::Result<Vec<(u32, u32)>> {
    let mut raw = vec![0u8; ENTRIES * 8];
    file.read_exact(&mut raw)?;
    Ok((0..ENTRIES)
        .map(|i| {
            let o = u32::from_le_bytes(raw[i * 8..i * 8 + 4].try_into().unwrap());
            let l = u32::from_le_bytes(raw[i * 8 + 4..i * 8 + 8].try_into().unwrap());
            (o, l)
        })
        .collect())
}

fn read_region_mask(path: &Path) -> [u64; ENTRIES / 64] {
    count_open(REGION_OPEN_HEADER);
    let mut raw = vec![0u8; ENTRIES * 8];
    if File::open(path)
        .and_then(|mut f| f.read_exact(&mut raw))
        .is_err()
    {
        return [0; ENTRIES / 64];
    }
    mask_of((0..ENTRIES).map(|i| u32::from_le_bytes(raw[i * 8 + 4..i * 8 + 8].try_into().unwrap())))
}

fn region_of(cube: IVec3) -> (IVec3, usize) {
    let r = IVec3::new(cube.x.div_euclid(REGION), cube.y.div_euclid(REGION), cube.z.div_euclid(REGION));
    let l = cube - r * REGION;
    (r, ((l.y * REGION + l.z) * REGION + l.x) as usize)
}

impl Storage {
    pub fn open(mut meta: WorldMeta, c: &Content) -> Storage {
        // What isn't loaded stays listed: its blocks are kept by name until it comes back.
        let loaded = |id: &str| c.mods.iter().any(|m| m.id == id);
        let old_mods: Vec<_> = meta.mods.drain(..).filter(|(id, _)| !loaded(id)).collect();
        let old_packages: Vec<_> = meta
            .packages
            .drain(..)
            .filter(|(id, _)| !loaded(id))
            .collect();
        meta.mods = c
            .mods
            .iter()
            .map(|m| (m.id.clone(), m.version.clone()))
            .chain(old_mods)
            .collect();
        meta.packages = c
            .mods
            .iter()
            .filter_map(|m| Some((m.id.clone(), m.package.clone()?)))
            .chain(old_packages)
            .collect();
        let ids = IdTable::load(&meta.dir, c);
        let biomes = BiomeIds::load(&meta.dir, c);
        let dim_dirs: Vec<PathBuf> = c
            .dims
            .iter()
            .map(|d| meta.dir.join("dims").join(d.name.replace(':', "_")))
            .collect();
        // chiacraft (join-speed, 12-03): only the region files' names are listed here; their
        // headers are read as views reach them (`saved_mask`). Was: every header read in parallel
        // at open (7713ca141), 48 s at 22,844 files on the 5090 (lc9), all before the join.
        let t_list = std::time::Instant::now();
        let on_disk: FxHashSet<(u32, IVec3)> = dim_dirs
            .iter()
            .enumerate()
            .flat_map(|(dim, dir)| {
                std::fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter_map(move |e| Some((dim as u32, region_name(&e.file_name().to_string_lossy())?)))
            })
            .collect();
        log::info!(
            "saved regions listed: {} files in {:.3} s (their cubes read as views reach them)",
            on_disk.len(),
            t_list.elapsed().as_secs_f32()
        );
        crate::chiacraft::join_timeline::mark(format_args!("storage: {} region files listed", on_disk.len()));
        // chiacraft (lodjoin, 12-05): a dimension's index key only where it has a saved index to
        // check, those worked out side by side; the others' at their first index write (`flush`).
        // All of them one after another held the join 4.05 s on the laptop (lfs_b8: 2 s each for the
        // imported hv7imp's generated dimensions 0 and 2, which had no index).
        let keys: Vec<Option<u64>> = {
            use rayon::prelude::*;
            dim_dirs
                .par_iter()
                .enumerate()
                .map(|(dim, dir)| {
                    dir.join("lod")
                        .join("index.bin")
                        .is_file()
                        .then(|| crate::server::lod_tops::index_key(c, dim as u32, meta.seed))
                })
                .collect()
        };
        let lod = dim_dirs
            .iter()
            .zip(keys)
            .map(|(dir, key)| {
                // chiacraft: one file per region under `lod/` (`DimTops::write`), not one `lod.bin`.
                let mut tops = crate::server::lod_tops::DimTops::read(dir);
                tops.set_runtime(ids.runtime_table());
                tops.set_world(ids.world_table());
                tops.set_biomes(biomes.runtime_table(), biomes.world_table());
                // chiacraft: the far columns as last saved, when they still fit (`read_index`).
                tops.index_key = key.unwrap_or(0);
                tops.index_key_pending = key.is_none();
                tops.read_index(dir, &|w| ids.runtime_id(w));
                tops
            })
            .collect();
        crate::chiacraft::join_timeline::mark("storage: saved far columns' index read (lod_tops)");
        let far = dim_dirs
            .iter()
            .map(|dir| {
                std::fs::read(dir.join("far.bin"))
                    .ok()
                    .map(std::sync::Arc::new)
            })
            .collect::<Vec<Option<std::sync::Arc<Vec<u8>>>>>();
        // chiacraft (import-guards): known to the cube loads without the lock (`imported_dim`).
        let bits = far
            .iter()
            .enumerate()
            .filter(|(d, f)| *d < 64 && f.as_ref().is_some_and(|f| !f.is_empty()))
            .fold(0u64, |b, (d, _)| b | 1 << d);
        IMPORTED_DIMS.store(bits, std::sync::atomic::Ordering::Relaxed);
        crate::chiacraft::join_timeline::mark("storage: far.bin read (imported worlds)");
        let mut light_stale = FxHashSet::default();
        for (dim, dir) in dim_dirs.iter().enumerate() {
            read_light_stale(dim as u32, dir, &mut light_stale);
        }
        Storage {
            meta,
            ids,
            biomes,
            regions: FxHashMap::default(),
            region_order: Default::default(),
            region_writes: FxHashMap::default(),
            dim_dirs,
            on_disk,
            saved: FxHashMap::default(),
            headers_pending: FxHashSet::default(),
            ahead_done: FxHashSet::default(),
            unknown: FxHashMap::default(),
            last_written: FxHashMap::default(),
            lod,
            far,
            tables: None,
            light_stale,
            light_stale_dirty: false,
            in_flight: FxHashMap::default(),
            in_flight_regions: FxHashMap::default(),
            drop_later: FxHashSet::default(),
            opening: FxHashMap::default(),
            region_tick: 0,
            evicted: FxHashSet::default(),
        }
    }

    /// chiacraft (light-load): cubes of `dim` light taken back would have reached while they
    /// weren't loaded (`Lighter::missed`). A cube unloaded a moment ago may still be on its way to
    /// the disk, so all are kept here; ones never saved are dropped at `flush`.
    pub fn mark_light_stale(&mut self, dim: u32, cubes: impl IntoIterator<Item = IVec3>) {
        for pos in cubes {
            self.light_stale_dirty |= self.light_stale.insert((dim, pos));
        }
    }

    /// chiacraft (light-load): the cube was loaded to be lit afresh; it is saved again with that
    /// light (marked modified, `DimSet::insert`).
    pub fn light_relit(&mut self, dim: u32, pos: IVec3) {
        self.light_stale_dirty |= self.light_stale.remove(&(dim, pos));
    }

    /// chiacraft, test only: the folder of dimension `dim`'s files (`far.bin` goes there).
    pub fn dim_dir(&self, dim: u32) -> &Path {
        &self.dim_dirs[dim as usize]
    }

    /// Region `r`, opened if it isn't. `write`: to save into (chiacraft, region-ro: a region open
    /// only to read is given its write handles; to read, one not open yet opens read only with
    /// `core:region_read_only`).
    fn region(&mut self, dim: u32, r: IVec3, write: bool) -> Option<&mut Region> {
        if !self.regions.contains_key(&(dim, r)) {
            let path = self.region_path(dim, r);
            let opened = if write || !region_read_only() {
                count_open(if write { REGION_OPEN_WRITE } else { REGION_OPEN_READ });
                Region::open(&path)
            } else {
                count_open(REGION_OPEN_READ);
                Region::open_read(&path, &mut |_| {}).map(|o| o.0)
            };
            match opened {
                Ok(reg) => self.keep_region((dim, r), reg),
                Err(e) => {
                    log::error!("opening {}: {e}", path.display());
                    return None;
                }
            }
        }
        if write && self.regions.get(&(dim, r)).is_some_and(Region::read_only) {
            let path = self.region_path(dim, r);
            let reg = self.regions.get_mut(&(dim, r))?;
            if let Err(e) = reg.writable(&path) {
                log::error!("opening {} to write: {e}", path.display());
                return None;
            }
        }
        let tick = self.next_tick();
        let reg = self.regions.get_mut(&(dim, r))?;
        reg.used = tick;
        Some(reg)
    }

    /// chiacraft (region-lru): the clock regions' last use is told by.
    fn next_tick(&mut self) -> u64 {
        self.region_tick += 1;
        self.region_tick
    }

    /// chiacraft (joinwelcome): an open region kept, the oldest let go past `REGIONS_OPEN`.
    /// chiacraft (region-lru): with `core:region_lru`, the least recently used past
    /// `regions_open()`; one let go is noted, to count it when opened again.
    fn keep_region(&mut self, key: (u32, IVec3), mut reg: Region) {
        if self.evicted.remove(&key) {
            count_open(REGION_OPEN_REOPEN);
        }
        if region_lru() {
            let cap = regions_open();
            while self.regions.len() >= cap {
                // chiacraft (cubesave): a region with writes in flight stays.
                let oldest = self
                    .regions
                    .iter()
                    .filter(|(k, _)| !self.in_flight_regions.contains_key(*k))
                    .min_by_key(|(_, r)| r.used)
                    .map(|(k, _)| *k);
                let Some(old) = oldest else { break };
                self.regions.remove(&old);
                self.evicted.insert(old);
            }
            reg.used = self.next_tick();
            self.regions.insert(key, reg);
            self.on_disk.insert(key);
            return;
        }
        // chiacraft (cubesave): a region with writes in flight stays (its handles and `end`).
        let mut kept = 0;
        while self.regions.len() >= REGIONS_OPEN && kept < self.region_order.len() {
            let Some(old) = self.region_order.pop_front() else { break };
            if self.in_flight_regions.contains_key(&old) {
                self.region_order.push_back(old);
                kept += 1;
                continue;
            }
            if self.regions.remove(&old).is_some() {
                self.evicted.insert(old);
            }
        }
        self.regions.insert(key, reg);
        self.region_order.push_back(key);
        self.on_disk.insert(key);
    }

    /// chiacraft (joinwelcome, 12-05): what reading cube `pos` takes, worked out under the lock
    /// and done without it (`PendingRead::read`); a region not open yet is opened without it too
    /// (`OpenedRegion::open`, then `install_region`). The 5090's join waited 6.2 s for its
    /// welcome with the spawn's loads in a queue on this lock (jc_h5).
    pub fn plan_read(&mut self, dim: u32, pos: IVec3) -> ReadPlan {
        if let Some(raw) = self.in_flight_raw(dim, pos) {
            return ReadPlan::Ready(raw);
        }
        let (r, i) = region_of(pos);
        if !self.region_exists(dim, r) {
            return ReadPlan::None;
        }
        if !self.regions.contains_key(&(dim, r)) && !self.saved.contains_key(&(dim, r)) {
            return self.plan_open(dim, r);
        }
        if self.saved_mask(dim, r)[i / 64] & (1 << (i % 64)) == 0 {
            return ReadPlan::None;
        }
        let tick = self.next_tick();
        let Some(reg) = self.regions.get_mut(&(dim, r)) else {
            return self.plan_open(dim, r);
        };
        reg.used = tick;
        let (at, len) = reg.header[i];
        if len == 0 {
            return ReadPlan::None;
        }
        let reader = reg.reader.clone();
        let light_stale = self.light_stale.contains(&(dim, pos));
        ReadPlan::Read(PendingRead { dim, pos, reader, at: at as u64, len: len as usize, light_stale, tables: self.decode_tables() })
    }

    /// chiacraft (region-flight): region `r` (not open) to open without the lock: by this reader,
    /// marked opening; or, with another opening it, to wait for (`region_single_flight`).
    fn plan_open(&mut self, dim: u32, r: IVec3) -> ReadPlan {
        if region_single_flight() {
            if let Some(o) = self.opening.get(&(dim, r))
                && o.since.elapsed() < OPENING_STALE
            {
                return ReadPlan::Wait(o.clone());
            }
            if let Some(old) = self
                .opening
                .insert((dim, r), std::sync::Arc::new(OpeningRegion::new()))
            {
                old.finish();
            }
        }
        ReadPlan::Open { dim, r, path: self.region_path(dim, r), writes: self.writes_of(dim, r) }
    }

    /// chiacraft (region-flight, 12-09): region `r` to open ahead of the reads that need it
    /// (`server::load::open_region_ahead`): its path and writes, marked opening; none when it is
    /// open, opening, or has no file.
    pub fn plan_open_ahead(&mut self, dim: u32, r: IVec3) -> Option<(PathBuf, u64)> {
        if self.regions.contains_key(&(dim, r)) || !self.region_exists(dim, r) {
            return None;
        }
        if self
            .opening
            .get(&(dim, r))
            .is_some_and(|o| o.since.elapsed() < OPENING_STALE)
        {
            return None;
        }
        match self.plan_open(dim, r) {
            ReadPlan::Open { path, writes, .. } => Some((path, writes)),
            _ => None,
        }
    }

    /// chiacraft (region-lru, `core:region_header_handover`): what a header thread does for region
    /// `r`: its mask when it is open (or has no file); to open it, marked opening, as a reader
    /// would; or, with another opening it, to read the header alone as before.
    pub fn plan_open_header(&mut self, dim: u32, r: IVec3) -> HeaderPlan {
        if let Some(reg) = self.regions.get(&(dim, r)) {
            return HeaderPlan::Known(mask_of(reg.header.iter().map(|h| h.1)));
        }
        if !self.region_exists(dim, r) {
            return HeaderPlan::Known([0; ENTRIES / 64]);
        }
        if self
            .opening
            .get(&(dim, r))
            .is_some_and(|o| o.since.elapsed() < OPENING_STALE)
        {
            return HeaderPlan::Alone;
        }
        match self.plan_open(dim, r) {
            ReadPlan::Open { path, writes, .. } => HeaderPlan::Open(path, writes),
            _ => HeaderPlan::Alone,
        }
    }

    /// chiacraft (region-flight): region `r`'s open done or given up: its waiters plan again.
    fn open_finished(&mut self, dim: u32, r: IVec3) {
        if let Some(o) = self.opening.remove(&(dim, r)) {
            o.finish();
        }
    }

    /// chiacraft (region-flight): a region's open without the lock failed (`ReadPlan::Open`).
    pub fn open_failed(&mut self, dim: u32, r: IVec3) {
        self.open_finished(dim, r);
    }

    fn writes_of(&self, dim: u32, r: IVec3) -> u64 {
        self.region_writes.get(&(dim, r)).copied().unwrap_or(0)
    }

    /// A region opened without the lock (`plan_read`), put in unless it is open already or a save
    /// wrote to it since it was asked for (`writes`): then it is dropped and asked again.
    /// chiacraft (region-ro): one open only to read is replaced by one opened to write (a save's
    /// `save_open_plan`); nothing was written to it meanwhile (`writes`), so their headers agree.
    /// True when it was put in. chiacraft (region-flight): those waiting on its open plan again.
    pub fn install_region(&mut self, dim: u32, r: IVec3, opened: OpenedRegion, writes: u64) -> bool {
        self.open_finished(dim, r);
        if self.writes_of(dim, r) != writes {
            return false;
        }
        let upgrade = match self.regions.get(&(dim, r)) {
            None => false,
            Some(old) if old.read_only() && !opened.region.read_only() => true,
            Some(_) => return false,
        };
        let OpenedRegion { mut region, len, path } = opened;
        if let Err(e) = region.compact(&path, len) {
            log::warn!("compacting {}: {e} (later)", path.display());
        }
        if upgrade {
            region.used = self.next_tick();
            self.regions.insert((dim, r), region);
        } else {
            self.keep_region((dim, r), region);
        }
        true
    }

    fn region_exists(&self, dim: u32, r: IVec3) -> bool {
        self.on_disk.contains(&(dim, r))
    }

    /// chiacraft (import-guards, 12-09): whether dimension `dim` is an imported world's (its
    /// `far.bin` was read), as the clients are told (`ToClient::LodFar`).
    pub fn imported(&self, dim: u32) -> bool {
        self.far
            .get(dim as usize)
            .is_some_and(|f| f.as_ref().is_some_and(|f| !f.is_empty()))
    }

    /// chiacraft (import-guards, 12-09): why cube `pos` came back from no load
    /// (`server::load::load_unlocked`): its region has no file, the region's header says it was
    /// never saved, or it was saved and could not be read. Reads the header if it isn't known.
    pub fn miss_kind(&mut self, dim: u32, pos: IVec3) -> Miss {
        let (r, i) = region_of(pos);
        if !self.region_exists(dim, r) {
            return Miss::NoFile;
        }
        if self.saved_mask(dim, r)[i / 64] & (1 << (i % 64)) == 0 {
            return Miss::NotInHeader;
        }
        if self
            .regions
            .get(&(dim, r))
            .is_some_and(|reg| reg.header[i].1 == 0)
        {
            return Miss::NotInHeader;
        }
        Miss::Unreadable
    }

    /// chiacraft (import-guards, 12-09): whether the chunk column of cube `pos` has any cube saved
    /// in the region files at its x and z (the region's own and up to four above and below): an
    /// imported chunk, whose every section was saved (`chiacraft::mc_import` `chunk_cubes` writes
    /// air for the ones Minecraft left out), so one of its cubes missing is air there. None
    /// saved: past the import's edge, where the formula's land is right.
    pub fn column_imported(&mut self, dim: u32, pos: IVec3) -> bool {
        let r = region_at(pos);
        let l = pos - r * REGION;
        (r.y - 4..=r.y + 4).any(|ry| {
            let q = IVec3::new(r.x, ry, r.z);
            if !self.region_exists(dim, q) {
                return false;
            }
            let mask = *self.saved_mask(dim, q);
            (0..REGION).any(|ly| {
                let i = ((ly * REGION + l.z) * REGION + l.x) as usize;
                mask[i / 64] & (1 << (i % 64)) != 0
            })
        })
    }

    /// Which cubes of region `r` of dimension `dim` were saved, one bit each (`region_of`): read
    /// from its header the first time (none for a region with no file).
    fn saved_mask(&mut self, dim: u32, r: IVec3) -> &mut [u64; ENTRIES / 64] {
        if !self.saved.contains_key(&(dim, r)) {
            let mask = match self.regions.get(&(dim, r)) {
                Some(reg) => mask_of(reg.header.iter().map(|h| h.1)),
                None if self.region_exists(dim, r) => self.read_mask(dim, r),
                None => [0; ENTRIES / 64],
            };
            self.saved.insert((dim, r), mask);
        }
        self.saved.get_mut(&(dim, r)).expect("just inserted")
    }

    /// The saved-cube bits of a region on disk, from its header alone.
    fn read_mask(&self, dim: u32, r: IVec3) -> [u64; ENTRIES / 64] {
        read_region_mask(&self.region_path(dim, r))
    }

    fn region_path(&self, dim: u32, r: IVec3) -> PathBuf {
        self.dim_dirs[dim as usize].join(format!("r.{}.{}.{}.bin", r.x, r.y, r.z))
    }

    /// The saved cubes of dimension `dim` inside the box `lo..=hi` (cube positions) for which
    /// `keep` holds. chiacraft (join-speed): what `send_far` asked of the whole saved set, now
    /// only the regions the box touches; those not read yet are read together (in parallel).
    pub fn saved_in(&mut self, dim: u32, lo: IVec3, hi: IVec3, mut keep: impl FnMut(IVec3) -> bool) -> Vec<IVec3> {
        let (rlo, rhi) = (lo.div_euclid(IVec3::splat(REGION)), hi.div_euclid(IVec3::splat(REGION)));
        let mut regions = Vec::new();
        for y in rlo.y..=rhi.y {
            for z in rlo.z..=rhi.z {
                for x in rlo.x..=rhi.x {
                    regions.push(IVec3::new(x, y, z));
                }
            }
        }
        // Headers not read yet, read at once: one at a time they wait on the disk in turn.
        let unread: Vec<IVec3> = regions
            .iter()
            .copied()
            .filter(|&r| !self.saved.contains_key(&(dim, r)) && !self.regions.contains_key(&(dim, r)) && self.region_exists(dim, r))
            .collect();
        if unread.len() > 1 {
            use rayon::prelude::*;
            let paths: Vec<PathBuf> = unread.iter().map(|&r| self.region_path(dim, r)).collect();
            let masks: Vec<[u64; ENTRIES / 64]> = paths.par_iter().map(|p| read_region_mask(p)).collect();
            for (r, m) in unread.into_iter().zip(masks) {
                self.saved.insert((dim, r), m);
            }
        }
        let mut out = Vec::new();
        for r in regions {
            let mask = *self.saved_mask(dim, r);
            saved_of(r, &mask, lo, hi, &mut keep, &mut out);
        }
        out
    }

    /// chiacraft (headers-async, 12-07): `saved_in` that reads no header under the lock. The
    /// saved cubes of the regions whose headers are known; the regions of the box whose headers
    /// are not (`waiting`); and of those, the ones nobody reads yet, nearest `near` first, to be
    /// read off the lock (`read_header`) and put in (`header_read`). A cold disk cache made one
    /// `saved_in` hold the lock 5.3 s on the 5090's imported world (slA2) with the spawn's loads
    /// and the server's tick behind it.
    pub fn saved_in_known(
        &mut self,
        dim: u32,
        lo: IVec3,
        hi: IVec3,
        near: IVec3,
        mut keep: impl FnMut(IVec3) -> bool,
    ) -> (Vec<IVec3>, Vec<IVec3>, Vec<(IVec3, PathBuf)>) {
        let (rlo, rhi) = (region_at(lo), region_at(hi));
        let (mut out, mut waiting, mut to_read) = (Vec::new(), Vec::new(), Vec::new());
        for y in rlo.y..=rhi.y {
            for z in rlo.z..=rhi.z {
                for x in rlo.x..=rhi.x {
                    let r = IVec3::new(x, y, z);
                    let key = (dim, r);
                    if !self.saved.contains_key(&key) && !self.regions.contains_key(&key) && self.region_exists(dim, r) {
                        waiting.push(r);
                        if self.headers_pending.insert(key) {
                            to_read.push((r, self.region_path(dim, r)));
                        }
                        continue;
                    }
                    let mask = *self.saved_mask(dim, r);
                    saved_of(r, &mask, lo, hi, &mut keep, &mut out);
                }
            }
        }
        let nr = region_at(near);
        to_read.sort_by_key(|(r, _)| (*r - nr).length_squared());
        (out, waiting, to_read)
    }

    /// chiacraft (headers-ahead, 12-09, `core:headers_ahead`): up to `n` of dimension `dim`'s region
    /// files whose header is not known, open nor being read, smallest `key` first (none: too far
    /// for now, looked at again as the player moves), marked as being
    /// read (`headers_pending`, put in by `header_read`), to be read off the lock. One look through
    /// the dimension's files (`on_disk`) a call, none once all are known.
    pub fn headers_ahead(&mut self, dim: u32, n: usize, key: impl Fn(IVec3) -> Option<i64>) -> Vec<(IVec3, PathBuf)> {
        if n == 0 || self.ahead_done.contains(&dim) {
            return Vec::new();
        }
        let mut beyond = false;
        let mut left: Vec<(i64, IVec3)> = self
            .on_disk
            .iter()
            .filter(|&&(d, r)| {
                d == dim
                    && !self.saved.contains_key(&(d, r))
                    && !self.regions.contains_key(&(d, r))
                    && !self.headers_pending.contains(&(d, r))
            })
            .filter_map(|&(_, r)| {
                let k = key(r);
                beyond |= k.is_none();
                Some((k?, r))
            })
            .collect();
        if left.is_empty() {
            if !beyond && !self.headers_pending.iter().any(|&(d, _)| d == dim) {
                self.ahead_done.insert(dim);
                log::info!(target: "load", "region headers ahead: all of dimension {dim} known");
            }
            return Vec::new();
        }
        if left.len() > n {
            left.select_nth_unstable_by_key(n, |e| e.0);
            left.truncate(n);
        }
        left.sort_unstable_by_key(|e| e.0);
        left.into_iter()
            .map(|(_, r)| {
                self.headers_pending.insert((dim, r));
                (r, self.region_path(dim, r))
            })
            .collect()
    }

    /// chiacraft (headers-async): a header read off the lock (`saved_in_known`) put in, unless
    /// something read it under the lock meanwhile (a save: its bits are newer).
    pub fn header_read(&mut self, dim: u32, r: IVec3, mask: SavedMask) {
        self.headers_pending.remove(&(dim, r));
        self.saved.entry((dim, r)).or_insert(mask);
    }

    /// chiacraft: keeps only the saved far runs near `centers` (chunk columns and view radius)
    /// of `dim` in memory (`DimTops::keep_near`).
    pub fn lod_keep(&mut self, dim: u32, centers: &[(IVec2, i32)]) {
        let ids = &self.ids;
        if let Some(tops) = self.lod.get_mut(dim as usize) {
            // Every id a region written so far names, before any is let go and read again.
            tops.set_runtime(ids.runtime_table());
            tops.set_world(ids.world_table());
            tops.keep_near(centers, &|w| ids.runtime_id(w));
        }
    }

    /// chiacraft: the saved far columns of `dim` for a player near chunk column `near`, by
    /// region nearest first (`DimTops::columns_by_region`); none till the index is whole.
    pub fn lod_columns(&mut self, dim: u32, near: IVec2) -> Vec<Vec<crate::server::lod_tops::LodColumn>> {
        let lod = &mut self.lod[dim as usize];
        // chiacraft (lodstale, 12-06): while the rebuild runs, the old index as it is on disk.
        if lod.request(crate::content::content(), dim, self.meta.seed) { lod.columns_by_region(near) } else { lod.stale_by_region(near) }
    }

    /// The cube and the serialized entities that were in it.
    pub fn load(&mut self, dim: u32, pos: IVec3) -> Option<(Cube, Vec<u8>)> {
        let (cube, entities, unknown) = self.load_raw(dim, pos)?.decode();
        self.loaded_unknown(dim, pos, unknown);
        Some((cube?, entities))
    }

    /// chiacraft (join-speed, 12-03): `load`'s part that needs the storage: the cube's bytes as
    /// stored. `RawCube::decode` (no lock) and `loaded_unknown` (only with missing content) do
    /// the rest. Whole under the server's storage lock, the spawn's 3,307 saved cubes waited on
    /// each other's decompressing and reading (742 us each, all in turn; lc9).
    pub fn load_raw(&mut self, dim: u32, pos: IVec3) -> Option<RawCube> {
        if let Some(raw) = self.in_flight_raw(dim, pos) {
            return Some(raw);
        }
        let (r, i) = region_of(pos);
        if !self.region_exists(dim, r) {
            return None;
        }
        // chiacraft (join-speed): a cube never saved is not looked for in its region's file.
        if self.saved_mask(dim, r)[i / 64] & (1 << (i % 64)) == 0 {
            return None;
        }
        let raw = self.region(dim, r, false)?.read(i)?;
        let light_stale = self.light_stale.contains(&(dim, pos));
        Some(RawCube { dim, pos, light_stale, raw, tables: self.decode_tables() })
    }

    /// The tables a stored cube is read with, made again only when the world's ids grew.
    fn decode_tables(&mut self) -> std::sync::Arc<DecodeTables> {
        let key = (self.ids.names.len(), self.biomes.names.len());
        match &self.tables {
            Some(t) if t.key == key => t.clone(),
            _ => {
                let t = std::sync::Arc::new(DecodeTables {
                    key,
                    blocks: self.ids.to_runtime.clone(),
                    missing: self.ids.missing.clone(),
                    biomes: self.biomes.to_runtime.clone(),
                });
                self.tables = Some(t.clone());
                t
            }
        }
    }

    /// After a cube of `dim` at `pos` was read (`RawCube::decode`): the blocks of missing content
    /// it holds, kept so saving it writes their names back (`unknown`).
    /// chiacraft (joinwelcome): after a read without the lock: its missing content's cells
    /// (`loaded_unknown`) and the stored bytes' hash, so letting it go unchanged writes nothing.
    pub fn loaded(&mut self, dim: u32, pos: IVec3, cells: Option<Vec<(usize, u32)>>, hash: Option<u64>) {
        if let Some(h) = hash {
            self.last_written.insert((dim, pos), h);
        }
        self.loaded_unknown(dim, pos, cells);
    }

    pub fn loaded_unknown(&mut self, dim: u32, pos: IVec3, cells: Option<Vec<(usize, u32)>>) {
        if self.ids.missing.is_empty() && self.unknown.is_empty() {
            return;
        }
        self.unknown.remove(&(dim, pos));
        if let Some(cells) = cells {
            self.unknown.insert((dim, pos), cells);
        }
    }

    pub fn save(&mut self, c: &Content, dim: u32, pos: IVec3, cube: &Cube, around: &crate::server::lod_tops::Around, entities: &[u8]) {
        self.save_cube(c, dim, pos, cube, Some(around), entities);
    }

    /// chiacraft, test only: a cube of an imported world (`chiacraft::mc_import`). Like `save`,
    /// but its tops are left out of `lod_tops`: the import's far grid (`far`) covers distant
    /// terrain, and millions of columns there would swamp it.
    pub fn save_imported(&mut self, c: &Content, dim: u32, pos: IVec3, cube: &Cube) {
        self.save_cube(c, dim, pos, cube, None, &[]);
        // chiacraft (test only, lod-ab 11-27): distant terrain draws the imported land from its
        // saved columns (upstream's `lod_tops`), not from Distant Horizons' data; none of them is as
        // our generation makes it, so no check generates them again.
        if c.dims[dim as usize].saved {
            let ids = &self.ids;
            self.lod[dim as usize].ensure(IVec2::new(pos.x, pos.z), &|w| ids.runtime_id(w));
            self.lod[dim as usize].saved_imported(c, pos, cube);
        }
    }

    /// chiacraft (batch-unpack): world ids for a chunk's cubes prepared without the lock
    /// (`prepare_imported`); its cubes are then encoded without it too (`ImportPrep::encode`).
    pub fn imported_ids(&mut self, c: &Content, dim: u32, prep: &ImportPrep) -> ImportIds {
        ImportIds(
            prep.0
                .iter()
                .map(|(pos, p, _)| self.save_ids(c, dim, *pos, p))
                .collect(),
        )
    }

    /// chiacraft (batch-unpack): `save_imported` for a chunk's cubes encoded without the lock:
    /// only their writes and far runs' keeping are left under it.
    pub fn save_imported_done(&mut self, c: &Content, dim: u32, done: ImportDone) {
        let saved = c.dims[dim as usize].saved;
        for (pos, d, tops) in done.0 {
            if let Some(d) = d {
                self.save_write(c, dim, pos, d, None);
            }
            if saved {
                let ids = &self.ids;
                self.lod[dim as usize].ensure(IVec2::new(pos.x, pos.z), &|w| ids.runtime_id(w));
                self.lod[dim as usize].saved_imported_tops(pos, tops);
            }
        }
    }

    /// chiacraft (batch-unpack): the id standing in for missing content (`prepare_imported`).
    pub fn unknown_id(&self) -> u32 {
        self.ids.unknown
    }

    /// chiacraft (memory-cuts, test only): every cube of the imported Minecraft region `r` (its
    /// 32 × 32 chunks, the far runs' `lod_tops` region too) is saved: its far runs are written and
    /// let go (`DimTops::finish_imported_region`), and what this store keeps per cube and per open
    /// file there is dropped. Kept till the end of the import they were most of its peak.
    pub fn finish_imported_region(&mut self, c: &Content, dim: u32, r: IVec2) {
        if !c.dims[dim as usize].saved {
            return;
        }
        let ids = &mut self.ids;
        self.lod[dim as usize].finish_imported_region(&self.dim_dirs[dim as usize], r, &mut |s| ids.world_id(c, s));
        let (lo, hi) = (r * 32, r * 32 + IVec2::splat(32));
        let inside = |p: IVec3| p.x >= lo.x && p.x < hi.x && p.z >= lo.y && p.z < hi.y;
        self.last_written
            .retain(|&(d, p), _| d != dim || !inside(p));
        // Store regions (`REGION` cubes a side) wholly inside it: closed.
        let per = 32 / REGION;
        self.regions.retain(|&(d, q), f| {
            let gone = d == dim && q.x >= r.x * per && q.x < (r.x + 1) * per && q.z >= r.y * per && q.z < (r.y + 1) * per;
            if gone && let Some(f) = f.file.as_mut() {
                let _ = f.flush();
            }
            !gone
        });
    }

    /// `around`: the cubes beside it for its far columns' light; `None` leaves it out of them.
    fn save_cube(
        &mut self,
        c: &Content,
        dim: u32,
        pos: IVec3,
        cube: &Cube,
        around: Option<&crate::server::lod_tops::Around>,
        entities: &[u8],
    ) {
        if !c.dims[dim as usize].saved {
            return;
        }
        let prep = SavePrep::new(cube, self.unknown.get(&(dim, pos)).cloned(), self.ids.unknown);
        let ids = self.save_ids(c, dim, pos, &prep);
        if let Some(done) = prep.encode(&ids, entities) {
            self.save_write(c, dim, pos, done, around);
        }
    }

    /// chiacraft (joinwelcome): the world ids a cube being saved needs (new ones named here),
    /// the biomes' table and what was last written for it: the part of a save that needs the
    /// storage (`save_shared`).
    fn save_ids(&mut self, c: &Content, dim: u32, pos: IVec3, prep: &SavePrep) -> SaveIds {
        let map = prep
            .states
            .iter()
            .map(|&s| {
                let w = match prep.kept.get(&s) {
                    Some(&w) => w,
                    None => self.ids.world_id(c, s),
                };
                (s, w)
            })
            .collect();
        SaveIds { map, biomes: self.biomes.to_world.clone(), last: self.last_written.get(&(dim, pos)).copied() }
    }

    /// chiacraft (joinwelcome): a cube's encoded bytes into its region, its far columns after.
    fn save_write(&mut self, c: &Content, dim: u32, pos: IVec3, done: SaveDone, around: Option<&crate::server::lod_tops::Around>) {
        self.save_write_parts(c, dim, pos, done, around, &mut SaveParts::default());
    }

    /// `save_write`, its parts timed (`SaveParts`).
    fn save_write_parts(
        &mut self,
        c: &Content,
        dim: u32,
        pos: IVec3,
        done: SaveDone,
        around: Option<&crate::server::lod_tops::Around>,
        parts: &mut SaveParts,
    ) {
        let SaveDone { hash, packed, cube, cells } = done;
        if let Some(cells) = cells {
            self.unknown.insert((dim, pos), cells);
        }
        if self.last_written.get(&(dim, pos)) == Some(&hash) {
            SAVES_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        let (r, i) = region_of(pos);
        let Some(reg) = SaveParts::time(&mut parts.open, || self.region(dim, r, true)) else { return };
        if let Err(e) = SaveParts::time(&mut parts.write, || reg.write(i, &packed)) {
            log::error!("saving cube {pos}: {e}");
            self.drop_region(dim, r);
            return;
        }
        *self.region_writes.entry((dim, r)).or_default() += 1;
        SAVES_WRITTEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.last_written.insert((dim, pos), hash);
        self.saved_mask(dim, r)[i / 64] |= 1 << (i % 64);
        if let Some(around) = around {
            let seed = self.meta.seed;
            // chiacraft: its run region read first, when only part of the dimension's is in memory.
            let ids = &self.ids;
            let lod = &mut self.lod[dim as usize];
            SaveParts::time(&mut parts.runs_read, || lod.ensure(IVec2::new(pos.x, pos.z), &|w| ids.runtime_id(w)));
            parts.copied = lod.shared_runs().is_some();
            SaveParts::time(&mut parts.runs, || lod.saved(c, dim, seed, pos, &cube, around));
        }
    }

    /// chiacraft (cubesave, 12-08): `save_write` with the cube's bytes given their place in its
    /// region and left to be written without the lock (`PendingWrite`, then `save_end`); its far
    /// runs worked out already (`tops`). None when there is nothing to write; given back when the
    /// same cube is still being written (it goes after).
    fn save_begin(
        &mut self,
        dim: u32,
        pos: IVec3,
        done: SaveDone,
        tops: Option<crate::server::lod_tops::SaveTops>,
        parts: &mut SaveParts,
    ) -> Result<Option<PendingWrite>, Box<(SaveDone, Option<crate::server::lod_tops::SaveTops>)>> {
        if self.in_flight.contains_key(&(dim, pos)) {
            return Err(Box::new((done, tops)));
        }
        let SaveDone { hash, packed, cube: _, cells } = done;
        if let Some(cells) = cells {
            self.unknown.insert((dim, pos), cells);
        }
        if self.last_written.get(&(dim, pos)) == Some(&hash) {
            SAVES_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Ok(None);
        }
        let (r, i) = region_of(pos);
        let Some(reg) = SaveParts::time(&mut parts.open, || self.region(dim, r, true)) else { return Ok(None) };
        let at = reg.end;
        if at + packed.len() as u64 > u32::MAX as u64 {
            log::error!("saving cube {pos}: region file over 4 GB until it is reopened and compacted");
            self.drop_region(dim, r);
            return Ok(None);
        }
        let Some(writer) = reg.writer.clone() else {
            log::error!("saving cube {pos}: its region has no write handle");
            return Ok(None);
        };
        reg.end = at + packed.len() as u64;
        let bytes = std::sync::Arc::new(packed);
        self.in_flight.insert((dim, pos), bytes.clone());
        *self.in_flight_regions.entry((dim, r)).or_default() += 1;
        *self.region_writes.entry((dim, r)).or_default() += 1;
        SAVES_WRITTEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.last_written.insert((dim, pos), hash);
        self.saved_mask(dim, r)[i / 64] |= 1 << (i % 64);
        if let Some(tops) = tops {
            let seed = self.meta.seed;
            // Read without the lock already (`save_shared`); here only if that kept failing.
            let ids = &self.ids;
            let lod = &mut self.lod[dim as usize];
            SaveParts::time(&mut parts.runs_read, || lod.ensure(IVec2::new(pos.x, pos.z), &|w| ids.runtime_id(w)));
            parts.copied = lod.shared_runs().is_some();
            SaveParts::time(&mut parts.runs, || lod.saved_tops(dim, seed, pos, tops));
        }
        Ok(Some(PendingWrite { dim, pos, i, at, bytes, writer }))
    }

    /// chiacraft (cubesave): a write made without the lock (`save_begin`) done: the region's
    /// header in memory points at it; failed, it is said so and the cube is saved again next time.
    fn save_end(&mut self, w: PendingWrite, result: std::io::Result<()>) {
        let (r, i) = region_of(w.pos);
        self.in_flight.remove(&(w.dim, w.pos));
        if let Some(n) = self.in_flight_regions.get_mut(&(w.dim, r)) {
            *n -= 1;
            if *n == 0 {
                self.in_flight_regions.remove(&(w.dim, r));
                if self.drop_later.remove(&(w.dim, r)) {
                    self.regions.remove(&(w.dim, r));
                }
            }
        }
        match result {
            Ok(()) => {
                if let Some(reg) = self.regions.get_mut(&(w.dim, r)) {
                    reg.header[i] = (w.at as u32, w.bytes.len() as u32);
                }
            }
            Err(e) => {
                log::error!("saving cube {}: {e}", w.pos);
                self.last_written.remove(&(w.dim, w.pos));
                self.drop_region(w.dim, r);
            }
        }
    }

    /// chiacraft (cubesave): an open region let go after a write to it failed; with writes to it
    /// still in flight, once they are done (`save_end`): opened again meanwhile, it could be
    /// compacted, and they would land in the old file, renamed away, with `last_written` saying
    /// they were saved.
    fn drop_region(&mut self, dim: u32, r: IVec3) {
        if self.in_flight_regions.contains_key(&(dim, r)) {
            self.drop_later.insert((dim, r));
        } else {
            self.regions.remove(&(dim, r));
        }
    }

    /// chiacraft (cubesave): cube `pos` as a load reads it while its bytes are being written.
    fn in_flight_raw(&mut self, dim: u32, pos: IVec3) -> Option<RawCube> {
        let bytes = self.in_flight.get(&(dim, pos))?.clone();
        let light_stale = self.light_stale.contains(&(dim, pos));
        Some(RawCube { dim, pos, light_stale, raw: (*bytes).clone(), tables: self.decode_tables() })
    }

    /// chiacraft (cubesave): cube `pos`'s region file to open without the lock before it is saved
    /// (`OpenedRegion::open`, `install_region`): none when it is open or has no file.
    /// chiacraft (region-ro): also when it is open only to read, for its write handles.
    fn save_open_plan(&self, dim: u32, pos: IVec3) -> Option<(IVec3, PathBuf, u64)> {
        let (r, _) = region_of(pos);
        let open = self
            .regions
            .get(&(dim, r))
            .is_some_and(|reg| !reg.read_only());
        (!open && self.region_exists(dim, r)).then(|| (r, self.region_path(dim, r), self.writes_of(dim, r)))
    }

    pub fn flush(&mut self) {
        let c = crate::content::content();
        self.flush_light_stale();
        for (dim, tops) in self.lod.iter_mut().enumerate() {
            let ids = &mut self.ids;
            tops.write(&self.dim_dirs[dim], &mut |s| ids.world_id(c, s));
            if tops.idle_pending_index() {
                continue;
            }
            if tops.key_wanted() {
                tops.index_key = crate::server::lod_tops::index_key(c, dim as u32, self.meta.seed);
                tops.index_key_pending = false;
            }
            tops.write_index(&self.dim_dirs[dim], &mut |s| ids.world_id(c, s));
        }
        self.flush_rest();
    }

    /// chiacraft (asyncsave): `flush`'s first part: which saved light is stale.
    fn flush_light_stale(&mut self) {
        if std::mem::take(&mut self.light_stale_dirty) {
            // Only saved cubes have saved light to doubt.
            let mut stale = std::mem::take(&mut self.light_stale);
            stale.retain(|&(dim, pos)| {
                let (r, i) = region_of(pos);
                self.region_exists(dim, r) && self.saved_mask(dim, r)[i / 64] & (1 << (i % 64)) != 0
            });
            self.light_stale = stale;
            for dim in 0..self.dim_dirs.len() {
                write_light_stale(dim as u32, &self.dim_dirs[dim], &self.light_stale);
            }
        }
    }

    /// chiacraft (asyncsave): `flush`'s last part: the ids, biomes, world meta and region files.
    /// chiacraft (cubesave): `flush_rest`'s files, to write without the lock: `ids.txt` and
    /// `biomes.txt` if they changed, and `world.txt` (the world's folder and its text).
    fn rest_files(&mut self) -> (Vec<(PathBuf, String)>, PathBuf, String) {
        let dir = self.meta.dir.clone();
        let list = self
            .ids
            .take_dirty(&dir)
            .into_iter()
            .chain(self.biomes.take_dirty(&dir))
            .collect();
        self.meta.last_played = now_secs();
        let text = self.meta.text();
        (list, dir, text)
    }

    fn flush_rest(&mut self) {
        self.ids.save(&self.meta.dir);
        self.biomes.save(&self.meta.dir);
        self.meta.last_played = now_secs();
        self.meta.save();
        for r in self.regions.values_mut() {
            if let Some(f) = r.file.as_mut() {
                let _ = f.flush();
            }
        }
    }

    pub fn player_path(&self, name: &str) -> PathBuf {
        let safe: String = name
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .collect();
        self.meta.dir.join("players").join(format!("{safe}.txt"))
    }
}

// ---------------------------------------------------------------- screens

/// Asks before a world is deleted; deleting moves it to `saves/.trash` so a misclick is recoverable.
pub struct ConfirmDelete {
    world: WorldMeta,
}

impl Screen for ConfirmDelete {
    fn name(&self) -> &str {
        "core:confirm_delete"
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        let name = self.world.name.clone();
        frame(ui, cx, "world.delete.title", |ui| {
            label(ui, cx, "world.delete.question", &[Arg::Text(name)], "default");
            label(ui, cx, "world.delete.note", &[], "dim");
            ui.container(Style::row().gap(6.0), |ui| {
                let dir = self.world.dir.clone();
                button(ui, cx, "world.delete", &[], 145.0, move |c| {
                    if let (Some(parent), Some(leaf)) = (dir.parent(), dir.file_name()) {
                        let trash = parent.join(".trash");
                        let _ = std::fs::create_dir_all(&trash);
                        let target = trash.join(format!("{}-{}", leaf.to_string_lossy(), now_secs()));
                        // The screen promised it can be got back, so failing means keeping it.
                        if let Err(e) = std::fs::rename(&dir, &target) {
                            log::error!("could not move {} to the trash, it stays where it is: {e}", dir.display());
                        } else {
                            c.requests.push(Request::Close);
                        }
                    }
                    c.requests.push(Request::Close);
                });
                back_button(ui, cx, "menu.cancel", &[], 145.0, |c| c.requests.push(Request::Close));
            });
        });
    }
}

struct WorldEdit {
    world: WorldMeta,
    cheats: Rc<std::cell::Cell<bool>>,
}

impl WorldEdit {
    fn new(world: WorldMeta) -> Self {
        crate::config::load_world(&world.configs);
        Self { cheats: Rc::new(std::cell::Cell::new(world.cheats)), world }
    }
}

impl Screen for WorldEdit {
    fn name(&self) -> &str {
        "core:world_edit"
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        frame(ui, cx, "world.edit", |ui| {
            label(ui, cx, "world.name", &[], "default");
            let name = ui.add(Kind::input(&self.world.name, 32), Style::default().h(18.0).w(240.0));
            ui.set_id(name, "name");
            let hardcore = is_hardcore(&self.world);
            let (cheats, shown) = (self.cheats.clone(), self.cheats.clone());
            let toggle = bound_button(
                ui,
                cx,
                240.0,
                move || ("world.cheats".into(), vec![on_off(shown.get() && !hardcore)]),
                move |_| {
                    if !hardcore {
                        cheats.set(!cheats.get());
                    }
                },
            );
            if let Kind::Button { enabled, .. } = &mut ui.nodes[toggle].kind {
                *enabled = !hardcore;
            }
            let rules = button(ui, cx, "world.rules", &[], 240.0, |c| c.requests.push(Request::Screen("core:world_rules".into())));
            if let Kind::Button { enabled, .. } = &mut ui.nodes[rules].kind {
                *enabled = !hardcore;
            }
            let world = self.world.clone();
            button(ui, cx, "world.delete", &[], 240.0, move |c| {
                c.requests
                    .push(Request::Open(Box::new(ConfirmDelete { world: world.clone() })));
            });
            ui.container(Style::row().gap(6.0), |ui| {
                let (world, cheats) = (self.world.clone(), self.cheats.clone());
                button(ui, cx, "menu.done", &[], 117.0, move |c| {
                    if let Some(mut latest) = WorldMeta::load(&world.dir) {
                        if let Some(name) = c.input_text("name").filter(|s| !s.trim().is_empty()) {
                            latest.name = name.trim().replace(['\r', '\n'], " ");
                        }
                        if !hardcore {
                            latest.cheats = cheats.get();
                            let edited = crate::config::world_values();
                            latest
                                .configs
                                .retain(|(name, _)| crate::config::by_name(name).is_none());
                            latest.configs.extend(edited);
                        }
                        latest.save();
                    }
                    c.requests.push(Request::Close);
                });
                back_button(ui, cx, "menu.cancel", &[], 117.0, |c| c.requests.push(Request::Close));
            });
        });
    }
}

/// Opening a world played with mods that are not loaded now: their blocks and items are lost and
/// players in their dimensions start at the spawn, so the player decides.
pub struct MissingMods {
    pub world: WorldMeta,
    pub missing: Vec<String>,
}

impl Screen for MissingMods {
    fn name(&self) -> &str {
        "core:missing_mods"
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        frame(ui, cx, "world.missing_mods.title", |ui| {
            label(ui, cx, "world.missing_mods.question", &[Arg::Text(self.world.name.clone())], "default");
            for m in &self.missing {
                ui.text(text::plain(m), "button");
            }
            label(ui, cx, "world.missing_mods.note", &[], "dim");
            ui.container(Style::row().gap(6.0), |ui| {
                let world = self.world.clone();
                let go = button(ui, cx, "world.missing_mods.continue", &[], 145.0, move |c| {
                    c.requests.push(Request::StartWorldAnyway(world.clone()))
                });
                ui.set_id(go, "continue");
                back_button(ui, cx, "menu.cancel", &[], 145.0, |c| c.requests.push(Request::Close));
            });
        });
    }
}

#[derive(Default)]
pub struct WorldSelect {
    /// The world's folder: a deleted one is simply no longer there.
    selected: Option<PathBuf>,
}

impl Screen for WorldSelect {
    fn name(&self) -> &str {
        "core:worlds"
    }

    /// Like the title screen: the buttons down a bar on the left, the worlds as pictures filling
    /// the rest, each with its name and game mode; the rest of what is known of it in its tooltip.
    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        let worlds = list(&cx.settings.saves_dir());
        let selected = worlds
            .iter()
            .position(|w| self.selected.as_ref() == Some(&w.dir));
        // Style 1 (chiacraft, Planner 11-24): the bar is a framed window inset from the edges (a
        // `panel`, drawn see-through as `menu_window` out of a world), not the edge strip.
        let framed = cx.look.texture("menu_window", "").is_some();
        let (bar, inset) = if framed { ("panel", 8.0) } else { ("sidebar", 0.0) };
        ui.root_style(Style::default().stretch());
        ui.panel("background", Style::row().grow().stretch().pad(inset), |ui| {
            ui.panel(bar, Style::default().w(180.0).pad(12.0).gap(4.0).stretch(), |ui| {
                // As wide as the bar, whatever the language says.
                let t = label(ui, cx, "world.select", &[], "title");
                if let Some(t) = ui.text_mut(t) {
                    t.wrap = false;
                    let chars = cx.lang.get("world.select").chars().count().max(1) as f32;
                    // Whole steps only: an uneven scale draws uneven pixels (the text-fit check).
                    t.scale = (156.0 / (chars * 6.0)).floor().clamp(1.0, 3.0);
                }
                ui.spacer();
                let sel = selected.and_then(|i| worlds.get(i)).cloned();
                ui.container(Style::row().gap(4.0), |ui| {
                    let world = sel.clone();
                    let play = button(ui, cx, "world.play", &[], 131.0, move |c| {
                        if let Some(w) = &world {
                            enter(c, w);
                        }
                    });
                    let edit = crate::mods_screen::icon_button(ui, cx, "button", "menu_editor", "world.edit", &[], move |c| {
                        if let Some(w) = &sel {
                            c.requests
                                .push(Request::Open(Box::new(WorldEdit::new(w.clone()))));
                        }
                    });
                    ui.set_id(play, "play");
                    ui.set_id(edit, "edit");
                    ui.nodes[edit].style = Style::default().size(21.0, 20.0).center();
                    for id in [play, edit] {
                        if let Kind::Button { enabled, .. } = &mut ui.nodes[id].kind {
                            *enabled = selected.is_some();
                        }
                    }
                });
                button(ui, cx, "world.create", &[], 156.0, |c| c.requests.push(Request::Screen("core:create_world".into())));
                let sel = selected.and_then(|i| worlds.get(i)).cloned();
                let del = button(ui, cx, "world.delete", &[], 156.0, move |c| {
                    if let Some(w) = &sel {
                        c.requests
                            .push(Request::Open(Box::new(ConfirmDelete { world: w.clone() })));
                    }
                });
                if let Kind::Button { enabled, .. } = &mut ui.nodes[del].kind {
                    *enabled = selected.is_some();
                }
                ui.set_id(del, "delete_world");
                // The selected world's cheats, changed where it is chosen.
                let sel = selected.and_then(|i| worlds.get(i)).cloned();
                let on = sel.as_ref().is_some_and(|w| w.cheats);
                let cheats = button(ui, cx, "world.cheats", &[on_off(on)], 156.0, move |c| {
                    if let Some(mut w) = sel.clone() {
                        w.cheats = !w.cheats;
                        w.save();
                        c.requests.push(Request::Rebuild);
                    }
                });
                // Hardcore stays without.
                let hardcore = selected
                    .and_then(|i| worlds.get(i))
                    .is_some_and(is_hardcore);
                if let Kind::Button { enabled, .. } = &mut ui.nodes[cheats].kind {
                    *enabled = selected.is_some() && !hardcore;
                }
                // A new address for the selected world (chiacraft, `friends`).
                let sel = selected.and_then(|i| worlds.get(i)).cloned();
                let addr = button(ui, cx, "world.new_address", &[], 156.0, move |c| {
                    if let Some(w) = &sel {
                        c.requests
                            .push(Request::Open(Box::new(crate::friends::ConfirmNewAddress { world: w.clone() })));
                    }
                });
                if let Kind::Button { enabled, .. } = &mut ui.nodes[addr].kind {
                    *enabled = selected.is_some();
                }
                ui.set_id(addr, "new_address");
                let dir = cx.settings.run_dir.join("saves");
                let open = button(ui, cx, "world.folder", &[], 156.0, move |_| crate::packs::open_folder(&dir));
                ui.set_id(open, "saves_folder");
                ui.add(Kind::Container { class: None }, Style::default().h(6.0));
                back_button(ui, cx, "menu.back", &[], 156.0, |c| c.requests.push(Request::Close));
            });
            // As many pictures to a row as fit.
            let free = cx.size.x - 180.0 - 2.0 * 12.0 - 2.0 * inset;
            let columns = (((free + TILE_GAP) / (TILE_W + TILE_GAP)).floor() as usize).max(1);
            let list = ui.container(
                Style::default()
                    .grow()
                    .pad(12.0)
                    .gap(TILE_GAP)
                    .self_align(crate::ui::Align::Stretch)
                    .scroll(),
                |ui| {
                    if worlds.is_empty() {
                        label(ui, cx, "world.empty", &[], "dim");
                    }
                    for (row, line) in worlds.chunks(columns).enumerate() {
                        ui.container(Style::row().gap(TILE_GAP), |ui| {
                            for (k, w) in line.iter().enumerate() {
                                let i = row * columns + k;
                                tile(ui, cx, w, i, selected == Some(i));
                            }
                        });
                    }
                },
            );
            ui.set_id(list, "worlds");
        });
    }
}

/// A world's tile in the list, across.
const TILE_W: f32 = 136.0;
const TILE_GAP: f32 = 6.0;

/// A world's picture as last seen, whole, and made small for the list.
pub const PREVIEW: &str = "preview.png";
pub const PREVIEW_SMALL: &str = "preview_small.png";

/// The picture a world shows in the list (`small`) or going into it: the last frame it was seen
/// in, else a question mark.
fn picture(w: &WorldMeta, small: bool) -> String {
    let file = |name: &str| crate::ui::render::file_texture(&w.dir.join(name));
    small
        .then(|| file(PREVIEW_SMALL))
        .flatten()
        .or_else(|| file(PREVIEW))
        .unwrap_or_else(|| "core:gui/world_unknown".into())
}

/// Into the world, its picture growing from where it is in the list.
fn enter(c: &mut Ctx, w: &WorldMeta) {
    let i = list_index(c, w);
    let from = c
        .top
        .as_ref()
        .and_then(|t| {
            t.ui.find(&format!("picture:{i}"))
                .map(|n| t.ui.nodes[n].rect)
        })
        .unwrap_or_default();
    c.requests
        .push(Request::EnterWorld { world: w.clone(), picture: picture(w, false), from });
}

/// Where `w` is in the list as built (its picture's id).
fn list_index(c: &Ctx, w: &WorldMeta) -> usize {
    list(&c.settings.saves_dir())
        .iter()
        .position(|x| x.dir == w.dir)
        .unwrap_or(0)
}

/// World `w`, `i`-th in the list: its picture over its name and game mode, selected with a
/// click, played with two.
fn tile(ui: &mut Ui, cx: &BuildCx, w: &WorldMeta, i: usize, selected: bool) {
    let dir = w.dir.clone();
    // Its own part where the look has one (style 1's card: a frame, not a stretched button).
    let class = if cx.look.texture("world_card", "").is_some() { "world_card" } else { "button" };
    let b = ui.button(
        class,
        Style::default().w(TILE_W).pad(4.0).gap(2.0),
        Rc::new(move |c: &mut Ctx| {
            if let Some(s) = c.screen::<WorldSelect>() {
                s.selected = Some(dir.clone());
            }
            c.requests.push(Request::Rebuild);
        }),
        |ui| {
            let p = ui.add(
                Kind::Image { texture: picture(w, true), color: 0xFFFFFFFF },
                Style::default()
                    .w(TILE_W - 8.0)
                    .h((TILE_W - 8.0) * 9.0 / 16.0),
            );
            ui.set_id(p, &format!("picture:{i}"));
            let name = ui.text(text::plain(&w.name), "button");
            if let Some(t) = ui.text_mut(name) {
                t.wrap = false;
            }
            let key = if is_hardcore(w) { "gamemode.hardcore".to_string() } else { format!("gamemode.{}", w.game_mode.name()) };
            let mut chars = cx.lang.get(&key).chars();
            let mode: String = chars
                .next()
                .map(|f| f.to_uppercase().chain(chars).collect())
                .unwrap_or_default();
            ui.text(text::plain(&mode), "dim");
        },
    );
    if let Kind::Button { selected: s, .. } = &mut ui.nodes[b].kind {
        *s = selected;
    }
    let world = w.clone();
    ui.on_double_click(b, Rc::new(move |c: &mut Ctx| enter(c, &world)));
    ui.set_id(b, &format!("world:{i}"));
    let when = format_age(now_secs().saturating_sub(w.last_played));
    let folder: String = w
        .dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into();
    let mut tip = cx.t("world.info", &[Arg::Text(folder), Arg::Text(when)]);
    tip.push(text::Span::text("\n", None));
    tip.extend(cx.t("world.cheats", &[on_off(w.cheats)]));
    ui.nodes[b].tooltip = Some(tip);
}

/// A world of one life: no cheats for it, ever.
fn is_hardcore(w: &WorldMeta) -> bool {
    w.configs
        .iter()
        .any(|(n, v)| n == "core:lives" && *v == 1.0)
}

/// The name shown for choice `i` of the world screen: a game mode, or past them hardcore.
fn mode_key(i: usize, modes: usize) -> String {
    if i >= modes { "gamemode.hardcore".into() } else { format!("gamemode.{}", game_mode(i).name()) }
}

/// The `i`-th game mode, the engine's first.
fn game_mode(i: usize) -> crate::world::GameMode {
    crate::world::GameMode::all().nth(i).unwrap_or_default()
}

fn format_age(s: u64) -> String {
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

/// A new world: its name and seed, the mode new players start in, whether its owner has commands,
/// its rules (`ConfigScreen` over the world's settings, which start at their defaults here).
pub struct CreateWorld {
    mode: Rc<std::cell::Cell<usize>>,
    cheats: Rc<std::cell::Cell<bool>>,
}

impl CreateWorld {
    pub fn new() -> CreateWorld {
        crate::config::load_world(&[]);
        CreateWorld { mode: Rc::default(), cheats: Rc::new(std::cell::Cell::new(false)) }
    }
}

impl Screen for CreateWorld {
    fn name(&self) -> &str {
        "core:create_world"
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        // Style 1: in the titled window; the name and seed need no frame of their own there.
        let framed = cx.look.texture("menu_panel", "").is_some();
        crate::screens::window(ui, cx, "world.create", 6.0, |ui| {
            let fields = Kind::Container { class: (!framed).then(|| "panel".to_string()) };
            let pad = if framed { 0.0 } else { 8.0 };
            // Style 1 (the spacing in `UI Style Guide.md`): fields 22 tall for their 2x text, a
            // label 2 over its field, 8 between the pairs.
            let (field_h, pair_gap, gap) = if framed { (22.0, 2.0, 8.0) } else { (18.0, 4.0, 4.0) };
            // chiacraft (android-hud-fit): on a phone the name and the seed side by side, the game
            // mode and cheats too: in a column the Create row ran off the screen (Pixel 10, 12-03).
            let tight = crate::screens::short(cx);
            let (fields_style, width) = if tight {
                (
                    Style::row()
                        .pad(pad)
                        .gap(gap)
                        .stretch()
                        .w(500.0)
                        .align(crate::ui::Align::End),
                    500.0,
                )
            } else {
                (Style::default().pad(pad).gap(gap).stretch().w(260.0), 260.0)
            };
            // The seed's label is the longer: its half the wider.
            let pair = |s: Style, share: f32| {
                if tight {
                    // Its label and field across it, as in the column.
                    let mut s = s.w(0.0).stretch();
                    s.grow = share;
                    s
                } else {
                    s.stretch()
                }
            };
            ui.with(fields, fields_style, |ui| {
                ui.container(pair(Style::default().gap(pair_gap), 1.0), |ui| {
                    let t = label(ui, cx, "world.name", &[], "default");
                    crate::screens::field_label(ui, cx, t);
                    // The default name in the player's language (chiacraft; it was "New World" in every one).
                    let name = ui.add(Kind::input(cx.lang.get("world.default_name"), 32), Style::default().h(field_h).stretch());
                    ui.set_id(name, "name");
                });
                ui.container(pair(Style::default().gap(pair_gap), 1.5), |ui| {
                    let t = label(ui, cx, "world.seed", &[], "default");
                    crate::screens::field_label(ui, cx, t);
                    let seed = ui.add(Kind::input("", 32), Style::default().h(field_h).stretch());
                    ui.set_id(seed, "seed");
                });
            });
            // Every game mode, then hardcore: survival with one life and no cheats.
            let modes = crate::world::GameMode::all().count();
            let (mode, shown, cheats) = (self.mode.clone(), self.mode.clone(), self.cheats.clone());
            let toggles = tight.then(|| ui.open(Kind::Container { class: None }, Style::row().gap(6.0).w(width)));
            let half = if tight { (width - 6.0) / 2.0 } else { width };
            bound_button(
                ui,
                cx,
                half,
                move || ("world.game_mode".into(), vec![Arg::Key(mode_key(shown.get(), modes))]),
                move |_| {
                    let next = (mode.get() + 1) % (modes + 1);
                    mode.set(next);
                    // Creative and spectator come with cheats, as vanilla's.
                    let m = game_mode(next);
                    cheats.set(next < modes && (m == crate::world::GameMode::CREATIVE || m == crate::world::GameMode::SPECTATOR));
                },
            );
            let (cheats, shown) = (self.cheats.clone(), self.cheats.clone());
            bound_button(ui, cx, half, move || ("world.cheats".into(), vec![on_off(shown.get())]), move |_| cheats.set(!cheats.get()));
            if let Some(row) = toggles {
                ui.close();
                for b in ui.nodes[row].children.clone() {
                    ui.nodes[b].style.grow = 1.0;
                }
            }
            button(ui, cx, "world.rules", &[], width, |c| c.requests.push(Request::Screen("core:world_rules".into())));
            ui.container(Style::row().gap(6.0), |ui| {
                let (mode, cheats) = (self.mode.clone(), self.cheats.clone());
                // Create wider than Cancel, so its label has room at 2x (chiacraft, style 1).
                let create_button = button(ui, cx, "world.create", &[], 150.0, move |c| {
                    let name = c.input_text("name").unwrap_or_default();
                    let seed = parse_seed(&c.input_text("seed").unwrap_or_default());
                    let name = if name.trim().is_empty() { "World".to_string() } else { name.trim().to_string() };
                    let mut meta = create(&c.settings.saves_dir(), &name, seed);
                    let modes = crate::world::GameMode::all().count();
                    let hardcore = mode.get() >= modes;
                    if hardcore {
                        if let Some(lives) = crate::config::by_name("core:lives") {
                            crate::config::set(lives, 1.0);
                        }
                    }
                    let picked = if hardcore { crate::world::GameMode::SURVIVAL } else { game_mode(mode.get()) };
                    (meta.game_mode, meta.cheats, meta.configs) = (picked, cheats.get() && !hardcore, crate::config::world_values());
                    meta.save();
                    c.requests.push(Request::StartWorldAnyway(meta));
                });
                ui.set_id(create_button, "create");
                back_button(ui, cx, "menu.cancel", &[], 104.0, |c| c.requests.push(Request::Close));
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shown_seed_makes_the_same_world() {
        for seed in [0, 5, u64::MAX, 1 << 63, 0x9E37_79B9_7F4A_7C15] {
            assert_eq!(parse_seed(&shown_seed(seed)), seed);
        }
    }

    /// chiacraft (join-speed): a cube's index in its region and back, and a region file's
    /// header read as the bits of its saved cubes (`saved_in`, `load`).
    #[test]
    fn saved_bits_name_the_cubes_written() {
        for cube in [IVec3::ZERO, IVec3::new(-1, -9, 17), IVec3::new(123, -64, -4097)] {
            let (r, i) = region_of(cube);
            assert_eq!(cube_in_region(r, i), cube);
        }
        assert_eq!(region_name("r.-3.0.12.bin"), Some(IVec3::new(-3, 0, 12)));
        assert_eq!(region_name("r.1.2.bin"), None);
        assert_eq!(region_name("lod"), None);
        let dir = std::env::temp_dir().join(format!("weft-saved-bits-{}", std::process::id()));
        let path = dir.join("r.0.0.0.bin");
        let mut region = Region::open(&path).unwrap();
        for i in [0, 63, 64, 300, ENTRIES - 1] {
            region.write(i, &[1, 2, 3]).unwrap();
        }
        drop(region);
        let mask = read_region_mask(&path);
        let set: Vec<usize> = (0..ENTRIES)
            .filter(|&i| mask[i / 64] & (1 << (i % 64)) != 0)
            .collect();
        assert_eq!(set, vec![0, 63, 64, 300, ENTRIES - 1]);
        assert_eq!(read_region_mask(&dir.join("r.9.9.9.bin")), [0; ENTRIES / 64]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// chiacraft (headers-async): a header read off the lock names the same cubes `saved_in`'s
    /// scan does, and one a save read meanwhile is not replaced by it.
    #[test]
    fn a_header_read_off_the_lock_names_the_saved_cubes() {
        assert_eq!(region_at(IVec3::new(-1, 7, 8)), IVec3::new(-1, 0, 1));
        let r = IVec3::new(-1, 0, 2);
        let mut mask: SavedMask = [0; ENTRIES / 64];
        for i in [0, 65, ENTRIES - 1] {
            mask[i / 64] |= 1 << (i % 64);
        }
        let (lo, hi) = (r * REGION, r * REGION + IVec3::splat(REGION - 1));
        let mut all = Vec::new();
        saved_of(r, &mask, lo, hi, &mut |_| true, &mut all);
        let want: Vec<IVec3> = [0, 65, ENTRIES - 1]
            .iter()
            .map(|&i| cube_in_region(r, i))
            .collect();
        assert_eq!(all, want);
        // A box that leaves the last cube out, and a `keep` that drops the first.
        let mut some = Vec::new();
        saved_of(r, &mask, lo, hi - IVec3::ONE, &mut |q| q != want[0], &mut some);
        assert_eq!(some, vec![want[1]]);
    }

    #[test]
    fn a_renamed_copy_is_not_its_own_folder() {
        let dir = std::env::temp_dir().join(format!("weft-saves-{}", std::process::id()));
        let w = create(&dir, "test-thing", 1);
        assert!(in_own_folder(&w));
        let copy = dir.join("my_build");
        std::fs::rename(&w.dir, &copy).unwrap();
        let moved = list(&dir).into_iter().next().unwrap();
        assert_eq!(moved.name, "test-thing");
        assert!(!in_own_folder(&moved));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
