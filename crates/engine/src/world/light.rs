//! Flood-fill lighting across cubes. Four 8-bit channels in one u32: sky, then block red, green,
//! blue. Colored light is just three independent block channels; each block can absorb channels
//! differently (stained glass). Sky light keeps full strength going straight down through fully
//! transparent blocks.

use std::cell::Cell;
use std::collections::VecDeque;

use glam::IVec3;
use rustc_hash::FxHashSet;

use super::cube::{Cube, index};
use crate::content::{Content, Tight};

pub trait CubeMap {
    fn cube(&self, c: IVec3) -> Option<&Cube>;
    /// `None` for cubes that may be read but not written (light toward them is left for later).
    fn cube_mut(&mut self, c: IVec3) -> Option<&mut Cube>;
    fn writable(&self, _c: IVec3) -> bool {
        true
    }
    /// Whether light may be taken from this cube's edge (a server's cube already has the light it
    /// should have: what its neighbor still holds from before may be gone by now).
    fn gives_light(&self, _c: IVec3) -> bool {
        true
    }
}

use super::DIRS;
pub const SKY_FULL: u8 = 15;

/// The one rule light moves by: from a block at `v` into one taking `op` (its opacity, or the
/// channel's absorption), losing at least one, except full sky going straight down (`down_sky`)
/// through clear blocks.
#[inline]
pub fn step(v: u8, op: u8, down_sky: bool) -> u8 {
    if down_sky && v == SKY_FULL && op == 0 { SKY_FULL } else { v.saturating_sub(op.max(1)) }
}

/// What of light `v` on channel `c` goes from a block of `from` into its neighbor `to` in
/// direction `dir` (`DIRS` order), 0 for none. Every path light takes, lighting cubes
/// together or alone, goes by this and nothing else.
#[inline]
pub fn passed(from: &Tight, to: &Tight, dir: usize, v: u8, c: usize) -> u8 {
    let op = if c == SKY { to.opacity } else { to.absorb[c - 1] };
    if (op >= 15 && to.opacity >= 15) || !from.lets_into(to, dir) {
        return 0;
    }
    step(v, op, c == SKY && dir == 2)
}

/// The most light at `v` gives a neighbor (`step` into a clear block).
#[inline]
pub fn reach(v: u8, down_sky: bool) -> u8 {
    step(v, 0, down_sky)
}

/// Whether a spot lit `light` is out of the sky's sight: a cave or under a roof. Never in a
/// dimension without a sky.
pub fn enclosed(def: &crate::content::DimensionDef, light: u32) -> bool {
    def.sky_light && weft_abi::light::sky(light) < 6
}

/// Nothing above cube height `y` can shade it: open sky (`sky_above`) or the dimension's top.
#[inline]
pub fn open_above(def: &crate::content::DimensionDef, y: i32) -> bool {
    y + 1 >= def.sky_cube_y || y + 1 > def.max_cube_y
}

/// Sky light a cube's bottom gives the cube under it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SkyBelow {
    /// Full sky everywhere: a cube lit as if under open sky (`prelight`) is right.
    Full,
    /// None anywhere: right without its sky light.
    Dark,
    /// Some: it has to be lit again.
    Partial,
}

/// What comes down from `above` (`None`: not loaded; `open`: open sky is there, `open_above`).
pub fn sky_below(above: Option<&Cube>, open: bool) -> SkyBelow {
    let Some(a) = above else { return if open { SkyBelow::Full } else { SkyBelow::Dark } };
    let sky = |i: usize| weft_abi::light::sky(a.light(crate::world::cube::index(i % 16, 0, i / 16)));
    let v = match a.uniform_light() {
        Some(l) => weft_abi::light::sky(l),
        None if (1..256).all(|i| sky(i) == sky(0)) => sky(0),
        None => return SkyBelow::Partial,
    };
    match v {
        0 => SkyBelow::Dark,
        v if v == SKY_FULL as u32 => SkyBelow::Full,
        _ => SkyBelow::Partial,
    }
}
/// Channel index: 0 sky, 1..4 red, green, blue.
const SKY: usize = 0;

#[derive(Clone, Copy)]
pub enum Sky {
    Dark,
    Loaded,
    Open,
}

impl Sky {
    pub fn local(finite: bool, sky_light: bool) -> Self {
        if finite {
            Self::Open
        } else if sky_light {
            Self::Loaded
        } else {
            Self::Dark
        }
    }
}

/// Relights a cell edit, with light from outside the grid included. `old` is the previous main
/// state, or `None` for a change to the emitters only.
pub fn relight<M: CubeMap>(
    map: &mut M,
    c: &crate::content::Content,
    sky: Sky,
    glow: &rustc_hash::FxHashMap<IVec3, [u8; 3]>,
    pos: IVec3,
    old: Option<u32>,
) -> Vec<IVec3> {
    relight_tracked(map, c, sky, glow, pos, old, false).changed
}

/// chiacraft (light-load): what a relight changed.
#[derive(Default)]
pub struct Relit {
    /// Cubes whose light changed.
    pub changed: Vec<IVec3>,
    /// Cubes not loaded that light taken back would have reached (`Lighter::missed`).
    pub missed: Vec<IVec3>,
    /// With `cells`: every cell whose light changed (repeats possible), for sending only those.
    pub cells: Vec<IVec3>,
}

