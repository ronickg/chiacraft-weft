// tile-key: skip (the cover recorder and its replay: no tile is shaped here; `build.rs` `mesher_hash`)
//! chiacraft (lod-replay, 12-11): ported from PR #6 "Record and replay far terrain coverage without a GPU" onto
//! the LOD fold. An opt-in record of every input `Lod::cover` reads in a pick, and a CPU-only replay of it.
//!
//! With `WEFT_LOD_RECORD=<new file>` set when the game starts, each pick that runs `cover` writes one JSON line:
//! the pick's tree (`needed`), last frame's shown set (`frontier`), the made tiles and which are GPU-made (`far`),
//! those waiting for their groves (`grove_wait`), those held for their imported region (`import_held`), the
//! cover switches (`CoverFlags`), and for the time-based holds the ages `cover` compares (`left_at` under
//! `keep_recent`; `hold_times`, `hold_cap` and `frontier_above` under `merge_hold`). Then what `cover` chose (the
//! next shown set, and the masked parents with their quadrants), and what happened since the last line: tiles
//! asked, made, let go, refused for memory, and remakes refused. Sets are written as changes from the line before.
//!
//! `cargo run -p weft_engine --example lod_replay -- FILE` runs `cover` again on each line's own inputs and
//! reports any pick where it chooses differently (a divergence). It also lists leads: tiles drawn last frame
//! inside the view and far band whose whole area nothing draws now (possible gaps), fine-coarse-fine returns,
//! tiles asked again while the camera stood still, refusals, and refused remakes still wanted at the end.
//!
//! Recording clones the sets and writes a line on the frame thread every pick: never for timing runs. It answers
//! cover logic on identical inputs; not timing, streaming, uploads, fades, shader masks or looks
//! (`notes/crew/lod-replay.md`).
use super::*;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;

/// A tile key as written: (level, x, z).
type K = (u32, i32, i32);
type Keys = FxHashSet<TileKey>;

fn k(t: TileKey) -> K {
    (t.level, t.x, t.z)
}

fn t(k: K) -> TileKey {
    TileKey { level: k.0, x: k.1, z: k.2 }
}

fn sorted(keys: impl Iterator<Item = TileKey>) -> Vec<K> {
    let mut v: Vec<K> = keys.map(k).collect();
    v.sort_unstable();
    v
}

#[derive(Default, Serialize, Deserialize)]
struct Delta {
    add: Vec<K>,
    remove: Vec<K>,
}

impl Delta {
    fn between(old: &mut Keys, new: Keys) -> Self {
        let add = sorted(new.difference(old).copied());
        let remove = sorted(old.difference(&new).copied());
        *old = new;
        Self { add, remove }
    }

    fn apply(&self, keys: &mut Keys) {
        for &r in &self.remove {
            keys.remove(&t(r));
        }
        keys.extend(self.add.iter().map(|&a| t(a)));
    }
}

/// The sets as of the last line (the recorder's to diff against, the replay's to rebuild).
#[derive(Default)]
struct State {
    needed: Keys,
    prior: Keys,
    expected: Keys,
    ready: Keys,
    far: Keys,
    waiting: Keys,
    held: Keys,
    above: Keys,
    pending: Keys,
}

#[derive(Default, Serialize, Deserialize)]
struct Events {
    /// Asked since the last line (new in `pending`).
    asked: Vec<K>,
    /// Made (new in `ready`) and let go (gone from it) since the last line.
    made: Vec<K>,
    gone: Vec<K>,
    /// Refused an upload for far memory (`memory_pressure`, `memory_soft_fail`).
    refused: Vec<K>,
    /// A remake not uploaded (far memory): the shown slot stays.
    rejected: Vec<K>,
}

#[derive(Default, Serialize, Deserialize)]
struct Frame {
    version: u8,
    frame: u64,
    ms: u64,
    pos: [f64; 3],
    level: u32,
    flags: CoverFlags,
    masked_force: bool,
    hold_cap_ns: u64,
    needed: Delta,
    prior: Delta,
    ready: Delta,
    far: Delta,
    waiting: Delta,
    held: Delta,
    above: Delta,
    /// `left_at` younger than `KEEP_RECENT` (key, ns before the pass), under `keep_recent`.
    left: Vec<(K, u64)>,
    /// `hold_times` (key, ns before the pass), under `merge_hold`.
    holds: Vec<(K, u64)>,
    /// What `cover` chose: the next shown set, and the masked parents with their children's quadrants.
    expected: Delta,
    mask: Vec<(K, u8)>,
    /// Tiles shown last frame and not now, inside the view and the far band (possible gaps, for the replay).
    check: Vec<K>,
    events: Events,
}

