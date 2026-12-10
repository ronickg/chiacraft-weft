//! Sound: events (`registry::SoundDef`) play one of their files, positioned in the world or not;
//! every category has its own volume (`core:volume_*` settings). All categories share one
//! environment track with low-pass filtering, volume gain and a reverb send.
//! Music streams on its own track after quiet stretches. Without an audio device everything
//! here does nothing.
//!
//! Every sound is a voice. A client may start one with a handle (`start`), loop it, and ease its
//! volume, pitch, place and muffle while it plays (`change`), then fade it out (`stop`): weather
//! beds, fire, a creature's moving call. At most `VOICES` play at once; a new one replaces the
//! one that matters least (`SoundDef::priority`, then how loud it is where the listener is) or is
//! not played, and an event may cap its own (`SoundDef::voices`).
//!
//! Files are read on their own thread, never the frame's: a small one is decoded whole (once,
//! kept while memory allows), a large one streams. A file that is too large, broken or panics
//! its decoder logs once and plays nothing.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use glam::{DVec3, Quat};
use kira::effect::filter::{FilterBuilder, FilterHandle};
use kira::effect::reverb::{ReverbBuilder, ReverbHandle};
use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};
use kira::sound::streaming::{StreamingSoundData, StreamingSoundHandle};
use kira::sound::{FromFileError, PlaybackState};
use kira::track::{SendTrackBuilder, SendTrackHandle, SpatialTrackBuilder, SpatialTrackHandle, TrackBuilder, TrackHandle};
use kira::{AudioManager, AudioManagerSettings, Decibels, DefaultBackend, Mix, Tween};
use rustc_hash::{FxHashMap, FxHashSet};
use weft_abi::{MusicSource, MusicStatus, Str, local_music as op};

use crate::assets::Assets;
use crate::content::content;

mod live;

/// How far a mod's live stream (`open_stream`) is heard.
pub(crate) const STREAM_REACH: f64 = live::REACH;
/// Live streams open at once, at most.
const MAX_STREAMS: usize = 32;

/// Sounds playing at once, at most (music aside).
pub const VOICES: usize = 64;
/// Of them streaming from disk.
pub const STREAMS: usize = 8;
/// Files larger than this stream instead of being decoded whole.
const STREAM_ABOVE: u64 = 256 * 1024;
/// Files larger than this are refused (data packages come from other players).
const MAX_FILE: u64 = 32 << 20;
/// Decoded audio kept for reuse, in frames (8 bytes each): 128 MiB. Past it the cache is
/// emptied; playing sounds keep their own copy.
const CACHE_FRAMES: usize = 16 << 20;
/// A one-shot whose file took longer than this to read is dropped: heard late is wrong.
/// Loops start whenever theirs is ready.
const LATE: Duration = Duration::from_millis(300);
/// How fast a sound that gives way to a more important one fades out.
const STEAL: Tween = Tween { start_time: kira::StartTime::Immediate, duration: Duration::from_millis(60), easing: kira::Easing::Linear };

/// A sound to play this frame: event id, position (`None` = not positioned), volume, pitch (0 =
/// the event's random range).
#[derive(Clone, Copy, Debug)]
pub struct Play {
    pub sound: u32,
    pub pos: Option<DVec3>,
    pub volume: f32,
    pub pitch: f32,
}

pub(crate) fn travel_time(distance: f64) -> f64 {
    distance / 343.0
}