/// `relight`, also telling the cubes it missed and, with `cells`, each cell it changed.
pub fn relight_tracked<M: CubeMap>(
    map: &mut M,
    c: &crate::content::Content,
    sky: Sky,
    glow: &rustc_hash::FxHashMap<IVec3, [u8; 3]>,
    pos: IVec3,
    old: Option<u32>,
    cells: bool,
) -> Relit {
    let mut lighter = Lighter::new(map, c, !matches!(sky, Sky::Dark)).with_extra(glow);
    lighter.open_sky = matches!(sky, Sky::Open);
    lighter.cells = cells.then(Vec::new);
    match old {
        Some(old) => lighter.block_changed(pos, old),
        None => {
            if let Some((material, _)) = lighter.read(pos) {
                for &ch in lighter.channels() {
                    lighter.relight_at(pos, material, ch);
                }
            }
        }
    }
    lighter.narrow();
    Relit {
        changed: std::mem::take(&mut lighter.changed).into_iter().collect(),
        missed: std::mem::take(&mut lighter.missed).into_iter().collect(),
        cells: lighter.cells.take().unwrap_or_default(),
    }
}

/// A queue entry seeded, not reached from a neighbor.
const NO_DIR: u8 = 6;

/// chiacraft (light-speed): `/lightbench`'s choice for every lighter made while it runs: 1 the
/// reference spread, 2 the fast one, 0 the usual (`light_fast_on`).
/// chiacraft (light-load): cubes copied to be written because another holder kept them (server).
pub static COPIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static FORCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// chiacraft (light-speed): `Lighter::fast` unless `WEFT_LIGHT_FAST=0`.
pub fn light_fast_on() -> bool {
    match FORCE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("WEFT_LIGHT_FAST").map_or(true, |v| v != "0"))
}

#[inline]
fn ch(v: u32, c: usize) -> u8 {
    (v >> (c * 8)) as u8
}

#[inline]
fn with(v: u32, c: usize, x: u8) -> u32 {
    (v & !(0xFF << (c * 8))) | ((x as u32) << (c * 8))
}

pub struct Lighter<'a, M: CubeMap> {
    pub map: &'a mut M,
    c: &'a Content,
    sky: bool,
    open_sky: bool,
    /// Cubes whose light changed, the caller resends them.
    pub changed: FxHashSet<IVec3>,
    /// chiacraft (light-load): cubes not here that light being taken back would have reached: their
    /// saved light may hold some of it, so they are lit afresh when they load (`Storage::light_stale`).
    pub missed: FxHashSet<IVec3>,
    /// chiacraft (light-load): when kept, every cell written (`relight_tracked`).
    pub cells: Option<Vec<IVec3>>,
    /// (cell, value, the direction it was reached by or `NO_DIR`).
    add: VecDeque<(IVec3, u8, u8)>,
    remove: VecDeque<(IVec3, u8)>,
    /// Last cube looked up. A flood fill stays inside one cube most of the time, so this saves
    /// almost every hash lookup. Null pointer = cached miss.
    cache: Cell<(IVec3, *const Cube)>,
    /// chiacraft (light-speed): the last cube written and where it is, to skip the map's
    /// `cube_mut` (a hash lookup) on every write. A cube stays where it is while lighting runs.
    wcache: (IVec3, *mut Cube),
    /// chiacraft (light-speed): `propagate_fast` (Starlight's tricks), else the reference;
    /// `WEFT_LIGHT_FAST=0` for the reference.
    pub fast: bool,
    /// Last cube added to `changed`, to skip the hash insert on every write.
    last_changed: IVec3,
    /// Light from what isn't a block of these cubes: moving bodies going through them.
    extra: Option<&'a rustc_hash::FxHashMap<IVec3, [u8; 3]>>,
}

impl<M: CubeMap> Drop for Lighter<'_, M> {
    /// The cubes this pass widened (`put`) go back to their narrowest light form.
    fn drop(&mut self) {
        self.narrow();
    }
}

#[inline]
fn split(p: IVec3) -> (IVec3, usize) {
    (p >> 4, index((p.x & 15) as usize, (p.y & 15) as usize, (p.z & 15) as usize))
}

impl<'a, M: CubeMap> Lighter<'a, M> {
    pub fn new(map: &'a mut M, c: &'a Content, sky: bool) -> Self {
        Lighter {
            map,
            c,
            sky,
            open_sky: false,
            changed: FxHashSet::default(),
            missed: FxHashSet::default(),
            cells: None,
            add: VecDeque::new(),
            remove: VecDeque::new(),
            cache: Cell::new((IVec3::MAX, std::ptr::null())),
            wcache: (IVec3::MAX, std::ptr::null_mut()),
            fast: light_fast_on(),
            last_changed: IVec3::MAX,
            extra: None,
        }
    }