const VERSION: u8 = 2;
const LIMIT: usize = 256 << 20;

pub(super) struct Recorder {
    out: BufWriter<File>,
    started: Instant,
    bytes: usize,
    state: State,
    frame: Frame,
    /// A line taken (`begin`, `end`) and not written yet.
    open: bool,
    events: Events,
}

impl Recorder {
    /// `WEFT_LOD_RECORD`: a new file (never one that exists). None when unset (nothing more is done) or not made.
    pub fn open() -> Option<Box<Self>> {
        let path = std::env::var_os("WEFT_LOD_RECORD")?;
        let file = File::create_new(&path)
            .map_err(|e| log::warn!("lod record: not recording ({e}): {}", path.to_string_lossy()))
            .ok()?;
        log::warn!(
            "lod record: every pick's cover inputs to {} (WEFT_LOD_RECORD; adds frame-thread work: not for timing runs)",
            path.to_string_lossy()
        );
        Some(Box::new(Self {
            out: BufWriter::new(file),
            started: Instant::now(),
            bytes: 0,
            state: State::default(),
            frame: Frame::default(),
            open: false,
            events: Events::default(),
        }))
    }

    /// Before the cover pass: its inputs (`lod.cover_now` and `lod.cover_flags` already set for it).
    pub fn begin(&mut self, lod: &Lod, view: LodView, needed: &Keys) {
        let now = lod.cover_now;
        let ns = |at: Instant| now.saturating_duration_since(at).as_nanos() as u64;
        let s = &mut self.state;
        let ready: Keys = lod.ready.keys().copied().collect();
        self.events
            .made
            .extend(sorted(ready.difference(&s.ready).copied()));
        self.events
            .gone
            .extend(sorted(s.ready.difference(&ready).copied()));
        let flags = lod.cover_flags;
        let left = if flags.keep_recent {
            let mut v: Vec<(K, u64)> = lod
                .left_at
                .iter()
                .filter(|(_, at)| now.saturating_duration_since(**at) < KEEP_RECENT)
                .map(|(&key, &at)| (k(key), ns(at)))
                .collect();
            v.sort_unstable();
            v
        } else {
            Vec::new()
        };
        let (holds, above) = if flags.merge_hold {
            let times = lod.hold_times.lock().unwrap();
            let mut v: Vec<(K, u64)> = times.0.iter().map(|(&key, &at)| (k(key), ns(at))).collect();
            v.sort_unstable();
            (v, lod.frontier_above.clone())
        } else {
            (Vec::new(), Keys::default())
        };
        let far: Keys = lod
            .ready
            .iter()
            .filter(|(_, tile)| tile.far)
            .map(|(&key, _)| key)
            .collect();
        self.frame = Frame {
            version: VERSION,
            frame: lod.pick_frame,
            ms: self.started.elapsed().as_millis() as u64,
            pos: view.pos.to_array(),
            level: lod.max_level,
            flags,
            masked_force: lod.masked_force,
            hold_cap_ns: lod.hold_cap.as_nanos() as u64,
            needed: Delta::between(&mut s.needed, needed.clone()),
            prior: Delta::between(&mut s.prior, lod.frontier.clone()),
            ready: Delta::between(&mut s.ready, ready),
            far: Delta::between(&mut s.far, far),
            waiting: Delta::between(&mut s.waiting, lod.grove_wait.keys().copied().collect()),
            held: Delta::between(&mut s.held, lod.import_held.keys().copied().collect()),
            above: Delta::between(&mut s.above, above),
            left,
            holds,
            ..Frame::default()
        };
    }

    /// After the cover pass (`lod.frontier` still last frame's): what it chose.
    pub fn end(&mut self, lod: &Lod, view: LodView, next: &[TileKey], mask: &FxHashMap<TileKey, u8>) {
        let expected: Keys = next.iter().copied().collect();
        let p = DVec2::new(view.pos.x, view.pos.z);
        let planes = super::super::world_render::projection_planes(view.projection);
        let check = sorted(lod.frontier.difference(&expected).copied().filter(|key| {
            let (near, far) = key.distance(p);
            if near < view.hide as f64 || far > view.reach as f64 {
                return false;
            }
            let o = key.origin();
            let min = DVec3::new(o.x as f64, lod.heights_at.0, o.y as f64);
            let max = DVec3::new((o.x + key.size()) as f64, lod.heights_at.1, (o.y + key.size()) as f64);
            view.area((min - view.pos).as_vec3(), (max - view.pos).as_vec3(), &planes) > 0.0
        }));
        let mut m: Vec<(K, u8)> = mask.iter().map(|(&key, &kids)| (k(key), kids)).collect();
        m.sort_unstable();
        self.frame.expected = Delta::between(&mut self.state.expected, expected);
        self.frame.mask = m;
        self.frame.check = check;
        self.open = true;
    }