#[derive(Clone, Copy)]
pub(crate) struct Arrival {
    pub pos: DVec3,
    pub distance: f64,
    pub gain: f32,
    pub cutoff: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct SourceFilter {
    pub cutoff: f32,
    pub gain: f32,
}

impl Default for SourceFilter {
    fn default() -> Self {
        Self { cutoff: 20_000.0, gain: 1.0 }
    }
}

impl SourceFilter {
    pub fn from_liquid(source: u16, listener: Option<u16>) -> Self {
        if Some(source) == listener {
            return Self::default();
        }
        content().liquids[source as usize].source_filter
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Acoustics {
    pub cutoff: f32,
    pub reverb: f32,
    pub volume: f32,
    pub feedback: f32,
    pub damping: f32,
}

impl Default for Acoustics {
    fn default() -> Self {
        Self { cutoff: 20_000.0, reverb: 0.0, volume: 1.0, feedback: 0.85, damping: 0.60 }
    }
}

const RAIN_EDGE: f32 = 0.04;
const BED_LINGER: Duration = Duration::from_secs(8);
const GAIN_STEP: f32 = 0.005;
const SILENT: f32 = 0.001;

struct Bed {
    handle: StreamingSoundHandle<kira::sound::FromFileError>,
    gain: f32,
    silent_since: Option<Instant>,
}

fn rain_weight(rain: f32, [lo, hi]: [f32; 2]) -> f32 {
    let rise = if lo <= 0.0 { 1.0 } else { ((rain - lo) / RAIN_EDGE + 0.5).clamp(0.0, 1.0) };
    let fall = if hi >= 1.0 { 1.0 } else { ((hi - rain) / RAIN_EDGE + 0.5).clamp(0.0, 1.0) };
    rise.min(fall)
}

fn bed_weight(m: &crate::registry::MusicDef, l: &Listener) -> f32 {
    if !(m.dimension.is_none_or(|d| d == l.dim) && m.when.iter().all(|w| l.holds.contains(w))) {
        return 0.0;
    }
    let rain = rain_weight(l.rain, m.rain);
    if rain <= 0.0 || m.biomes.is_empty() {
        return rain;
    }
    let near = |d: f32| match d {
        d if d <= 0.0 => 1.0,
        d if m.biome_fade > 0.0 => (1.0 - d / m.biome_fade).max(0.0),
        _ => 0.0,
    };
    let biome = (l.biome_dist.iter())
        .filter(|(id, _)| m.biomes.contains(id))
        .map(|&(_, d)| near(d))
        .fold(0.0, f32::max);
    rain * biome
}

/// Where the listener is, for positions and the environment.
pub struct Listener {
    pub pos: DVec3,
    pub yaw: f32,
    pub pitch: f32,
    pub acoustics: Acoustics,
    pub dim: u32,
    /// The conditions music asks for that hold now, by id.
    pub holds: Vec<u32>,
    pub rain: f32,
    pub biome_dist: Vec<(u32, f32)>,
}

/// A file as far as it has been read.
enum File {
    Loading,
    Ready(Box<StaticSoundData>),
    /// Too large to decode whole: each voice opens its own stream.
    Stream(PathBuf),
    Failed,
}

/// Work for the reading thread.
enum Job {
    Decode(String, PathBuf),
    /// Opens a stream for voice `id`.
    Open(u64, PathBuf),
    /// Opens the game's music track (its name) for asking `n` (`Audio::music_open`).
    Music(u64, String, PathBuf),
    /// Opens an ambience bed's track (its name) for bed `i` (`Audio::bed_open`).
    Bed(usize, String, PathBuf),
    /// chiacraft (sound-index): files to keep in memory, read while no other job waits.
    Keep(Vec<(String, PathBuf)>),
    /// Drops the kept files (their packs changed).
    Forget,
}

enum Done {
    Decoded(String, Option<StaticSoundData>),
    /// chiacraft (sound-start, 12-08): the reader found the file too large to decode whole.
    Stream(String, PathBuf),
    Opened(u64, Option<StreamingSoundData<FromFileError>>),
    Music(u64, String, Option<Ready>),
    Bed(usize, String, Option<Ready>),
}

/// chiacraft (sounds-freeze, 11-30): `core:sound_off_thread` (on): the game's music is opened on
/// the sound files' thread, and `name*` patterns are listed from the asset index
/// (`Assets::list_known`) instead of walking the disk. Opening a track on the frame's thread
/// (header, the scan for its length, a cold file's first open) froze a frame for 165-209 ms on
/// the 5090 when the first track started, about 20 s into a run.
fn off_thread() -> bool {
    crate::config::by_name("core:sound_off_thread").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (sound-start, 12-08): `core:sound_start_ms` and `core:sound_starts_per_frame`, the
/// frame's budget for starting queued sounds (held ones a mod starts, `client_sound_start`): past
/// either, the rest start next frame. tfallnw10 at 20x froze one frame for 263 ms in
/// `sounds/queued`. 0: no limit. With `core:sound_off_thread` a new file's size is also looked up
/// on the sound files' thread, not the frame's.
fn start_budget() -> (Duration, usize) {
    let get = |n: &str, d: f64| {
        crate::config::try_by_name(n)
            .map_or(d, crate::config::get)
            .max(0.0)
    };
    let ms = get("core:sound_start_ms", 4.0);
    let count = get("core:sound_starts_per_frame", 32.0) as usize;
    (if ms == 0.0 { Duration::MAX } else { Duration::from_secs_f64(ms / 1000.0) }, if count == 0 { usize::MAX } else { count })
}

/// chiacraft (sound-index, 12-08): a music track or bed made ready to play on the sound files'
/// thread. Kira's `play` of a stream seeks the file and starts its decoding thread
/// (`StreamingSoundData::into_sound`) on the caller's: 3.9-4.5 ms of the frame's thread when music
/// or a bed started (si_new, 12-08). Here `play` only hands it over.
pub(crate) struct Ready(Box<dyn kira::sound::Sound>, StreamingSoundHandle<FromFileError>);

impl kira::sound::SoundData for Ready {
    type Error = std::convert::Infallible;
    type Handle = StreamingSoundHandle<FromFileError>;

    fn into_sound(self) -> Result<(Box<dyn kira::sound::Sound>, Self::Handle), Self::Error> {
        Ok((self.0, self.1))
    }
}

const FADE_IN: Tween = Tween { start_time: kira::StartTime::Immediate, duration: Duration::from_secs(3), easing: kira::Easing::Linear };

/// Music fades in; a bed also loops and starts silent (its volume is set as it plays).
fn ready(data: StreamingSoundData<FromFileError>, bed: bool) -> Result<Ready, FromFileError> {
    let data = data.fade_in_tween(FADE_IN);
    let data = if bed { data.loop_region(..).volume(Decibels::SILENCE) } else { data };
    let (sound, handle) = kira::sound::SoundData::into_sound(data)?;
    Ok(Ready(sound, handle))
}

/// A ready stream that won't play: played stopped, so its decoding thread ends (dropped
/// unplayed, it would wait forever).
fn discard(group: &mut TrackHandle, r: Ready) {
    if let Ok(mut h) = group.play(r) {
        h.stop(Tween::default());
    }
}

/// chiacraft (sound-index, 12-08): `core:sound_keep_mb` in bytes, the small files the sound files'
/// thread keeps in memory after joining (Unity's "compressed in memory", Minecraft's `preload`).
fn keep_cap() -> u64 {
    crate::config::try_by_name("core:sound_keep_mb")
        .map_or(32.0, crate::config::get)
        .max(0.0) as u64
        * (1 << 20)
}

enum Handle {
    Static(StaticSoundHandle),
    Stream(StreamingSoundHandle<FromFileError>),
}

impl Handle {
    fn state(&self) -> PlaybackState {
        match self {
            Handle::Static(h) => h.state(),
            Handle::Stream(h) => h.state(),
        }
    }
    fn set_volume(&mut self, v: Decibels, t: Tween) {
        match self {
            Handle::Static(h) => h.set_volume(v, t),
            Handle::Stream(h) => h.set_volume(v, t),
        }
    }
    fn set_rate(&mut self, r: f64, t: Tween) {
        match self {
            Handle::Static(h) => h.set_playback_rate(r, t),
            Handle::Stream(h) => h.set_playback_rate(r, t),
        }
    }
    fn stop(&mut self, t: Tween) {
        match self {
            Handle::Static(h) => h.stop(t),
            Handle::Stream(h) => h.stop(t),
        }
    }
}

/// The voice's own track: needed to move it or muffle it.
enum Track {
    None,
    Plain(TrackHandle),
    Spatial(SpatialTrackHandle),
}

/// What a voice waits for before it starts.
struct Wait {
    file: String,
    asked: Instant,
}

/// How many started sounds `/sounds recent` remembers.
const RECENT: usize = 40;

struct Voice {
    id: u64,
    sound: u32,
    /// Started with a handle a mod holds: it gets a track of its own (moves, muffles).
    held: bool,
    looped: bool,
    stream: bool,
    priority: i32,
    /// Times the event's volume, as asked.
    volume: f32,
    pitch: f64,
    fade: f32,
    pos: Option<DVec3>,
    /// Blocks away it is still heard.
    reach: f32,
    /// Blocks within which it is at full volume (`SoundDesc::full_within`), and the curve it
    /// fades by beyond (`falloff`).
    near: f32,
    falloff: i32,
    /// Asked for before it started (its file was being read).
    lowpass: f32,
    /// When it is to be heard: later than asked for a far one (an arrival's travel time,
    /// `play_paths`).
    due: Instant,
    started: Instant,
    track: Track,
    filter: Option<FilterHandle>,
    handle: Option<Handle>,
    wait: Option<Wait>,
}

pub struct Audio {
    mgr: AudioManager<DefaultBackend>,
    listener: kira::listener::ListenerHandle,
    /// Where the listener is (Kira's listener stays at zero: positions are sent relative to it,
    /// subtracted in f64), and in which dimension.
    ear: DVec3,
    ear_dim: Option<u32>,
    /// Mods' live PCM streams (`open_stream`), by id.
    streams: FxHashMap<u64, live::Stream>,
    next_stream: u64,
    reverb: SendTrackHandle,
    reverb_shape: ReverbHandle,
    environment: TrackHandle,
    lowpass: FilterHandle,
    /// Per category (`sound_category`): its track.
    groups: Vec<TrackHandle>,
    files: FxHashMap<String, File>,
    /// Frames decoded and kept in `files`.
    cached: usize,
    /// Files of a `name*` pattern.
    globs: FxHashMap<String, Vec<String>>,
    /// The file each event played last, so the next is another (round robin).
    last: FxHashMap<u32, String>,
    jobs: Option<Sender<Job>>,
    done: Option<Receiver<Done>>,
    voices: Vec<Voice>,
    /// Handles given out and not ended: answered at once, before their voice starts.
    live: FxHashSet<u64>,
    next_id: u64,
    /// Asked for by mods since the last frame (id, sound, looped, fade, low-pass): started at
    /// the next.
    queue: Vec<(u64, Play, bool, f32, f32)>,
    music: Option<StreamingSoundHandle<FromFileError>>,
    /// chiacraft (sounds-freeze): the music track asked of the reading thread (its asking's
    /// number), and one it opened, to start at the next `music`. Leaving the world forgets both.
    music_open: Option<u64>,
    music_ready: Option<(String, Ready)>,
    music_asks: u64,
    next_music: Instant,
    beds: FxHashMap<usize, Bed>,
    /// chiacraft (sound-beds, 12-07): beds whose track the reading thread is opening, and ones
    /// it opened, to start at the next `beds` (under `core:sound_off_thread`, like music).
    bed_open: FxHashSet<usize>,
    bed_ready: FxHashMap<usize, (String, Ready)>,
    spots: FxHashMap<usize, Instant>,
    state: Acoustics,
    /// Per category, then the master volume.
    volumes: Vec<f64>,
    rng: weft_noise::Rng,
    /// Sounds started so far.
    pub played: u32,
    /// The last sounds started, newest last (name, volume, looped): `/sounds recent`, for checking
    /// one-shot steps and calls after the fact.
    recent: std::collections::VecDeque<(String, f32, bool)>,
    /// Sounds not played or cut short for more important ones.
    pub dropped: u32,
    /// Automated runs (tests, scripts): everything plays and counts, silently.
    pub muted: bool,
    /// The window is in front (a phone's app in the background is silent).
    active: bool,
    /// Each category's volume setting id, then the master volume's, looked up once.
    volume_ids: Option<Vec<Option<u32>>>,
    /// Every event's files were looked for (`check_files`).
    checked: bool,
    /// chiacraft (sound-index): the small files were handed to the reader to keep (`Job::Keep`).
    keep_asked: bool,
}

fn audio_position(source: DVec3, listener: DVec3) -> glam::Vec3 {
    (source - listener).as_vec3()
}

pub(crate) struct LocalMusic {
    tracks: Vec<LocalTrack>,
    volume: f32,
    playing: Option<LocalPlayback>,
    failed: Option<MusicSource>,
}

#[derive(PartialEq)]
struct LocalTrack {
    name: String,
    stamp: (u64, Option<std::time::SystemTime>),
    duration: f64,
}

struct LocalPlayback {
    source: MusicSource,
    name: String,
    duration: f64,
    paused: bool,
    sound: StreamingSoundHandle<kira::sound::FromFileError>,
    track: SpatialTrackHandle,
    filter: FilterHandle,
    source_filter: SourceFilter,
}

impl Default for LocalMusic {
    fn default() -> Self {
        Self { tracks: Vec::new(), volume: 1.0, playing: None, failed: None }
    }
}

pub(crate) fn music_folder(run: &Path) -> PathBuf {
    run.join("music")
}

impl LocalMusic {
    pub fn refresh(&mut self, folder: &Path) -> std::io::Result<bool> {
        std::fs::create_dir_all(folder)?;
        let mut tracks: Vec<_> = std::fs::read_dir(folder)?
            .flatten()
            .filter_map(|entry| {
                if !entry.file_type().ok()?.is_file() {
                    return None;
                }
                let path = entry.path();
                let format = path.extension()?.to_str()?;
                if !["mp3", "flac", "ogg", "wav"]
                    .iter()
                    .any(|ext| format.eq_ignore_ascii_case(ext))
                {
                    return None;
                }
                let name = entry.file_name().into_string().ok()?;
                let metadata = entry.metadata().ok()?;
                let stamp = (metadata.len(), metadata.modified().ok());
                let duration = self
                    .tracks
                    .binary_search_by(|track| track.name.cmp(&name))
                    .ok()
                    .map(|i| &self.tracks[i])
                    .filter(|track| track.stamp == stamp)
                    .map_or_else(
                        || StreamingSoundData::from_file(&path).map_or(0.0, |data| data.duration().as_secs_f64()),
                        |track| track.duration,
                    );
                Some(LocalTrack { name, stamp, duration })
            })
            .collect();
        tracks.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        let changed = self.tracks != tracks;
        self.tracks = tracks;
        Ok(changed)
    }

    pub fn track(&self, index: u32) -> weft_abi::MusicTrack {
        self.tracks
            .get(index as usize)
            .map_or(weft_abi::MusicTrack { file: Str::EMPTY, duration: 0.0 }, |track| weft_abi::MusicTrack {
                file: Str::new(&track.name),
                duration: track.duration,
            })
    }

    pub fn status(&self, source: MusicSource) -> MusicStatus {
        let empty = MusicStatus { track: Str::EMPTY, position: 0.0, duration: 0.0, volume: self.volume, state: op::STOPPED };
        if self.failed == Some(source) {
            return MusicStatus { state: op::ERROR, ..empty };
        }
        self.playing
            .as_ref()
            .filter(|p| p.source == source)
            .map_or(empty, |p| MusicStatus {
                track: Str::new(&p.name),
                position: p.sound.position(),
                duration: p.duration,
                volume: self.volume,
                state: if p.paused { op::PAUSED } else { op::PLAYING },
            })
    }

    pub fn source(&self) -> Option<MusicSource> {
        self.playing.as_ref().map(|p| p.source)
    }

    pub fn fail(&mut self, source: MusicSource) {
        if self.source() == Some(source) {
            self.playing = None;
        }
        self.failed = Some(source);
    }

    pub fn update(&mut self, source: Option<(DVec3, SourceFilter)>, listener: DVec3) -> bool {
        let Some(playback) = &mut self.playing else { return false };
        if let Some(error) = playback.sound.pop_error() {
            log::warn!("local music {}: {error}", playback.name);
            self.failed = Some(playback.source);
        } else if let Some((position, filter)) = source.filter(|_| playback.sound.state() != PlaybackState::Stopped) {
            playback
                .track
                .set_position(audio_position(position, listener), Tween::default());
            if filter != playback.source_filter {
                playback.filter.set_cutoff(f64::from(filter.cutoff), QUICK);
                playback.track.set_volume(db(f64::from(filter.gain)), QUICK);
                playback.source_filter = filter;
                log::trace!(target: "acoustics::paths", "local music at {position}: source cutoff {:.0}, gain {:.3}", filter.cutoff, filter.gain);
            }
            return false;
        }
        self.playing = None;
        true
    }

    pub fn control(&mut self, source: MusicSource, op: u32, value: f64) -> bool {
        if op == op::VOLUME && value.is_finite() {
            self.volume = value.clamp(0.0, 1.0) as f32;
            if let Some(playback) = &mut self.playing {
                playback
                    .sound
                    .set_volume(db(f64::from(self.volume)), Tween::default());
            }
            return true;
        }
        if op == op::STOP {
            let failed = self.failed == Some(source);
            if failed {
                self.failed = None;
            }
            let active = self.playing.as_ref().is_some_and(|p| p.source == source);
            if active {
                self.playing = None;
            }
            return active || failed;
        }
        let Some(playback) = self.playing.as_mut().filter(|p| p.source == source) else { return false };
        match op {
            op::TOGGLE_PAUSE => {
                if playback.paused {
                    playback.sound.resume(Tween::default());
                } else {
                    playback.sound.pause(Tween::default());
                }
                playback.paused = !playback.paused;
            }
            op::SEEK if value.is_finite() => playback
                .sound
                .seek_to(playback.duration * value.clamp(0.0, 1.0)),
            _ => return false,
        }
        true
    }
}

/// chiacraft (sound-index): from the index built when the files were listed, not the disk.
fn sound_path(assets: &Assets, name: &str) -> Option<PathBuf> {
    assets.sounds().file(name).map(|f| f.0.clone())
}

const QUICK: Tween = Tween { start_time: kira::StartTime::Immediate, duration: Duration::from_millis(400), easing: kira::Easing::Linear };

fn tween(secs: f32) -> Tween {
    let secs = if secs.is_finite() { secs.clamp(0.0, 600.0) } else { 0.0 };
    Tween { duration: Duration::from_secs_f32(secs), ..Default::default() }
}

fn db(volume: f64) -> Decibels {
    if volume <= 0.001 { Decibels::SILENCE } else { Decibels((20.0 * volume.log10()) as f32) }
}

/// Reads files for `Audio` on its own thread. A decoder that panics on a broken file is caught:
/// the file plays nothing.
fn reader(jobs: Receiver<Job>, done: Sender<Done>) {
    let guard = |what: &str, f: &mut dyn FnMut() -> Result<(), String>| match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log::warn!("sound {what}: {e}"),
        Err(_) => log::warn!("sound {what}: its decoder failed, it plays nothing"),
    };
    // chiacraft (sound-index): small files kept in memory (`Job::Keep`), read one at a time while
    // no other job waits, so a sound asked for never queues behind them.
    let mut kept: FxHashMap<String, std::sync::Arc<[u8]>> = FxHashMap::default();
    let mut to_keep: std::collections::VecDeque<(String, PathBuf)> = Default::default();
    let mut kept_bytes = 0u64;
    loop {
        let job = if to_keep.is_empty() {
            match jobs.recv() {
                Ok(j) => j,
                Err(_) => return,
            }
        } else {
            match jobs.try_recv() {
                Ok(j) => j,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    if let Some((name, path)) = to_keep.pop_front()
                        && !kept.contains_key(&name)
                        && let Ok(bytes) = std::fs::read(&path)
                    {
                        kept_bytes += bytes.len() as u64;
                        kept.insert(name, bytes.into());
                        if to_keep.is_empty() {
                            log::debug!("sound files: {} kept in memory, {:.1} MiB", kept.len(), kept_bytes as f64 / (1 << 20) as f64);
                        }
                    }
                    continue;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        };
        let sent = match job {
            Job::Keep(files) => {
                to_keep.extend(files);
                continue;
            }
            Job::Forget => {
                (kept, kept_bytes) = (FxHashMap::default(), 0);
                to_keep.clear();
                continue;
            }
            Job::Decode(name, path) => {
                // chiacraft (sound-start): the size, asked here instead of on the frame's thread.
                match std::fs::metadata(&path).map(|m| m.len()) {
                    Err(e) => {
                        log::warn!("sound {name}: {e}");
                        if done.send(Done::Decoded(name, None)).is_err() {
                            return;
                        }
                        continue;
                    }
                    Ok(n) if n > MAX_FILE => {
                        log::warn!("sound {name}: {} MiB is too large, it plays nothing", n >> 20);
                        if done.send(Done::Decoded(name, None)).is_err() {
                            return;
                        }
                        continue;
                    }
                    Ok(n) if n > STREAM_ABOVE => {
                        if done.send(Done::Stream(name, path)).is_err() {
                            return;
                        }
                        continue;
                    }
                    Ok(_) => {}
                }
                let mut data = None;
                let bytes = kept.get(&name).cloned();
                guard(&name, &mut || {
                    data = Some(
                        match &bytes {
                            Some(b) => StaticSoundData::from_cursor(std::io::Cursor::new(b.clone())),
                            None => StaticSoundData::from_file(&path),
                        }
                        .map_err(|e| e.to_string())?,
                    );
                    Ok(())
                });
                done.send(Done::Decoded(name, data))
            }
            Job::Open(id, path) => {
                let mut data = None;
                guard(&path.display().to_string(), &mut || {
                    data = Some(StreamingSoundData::from_file(&path).map_err(|e| e.to_string())?);
                    Ok(())
                });
                done.send(Done::Opened(id, data))
            }
            Job::Music(n, track, path) => {
                let t = Instant::now();
                let mut data = None;
                guard(&track, &mut || {
                    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_FILE * 4) {
                        return Err("too large, skipped".into());
                    }
                    // Opening reads the header and scans for the length; the stream decodes on
                    // kira's own thread.
                    data = Some(ready(StreamingSoundData::from_file(&path).map_err(|e| e.to_string())?, false).map_err(|e| e.to_string())?);
                    Ok(())
                });
                log::debug!("music {track}: opened in {:.2} ms on the sound files' thread", t.elapsed().as_secs_f64() * 1000.0);
                done.send(Done::Music(n, track, data))
            }
            Job::Bed(i, track, path) => {
                let t = Instant::now();
                let mut data = None;
                guard(&track, &mut || {
                    data = Some(ready(StreamingSoundData::from_file(&path).map_err(|e| e.to_string())?, true).map_err(|e| e.to_string())?);
                    Ok(())
                });
                log::debug!("ambient {track}: opened in {:.2} ms on the sound files' thread", t.elapsed().as_secs_f64() * 1000.0);
                done.send(Done::Bed(i, track, data))
            }
        };
        if sent.is_err() {
            return;
        }
    }
}

impl Audio {
    pub fn new() -> Option<Audio> {
        let mut mgr = match AudioManager::<DefaultBackend>::new(AudioManagerSettings::default()) {
            Ok(m) => m,
            Err(e) => {
                log::warn!("no sound: {e}");
                return None;
            }
        };
        let (job_tx, job_rx) = channel();
        let (done_tx, done_rx) = channel();
        let reading = std::thread::Builder::new()
            .name("sound files".into())
            .spawn(move || reader(job_rx, done_tx))
            .map_err(|e| log::warn!("no sound file thread: {e}"))
            .is_ok();
        let made = (|| -> Result<Audio, kira::ResourceLimitReached> {
            let listener = mgr.add_listener(glam::Vec3::ZERO, Quat::IDENTITY)?;
            let acoustics = Acoustics::default();
            let mut wet = SendTrackBuilder::new();
            let reverb_shape = wet.add_effect(
                ReverbBuilder::new()
                    .mix(Mix::WET)
                    .damping(f64::from(acoustics.damping))
                    .feedback(f64::from(acoustics.feedback)),
            );
            let reverb = mgr.add_send_track(wet)?;
            let mut track = TrackBuilder::new()
                .sub_track_capacity(content().game.sound_categories.len())
                .with_send(&reverb, Decibels::SILENCE);
            let lowpass = track.add_effect(FilterBuilder::new().cutoff(acoustics.cutoff as f64));
            let mut environment = mgr.add_sub_track(track)?;
            let mut groups = Vec::new();
            for _ in &crate::content::content().game.sound_categories {
                let b = TrackBuilder::new()
                    .sub_track_capacity(256)
                    .sound_capacity(256);
                groups.push(environment.add_sub_track(b)?);
            }
            Ok(Audio {
                mgr,
                listener,
                ear: DVec3::ZERO,
                ear_dim: None,
                streams: FxHashMap::default(),
                next_stream: 1,
                reverb,
                reverb_shape,
                environment,
                lowpass,
                groups,
                files: FxHashMap::default(),
                cached: 0,
                globs: FxHashMap::default(),
                last: FxHashMap::default(),
                jobs: reading.then_some(job_tx),
                done: reading.then_some(done_rx),
                voices: Vec::new(),
                live: FxHashSet::default(),
                next_id: 1,
                queue: Vec::new(),
                music: None,
                music_open: None,
                music_ready: None,
                music_asks: 0,
                next_music: Instant::now() + Duration::from_secs(20),
                beds: FxHashMap::default(),
                bed_open: FxHashSet::default(),
                bed_ready: FxHashMap::default(),
                spots: FxHashMap::default(),
                state: acoustics,
                volumes: Vec::new(),
                rng: weft_noise::Rng(0x2545_F491_4F6C_DD1D),
                played: 0,
                recent: std::collections::VecDeque::new(),
                dropped: 0,
                muted: false,
                active: true,
                volume_ids: None,
                checked: false,
                keep_asked: false,
            })
        })();
        match made {
            Ok(a) => Some(a),
            Err(e) => {
                log::warn!("no sound: {e:?}");
                None
            }
        }
    }

    fn random(&mut self) -> f32 {
        self.rng.float()
    }

    pub fn set_active(&mut self, active: bool) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.apply_master_volume();
        if let Some(music) = &mut self.music {
            if active {
                music.resume(Tween::default());
            } else {
                music.pause(Tween::default());
            }
        }
    }

    fn apply_master_volume(&mut self) {
        let volume = if self.muted || !self.active { 0.0 } else { self.volumes.last().copied().unwrap_or(1.0) };
        self.mgr
            .main_track()
            .set_volume(db(volume), Tween::default());
    }

    /// Forgets read files, for packs that changed them (F3+T).
    pub fn reload(&mut self) {
        self.files.retain(|_, f| matches!(f, File::Loading));
        self.cached = 0;
        self.globs.clear();
        if let Some(j) = &self.jobs {
            let _ = j.send(Job::Forget);
        }
        self.keep_asked = false;
    }

    /// Sounds playing now, and of them those a mod holds a handle to.
    pub fn counts(&self) -> (u32, u32) {
        (self.voices.len() as u32, self.voices.iter().filter(|v| v.held).count() as u32)
    }

    /// `/sounds recent`: the last sounds started, newest first (name, volume, looped).
    pub fn recent(&self) -> Vec<(String, f32, bool)> {
        self.recent.iter().rev().cloned().collect()
    }

    /// `/sounds`: what plays now, most important first.
    pub fn describe(&self) -> Vec<(String, f32, bool, bool)> {
        let c = content();
        let mut v: Vec<&Voice> = self.voices.iter().collect();
        v.sort_by(|a, b| {
            self.importance(b)
                .partial_cmp(&self.importance(a))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        v.iter()
            .map(|v| {
                let name = c
                    .game
                    .sounds
                    .get(v.sound as usize)
                    .map_or_else(String::new, |d| d.name.clone());
                (name, v.volume, v.looped, v.wait.is_some())
            })
            .collect()
    }

    /// A sound with a handle, started at the next frame (`client_sound_start`).
    pub fn start(&mut self, p: Play, looped: bool, fade: f32) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.live.insert(id);
        self.queue.push((id, p, looped, fade, 20_000.0));
        id
    }

    pub fn playing(&self, id: u64) -> bool {
        self.live.contains(&id)
    }

    /// Eases a held sound's volume, pitch, place or muffle.
    pub fn change(&mut self, id: u64, ch: &weft_abi::SoundChange) {
        use weft_abi::sound_change as sc;
        let Some(v) = self.voices.iter_mut().find(|v| v.id == id) else {
            // Still in the queue: start it as changed.
            if let Some(q) = self.queue.iter_mut().find(|q| q.0 == id) {
                if ch.what & sc::VOLUME != 0 {
                    q.1.volume = ch.volume;
                }
                if ch.what & sc::PITCH != 0 {
                    q.1.pitch = ch.pitch;
                }
                if ch.what & sc::POS != 0 && q.1.pos.is_some() {
                    q.1.pos = Some(DVec3::from_array(ch.pos));
                }
                if ch.what & sc::LOWPASS != 0 && ch.lowpass.is_finite() {
                    q.4 = ch.lowpass.clamp(20.0, 20_000.0);
                }
            }
            return;
        };
        let t = tween(ch.secs);
        let def_volume = content()
            .game
            .sounds
            .get(v.sound as usize)
            .map_or(1.0, |d| d.volume);
        if ch.what & sc::VOLUME != 0 && ch.volume.is_finite() {
            v.volume = ch.volume.max(0.0);
            if let Some(h) = &mut v.handle {
                h.set_volume(db((v.volume * def_volume) as f64), t);
            }
        }
        if ch.what & sc::PITCH != 0 && ch.pitch.is_finite() && ch.pitch > 0.0 {
            v.pitch = ch.pitch.clamp(0.05, 8.0) as f64;
            if let Some(h) = &mut v.handle {
                h.set_rate(v.pitch, t);
            }
        }
        if ch.what & sc::POS != 0 && ch.pos.iter().all(|c| c.is_finite()) {
            let p = DVec3::from_array(ch.pos);
            if v.pos.is_some() {
                v.pos = Some(p);
            }
            if let Track::Spatial(tr) = &mut v.track {
                tr.set_position(audio_position(p, self.ear), t);
            }
        }
        if ch.what & sc::LOWPASS != 0 && ch.lowpass.is_finite() {
            v.lowpass = ch.lowpass.clamp(20.0, 20_000.0);
            if let Some(f) = &mut v.filter {
                f.set_cutoff(v.lowpass as f64, t);
            }
        }
    }

    /// Fades a held sound out over `fade` seconds.
    pub fn stop(&mut self, id: u64, fade: f32) {
        self.live.remove(&id);
        self.queue.retain(|q| q.0 != id);
        if let Some(i) = self.voices.iter().position(|v| v.id == id) {
            let mut v = self.voices.swap_remove(i);
            if let Some(h) = &mut v.handle {
                h.stop(tween(fade.max(0.01)));
            }
        }
    }

    /// How much a voice matters: its priority, then how loud it is at the listener.
    fn importance(&self, v: &Voice) -> (i32, f32) {
        (v.priority, audible(v.volume, v.pos, v.near, v.reach, self.ear))
    }

    /// Makes room for a sound of event `sound` that matters `new`: false if it should not play.
    fn room(&mut self, sound: u32, cap: u32, stream: bool, new: (i32, f32)) -> bool {
        let less = |a: (i32, f32), b: (i32, f32)| a.0 < b.0 || (a.0 == b.0 && a.1 < b.1);
        let take = |a: &mut Audio, pick: &dyn Fn(&Voice) -> bool, ties: bool| -> bool {
            // The one that matters least, the oldest of equals.
            let victim = a
                .voices
                .iter()
                .enumerate()
                .filter(|(_, v)| pick(v))
                .min_by(|(_, x), (_, y)| {
                    let (ix, iy) = (a.importance(x), a.importance(y));
                    ix.partial_cmp(&iy)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then(x.started.cmp(&y.started))
                })
                .map(|(i, v)| (i, a.importance(v)));
            match victim {
                Some((i, imp)) if less(imp, new) || (ties && imp == new) => {
                    let mut v = a.voices.swap_remove(i);
                    if let Some(h) = &mut v.handle {
                        h.stop(STEAL);
                    }
                    a.live.remove(&v.id);
                    a.dropped += 1;
                    true
                }
                _ => false,
            }
        };
        if cap > 0 && self.voices.iter().filter(|v| v.sound == sound).count() >= cap as usize && !take(self, &|v| v.sound == sound, true) {
            return false;
        }
        if stream && self.voices.iter().filter(|v| v.stream).count() >= STREAMS && !take(self, &|v| v.stream, false) {
            return false;
        }
        self.voices.len() < VOICES || take(self, &|_| true, false)
    }

    /// The file of event `sound` to play now: another than last time when it has several.
    fn pick(&mut self, assets: &Assets, sound: u32) -> Option<String> {
        let c = content();
        let def = c.game.sounds.get(sound as usize)?;
        let mut names: Vec<String> = Vec::new();
        for f in &def.files {
            // `hurt*`: the files whose names start so, found once.
            if let Some(prefix) = f.strip_suffix('*') {
                // chiacraft (sound-index): a range of the index's sorted names.
                let found = self.globs.entry(f.clone()).or_insert_with(|| {
                    let v = assets.sounds().starting(prefix).to_vec();
                    if v.is_empty() {
                        log::warn!("no sound files {f}");
                    }
                    v
                });
                names.extend(found.iter().cloned());
            } else {
                names.push(f.clone());
            }
        }
        let last = self.last.get(&sound);
        if names.len() > 1 {
            names.retain(|n| Some(n) != last);
        }
        if names.is_empty() {
            return None;
        }
        let i = (self.random() * names.len() as f32) as usize % names.len();
        let name = names.swap_remove(i);
        self.last.insert(sound, name.clone());
        Some(name)
    }

    /// Where file `name` stands, asking the reading thread for it the first time.
    fn file(&mut self, assets: &Assets, name: &str) -> &File {
        if !self.files.contains_key(name) {
            // chiacraft (sound-index): path and size from the index, no disk on this thread.
            let f = match assets.sounds().file(name) {
                None => {
                    log::warn!("missing sound {name}");
                    File::Failed
                }
                Some(&(_, n)) if n > MAX_FILE => {
                    log::warn!("sound {name}: {} MiB is too large, it plays nothing", n >> 20);
                    File::Failed
                }
                Some((path, n)) if *n > STREAM_ABOVE => File::Stream(path.clone()),
                Some((path, _)) => match &self.jobs {
                    Some(j) if j.send(Job::Decode(name.to_string(), path.clone())).is_ok() => File::Loading,
                    _ => File::Failed,
                },
            };
            self.files.insert(name.to_string(), f);
        }
        &self.files[name]
    }

    /// Logs, once, the sound events with a file that isn't there (`sound files:` in the log).
    fn check_files(&mut self, assets: &Assets) {
        self.checked = true;
        let c = sound_check(assets);
        if c.missing.is_empty() {
            log::info!("sound files: all {} events have their files", c.events);
        } else {
            log::warn!("sound files: {} of {} events miss files: {}", c.missing.len(), c.events, c.missing.join(", "));
        }
    }

    /// Settings, listener, environment, music, files read and sounds asked for, once a frame.
    /// `local_playing`: a jukebox's track plays (`LocalMusic`), so the game's music waits.
    pub fn update(&mut self, assets: &Assets, l: Option<&Listener>, local_playing: bool) {
        let whole = Instant::now();
        let ids = self.volume_ids.get_or_insert_with(|| {
            let mut ids: Vec<Option<u32>> = crate::content::content()
                .game
                .sound_categories
                .iter()
                .map(|k| k.setting.as_deref().and_then(crate::config::by_name))
                .collect();
            ids.push(crate::config::by_name("core:volume_master"));
            ids
        });
        // UI has no setting of its own: full volume.
        let volumes: Vec<f64> = ids
            .iter()
            .map(|id| id.map_or(1.0, |id| crate::config::get(id) / 100.0))
            .collect();
        if volumes != self.volumes {
            for (g, v) in self.groups.iter_mut().zip(&volumes) {
                g.set_volume(db(*v), Tween::default());
            }
            self.volumes = volumes;
            self.apply_master_volume();
        }
        let acoustics = l.map_or_else(Acoustics::default, |l| l.acoustics);
        if acoustics != self.state {
            if acoustics.feedback != self.state.feedback {
                self.reverb_shape
                    .set_feedback(acoustics.feedback as f64, QUICK);
            }
            if acoustics.damping != self.state.damping {
                self.reverb_shape
                    .set_damping(acoustics.damping as f64, QUICK);
            }
            self.state = acoustics;
            self.lowpass.set_cutoff(acoustics.cutoff as f64, QUICK);
            self.environment
                .set_volume(db(acoustics.volume as f64), QUICK);
            if let Err(e) = self
                .environment
                .set_send(&self.reverb, db(acoustics.reverb as f64), QUICK)
            {
                log::debug!("environment reverb: {e:?}");
            }
        }
        if !self.checked {
            let _s = crate::diag::span("sounds/check files");
            self.check_files(assets);
        }
        let s = crate::diag::span("sounds/read done");
        let t_read = Instant::now();
        self.read_done();
        let read = t_read.elapsed();
        drop(s);
        // Ended sounds give back their room and their handles.
        let live = &mut self.live;
        self.voices.retain(|v| {
            let on = v
                .handle
                .as_ref()
                .is_none_or(|h| h.state() != PlaybackState::Stopped);
            if !on {
                live.remove(&v.id);
            }
            on
        });
        let Some(l) = l else {
            self.ear_dim = None;
            self.clear_streams();
            self.music_open = None;
            if let Some((_, r)) = self.music_ready.take() {
                discard(&mut self.groups[crate::registry::MUSIC_CATEGORY as usize], r);
            }
            if let Some(m) = &mut self.music {
                m.stop(Tween { duration: Duration::from_secs(2), ..Default::default() });
                self.music = None;
            }
            // Out of the world: what mods started there ends.
            for v in &mut self.voices {
                if let Some(h) = &mut v.handle {
                    h.stop(QUICK);
                }
            }
            self.voices.clear();
            self.live.clear();
            self.queue.clear();
            self.beds(assets, None);
            return;
        };
        // Another dimension: what played in the last one ends.
        if self.ear_dim != Some(l.dim) {
            if self.ear_dim.is_some() {
                for v in &mut self.voices {
                    if let Some(h) = &mut v.handle {
                        h.stop(QUICK);
                    }
                    self.live.remove(&v.id);
                }
                self.voices.clear();
            }
            self.ear_dim = Some(l.dim);
            self.clear_streams();
        }
        // Kira's listener stays at zero. Subtract in f64 before mixing nearby positions in f32.
        if l.pos != self.ear {
            self.ear = l.pos;
            for v in &mut self.voices {
                if let (Track::Spatial(t), Some(p)) = (&mut v.track, v.pos) {
                    t.set_position(audio_position(p, l.pos), Tween::default());
                }
            }
        }
        if !self.keep_asked {
            self.keep_asked = true;
            self.keep(assets);
        }
        let orientation = Quat::from_rotation_y(l.yaw) * Quat::from_rotation_x(l.pitch);
        self.listener.set_orientation(orientation, Tween::default());
        let s = crate::diag::span("sounds/queued");
        // chiacraft (lodall 12-08, probe): tfallnw10's one stutter was 263 ms in this loop (clip frames
        // ~430-446 at 20x). A slow pass logs how many it began and the slowest, by name and part.
        let queued = std::mem::take(&mut self.queue);
        let (count, t0) = (queued.len(), Instant::now());
        let mut slowest = (Duration::ZERO, 0u32);
        let (budget, most) = start_budget();
        let mut rest = queued.into_iter();
        let mut begun = 0;
        while let Some((id, p, looped, fade, lowpass)) = rest.next() {
            if begun >= most || t0.elapsed() >= budget {
                // The rest start next frame, before any queued meanwhile.
                let later = std::mem::take(&mut self.queue);
                self.queue = std::iter::once((id, p, looped, fade, lowpass))
                    .chain(rest)
                    .chain(later)
                    .collect();
                break;
            }
            begun += 1;
            let t = Instant::now();
            let sound = p.sound;
            self.begin(assets, id, p, looped, fade, lowpass, Duration::ZERO);
            slowest = slowest.max((t.elapsed(), sound));
        }
        if t0.elapsed() > Duration::from_millis(20) {
            let name = content()
                .game
                .sounds
                .get(slowest.1 as usize)
                .map_or("?", |d| d.name.as_str());
            log::info!(
                "sounds queued: {begun} of {count} begun in {:.1} ms, slowest {name} {:.1} ms; files known {}",
                t0.elapsed().as_secs_f64() * 1000.0,
                slowest.0.as_secs_f64() * 1000.0,
                self.files.len()
            );
        }
        drop(s);
        let queued_took = t0.elapsed();
        let t_music = Instant::now();
        if self.active && !local_playing {
            let _s = crate::diag::span("sounds/music");
            self.music(assets, l);
        }
        let music = t_music.elapsed();
        // Beds follow `active` like music: when it's off they fade out.
        let s = crate::diag::span("sounds/beds");
        let t_beds = Instant::now();
        self.beds(assets, Some(l).filter(|_| self.active));
        let beds = t_beds.elapsed();
        drop(s);
        // chiacraft (sound-index, probe): any frame whose sound work passes 2 ms, by part, so a run
        // shows every one (slow-main lines show them only in slow frames).
        if whole.elapsed() > Duration::from_millis(2) {
            let ms = |d: Duration| d.as_secs_f64() * 1000.0;
            log::info!(
                "sounds slow: {:.2} ms (read done {:.2}, queued {:.2} for {begun}, music {:.2}, beds {:.2}); files known {}",
                ms(whole.elapsed()),
                ms(read),
                ms(queued_took),
                ms(music),
                ms(beds),
                self.files.len()
            );
        }
    }

    /// chiacraft (sound-index): hands the reader the small files to keep in memory, up to
    /// `keep_cap`: those of the game's sound events first, then the rest, each in name order.
    fn keep(&self, assets: &Assets) {
        let (cap, Some(jobs)) = (keep_cap(), &self.jobs) else { return };
        if cap == 0 {
            return;
        }
        let index = assets.sounds();
        let c = content();
        let mut used: FxHashSet<&str> = FxHashSet::default();
        for d in &c.game.sounds {
            for f in &d.files {
                match f.strip_suffix('*') {
                    Some(prefix) => used.extend(index.starting(prefix).iter().map(String::as_str)),
                    None => used.extend(index.name(f)),
                }
            }
        }
        let small = || index.iter().filter(|f| f.2 <= STREAM_ABOVE);
        let (mut total, mut files) = (0u64, Vec::new());
        for (name, path, size) in small()
            .filter(|f| used.contains(f.0.as_str()))
            .chain(small().filter(|f| !used.contains(f.0.as_str())))
        {
            if total + size > cap {
                break;
            }
            total += size;
            files.push((name.clone(), path.clone()));
        }
        log::debug!("sound files: keeping {} in memory, {:.1} MiB of {} MiB", files.len(), total as f64 / (1 << 20) as f64, cap >> 20);
        let _ = jobs.send(Job::Keep(files));
    }

    fn beds(&mut self, assets: &Assets, l: Option<&Listener>) {
        let fade = Tween { duration: Duration::from_secs(3), ..Default::default() };
        let follow = Tween { duration: Duration::from_secs(1), ..Default::default() };
        let now = Instant::now();
        for (i, m) in content()
            .game
            .music
            .iter()
            .enumerate()
            .filter(|(_, m)| m.ambient > 0.0)
        {
            let weight = l.map_or(0.0, |l| bed_weight(m, l));
            match l.filter(|_| weight > 0.0) {
                Some(l) => self.spot(assets, i, m, l, weight),
                None => {
                    self.spots.remove(&i);
                }
            }
            let gain = m.ambient * weight;
            if self
                .beds
                .get(&i)
                .is_some_and(|b| matches!(b.handle.state(), PlaybackState::Stopped | PlaybackState::Stopping))
            {
                self.beds.remove(&i);
            }
            if let Some(bed) = self.beds.get_mut(&i) {
                if (gain - bed.gain).abs() > GAIN_STEP || (gain == 0.0 && bed.gain != 0.0) {
                    bed.handle
                        .set_volume(db(f64::from(gain.max(SILENT))), follow);
                    bed.gain = gain;
                }
                let stop = if gain > 0.0 {
                    bed.silent_since = None;
                    false
                } else {
                    now.duration_since(*bed.silent_since.get_or_insert(now)) >= BED_LINGER
                };
                if stop {
                    bed.handle.stop(fade);
                    self.beds.remove(&i);
                }
                continue;
            }
            if gain <= 0.0 || m.tracks.is_empty() {
                // Opened for a bed that went quiet before it started: dropped.
                if let Some((_, r)) = self.bed_ready.remove(&i) {
                    discard(&mut self.groups[m.category.unwrap_or(crate::registry::MUSIC_CATEGORY) as usize], r);
                }
                continue;
            }
            // chiacraft (sound-beds): opening a track reads its header and scans the file, on
            // a cold file 134 ms of the frame's thread (5090, a new biome at 20x flight). Under
            // `core:sound_off_thread` the reading thread opens it and the bed starts a frame or
            // two later.
            let (track, data) = if let Some((track, data)) = self.bed_ready.remove(&i) {
                (track, data)
            } else {
                if self.bed_open.contains(&i) {
                    continue;
                }
                let track = m.tracks[(self.random() * m.tracks.len() as f32) as usize % m.tracks.len()].clone();
                let Some(path) = sound_path(assets, &track) else {
                    continue;
                };
                if off_thread()
                    && let Some(jobs) = &self.jobs
                    && jobs.send(Job::Bed(i, track.clone(), path.clone())).is_ok()
                {
                    self.bed_open.insert(i);
                    continue;
                }
                let t = Instant::now();
                let Some(data) = StreamingSoundData::from_file(path)
                    .and_then(|d| ready(d, true))
                    .inspect_err(|e| log::warn!("ambient {track}: {e}"))
                    .ok()
                else {
                    continue;
                };
                log::debug!("ambient {track}: opened in {:.2} ms on the frame's thread", t.elapsed().as_secs_f64() * 1000.0);
                (track, data)
            };
            let category = m.category.unwrap_or(crate::registry::MUSIC_CATEGORY);
            match self.groups[category as usize].play(data) {
                Ok(mut handle) => {
                    handle.set_volume(db(f64::from(gain)), Tween::default());
                    self.beds
                        .insert(i, Bed { handle, gain, silent_since: None });
                }
                Err(e) => log::warn!("ambient {track}: {e}"),
            }
        }
    }

    fn spot(&mut self, assets: &Assets, i: usize, m: &crate::registry::MusicDef, l: &Listener, weight: f32) {
        if m.spots.is_empty() {
            return;
        }
        let now = Instant::now();
        let gap = |audio: &mut Self| {
            let [min, max] = m.spot_every;
            now + Duration::from_secs_f32(min + (max - min) * audio.random())
        };
        let Some(&due) = self.spots.get(&i) else {
            let first = gap(self);
            self.spots.insert(i, first);
            return;
        };
        if now < due {
            return;
        }
        let next = gap(self);
        self.spots.insert(i, next);
        let sound = m.spots[(self.random() * m.spots.len() as f32) as usize % m.spots.len()];
        let [near, far] = m.spot_distance;
        let pos = (far > 0.0).then(|| {
            let (angle, away) = (self.random() * std::f32::consts::TAU, near + (far - near) * self.random());
            l.pos + DVec3::new(f64::from(angle.cos() * away), 0.0, f64::from(angle.sin() * away))
        });
        self.play(assets, Play { sound, pos, volume: m.ambient * weight, pitch: 0.0 });
    }

    /// Takes what the reading thread finished and starts the sounds that waited for it.
    fn read_done(&mut self) {
        let Some(rx) = &self.done else { return };
        let done: Vec<Done> = rx.try_iter().collect();
        for d in done {
            match d {
                Done::Decoded(name, data) => {
                    let f = match data {
                        Some(d) => {
                            self.cached += d.num_frames();
                            File::Ready(Box::new(d))
                        }
                        None => File::Failed,
                    };
                    let ready = match &f {
                        File::Ready(d) => Some((**d).clone()),
                        _ => None,
                    };
                    self.files.insert(name.clone(), f);
                    let waiting: Vec<u64> = self
                        .voices
                        .iter()
                        .filter(|v| v.wait.as_ref().is_some_and(|w| w.file == name))
                        .map(|v| v.id)
                        .collect();
                    for id in waiting {
                        match &ready {
                            Some(d) => self.go(id, |v, data| v.play_static(data), d.clone()),
                            None => self.forget(id),
                        }
                    }
                }
                Done::Stream(name, path) => {
                    self.files.insert(name.clone(), File::Stream(path.clone()));
                    let waiting: Vec<u64> = self
                        .voices
                        .iter_mut()
                        .filter(|v| v.wait.as_ref().is_some_and(|w| w.file == name))
                        .map(|v| {
                            v.stream = true;
                            v.id
                        })
                        .collect();
                    for id in waiting {
                        if self
                            .jobs
                            .as_ref()
                            .is_none_or(|j| j.send(Job::Open(id, path.clone())).is_err())
                        {
                            self.forget(id);
                        }
                    }
                }
                Done::Opened(id, data) => match data {
                    Some(d) => self.go(id, |v, data| v.play_stream(data), d),
                    None => self.forget(id),
                },
                // One asked before the world was left, or a failed one: the next waits its turn.
                Done::Music(n, track, data) => {
                    if self.music_open == Some(n) {
                        self.music_open = None;
                        self.music_ready = data.map(|d| (track, d));
                    } else if let Some(r) = data {
                        discard(&mut self.groups[crate::registry::MUSIC_CATEGORY as usize], r);
                    }
                }
                // A failed one stays asked: its bed keeps quiet instead of asking every frame.
                Done::Bed(i, track, data) => {
                    if let Some(d) = data {
                        self.bed_open.remove(&i);
                        self.bed_ready.insert(i, (track, d));
                    }
                }
            }
        }
        if self.cached > CACHE_FRAMES {
            self.files.retain(|_, f| !matches!(f, File::Ready(_)));
            self.cached = 0;
        }
    }

    fn forget(&mut self, id: u64) {
        self.voices.retain(|v| v.id != id);
        self.live.remove(&id);
    }

    /// Starts waiting voice `id` with its data, unless it waited too long for a one-shot.
    fn go<D>(&mut self, id: u64, play: impl FnOnce(&mut Voice, D) -> Result<Handle, String>, data: D) {
        let Some(i) = self.voices.iter().position(|v| v.id == id) else { return };
        if !self.voices[i].looped
            && self.voices[i]
                .wait
                .as_ref()
                .is_some_and(|w| w.asked.elapsed() > LATE)
        {
            self.forget(id);
            self.dropped += 1;
            return;
        }
        let g = self.category(self.voices[i].sound);
        let (listener, ear, group) = (&self.listener, self.ear, &mut self.groups[g]);
        let v = &mut self.voices[i];
        if let Err(e) = v.make_track(group, listener, ear) {
            log::debug!("sound {id}: {e}");
            self.forget(id);
            return;
        }
        let (sound, volume, looped) = (v.sound, v.volume, v.looped);
        match play(v, data) {
            Ok(h) => {
                v.handle = Some(h);
                v.wait = None;
                v.started = Instant::now();
                self.played += 1;
                let name = content()
                    .game
                    .sounds
                    .get(sound as usize)
                    .map_or_else(String::new, |d| d.name.clone());
                if self.recent.len() >= RECENT {
                    self.recent.pop_front();
                }
                self.recent.push_back((name, volume, looped));
            }
            Err(e) => {
                log::debug!("sound {id}: {e}");
                self.forget(id);
            }
        }
    }

    fn category(&self, sound: u32) -> usize {
        let c = content();
        let cat = c.game.sounds.get(sound as usize).map_or(0, |d| d.category);
        (cat as usize).min(self.groups.len().saturating_sub(1))
    }

    /// A one-shot nobody holds a handle to.
    /// A live PCM stream a mod feeds (`push_stream`), mono at `rate`, at `position` (None: not
    /// positioned); None when too many are open or the arguments are out of range.
    pub(crate) fn open_stream(&mut self, category: u32, rate: u32, position: Option<DVec3>) -> Option<u64> {
        if self.streams.len() >= MAX_STREAMS || !(8_000..=96_000).contains(&rate) || position.is_some_and(|p| !p.is_finite()) {
            return None;
        }
        self.ear_dim?;
        let ear = self.ear;
        let stream = live::Stream::new(self.groups.get_mut(category as usize)?, &self.listener, ear, rate, position)?;
        let id = self.next_stream;
        self.next_stream += 1;
        self.streams.insert(id, stream);
        Some(id)
    }

    pub(crate) fn push_stream(&mut self, id: u64, samples: &[f32]) -> bool {
        let Some(stream) = self.streams.get(&id) else { return false };
        if self.active {
            stream.push(samples);
        }
        true
    }

    pub(crate) fn position_stream(&mut self, id: u64, pos: DVec3) -> bool {
        let Some(stream) = self
            .streams
            .get_mut(&id)
            .filter(|s| s.pos.is_some() && pos.is_finite())
        else {
            return false;
        };
        stream.pos = Some(pos);
        true
    }

    pub(crate) fn filter_stream(&mut self, id: u64, cutoff: f32, gain: f32) -> bool {
        let Some(stream) = self
            .streams
            .get_mut(&id)
            .filter(|_| cutoff.is_finite() && gain.is_finite())
        else {
            return false;
        };
        stream.custom_filter = SourceFilter { cutoff: cutoff.clamp(20.0, 20_000.0), gain: gain.clamp(0.0, 2.0) };
        true
    }

    pub(crate) fn close_stream(&mut self, id: u64) -> bool {
        self.streams.remove(&id).is_some()
    }

    pub(crate) fn clear_streams(&mut self) {
        self.streams.clear();
    }

    pub(crate) fn update_streams(&mut self, listener: DVec3, mut trace: impl FnMut(DVec3) -> [Option<Arrival>; 3]) {
        for stream in self.streams.values_mut() {
            stream.update(listener, &mut trace);
        }
    }

    pub fn play(&mut self, assets: &Assets, p: Play) {
        self.play_paths(assets, p, 0.0, &[]);
    }

    /// A one-shot heard along `paths` (`client::acoustics`): the direct arrival and its echoes,
    /// each from where it comes, as loud and muffled as it says, after its travel time less
    /// `age` (seconds since it was made). Without paths it plays where it is, now.
    pub(crate) fn play_paths(&mut self, assets: &Assets, p: Play, age: f64, paths: &[Arrival]) {
        if !self.active {
            return;
        }
        let Some((&direct, echoes)) = paths.split_first().filter(|_| p.pos.is_some()) else {
            let id = self.next_id;
            self.next_id += 1;
            self.begin(assets, id, p, false, 0.0, 20_000.0, Duration::ZERO);
            return;
        };
        for (n, arrival) in std::iter::once(direct)
            .chain(echoes.iter().copied())
            .enumerate()
        {
            let id = self.next_id;
            self.next_id += 1;
            let at = Play { pos: Some(arrival.pos), volume: p.volume * arrival.gain, ..p };
            let delay = Duration::from_secs_f64((travel_time(arrival.distance) - age).max(0.0));
            let before = self.voices.len();
            self.begin(assets, id, at, false, 0.0, arrival.cutoff.clamp(20.0, 20_000.0), delay);
            if n > 0 && self.voices.len() == before {
                log::trace!(target: "acoustics", "reflection of sound {}: no room", p.sound);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn begin(&mut self, assets: &Assets, id: u64, p: Play, looped: bool, fade: f32, lowpass: f32, delay: Duration) {
        let held = self.live.contains(&id);
        let c = content();
        let Some(def) = c.game.sounds.get(p.sound as usize) else {
            self.live.remove(&id);
            return;
        };
        if def.files.is_empty() || !p.volume.is_finite() || p.pos.is_some_and(|q| !q.is_finite()) {
            self.live.remove(&id);
            return;
        }
        let picked = crate::diag::span("sounds/pick");
        let Some(name) = self.pick(assets, p.sound) else {
            self.live.remove(&id);
            return;
        };
        let volume = p.volume.max(0.0);
        let pitch = if p.pitch > 0.0 { p.pitch } else { def.pitch[0] + (def.pitch[1] - def.pitch[0]) * self.random() };
        // Heard up to `range` blocks (further for loud ones), full volume within `full_within`.
        let reach = (def.reach(volume * def.volume) as f32).max(1.5);
        let near = def.full_within.clamp(0.0, reach - 0.5);
        drop(picked);
        let file = crate::diag::span("sounds/file");
        let stream = matches!(self.file(assets, &name), File::Stream(_));
        drop(file);
        if !self.room(p.sound, def.voices, stream, (def.priority, audible(volume, p.pos, near, reach, self.ear))) {
            log::debug!("sound {}: no room", def.name);
            self.live.remove(&id);
            self.dropped += 1;
            return;
        }
        self.voices.push(Voice {
            id,
            sound: p.sound,
            held,
            looped,
            stream,
            priority: def.priority,
            volume,
            pitch: pitch.clamp(0.05, 8.0) as f64,
            fade,
            pos: p.pos,
            reach,
            near,
            falloff: def.falloff,
            lowpass,
            due: Instant::now() + delay,
            started: Instant::now(),
            track: Track::None,
            filter: None,
            handle: None,
            // A late file counts from when it is due to be heard.
            wait: Some(Wait { file: name.clone(), asked: Instant::now() + delay }),
        });
        let open = match self.file(assets, &name) {
            File::Ready(d) => Ok(Some((**d).clone())),
            File::Stream(path) => Err(Some(path.clone())),
            File::Loading => Ok(None),
            File::Failed => Err(None),
        };
        match open {
            Ok(Some(d)) => self.go(id, |v, data| v.play_static(data), d),
            Ok(None) => {}
            Err(Some(path)) => {
                if self
                    .jobs
                    .as_ref()
                    .is_none_or(|j| j.send(Job::Open(id, path)).is_err())
                {
                    self.forget(id);
                }
            }
            Err(None) => self.forget(id),
        }
    }

    pub(crate) fn start_local(
        &mut self,
        local: &mut LocalMusic,
        folder: &Path,
        source: MusicSource,
        pos: DVec3,
        listener: DVec3,
        source_filter: SourceFilter,
        name: &str,
    ) -> bool {
        if local
            .tracks
            .binary_search_by(|track| track.name.as_str().cmp(name))
            .is_err()
        {
            local.fail(source);
            return false;
        }
        let result = (|| -> Result<LocalPlayback, String> {
            let data = StreamingSoundData::from_file(folder.join(name)).map_err(|err| err.to_string())?;
            let duration = data.duration().as_secs_f64();
            let mut builder = SpatialTrackBuilder::new()
                .distances((4.0, 48.0))
                .volume(db(f64::from(source_filter.gain)))
                .sound_capacity(1);
            let filter = builder.add_effect(FilterBuilder::new().cutoff(f64::from(source_filter.cutoff)));
            let mut track = self.groups[crate::registry::MUSIC_CATEGORY as usize]
                .add_spatial_sub_track(&self.listener, audio_position(pos, listener), builder)
                .map_err(|err| format!("{err:?}"))?;
            let sound = track
                .play(data.volume(db(f64::from(local.volume))))
                .map_err(|err| err.to_string())?;
            Ok(LocalPlayback { source, name: name.to_owned(), duration, paused: false, sound, track, filter, source_filter })
        })();
        match result {
            Ok(playback) => {
                if let Some(mut music) = self.music.take() {
                    music.stop(Tween::default());
                }
                self.next_music = Instant::now() + Duration::from_secs(20);
                self.played += 1;
                local.failed = None;
                local.playing = Some(playback);
                log::debug!("local music: {name}");
                log::trace!(target: "acoustics::paths", "local music at {pos}: source cutoff {:.0}, gain {:.3}", source_filter.cutoff, source_filter.gain);
                true
            }
            Err(err) => {
                log::warn!("local music {name}: {err}");
                local.fail(source);
                false
            }
        }
    }

    fn music(&mut self, assets: &Assets, l: &Listener) {
        if let Some((track, data)) = self.music_ready.take() {
            self.start_music(&track, data);
            return;
        }
        if self.music_open.is_some()
            || self
                .music
                .as_ref()
                .is_some_and(|m| m.state() != kira::sound::PlaybackState::Stopped)
            || Instant::now() < self.next_music
        {
            return;
        }
        self.music = None;
        let c = content();
        let fits = |m: &crate::registry::MusicDef| m.dimension.is_none_or(|d| d == l.dim) && m.when.iter().all(|w| l.holds.contains(w));
        // Quiet for a few minutes between tracks, like vanilla's (shorter: there is less music).
        self.next_music = Instant::now() + Duration::from_secs(120 + (self.random() * 180.0) as u64);
        let Some(m) = c
            .game
            .music
            .iter()
            .find(|m| m.ambient == 0.0 && fits(m) && !m.tracks.is_empty())
        else {
            return;
        };
        let track = m.tracks[(self.random() * m.tracks.len() as f32) as usize % m.tracks.len()].clone();
        let Some(path) = sound_path(assets, &track) else {
            log::warn!("missing music {track}");
            return;
        };
        if off_thread()
            && let Some(jobs) = &self.jobs
        {
            self.music_asks += 1;
            if jobs
                .send(Job::Music(self.music_asks, track.clone(), path.clone()))
                .is_ok()
            {
                self.music_open = Some(self.music_asks);
                return;
            }
        }
        let s = crate::diag::span("sounds/music open");
        let t = Instant::now();
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_FILE * 4) {
            log::warn!("music {track}: too large, skipped");
            return;
        }
        // Opening only reads the header; the stream decodes on kira's own thread.
        let opened = StreamingSoundData::from_file(&path);
        drop(s);
        log::debug!("music {track}: opened in {:.2} ms on the frame's thread", t.elapsed().as_secs_f64() * 1000.0);
        match opened.and_then(|d| ready(d, false)) {
            Ok(data) => self.start_music(&track, data),
            Err(e) => log::warn!("music {track}: {e}"),
        }
    }

    fn start_music(&mut self, track: &str, data: Ready) {
        let _s = crate::diag::span("sounds/music play");
        let t = Instant::now();
        match self.groups[crate::registry::MUSIC_CATEGORY as usize].play(data) {
            Ok(h) => {
                log::debug!("music: {track} (started in {:.2} ms)", t.elapsed().as_secs_f64() * 1000.0);
                self.music = Some(h);
            }
            Err(e) => log::warn!("music {track}: {e}"),
        }
    }

    /// Ends the current track now and lets the next start soon (tests, `/music`).
    pub fn skip_music(&mut self) {
        if let Some(m) = &mut self.music {
            m.stop(QUICK);
        }
        self.music = None;
        self.next_music = Instant::now();
    }

    pub fn music_playing(&self) -> bool {
        self.music
            .as_ref()
            .is_some_and(|m| m.state() != kira::sound::PlaybackState::Stopped)
    }
}

/// How loud a sound of `volume` at `pos` is at `ear`: full within `near`, nothing past `reach`.
fn audible(volume: f32, pos: Option<DVec3>, near: f32, reach: f32, ear: DVec3) -> f32 {
    let Some(p) = pos else { return volume };
    let d = (p.distance(ear) as f32 - near).max(0.0);
    volume * (1.0 - d / (reach - near).max(0.5)).clamp(0.0, 1.0)
}

impl Voice {
    /// Its own track: positioned ones move with the listener's ears, held ones and muffled
    /// arrivals get a low-pass.
    fn make_track(&mut self, group: &mut TrackHandle, listener: &kira::listener::ListenerHandle, ear: DVec3) -> Result<(), String> {
        let muffled = self.held || self.lowpass < 20_000.0;
        let filter = FilterBuilder::new().cutoff(self.lowpass as f64);
        self.track = match self.pos {
            Some(pos) => {
                let curve = match self.falloff {
                    0 => kira::Easing::Linear,
                    n if n > 0 => kira::Easing::InPowi(n),
                    n => kira::Easing::OutPowi(-n),
                };
                let mut b = SpatialTrackBuilder::new()
                    .distances((self.near, self.reach))
                    .attenuation_function(curve)
                    .persist_until_sounds_finish(true);
                if muffled {
                    self.filter = Some(b.add_effect(filter));
                }
                Track::Spatial(
                    group
                        .add_spatial_sub_track(listener, audio_position(pos, ear), b)
                        .map_err(|e| format!("{e:?}"))?,
                )
            }
            None => {
                let mut b = TrackBuilder::new().persist_until_sounds_finish(true);
                if muffled {
                    self.filter = Some(b.add_effect(filter));
                }
                Track::Plain(group.add_sub_track(b).map_err(|e| format!("{e:?}"))?)
            }
        };
        Ok(())
    }

    fn volume_db(&self) -> Decibels {
        let def = content()
            .game
            .sounds
            .get(self.sound as usize)
            .map_or(1.0, |d| d.volume);
        db((self.volume * def) as f64)
    }

    fn play_static(&mut self, data: StaticSoundData) -> Result<Handle, String> {
        let delay = self.due.saturating_duration_since(Instant::now());
        let mut data = data
            .volume(self.volume_db())
            .playback_rate(self.pitch)
            .start_time(delay);
        if self.looped {
            data = data.loop_region(..);
        }
        if self.fade > 0.0 {
            data = data.fade_in_tween(tween(self.fade));
        }
        match &mut self.track {
            Track::Spatial(t) => t.play(data).map(Handle::Static).map_err(|e| e.to_string()),
            Track::Plain(t) => t.play(data).map(Handle::Static).map_err(|e| e.to_string()),
            Track::None => Err("no track".into()),
        }
    }

    fn play_stream(&mut self, data: StreamingSoundData<FromFileError>) -> Result<Handle, String> {
        let delay = self.due.saturating_duration_since(Instant::now());
        let mut data = data
            .volume(self.volume_db())
            .playback_rate(self.pitch)
            .start_time(delay);
        if self.looped {
            data = data.loop_region(..);
        }
        if self.fade > 0.0 {
            data = data.fade_in_tween(tween(self.fade));
        }
        match &mut self.track {
            Track::Spatial(t) => t.play(data).map(Handle::Stream).map_err(|e| e.to_string()),
            Track::Plain(t) => t.play(data).map(Handle::Stream).map_err(|e| e.to_string()),
            Track::None => Err("no track".into()),
        }
    }
}

/// What has no sound (`/sounds check`, chiacraft): events whose files aren't there, blocks with
/// none (air and liquids have none on purpose), and spawned kinds (those with a spawn category)
/// that make no sound on any event.
pub(crate) struct SoundCheck {
    pub events: usize,
    pub missing: Vec<String>,
    pub silent_blocks: Vec<String>,
    pub silent_kinds: Vec<String>,
}

pub(crate) fn sound_check(assets: &Assets) -> SoundCheck {
    let c = content();
    let mut missing: Vec<String> = Vec::new();
    // The folders are walked once, not once a pattern.
    let index = assets.sounds();
    for d in &c.game.sounds {
        for f in &d.files {
            let found = match f.strip_suffix('*') {
                Some(prefix) => !index.starting(prefix).is_empty(),
                None => sound_path(assets, f).is_some(),
            };
            if !found {
                missing.push(format!("{} ({f})", d.name));
            }
        }
    }
    let mut silent_blocks: Vec<String> = Vec::new();
    for s in &c.states {
        let name = &c.blocks[s.block as usize].name;
        if s.block != 0 && s.liquid.is_none() && s.effects.iter().all(|f| f.sound == u32::MAX) && silent_blocks.last() != Some(name) {
            silent_blocks.push(name.clone());
        }
    }
    silent_blocks.dedup();
    let silent_kinds = c
        .game
        .entities
        .iter()
        .filter(|k| !k.category_name.is_empty() && k.effects.iter().all(|f| f.sound == u32::MAX))
        .map(|k| k.name.clone())
        .collect();
    SoundCheck { events: c.game.sounds.len(), missing, silent_blocks, silent_kinds }
}