    /// Narrows the light of every cube this pass wrote (`Cube::narrow_light`); also on drop.
    /// Call it before taking `changed` out.
    pub fn narrow(&mut self) {
        for &cp in &self.changed {
            if let Some(cube) = self.map.cube_mut(cp) {
                cube.narrow_light();
            }
        }
        self.wcache = (IVec3::MAX, std::ptr::null_mut());
        self.cache.set((IVec3::MAX, std::ptr::null()));
    }

    /// Ends the pass: its cubes narrowed (`narrow`), the cubes whose light changed and the ones
    /// it missed handed back, and the map free again.
    pub fn finish(mut self) -> (FxHashSet<IVec3>, FxHashSet<IVec3>) {
        self.narrow();
        (std::mem::take(&mut self.changed), std::mem::take(&mut self.missed))
    }

    pub fn with_extra(mut self, extra: &'a rustc_hash::FxHashMap<IVec3, [u8; 3]>) -> Self {
        self.extra = Some(extra);
        self
    }

    #[inline]
    fn lookup(&self, cp: IVec3) -> Option<&Cube> {
        let (k, ptr) = self.cache.get();
        if k == cp {
            return unsafe { ptr.as_ref() };
        }
        let r = self.map.cube(cp);
        self.cache
            .set((cp, r.map_or(std::ptr::null(), |c| c as *const Cube)));
        r
    }

    #[inline]
    fn read(&self, p: IVec3) -> Option<(Tight, u32)> {
        let (c, i) = split(p);
        self.lookup(c)
            .map(|cube| (cube.light_material(self.c, i), cube.light(i)))
    }

    #[inline]
    fn get(&self, p: IVec3, c: usize) -> Option<u8> {
        let (cp, i) = split(p);
        self.lookup(cp).map(|cube| ch(cube.light(i), c))
    }

    /// Whether the value there is `v` now.
    #[inline]
    fn put(&mut self, p: IVec3, c: usize, v: u8) -> bool {
        let (cp, i) = split(p);
        let Some(cube) = self.lookup(cp) else { return false };
        let old = cube.light(i);
        let new = with(old, c, v);
        if new != old {
            // Writing may give the map a fresh copy of a shared cube; keep the cache on it.
            let cube: &mut Cube = if self.fast && self.wcache.0 == cp {
                // SAFETY: the map handed out this cube by `cube_mut` during this lighting; its cubes
                // are not moved, dropped or shared again until the lighter is gone (`wcache`).
                unsafe { &mut *self.wcache.1 }
            } else {
                let Some(cube) = self.map.cube_mut(cp) else { return false };
                // chiacraft (light-compact-speed): 32-bit words while this pass writes it, narrowed
                // once at the end (`Drop`), instead of a form check and widening on every write.
                cube.widen_light();
                self.wcache = (cp, cube as *mut Cube);
                cube
            };
            cube.set_light(i, new);
            self.cache.set((cp, cube as *const Cube));
            if let Some(cells) = &mut self.cells {
                cells.push(p);
            }
            if cp != self.last_changed {
                self.last_changed = cp;
                self.changed.insert(cp);
            }
        }
        true
    }

    #[inline]
    fn tight(&self, state: u32) -> &Tight {
        &self.c.tight[state as usize]
    }

    /// `passed` from the block at `p` (air where nothing is loaded: open sky) into a neighbor
    /// of state `to`.
    #[inline]
    fn passed_from(&self, p: IVec3, to: Tight, dir: usize, v: u8, c: usize) -> u8 {
        let from = self.read(p).map_or(self.c.tight[0], |(s, _)| s);
        passed(&from, &to, dir, v, c)
    }

    #[inline]
    fn emit(&self, p: IVec3, state: Tight, c: usize) -> u8 {
        if c == SKY {
            if self.open_sky && p.y & 15 == 15 && self.lookup((p + IVec3::Y) >> 4).is_none() {
                return passed(self.tight(crate::content::AIR), &state, 2, SKY_FULL, SKY);
            }
            return 0;
        }
        let own = state.light[c - 1];
        match self.extra {
            Some(extra) if !extra.is_empty() => extra.get(&p).map_or(own, |e| own.max(e[c - 1])),
            _ => own,
        }
    }

    /// Both cube caches dropped (a cube's light was replaced whole).
    fn forget(&mut self) {
        self.cache.set((IVec3::MAX, std::ptr::null()));
        self.wcache = (IVec3::MAX, std::ptr::null_mut());
    }

    fn propagate(&mut self, c: usize) {
        if self.fast {
            return self.propagate_fast(c);
        }
        let mut steps = self.add.len() as u64;
        while let Some((p, v, _)) = self.add.pop_front() {
            // Stale entry, a brighter value was written after it was queued.
            if self.get(p, c) != Some(v) {
                continue;
            }
            let from = self.read(p).map_or(self.c.tight[0], |(s, _)| s);
            for (d, dir) in DIRS.iter().enumerate() {
                let n = p + *dir;
                let Some((state, light)) = self.read(n) else { continue };
                let nv = passed(&from, &state, d, v, c);
                if nv > ch(light, c) && self.put(n, c, nv) {
                    self.add.push_back((n, nv, NO_DIR));
                    steps += 1;
                }
            }
        }
        crate::diag::LIGHT_STEPS.add(steps);
    }

