//! Opt-in trace of the inputs to Lod::cover, with a CPU-only replayer.
//! See tools/lod-replay.md. No terrain generation, graphics device or world files are needed to replay.
use super::*;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;

type Keys = FxHashSet<TileKey>;

#[derive(Default, Serialize, Deserialize)]
struct Delta {
    add: Vec<TileKey>,
    remove: Vec<TileKey>,
}

impl Delta {
    fn between(old: &mut Keys, new: Keys) -> Self {
        let add = new.difference(old).copied().collect();
        let remove = old.difference(&new).copied().collect();
        *old = new;
        Self { add, remove }
    }

    fn apply(&self, keys: &mut Keys) {
        for k in &self.remove {
            keys.remove(k);
        }
        keys.extend(self.add.iter().copied());
    }
}

#[derive(Default)]
struct State {
    needed: Keys,
    prior: Keys,
    expected: Keys,
    ready: Keys,
    waiting: Keys,
    held: Keys,
    protected: Keys,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Events {
    pub asked: Vec<TileKey>,
    pub uploaded: Vec<TileKey>,
    pub refused: Vec<TileKey>,
    pub rejected: Vec<TileKey>,
    pub evicted: Vec<TileKey>,
    pub lost_cover: Vec<TileKey>,
}

#[derive(Default, Serialize, Deserialize)]
struct Frame {
    version: u8,
    reset: bool,
    frame: u64,
    ms: u64,
    pos: [f64; 3],
    level: u32,
    needed: Delta,
    prior: Delta,
    expected: Delta,
    ready: Delta,
    waiting: Delta,
    held: Delta,
    protected: Delta,
    // Previously drawn tiles leaving the frontier inside the current view and far band.
    check: Vec<TileKey>,
    events: Events,
}

pub(super) struct Recorder {
    out: BufWriter<File>,
    started: Instant,
    bytes: usize,
    state: State,
    frame: Frame,
    pub events: Events,
}

impl Recorder {
    pub fn open() -> Option<Box<Self>> {
        let path = std::env::var_os("WEFT_LOD_RECORD")?;
        let file = File::create_new(path).map_err(|e| log::warn!("LOD recorder disabled: {e}")).ok()?;
        let mut r = Self {
            out: BufWriter::new(file),
            started: Instant::now(),
            bytes: 0,
            state: State::default(),
            frame: Frame::default(),
            events: Events::default(),
        };
        r.reset();
        Some(Box::new(r))
    }

    pub fn reset(&mut self) {
        self.frame.reset = true;
        self.state = State::default();
        self.events = Events::default();
    }

    pub fn capture(&mut self, lod: &Lod, view: LodView, needed: &Keys, next: &[TileKey]) -> bool {
        if !keep_partial() || keep_recent() || merge_hold() {
            log::warn!("LOD recording stopped: requires keep_partial=1, keep_recent=0 and merge_hold=0");
            return false;
        }
        let expected: Keys = next.iter().copied().collect();
        let p = DVec2::new(view.pos.x, view.pos.z);
        let planes = super::super::world_render::projection_planes(view.projection);
        let mut check = Vec::new();
        for &k in lod.frontier.difference(&expected) {
            let (near, far) = k.distance(p);
            if near < view.hide as f64 || far > view.reach as f64 {
                continue;
            }
            let o = k.origin();
            let min = DVec3::new(o.x as f64, lod.heights_at.0, o.y as f64);
            let max = DVec3::new((o.x + k.size()) as f64, lod.heights_at.1, (o.y + k.size()) as f64);
            if view.area((min - view.pos).as_vec3(), (max - view.pos).as_vec3(), &planes) > 0.0 {
                check.push(k);
            }
        }
        check.sort_unstable();
        let s = &mut self.state;
        self.frame = Frame {
            version: 1,
            reset: self.frame.reset,
            frame: lod.pick_frame,
            ms: self.started.elapsed().as_millis() as u64,
            pos: view.pos.to_array(),
            level: lod.max_level,
            needed: Delta::between(&mut s.needed, needed.clone()),
            prior: Delta::between(&mut s.prior, lod.frontier.clone()),
            expected: Delta::between(&mut s.expected, expected),
            ready: Delta::between(&mut s.ready, lod.ready.keys().copied().collect()),
            waiting: Delta::between(&mut s.waiting, lod.grove_wait.keys().copied().collect()),
            held: Delta::between(&mut s.held, lod.import_held.keys().chain(lod.held_above.keys()).copied().collect()),
            protected: Delta::between(&mut s.protected, lod.cover_held.keys().copied().collect()),
            check,
            events: Events::default(),
        };
        true
    }