    /// An upload refused for far memory.
    pub fn refused(&mut self, key: TileKey) {
        self.events.refused.push(k(key));
    }

    /// A remake not uploaded (far memory).
    pub fn rejected(&mut self, key: TileKey) {
        self.events.rejected.push(k(key));
    }

    /// After the pick's asks: the line, with the tiles asked since the last. False: recording stops.
    pub fn write(&mut self, pending: &Keys) -> bool {
        self.events
            .asked
            .extend(sorted(pending.difference(&self.state.pending).copied()));
        self.state.pending.clone_from(pending);
        if !std::mem::take(&mut self.open) {
            return true;
        }
        self.frame.events = std::mem::take(&mut self.events);
        let result = (|| -> io::Result<()> {
            let mut line = serde_json::to_vec(&self.frame)?;
            line.push(b'\n');
            if self.bytes + line.len() > LIMIT {
                return Err(io::Error::other("256 MiB written"));
            }
            self.out.write_all(&line)?;
            self.out.flush()?;
            self.bytes += line.len();
            Ok(())
        })();
        if let Err(e) = result {
            log::warn!("lod record: stopped: {e}");
            return false;
        }
        true
    }
}

/// Which of `parent`'s children `child` is.
fn quadrant(parent: TileKey, child: TileKey) -> usize {
    parent
        .children()
        .iter()
        .position(|&c| c == child)
        .unwrap_or(0)
}

/// Whether `key`'s whole area is drawn by `shown` or a masked parent's own quadrants (`mask`): by itself or a tile
/// above it, or all its children by what is under them. `above`: every ancestor of a shown tile (only those
/// branches are walked down).
fn area_drawn(key: TileKey, top: u32, shown: &Keys, above: &Keys, mask: &FxHashMap<TileKey, u8>) -> bool {
    let mut child = key;
    while child.level < top {
        let up = child.parent();
        if shown.contains(&up)
            || mask
                .get(&up)
                .is_some_and(|&kids| kids & (1 << quadrant(up, child)) == 0)
        {
            return true;
        }
        child = up;
    }
    drawn_down(key, shown, above, mask)
}

fn drawn_down(key: TileKey, shown: &Keys, above: &Keys, mask: &FxHashMap<TileKey, u8>) -> bool {
    if shown.contains(&key) {
        return true;
    }
    if key.level == 0 || !(above.contains(&key) || mask.contains_key(&key)) {
        return false;
    }
    let kids = mask.get(&key).copied();
    key.children()
        .into_iter()
        .enumerate()
        .all(|(i, c)| kids.is_some_and(|b| b & (1 << i) == 0) || drawn_down(c, shown, above, mask))
}