    /// chiacraft (light-speed): `propagate` with Starlight's tricks, the same light to the bit: the
    /// cell it was reached from is not looked at again (light passed back is always less than it
    /// has), neighbors inside the same cube are read off it by index (no cube lookup), and each
    /// cell's own block is read once.
    fn propagate_fast(&mut self, c: usize) {
        let mut steps = self.add.len() as u64;
        // Index steps inside a cube, `DIRS` order (index = (y * 16 + z) * 16 + x).
        const STEP: [isize; 6] = [-1, 1, -256, 256, -16, 16];
        while let Some((p, v, came)) = self.add.pop_front() {
            let (cp, i) = split(p);
            let Some(cube) = self.lookup(cp) else { continue };
            // Stale entry, a brighter value was written after it was queued.
            if ch(cube.light(i), c) != v {
                continue;
            }
            let from = cube.light_material(self.c, i);
            let l = p & 15;
            let back = if came == NO_DIR { NO_DIR } else { came ^ 1 };
            for d in 0..6usize {
                if d as u8 == back {
                    continue;
                }
                let inside = match d {
                    0 => l.x > 0,
                    1 => l.x < 15,
                    2 => l.y > 0,
                    3 => l.y < 15,
                    4 => l.z > 0,
                    _ => l.z < 15,
                };
                let n = p + DIRS[d];
                let (state, light) = if inside {
                    // Re-read: a write may have moved the cache to a fresh copy of this cube.
                    let Some(cube) = self.lookup(cp) else { break };
                    let j = (i as isize + STEP[d]) as usize;
                    (cube.light_material(self.c, j), cube.light(j))
                } else {
                    let Some(r) = self.read(n) else { continue };
                    r
                };
                let nv = passed(&from, &state, d, v, c);
                if nv > ch(light, c) && self.put(n, c, nv) {
                    self.add.push_back((n, nv, d as u8));
                    steps += 1;
                }
            }
        }
        crate::diag::LIGHT_STEPS.add(steps);
    }

    fn unpropagate(&mut self, c: usize) {
        while let Some((p, v)) = self.remove.pop_front() {
            for (d, dir) in DIRS.iter().enumerate() {
                let n = p + *dir;
                let Some(nl) = self.get(n, c) else {
                    // Light that reached a cube not here may have come from what is gone now.
                    if v > 1 {
                        self.missed.insert(n >> 4);
                    }
                    continue;
                };
                if nl == 0 {
                    continue;
                }
                let derived = nl <= reach(v, c == SKY && d == 2);
                if derived {
                    let (state, _) = self.read(n).unwrap();
                    let e = self.emit(n, state, c);
                    self.put(n, c, e);
                    self.remove.push_back((n, nl));
                    if e > 0 {
                        self.add.push_back((n, e, NO_DIR));
                    }
                } else {
                    self.add.push_back((n, nl, NO_DIR));
                }
            }
        }
    }