    pub fn write(&mut self) -> bool {
        self.frame.events = std::mem::take(&mut self.events);
        let result = (|| -> io::Result<()> {
            let mut line = serde_json::to_vec(&self.frame)?;
            line.push(b'\n');
            if self.bytes + line.len() > 256 << 20 {
                return Err(io::Error::other("256 MiB limit reached"));
            }
            self.out.write_all(&line)?;
            self.out.flush()?;
            self.bytes += line.len();
            Ok(())
        })();
        if let Err(e) = result {
            log::warn!("LOD recording stopped: {e}");
            return false;
        }
        self.frame.reset = false;
        true
    }
}

/// Replay each recorded cover decision from its own live inputs. A difference on one frame must
/// not feed back into the next one, so the first divergence is easy to isolate.
pub fn run(path: &Path) -> io::Result<()> {
    let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
    let mut state = State::default();
    let mut frames = 0;
    let mut mismatches = 0;
    let mut gaps = 0;
    let mut bounces = 0;
    let mut repeats = 0;
    let mut violations = 0;
    let mut failures = 0;
    let mut retries = FxHashMap::default();
    let mut asked = Keys::default();
    let mut coarse = Keys::default();
    let mut last_pos = None;
    let stamp = Instant::now();
    for line in BufReader::new(File::open(path)?).lines() {
        let f: Frame = serde_json::from_str(&line?)?;
        if f.version != 1 || f.level > MAX_LEVEL || frames == 0 && !f.reset {
            return Err(io::Error::other("invalid or incompatible LOD recording"));
        }
        if f.reset {
            state = State::default();
            drop(lod.ready.drain());
            retries.clear();
            last_pos = None;
        }
        if last_pos != Some(f.pos) {
            asked.clear();
            coarse.clear();
            last_pos = Some(f.pos);
        }
        let e = &f.events;
        for k in &e.lost_cover {
            violations += 1;
            println!("{} ms protected eviction {k:?}", f.ms);
        }
        f.needed.apply(&mut state.needed);
        f.prior.apply(&mut state.prior);
        f.expected.apply(&mut state.expected);
        f.waiting.apply(&mut state.waiting);
        f.held.apply(&mut state.held);
        f.protected.apply(&mut state.protected);
        for k in &f.ready.remove {
            lod.ready.remove(k);
        }
        for &k in &f.ready.add {
            lod.ready.insert(k, ReadyTile::default());
        }
        lod.max_level = f.level;
        lod.frontier.clone_from(&state.prior);
        lod.grove_wait = state.waiting.iter().map(|&k| (k, stamp)).collect();
        lod.import_held = state.held.iter().map(|&k| (k, stamp)).collect();
        let mut next = Vec::new();
        for &root in state.needed.iter().filter(|k| k.level == f.level) {
            lod.cover(root, &state.needed, &mut next);
        }
        lod.frontier = next.into_iter().collect();
        if lod.frontier != state.expected {
            mismatches += 1;
            let first = lod.frontier.symmetric_difference(&state.expected).min();
            println!("{} ms frame {} replay diverged at {first:?}", f.ms, f.frame);
        }
        for &k in &f.check {
            if !lod.area_drawn(k) {
                gaps += 1;
                println!("{} ms frame {} possible gap {k:?}", f.ms, f.frame);
            } else if (k.level + 1..=f.level).any(|l| lod.frontier.contains(&k.ancestor_at(l))) {
                coarse.insert(k);
            }
        }
        for k in &f.expected.add {
            if coarse.remove(k) {
                bounces += 1;
            }
        }
        for &k in &e.asked {
            if !asked.insert(k) {
                repeats += 1;
            }
        }
        failures += e.refused.len() + e.rejected.len();
        for &k in &e.rejected {
            retries.entry(k).or_insert(f.ms);
        }
        for k in &e.uploaded {
            retries.remove(k);
        }
        retries.retain(|k, _| state.needed.contains(k));
        frames += 1;
    }
    if frames == 0 {
        return Err(io::Error::other("no LOD frames"));
    }
    let mut pending: Vec<_> = retries.into_iter().collect();
    pending.sort_unstable();
    for (k, ms) in pending {
        println!("{ms} ms rejected replacement still wanted at trace end {k:?}");
    }
    println!("{frames} picks, {mismatches} divergences, {gaps} possible gaps, {bounces} fine-coarse-fine returns, {repeats} stationary re-asks, {failures} refusals, {violations} protected evictions");
    if mismatches + violations > 0 {
        return Err(io::Error::other("LOD replay invariant failed"));
    }
    Ok(())
}