/// Runs `cover` again on each recorded pick's own inputs (one pick's difference never feeds the next) and prints
/// what differs, then the leads. An error for a malformed or other-version file, or for any divergence.
pub fn run(path: &Path) -> io::Result<()> {
    let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
    let mut state = State::default();
    let (mut frames, mut divergences, mut mask_divergences) = (0u64, 0u64, 0u64);
    let (mut gaps, mut bounces, mut repeats, mut failures) = (0u64, 0u64, 0u64, 0u64);
    let mut retries: FxHashMap<TileKey, u64> = FxHashMap::default();
    let mut asked = Keys::default();
    let mut coarse = Keys::default();
    let mut last_pos = None;
    for line in BufReader::new(File::open(path)?).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let f: Frame = serde_json::from_str(&line).map_err(io::Error::other)?;
        if f.version != VERSION || f.level > MAX_LEVEL {
            return Err(io::Error::other(format!("not a version {VERSION} LOD recording (line {})", frames + 1)));
        }
        if last_pos != Some(f.pos) {
            asked.clear();
            coarse.clear();
            last_pos = Some(f.pos);
        }
        f.needed.apply(&mut state.needed);
        f.prior.apply(&mut state.prior);
        f.ready.apply(&mut state.ready);
        f.far.apply(&mut state.far);
        f.waiting.apply(&mut state.waiting);
        f.held.apply(&mut state.held);
        f.above.apply(&mut state.above);
        f.expected.apply(&mut state.expected);
        // This pick's inputs, as the game had them.
        let base = Instant::now();
        let at = |ns: u64| base.checked_sub(Duration::from_nanos(ns)).unwrap_or(base);
        drop(lod.ready.drain());
        for &key in &state.ready {
            lod.ready
                .insert(key, ReadyTile { far: state.far.contains(&key), ..ReadyTile::default() });
        }
        lod.max_level = f.level;
        lod.cover_flags = f.flags;
        lod.masked_force = f.masked_force;
        lod.cover_now = base;
        lod.hold_cap = Duration::from_nanos(f.hold_cap_ns);
        lod.frontier.clone_from(&state.prior);
        lod.frontier_above.clone_from(&state.above);
        lod.grove_wait = state.waiting.iter().map(|&key| (key, base)).collect();
        lod.import_held = state.held.iter().map(|&key| (key, base)).collect();
        lod.left_at = f.left.iter().map(|&(key, ns)| (t(key), at(ns))).collect();
        {
            let times = lod.hold_times.get_mut().unwrap();
            times.0 = f.holds.iter().map(|&(key, ns)| (t(key), at(ns))).collect();
            times.1.clear();
        }
        lod.mask_pass.get_mut().unwrap().clear();
        let mut next = Vec::new();
        let mut roots: Vec<TileKey> = state
            .needed
            .iter()
            .copied()
            .filter(|key| key.level == f.level)
            .collect();
        roots.sort_unstable();
        for root in roots {
            lod.cover(root, &state.needed, &mut next);
        }
        let mask = std::mem::take(lod.mask_pass.get_mut().unwrap());
        let chose: Keys = next.into_iter().collect();
        if chose != state.expected {
            divergences += 1;
            let differ = chose.symmetric_difference(&state.expected);
            println!(
                "{} ms pick {} diverged: {} tiles differ, first {:?} ({} replayed, {} recorded)",
                f.ms,
                f.frame,
                differ.clone().count(),
                differ.min(),
                chose.len(),
                state.expected.len()
            );
        }
        let recorded_mask: FxHashMap<TileKey, u8> = f.mask.iter().map(|&(key, kids)| (t(key), kids)).collect();
        if mask != recorded_mask {
            mask_divergences += 1;
            println!("{} ms pick {} masked parents differ: {} replayed, {} recorded", f.ms, f.frame, mask.len(), recorded_mask.len());
        }
        // Leads, on what the game chose.
        let mut above = Keys::default();
        for &key in &state.expected {
            let mut up = key;
            while up.level < f.level {
                up = up.parent();
                if !above.insert(up) {
                    break;
                }
            }
        }
        for key in f.check.iter().map(|&c| t(c)) {
            if !area_drawn(key, f.level, &state.expected, &above, &recorded_mask) {
                gaps += 1;
                println!("{} ms pick {} possible gap {key:?} (drawn last frame, its area not whole now)", f.ms, f.frame);
            } else if (key.level + 1..=f.level).any(|l| state.expected.contains(&key.ancestor_at(l))) {
                coarse.insert(key);
            }
        }
        for key in f.expected.add.iter().map(|&a| t(a)) {
            if coarse.remove(&key) {
                bounces += 1;
            }
        }
        for key in f.events.asked.iter().map(|&a| t(a)) {
            if !asked.insert(key) {
                repeats += 1;
            }
        }
        failures += (f.events.refused.len() + f.events.rejected.len()) as u64;
        for key in f.events.rejected.iter().map(|&r| t(r)) {
            retries.entry(key).or_insert(f.ms);
        }
        for key in f.events.made.iter().map(|&m| t(m)) {
            retries.remove(&key);
        }
        retries.retain(|key, _| state.needed.contains(key));
        frames += 1;
    }
    if frames == 0 {
        return Err(io::Error::other("no picks recorded"));
    }
    let mut left: Vec<_> = retries.into_iter().collect();
    left.sort_unstable();
    for (key, ms) in left {
        println!("{ms} ms remake refused, still wanted at the end: {key:?}");
    }
    println!(
        "{frames} picks, {divergences} divergences, {mask_divergences} masked-parent divergences, {gaps} possible gaps, {bounces} fine-coarse-fine returns, {repeats} asked again standing still, {failures} refusals"
    );
    if divergences + mask_divergences > 0 {
        return Err(io::Error::other("the replay chose differently from the game"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat 4x4 grid is an independent oracle for a two-split tree. Each
    /// quadrant must use four fine tiles if possible, or its ready parent.
    /// If a quadrant has neither, the ready root replaces the whole selection.
    /// No view history, masks, fades, import holds or pending grove work here.
    #[test]
    fn exhaustive_flat_grid_cover() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        let root = TileKey { level: 2, x: -1, z: -1 };
        lod.max_level = 2;
        let leaf = |i: i32| TileKey { level: 0, x: i % 4 - 4, z: i / 4 - 4 };
        let mut needed = Keys::default();
        needed.insert(root);
        needed.extend((0..16).map(leaf));
        let mut shown = Vec::with_capacity(16);
        // With and without intermediate meshes. Each bit is one ready leaf.
        for middle in [true, false] {
            lod.ready.clear();
            lod.ready.insert(root, ReadyTile::default());
            for i in 0..4 {
                let k = TileKey { level: 1, x: i % 2 - 2, z: i / 2 - 2 };
                needed.insert(k);
                if middle {
                    lod.ready.insert(k, ReadyTile::default());
                }
            }
            for i in 0..=u16::MAX {
                // Gray code flips a single ready tile between successive cases.
                let bits = i ^ (i >> 1);
                if i != 0 {
                    let bit = i.trailing_zeros();
                    let k = leaf(bit as i32);
                    if bits & (1 << bit) == 0 {
                        lod.ready.remove(&k);
                    } else {
                        lod.ready.insert(k, ReadyTile::default());
                    }
                }
                shown.clear();
                assert!(lod.cover(root, &needed, &mut shown));
                let mut covered = 0u16;
                for &k in &shown {
                    assert!(lod.ready.contains_key(&k));
                    let width = 1 << k.level;
                    let (x, z) = (4 + width * k.x, 4 + width * k.z);
                    assert!(x >= 0 && z >= 0 && x + width <= 4 && z + width <= 4);
                    for row in z..z + width {
                        for col in x..x + width {
                            let area = 1u16 << (4 * row + col);
                            assert_eq!(covered & area, 0, "overlap, ready {bits:04x}: {shown:?}");
                            covered |= area;
                            let quad = 0x33u16 << (8 * (row / 2) + 2 * (col / 2));
                            let want = if !middle && bits != u16::MAX { 2 } else if bits & quad == quad { 0 } else { 1 };
                            assert_eq!(k.level, want, "wrong detail, ready {bits:04x}: {shown:?}");
                        }
                    }
                }
                assert_eq!(covered, u16::MAX, "gap, ready {bits:04x}: {shown:?}");
            }
        }
    }

    /// A recorded pick replays to the same cover (a masked parent over part of its children included).
    #[test]
    fn a_recorded_pick_replays_the_same() {
        let path = std::env::temp_dir().join(format!("lod_replay_test_{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        lod.masked_force = true;
        let parent = TileKey { level: 2, x: 0, z: 0 };
        let kids = parent.children();
        for &key in &[parent, kids[0], kids[1]] {
            lod.ready.insert(key, ReadyTile::default());
        }
        lod.frontier.extend([kids[0], kids[1]]);
        lod.max_level = 2;
        let needed: Keys = [parent, kids[0], kids[1], kids[2]].into_iter().collect();
        let view = LodView { pos: DVec3::ZERO, projection: Mat4::IDENTITY, tiles_per_screen: 1.0, hide: 0, reach: 1 << 20, ring: 0 };
        let out = File::create_new(&path).unwrap();
        let mut r = Recorder {
            out: BufWriter::new(out),
            started: Instant::now(),
            bytes: 0,
            state: State::default(),
            frame: Frame::default(),
            open: false,
            events: Events::default(),
        };
        lod.cover_now = Instant::now();
        r.begin(&lod, view, &needed);
        let mut next = Vec::new();
        lod.cover(parent, &needed, &mut next);
        let mask = std::mem::take(lod.mask_pass.get_mut().unwrap());
        r.end(&lod, view, &next, &mask);
        assert!(r.write(&Keys::default()));
        drop(r);
        assert!(run(&path).is_ok());
        let _ = std::fs::remove_file(&path);

        // Optional real-game fixture from tools/checks/lod_fast.py. Reuse this
        // test executable to avoid a second engine build for the replay example.
        if let Some(path) = std::env::var_os("WEFT_LOD_TEST_TRACE") {
            let path = Path::new(&path);
            assert!(std::fs::metadata(path).unwrap().len() > 0, "empty LOD trace");
            run(path).unwrap();
        }
    }
}
// tile-key: end skip