    fn channels(&self) -> &'static [usize] {
        if self.sky { &[0, 1, 2, 3] } else { &[1, 2, 3] }
    }

    /// Lights a freshly inserted cube and spreads its light into loaded neighbors.
    /// `open_above`: the cube above is unloaded but known to be open sky.
    pub fn light_new(&mut self, cp: IVec3, open_above: bool) {
        crate::diag::LIGHT_CUBES.add(1);
        let _t = crate::diag::timed(&crate::diag::LIGHT_NS);
        let base = cp * 16;
        let Some(cube) = self.map.cube(cp) else { return };
        let states = &self.c.tight;
        let all_clear = cube.layouts().next().is_none() && cube.palette().iter().all(|&s| states[s as usize].clear());
        let all_opaque = cube.layouts().next().is_none() && cube.palette().iter().all(|&s| states[s as usize].dark());
        let emits = cube
            .palette()
            .iter()
            .any(|&s| states[s as usize].light != [0; 3])
            || cube
                .layouts()
                .any(|(i, _)| cube.light_material(self.c, i).light != [0; 3]);
        self.map.cube_mut(cp).unwrap().fill_light(0);
        self.forget();
        self.changed.insert(cp);

        if self.sky && !all_opaque {
            let above = cp + IVec3::Y;
            let from_above: Option<[u8; 256]> = match self.map.cube(above) {
                Some(a) => Some(std::array::from_fn(|i| ch(a.light(index(i % 16, 0, i / 16)), SKY))),
                None if open_above => Some([SKY_FULL; 256]),
                None => None,
            };
            let mut full = false;
            if let Some(src) = from_above {
                if all_clear && src.iter().all(|&v| v == SKY_FULL) {
                    full = true;
                    // Open air: the whole cube is full sky, only the borders can spread further.
                    self.map.cube_mut(cp).unwrap().fill_light(SKY_FULL as u32);
                    self.forget();
                    // Only faces whose neighbor can still take light need seeds; missing
                    // neighbors pull from this cube when they arrive.
                    for (d, face) in [(2, 0), (0, 1), (1, 2), (4, 3), (5, 4)] {
                        if !self.accepts(cp + DIRS[d], SKY, SKY_FULL) {
                            continue;
                        }
                        for a in 0..16 {
                            for b in 0..16 {
                                let p = base
                                    + match face {
                                        0 => IVec3::new(a, 0, b),
                                        1 => IVec3::new(0, a, b),
                                        2 => IVec3::new(15, a, b),
                                        3 => IVec3::new(a, b, 0),
                                        _ => IVec3::new(a, b, 15),
                                    };
                                // Seed only where the cell across can still get brighter: a
                                // neighbor lit earlier is usually full already.
                                let Some((state, light)) = self.read(p + DIRS[d]) else { continue };
                                if self.passed_from(p, state, d, SKY_FULL, SKY) > ch(light, SKY) {
                                    self.add.push_back((p, SKY_FULL, NO_DIR));
                                }
                            }
                        }
                    }
                } else if self.fast {
                    self.sky_down(cp, &src);
                } else {
                    for x in 0..16 {
                        for z in 0..16 {
                            let v = src[(z * 16 + x) as usize];
                            if v == 0 {
                                continue;
                            }
                            let p = base + IVec3::new(x, 15, z);
                            let (state, _) = self.read(p).unwrap();
                            let nv = self.passed_from(p + IVec3::Y, state, 2, v, SKY);
                            if nv > 0 {
                                self.put(p, SKY, nv);
                                self.add.push_back((p, nv, NO_DIR));
                            }
                        }
                    }
                }
            }
            // Full sky everywhere already: neighbors cannot raise anything here.
            if !full {
                self.seed_from_neighbors(cp, SKY, &[0, 1, 2, 4, 5]);
            }
            self.propagate(SKY);
        }

        for c in 1..4 {
            if !all_opaque {
                self.seed_from_neighbors(cp, c, &[0, 1, 2, 3, 4, 5]);
            }
            if emits {
                for i in 0..4096usize {
                    let state = self.map.cube(cp).unwrap().light_material(self.c, i);
                    let p = base + crate::world::cube::offset(i);
                    let e = self.emit(p, state, c);
                    if e > 0 {
                        self.put(p, c, e);
                        self.add.push_back((p, e, NO_DIR));
                    }
                }
            }
            self.propagate(c);
        }
    }

    /// chiacraft (light-runs, 12-06): sky from above into a cube cleared to dark, Starlight's way:
    /// each column filled straight down first (as the flood fill would: `passed_from` going down),
    /// then only cells whose light can still go somewhere queued: a side neighbor darker than them,
    /// or the cube below. Nothing above or straight below can gain from them (a column's light only
    /// falls going down), so the flood fill ends where it would from the 256 top cells, with a
    /// fraction of the queue (`light_new`'s ~430 us a mixed cube was mostly this, 12-06).
    fn sky_down(&mut self, cp: IVec3, src: &[u8; 256]) {
        let base = cp * 16;
        let mut lv = [0u8; 4096];
        for z in 0..16 {
            for x in 0..16 {
                let mut v = src[z * 16 + x];
                let mut from = base + IVec3::new(x as i32, 16, z as i32);
                for y in (0..16).rev() {
                    if v == 0 {
                        break;
                    }
                    let p = base + IVec3::new(x as i32, y as i32, z as i32);
                    let (state, _) = self.read(p).unwrap();
                    let nv = self.passed_from(from, state, 2, v, SKY);
                    if nv == 0 {
                        break;
                    }
                    self.put(p, SKY, nv);
                    lv[index(x, y, z)] = nv;
                    v = nv;
                    from = p;
                }
            }
        }
        for (i, &v) in lv.iter().enumerate() {
            if v == 0 {
                continue;
            }
            let l = crate::world::cube::offset(i);
            let p = base + l;
            let mut seed = false;
            for d in [0usize, 1, 4, 5, 2] {
                if d == 2 && l.y > 0 {
                    continue;
                }
                let n = l + DIRS[d];
                if n.cmpge(IVec3::ZERO).all() && n.cmplt(IVec3::splat(16)).all() && lv[index(n.x as usize, n.y as usize, n.z as usize)] >= v
                {
                    continue;
                }
                let Some((state, light)) = self.read(p + DIRS[d]) else { continue };
                if self.passed_from(p, state, d, v, SKY) > ch(light, SKY) {
                    seed = true;
                    break;
                }
            }
            if seed {
                self.add.push_back((p, v, NO_DIR));
            }
        }
    }

    /// Finishes a cube lit on its own by `prelight` (open sky above, its own emitters): pulls
    /// light in from loaded neighbors and pushes its own out to them. The caller checked that
    /// the cube above gives full sky (or is open), so the inside light needs no redo.
    pub fn light_prelit(&mut self, cp: IVec3) {
        self.join(cp, false);
    }

    /// chiacraft (light-load): finishes a cube loaded with the light it was saved with (the server's,
    /// whole: its sky from above included), as `light_prelit` does one lit on its own, except that
    /// sky may also come from the cube above and go up into it: whatever came while it was away is
    /// pulled in, whatever it gives is pushed out. Light that left while it was away is not in it:
    /// such a cube is lit afresh instead (`Lighter::missed`, area edits near it).
    pub fn light_saved(&mut self, cp: IVec3) {
        self.join(cp, true);
    }

    fn join(&mut self, cp: IVec3, saved: bool) {
        crate::diag::LIGHT_CUBES.add(1);
        let _t = crate::diag::timed(&crate::diag::LIGHT_NS);
        self.forget();
        self.changed.insert(cp);
        let base = cp * 16;
        let Some(cube) = self.map.cube(cp) else { return };
        let all_opaque = cube.layouts().next().is_none()
            && cube
                .palette()
                .iter()
                .all(|&s| self.c.tight[s as usize].dark());
        if all_opaque {
            return;
        }
        let uniform = cube.uniform_light();
        for &c in self.channels() {
            // Sky from above is already in; from below and the sides it may still come.
            let dirs: &[usize] = if c == SKY && !saved { &[0, 1, 2, 4, 5] } else { &[0, 1, 2, 3, 4, 5] };
            if !(c == SKY && uniform.is_some_and(|l| ch(l, SKY) == SKY_FULL)) {
                self.seed_from_neighbors(cp, c, dirs);
            }
            // Nothing of its own to push out (an air cube's block light).
            if uniform.is_some_and(|l| ch(l, c) <= 1) {
                self.propagate(c);
                continue;
            }
            for d in 0..6 {
                if c == SKY && d == 3 && !saved {
                    continue;
                }
                let n = cp + DIRS[d];
                if !self.accepts(n, c, 2) {
                    continue;
                }
                for a in 0..16 {
                    for b in 0..16 {
                        let local = match d {
                            0 => IVec3::new(0, a, b),
                            1 => IVec3::new(15, a, b),
                            2 => IVec3::new(a, 0, b),
                            3 => IVec3::new(a, 15, b),
                            4 => IVec3::new(a, b, 0),
                            _ => IVec3::new(a, b, 15),
                        };
                        let p = base + local;
                        let Some(v) = self.get(p, c) else { continue };
                        if v <= 1 {
                            continue;
                        }
                        let Some((state, light)) = self.read(p + DIRS[d]) else { continue };
                        if self.passed_from(p, state, d, v, c) > ch(light, c) {
                            self.add.push_back((p, v, NO_DIR));
                        }
                    }
                }
            }
            self.propagate(c);
        }
    }

    /// Whether cube `n` may still gain light on channel `c` from a neighbor at `level`: loaded,
    /// not solid all through, and not already uniformly at that level.
    fn accepts(&self, n: IVec3, c: usize, level: u8) -> bool {
        let Some(cube) = self.map.cube(n).filter(|_| self.map.writable(n)) else { return false };
        if cube.uniform_light().is_some_and(|l| ch(l, c) >= level) {
            return false;
        }
        cube.layouts().next().is_some()
            || !cube
                .palette()
                .iter()
                .all(|&s| self.c.tight[s as usize].dark())
    }

    fn seed_from_neighbors(&mut self, cp: IVec3, c: usize, dirs: &[usize]) {
        let base = cp * 16;
        for &d in dirs {
            if !self.map.gives_light(cp + DIRS[d]) {
                continue;
            }
            let Some(n) = self.map.cube(cp + DIRS[d]) else { continue };
            // A uniformly dark neighbor has nothing to give.
            if n.uniform_light().is_some_and(|l| ch(l, c) <= 1) {
                continue;
            }
            for a in 0..16 {
                for b in 0..16 {
                    let local = match d {
                        0 => IVec3::new(-1, a, b),
                        1 => IVec3::new(16, a, b),
                        2 => IVec3::new(a, -1, b),
                        3 => IVec3::new(a, 16, b),
                        4 => IVec3::new(a, b, -1),
                        _ => IVec3::new(a, b, 16),
                    };
                    let p = base + local;
                    if let Some(v) = self.get(p, c) {
                        if v > 1 {
                            // chiacraft (light-runs): only where the cell across can still get
                            // brighter (Starlight's way; the flood fill would stop there anyway).
                            if self.fast
                                && let Some((state, light)) = self.read(p - DIRS[d])
                                && self.passed_from(p, state, d ^ 1, v, c) <= ch(light, c)
                            {
                                continue;
                            }
                            self.add.push_back((p, v, NO_DIR));
                        }
                    }
                }
            }
        }
    }

    /// Spreads light on channel `c` from cells already holding it (`outward`'s seeds).
    pub fn spread(&mut self, c: usize, seeds: impl Iterator<Item = (IVec3, u8)>) {
        self.add.extend(seeds.map(|(p, v)| (p, v, NO_DIR)));
        self.propagate(c);
    }

    /// Relights after the block at `p` changed from `old` to the state now stored there.
    pub fn block_changed(&mut self, p: IVec3, old: u32) {
        let Some((new, _)) = self.read(p) else { return };
        if self.tight(old).same_light(&new) {
            return;
        }
        for &c in self.channels() {
            self.relight_at(p, new, c);
        }
    }

    /// `extra` changed at `p`.
    pub fn source_changed(&mut self, p: IVec3) {
        let Some((state, _)) = self.read(p) else { return };
        for c in 1..=3 {
            self.relight_at(p, state, c);
        }
    }

    /// chiacraft (near cubes, 11-30): cube `cp` was lit as if open sky were above it and the cube
    /// above has come now: the sky light of its top layer is taken back (with all that came of it,
    /// in this cube and around) and lit again from what is really there, the cube above included.
    /// The client's band guess (`client::terrain` `band_sky`), corrected when wrong.
    pub fn sky_above_came(&mut self, cp: IVec3) {
        if !self.sky {
            return;
        }
        let base = cp * 16;
        for z in 0..16 {
            for x in 0..16 {
                let p = base + IVec3::new(x, 15, z);
                let v = self.get(p, SKY).unwrap_or(0);
                if v > 0 {
                    self.put(p, SKY, 0);
                    self.remove.push_back((p, v));
                }
            }
        }
        self.unpropagate(SKY);
        for z in 0..16 {
            for x in 0..16 {
                let q = base + IVec3::new(x, 16, z);
                if let Some(v) = self.get(q, SKY).filter(|&v| v > 0) {
                    self.add.push_back((q, v, NO_DIR));
                }
            }
        }
        self.propagate(SKY);
    }

    fn relight_at(&mut self, p: IVec3, new: Tight, c: usize) {
        {
            let cur = self.get(p, c).unwrap_or(0);
            self.put(p, c, 0);
            self.remove.push_back((p, cur));
            self.unpropagate(c);
            let e = self.emit(p, new, c);
            if e > 0 {
                self.put(p, c, e);
                self.add.push_back((p, e, NO_DIR));
            }
            for dir in DIRS {
                if let Some(v) = self.get(p + dir, c) {
                    if v > 0 {
                        self.add.push_back((p + dir, v, NO_DIR));
                    }
                }
            }
            self.propagate(c);
        }
    }
}

/// Cells of cube `cp` whose light would raise a neighbor across its faces: (cell, channel,
/// value), for `Lighter::spread`. Only reads, so cubes lit apart can be looked at side by side.
pub fn outward<M: CubeMap>(map: &M, c: &Content, sky: bool, cp: IVec3, out: &mut Vec<(IVec3, u8, u8)>) {
    let Some(cube) = map.cube(cp) else { return };
    let opaque = |cube: &Cube| cube.layouts().next().is_none() && cube.palette().iter().all(|&s| c.tight[s as usize].dark());
    if opaque(cube) {
        return;
    }
    let base = cp * 16;
    let uniform = cube.uniform_light();
    let channels: &[usize] = if sky { &[0, 1, 2, 3] } else { &[1, 2, 3] };
    for d in 0..6 {
        let Some(n) = map.cube(cp + DIRS[d]) else { continue };
        if opaque(n) {
            continue;
        }
        let nu = n.uniform_light();
        for &ch_ in channels {
            let most = reach(SKY_FULL, ch_ == SKY && d == 2);
            if uniform.is_some_and(|l| ch(l, ch_) <= 1) || nu.is_some_and(|l| ch(l, ch_) >= most) {
                continue;
            }
            for a in 0..16 {
                for b in 0..16 {
                    let local = match d {
                        0 => IVec3::new(0, a, b),
                        1 => IVec3::new(15, a, b),
                        2 => IVec3::new(a, 0, b),
                        3 => IVec3::new(a, 15, b),
                        4 => IVec3::new(a, b, 0),
                        _ => IVec3::new(a, b, 15),
                    };
                    let v = ch(cube.light(index(local.x as usize, local.y as usize, local.z as usize)), ch_);
                    if v <= 1 {
                        continue;
                    }
                    let from = cube.light_material(c, index(local.x as usize, local.y as usize, local.z as usize));
                    let q = (local + DIRS[d]) & 15;
                    let i = index(q.x as usize, q.y as usize, q.z as usize);
                    if passed(&from, &n.light_material(c, i), d, v, ch_) > ch(n.light(i), ch_) {
                        out.push((base + local, ch_ as u8, v));
                    }
                }
            }
        }
    }
}

/// The light the other blocks of a cell give, per channel: each part shines.
fn parts_glow(t: &[Tight], parts: &[u32]) -> [u8; 3] {
    parts
        .iter()
        .fold([0; 3], |m, &s| std::array::from_fn(|i| m[i].max(t[s as usize].light[i])))
}

/// Lights a cube alone, as if open sky were above it and nothing beside it: the expensive
/// inside part of `light_new`, done on a generation worker.
pub fn prelight(c: &Content, cube: &mut Cube, sky: bool) {
    crate::diag::PRELIT.add(1);
    let _t = crate::diag::timed(&crate::diag::PRELIT_NS);
    if cube.layouts().next().is_some() {
        return prelight_reference(c, cube, sky);
    }
    let t = &c.tight;
    let palette = cube.palette();
    let all_opaque = palette.iter().all(|&s| t[s as usize].dark());
    let all_clear = palette.iter().all(|&s| t[s as usize].clear());
    let parts: Vec<(usize, [u8; 3])> = cube
        .all_extras()
        .map(|(i, parts)| (i, parts_glow(t, parts)))
        .filter(|g| g.1 != [0; 3])
        .collect();
    let emits = palette.iter().any(|&s| t[s as usize].light != [0; 3]) || !parts.is_empty();
    let sky = sky && !all_opaque;
    if !emits && (!sky || all_clear) {
        cube.fill_light(if sky { SKY_FULL as u32 } else { 0 });
        return;
    }
    // Flat arrays per property and per channel: the flood reads them for every step, and a
    // generic cube map (hash lookups, palette decoding) cost several times the flood itself.
    let props: Vec<Tight> = palette.iter().map(|&s| t[s as usize]).collect();
    let mut idx: Box<[u8; 4096]> = Box::new([0; 4096]);
    cube.palette_indices(&mut idx);
    let mut light = [[0u8; 4096]; 4];
    let mut queue: Vec<(u16, u8)> = Vec::new();
    let flood = |light: &mut [u8; 4096], queue: &mut Vec<(u16, u8)>, c: usize| {
        let mut head = 0;
        while head < queue.len() {
            let (i, v) = queue[head];
            head += 1;
            let i = i as usize;
            if light[i] != v {
                continue;
            }
            let (x, y, z) = (i & 15, i >> 8, (i >> 4) & 15);
            for (d, ok, n) in [
                (0, x > 0, i.wrapping_sub(1)),
                (1, x < 15, i + 1),
                (2, y > 0, i.wrapping_sub(256)),
                (3, y < 15, i + 256),
                (4, z > 0, i.wrapping_sub(16)),
                (5, z < 15, i + 16),
            ] {
                if !ok {
                    continue;
                }
                let nv = passed(&props[idx[i] as usize], &props[idx[n] as usize], d, v, c);
                if nv > light[n] {
                    light[n] = nv;
                    queue.push((n as u16, nv));
                }
            }
        }
        queue.clear();
    };
    if sky {
        // Straight down from open sky first, column by column; the flood spreads the rest.
        for col in 0..256 {
            let mut v = SKY_FULL;
            for y in (0..16).rev() {
                let i = y * 256 + col;
                // Open sky above the top: air.
                let above = if y == 15 { &t[0] } else { &props[idx[i + 256] as usize] };
                let nv = passed(above, &props[idx[i] as usize], 2, v, SKY);
                // Only full sky goes on down here, dimmer light is the flood's; but for the
                // top row, which nothing else in the cube lights.
                if nv == 0 || (nv < SKY_FULL && y < 15) {
                    break;
                }
                v = nv;
                light[0][i] = v;
                queue.push((i as u16, v));
            }
        }
        flood(&mut light[0], &mut queue, SKY);
    }
    if emits {
        for ch in 0..3 {
            for i in 0..4096 {
                let e = props[idx[i] as usize].light[ch];
                if e > 0 {
                    light[ch + 1][i] = e;
                    queue.push((i as u16, e));
                }
            }
            for &(i, glow) in &parts {
                if glow[ch] > light[ch + 1][i] {
                    light[ch + 1][i] = glow[ch];
                    queue.push((i as u16, glow[ch]));
                }
            }
            flood(&mut light[ch + 1], &mut queue, ch + 1);
        }
    }
    cube.set_light_channels(&light);
}

/// The way `prelight` did it before its flat arrays, for `core:terrain_check` to compare with.
pub fn prelight_reference(c: &Content, cube: &mut Cube, sky: bool) {
    struct One<'a>(&'a mut Cube);
    impl CubeMap for One<'_> {
        fn cube(&self, p: IVec3) -> Option<&Cube> {
            (p == IVec3::ZERO).then_some(&*self.0)
        }
        fn cube_mut(&mut self, p: IVec3) -> Option<&mut Cube> {
            (p == IVec3::ZERO).then_some(&mut *self.0)
        }
    }
    let mut one = One(cube);
    Lighter::new(&mut one, c, sky).light_new(IVec3::ZERO, true);
    cube.mask_light(!0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_packing() {
        let v = with(with(0, 0, 15), 3, 200);
        assert_eq!(ch(v, 0), 15);
        assert_eq!(ch(v, 3), 200);
        assert_eq!(ch(v, 1), 0);
    }

    #[test]
    fn light_steps() {
        // Full sky straight down through clear blocks keeps its strength, nothing else does.
        assert_eq!(step(SKY_FULL, 0, true), SKY_FULL);
        assert_eq!(step(SKY_FULL, 0, false), SKY_FULL - 1);
        assert_eq!(step(SKY_FULL, 1, true), SKY_FULL - 1);
        assert_eq!(step(SKY_FULL, 3, true), SKY_FULL - 3);
        assert_eq!(step(14, 0, true), 13);
        assert_eq!(step(2, 5, false), 0);
        assert_eq!(reach(SKY_FULL, true), SKY_FULL);
        assert_eq!(reach(0, false), 0);
    }

    #[test]
    fn sky_from_above() {
        assert_eq!(sky_below(None, true), SkyBelow::Full);
        assert_eq!(sky_below(None, false), SkyBelow::Dark);
        assert_eq!(sky_below(Some(&Cube::uniform(0, SKY_FULL as u32)), false), SkyBelow::Full);
        assert_eq!(sky_below(Some(&Cube::uniform(0, 0)), true), SkyBelow::Dark);
        assert_eq!(sky_below(Some(&Cube::uniform(0, 7)), true), SkyBelow::Partial);
    }
}
