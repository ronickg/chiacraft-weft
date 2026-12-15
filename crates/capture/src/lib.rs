//! chiacraft: in-game video and frame capture for test runs (fast flights for LOD pop-in, shader
//! swaps, animated looks), with no screen recorder and no window focus needed.
//!
//! The renderer copies each wanted presented frame into a ring of readback buffers
//! (`Backend::stream_frame`) and hands finished ones over without waiting (`poll_stream`). A
//! [`Recorder`] takes them on threads of its own:
//! - piped to ffmpeg as an H.264/H.265 mp4, when ffmpeg is found ([`find_ffmpeg`]); a hardware
//!   encoder where there is one (NVENC, VideoToolbox), else x264/x265;
//! - otherwise (or asked) as a PNG or QOI frame sequence.
//!
//! Each frame carries its index on the clip's timeline (`index / fps` seconds). A video fills a
//! gap (a frame the game was too slow for, or one dropped) with the frame before it, so the clip
//! plays at real speed; a sequence leaves the gap in its file numbers. Nothing here blocks the
//! game unless asked (`blocking`, for frame-exact fixed-clock captures): with the writer behind,
//! [`Recorder::send`] drops the frame and counts it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use weft_render::FrameGrab;

/// What a capture is written as.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    /// An mp4 when ffmpeg is found, else PNG frames.
    Auto,
    Video,
    Png,
    Qoi,
}

impl Format {
    pub fn parse(s: &str) -> Option<Format> {
        Some(match s {
            "" | "auto" => Format::Auto,
            "mp4" | "video" => Format::Video,
            "png" => Format::Png,
            "qoi" => Format::Qoi,
            _ => return None,
        })
    }
}

/// How a capture is written (the launch options, `--capture-*`).
#[derive(Clone, Debug)]
pub struct Settings {
    pub fps: u32,
    pub format: Format,
    /// ffmpeg named by `--ffmpeg` (a file, or a folder with it in it or in `bin`).
    pub ffmpeg: Option<PathBuf>,
    /// `h264`, `h265`, or an ffmpeg encoder by name (`libx264`, `h264_nvenc` ...).
    pub codec: String,
    /// Constant quality: x264/x265 CRF, NVENC CQ (lower is better); 18 by default.
    pub quality: u32,
    /// Scaled to this width (height kept in proportion) by ffmpeg; none: as presented.
    pub width: Option<u32>,
    /// Readback buffers in the renderer's ring; 0: as many as the writer needs.
    pub ring: u32,
    /// The window's size now: ffmpeg is started for it while the first frames wait.
    pub size: (u32, u32),
    /// Memory for frames waiting for ffmpeg, in MB (256).
    pub buffer_mb: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            fps: 60,
            format: Format::Auto,
            ffmpeg: None,
            codec: "h264".into(),
            quality: 18,
            width: None,
            ring: 0,
            size: (0, 0),
            buffer_mb: 256,
        }
    }
}

/// Counts shared with the writer threads.
#[derive(Default)]
struct Stats {
    written: AtomicU64,
    /// Video frames written again to fill a gap in the timeline.
    repeated: AtomicU64,
    /// Nanoseconds the writers spent per frame, summed.
    write_ns: AtomicU64,
    failed: AtomicBool,
}

/// One capture being written.
pub struct Recorder {
    tx: Option<SyncSender<(u64, FrameGrab)>>,
    threads: Vec<JoinHandle<()>>,
    stats: Arc<Stats>,
    /// Frames `send` dropped because the writer was behind.
    pub busy: u64,
    pub fps: u32,
    blocking: bool,
    ring: u32,
    /// The mp4, or the sequence's folder.
    pub path: PathBuf,
    started: Instant,
    what: String,
}

impl Recorder {
    /// Starts writing a capture named `name` in `dir`. `blocking`: `send` waits for the writer
    /// instead of dropping (fixed-clock captures, which must not lose a frame).
    pub fn start(dir: &Path, name: &str, s: &Settings, blocking: bool) -> std::io::Result<Recorder> {
        std::fs::create_dir_all(dir)?;
        let fps = s.fps.clamp(1, 1000);
        let stats = Arc::new(Stats::default());
        let ffmpeg = match s.format {
            Format::Auto | Format::Video => find_ffmpeg(s.ffmpeg.as_deref()),
            _ => None,
        };
        if s.format == Format::Video && ffmpeg.is_none() {
            log::warn!("capture: no ffmpeg found (PATH, --ffmpeg); writing PNG frames instead");
        }
        let (tx, rx) = sync_channel::<(u64, FrameGrab)>(2);
        let mut threads = Vec::new();
        let (path, what, ring) = match ffmpeg {
            Some(exe) => {
                let path = unique(dir.join(format!("{name}.mp4")));
                let video = Video::new(exe.clone(), path.clone(), fps, s);
                let st = stats.clone();
                // The copy queue: `buffer_mb` of frames at the window's size.
                let frame = (s.size.0 as usize * s.size.1 as usize * 4).max(1);
                let queue = (s.buffer_mb as usize * 1024 * 1024 / frame).clamp(4, 240);
                let hint = s.size;
                // The game never waits for ffmpeg: the encoder is chosen and ffmpeg started on
                // the writer's thread while the first frames wait in the copy queue (waiting here
                // was a 199 ms frame at every start, cp2 11-29).
                threads.push(
                    std::thread::Builder::new()
                        .name("capture video".into())
                        .spawn(move || video.run(rx, st, hint, queue))?,
                );
                // Two in flight on the GPU, two queued, one being copied, one spare.
                (path, format!("mp4 via {}, {queue} frames queued at most", exe.display()), 6)
            }
            None => {
                let qoi = s.format == Format::Qoi;
                let path = unique(dir.join(name));
                std::fs::create_dir_all(&path)?;
                let workers = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 4));
                let rx = Arc::new(Mutex::new(rx));
                for i in 0..workers {
                    let (rx, st, dir) = (rx.clone(), stats.clone(), path.clone());
                    threads.push(
                        std::thread::Builder::new()
                            .name(format!("capture frames {i}"))
                            .spawn(move || frames(rx, &dir, qoi, &st))?,
                    );
                }
                (path, format!("{} frames, {workers} writers", if qoi { "QOI" } else { "PNG" }), workers as u32 + 4)
            }
        };
        let ring = if s.ring > 0 { s.ring.max(3) } else { ring };
        log::info!("capture '{name}' started: {what} at {fps} fps{}, to {}", if blocking { ", fixed clock" } else { "" }, path.display());
        Ok(Recorder { tx: Some(tx), threads, stats, busy: 0, fps, blocking, ring, path, started: Instant::now(), what })
    }

    /// Readback buffers the renderer's ring should have for this writer.
    pub fn ring(&self) -> u32 {
        self.ring
    }

    /// Frame number `index` of the clip (its time is `index / fps`). Dropped, and counted, if the
    /// writer is behind, unless the recorder blocks.
    pub fn send(&mut self, index: u64, grab: FrameGrab) {
        let Some(tx) = &self.tx else { return };
        if self.blocking {
            let _ = tx.send((index, grab));
            return;
        }
        match tx.try_send((index, grab)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => self.busy += 1,
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    /// Whether the writer gave up (ffmpeg failed, the disk is full ...).
    pub fn failed(&self) -> bool {
        self.stats.failed.load(Ordering::Relaxed)
    }

    /// Ends the capture: the writers finish what they have on a thread of their own, and log a
    /// `CAPTURE` line with the counts (`skipped`: frames the renderer had no free buffer for).
    /// Join the handle before the renderer goes.
    pub fn finish(mut self, skipped: u64) -> JoinHandle<()> {
        drop(self.tx.take());
        let threads = std::mem::take(&mut self.threads);
        let (stats, path, fps, busy, started, what) =
            (self.stats.clone(), self.path.clone(), self.fps, self.busy, self.started, self.what.clone());
        std::thread::spawn(move || {
            for t in threads {
                let _ = t.join();
            }
            let n = stats.written.load(Ordering::Relaxed);
            let rep = stats.repeated.load(Ordering::Relaxed);
            let ms = stats.write_ns.load(Ordering::Relaxed) as f64 / 1e6 / (n.max(1)) as f64;
            log::info!(
                "CAPTURE {}: {n} frames ({:.1} s at {fps} fps), {rep} repeated to fill gaps, {busy} dropped (writer behind), \
                 {skipped} skipped (no free readback buffer), {ms:.1} ms per frame written, {what}, {:.1} s{}",
                path.display(),
                n as f64 / fps as f64,
                started.elapsed().as_secs_f64(),
                if stats.failed.load(Ordering::Relaxed) { ", FAILED (see above)" } else { "" }
            );
        })
    }
}

/// `path`, or `path` with `-2`, `-3` ... before its extension if taken.
fn unique(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|i| path.with_file_name(format!("{stem}-{i}{ext}")))
        .find(|p| !p.exists())
        .unwrap_or(path)
}

/// Rows packed tightly, red first.
fn rgba(g: &FrameGrab) -> Vec<u8> {
    let row = g.width as usize * 4;
    let src = g.bytes();
    let mut out = Vec::with_capacity(row * g.height as usize);
    for y in 0..g.height as usize {
        let r = &src[y * g.stride as usize..][..row];
        if g.bgra {
            for px in r.as_chunks::<4>().0 {
                out.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
        } else {
            for px in r.as_chunks::<4>().0 {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
    }
    out
}

/// A sequence writer: frames `frame_000123.png` (or `.qoi`), numbered by their index.
fn frames(rx: Arc<Mutex<Receiver<(u64, FrameGrab)>>>, dir: &Path, qoi: bool, st: &Stats) {
    loop {
        let next = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
        let Ok((index, grab)) = next else { return };
        let t = Instant::now();
        let (w, h) = (grab.width, grab.height);
        let px = rgba(&grab);
        // The readback buffer back to the ring before the slow part.
        drop(grab);
        let path = dir.join(format!("frame_{index:06}.{}", if qoi { "qoi" } else { "png" }));
        let done = if qoi {
            qoi::encode_to_vec(&px, w, h)
                .map_err(std::io::Error::other)
                .and_then(|b| std::fs::write(&path, b))
        } else {
            write_png(&path, w, h, &px)
        };
        if let Err(e) = done {
            if !st.failed.swap(true, Ordering::Relaxed) {
                log::error!("capture: {}: {e}", path.display());
            }
            continue;
        }
        st.write_ns
            .fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
        st.written.fetch_add(1, Ordering::Relaxed);
    }
}

fn write_png(path: &Path, w: u32, h: u32, px: &[u8]) -> std::io::Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut wr = enc.write_header().map_err(std::io::Error::other)?;
    wr.write_image_data(px).map_err(std::io::Error::other)
}

/// ffmpeg: `--ffmpeg` (a file, or a folder holding it or `bin/` with it), `WEFT_FFMPEG`, the
/// PATH, then the usual places (`E:\ffmpeg` on the test PC, Homebrew's folders on a Mac, whose
/// apps don't get the shell's PATH).
pub fn find_ffmpeg(given: Option<&Path>) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let in_dir = |d: &Path| -> Option<PathBuf> {
        [d.join(exe), d.join("bin").join(exe)]
            .into_iter()
            .find(|p| p.is_file())
    };
    let at = |p: &Path| -> Option<PathBuf> { if p.is_file() { Some(p.to_path_buf()) } else { in_dir(p) } };
    if let Some(p) = given {
        let found = at(p);
        if found.is_none() {
            log::warn!("capture: --ffmpeg {}: no ffmpeg there", p.display());
        }
        return found;
    }
    if let Some(p) = std::env::var_os("WEFT_FFMPEG").and_then(|p| at(Path::new(&p))) {
        return Some(p);
    }
    if let Some(p) = std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).find_map(|d| in_dir(&d))) {
        return Some(p);
    }
    let usual: &[&str] = if cfg!(windows) {
        &["E:\\ffmpeg", "C:\\ffmpeg", "C:\\Program Files\\ffmpeg"]
    } else {
        &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"]
    };
    for d in usual {
        let d = Path::new(d);
        if let Some(p) = in_dir(d) {
            return Some(p);
        }
        // An unpacked release keeps its own folder (`ffmpeg-7.1-essentials_build\bin`).
        if let Ok(entries) = std::fs::read_dir(d) {
            for e in entries.flatten() {
                if let Some(p) = in_dir(&e.path()) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// The encoders this ffmpeg has (`ffmpeg -encoders`).
fn encoders(exe: &Path) -> Vec<String> {
    let mut cmd = Command::new(exe);
    cmd.args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    no_window(&mut cmd);
    let Ok(out) = cmd.output() else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let flags = w.next()?;
            (flags.len() == 6 && flags.starts_with('V')).then(|| w.next().map(str::to_string))?
        })
        .collect()
}

/// Whether `encoder` encodes on this machine (a GPU encoder needs its GPU and driver): a tenth of
/// a second of black, thrown away.
fn works(exe: &Path, encoder: &str) -> bool {
    let mut cmd = Command::new(exe);
    cmd.args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=black:s=256x256:r=30:d=0.1", "-c:v", encoder])
        .args(["-pix_fmt", "yuv420p", "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    no_window(&mut cmd);
    cmd.status().is_ok_and(|s| s.success())
}

/// Chooses the encoder ahead, on a thread of its own, for a game that will capture (`--capture-dir`,
/// a script with `capture` steps): ffmpeg's test run (0.2-0.5 s) then never falls inside a clip,
/// whose first frames would overflow the queue while it ran (5 dropped in cs2's first clip, 11-29).
pub fn warm(s: &Settings) {
    if !matches!(s.format, Format::Auto | Format::Video) {
        return;
    }
    let (given, codec) = (s.ffmpeg.clone(), s.codec.clone());
    let _ = std::thread::Builder::new()
        .name("capture warm".into())
        .spawn(move || {
            let t = Instant::now();
            if let Some(exe) = find_ffmpeg(given.as_deref()) {
                let (encoder, _) = choose_encoder(&exe, &codec);
                log::info!("capture: encoder chosen ahead: {encoder} ({:.2} s)", t.elapsed().as_secs_f64());
            }
        });
}

/// The encoder for `codec` with this ffmpeg, and the software one to fall back on: looked up and
/// test-run once per game (about 0.2 s), then remembered.
fn choose_encoder(exe: &Path, codec: &str) -> (String, String) {
    type Known = Vec<((PathBuf, String), (String, String))>;
    static KNOWN: Mutex<Known> = Mutex::new(Vec::new());
    // One test run at a time: a clip starting while `warm` runs waits for its answer.
    static PROBING: Mutex<()> = Mutex::new(());
    let _probing = PROBING.lock().unwrap_or_else(|e| e.into_inner());
    let key = (exe.to_path_buf(), codec.to_string());
    if let Some((_, v)) = KNOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(k, _)| *k == key)
    {
        return v.clone();
    }
    let (mut encoder, software) = pick_encoder(codec, &encoders(exe));
    if encoder != software && !works(exe, &encoder) {
        log::info!("capture: ffmpeg's {encoder} doesn't run here; {software} instead");
        encoder = software.clone();
    }
    let v = (encoder, software);
    KNOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((key, v.clone()));
    v
}

/// The encoder for `codec`: the GPU's where this ffmpeg has it, else software. The second is the
/// software one to fall back on.
fn pick_encoder(codec: &str, have: &[String]) -> (String, String) {
    let has = |n: &str| have.iter().any(|h| h == n);
    let (hw, sw): (&[&str], &str) = match codec {
        "h264" | "avc" => (&["h264_videotoolbox", "h264_nvenc"], "libx264"),
        "h265" | "hevc" => (&["hevc_videotoolbox", "hevc_nvenc"], "libx265"),
        other => return (other.to_string(), other.to_string()),
    };
    // VideoToolbox only on a Mac, NVENC elsewhere (an ffmpeg build lists it without the GPU).
    let hw = hw
        .iter()
        .find(|n| has(n) && (n.ends_with("videotoolbox") == cfg!(target_os = "macos")));
    let sw = if has(sw) || have.is_empty() {
        sw
    } else if codec.starts_with('h') && has("libopenh264") {
        "libopenh264"
    } else {
        "mpeg4"
    };
    (hw.map_or(sw, |v| *v).to_string(), sw.to_string())
}

#[cfg(windows)]
fn no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW: no console flashing up over the game.
    cmd.creation_flags(0x0800_0000);
}
#[cfg(not(windows))]
fn no_window(_: &mut Command) {}

/// An mp4 written by ffmpeg from raw frames on its standard input.
struct Video {
    exe: PathBuf,
    path: PathBuf,
    fps: u32,
    codec: String,
    quality: u32,
    width: Option<u32>,
}

impl Video {
    fn new(exe: PathBuf, path: PathBuf, fps: u32, s: &Settings) -> Video {
        Video { exe, path, fps, codec: s.codec.clone(), quality: s.quality, width: s.width }
    }

    fn spawn(&self, encoder: &str, w: u32, h: u32, bgra: bool) -> std::io::Result<(Child, ChildStdin)> {
        let q = self.quality.to_string();
        // Even sizes for 4:2:0, and the asked width.
        let mut vf = "crop=trunc(iw/2)*2:trunc(ih/2)*2".to_string();
        if let Some(width) = self.width {
            vf.push_str(&format!(",scale={}:-2:flags=bicubic", width & !1));
        }
        let mut cmd = Command::new(&self.exe);
        cmd.args(["-hide_banner", "-loglevel", "warning", "-y", "-f", "rawvideo", "-pix_fmt"])
            .arg(if bgra { "bgra" } else { "rgba" })
            .args(["-s", &format!("{w}x{h}"), "-framerate", &self.fps.to_string(), "-i", "-"])
            .args(["-vf", &vf, "-c:v", encoder, "-pix_fmt", "yuv420p"]);
        if encoder.starts_with("libx26") {
            cmd.args(["-preset", "veryfast", "-crf", &q]);
        } else if encoder.ends_with("_nvenc") {
            cmd.args(["-preset", "p4", "-tune", "hq", "-rc", "vbr", "-cq", &q, "-b:v", "0"]);
        } else if encoder.ends_with("_videotoolbox") {
            // About 0.25 bits a pixel at quality 18, more for better.
            let px = self
                .width
                .map_or(w as u64 * h as u64, |x| x as u64 * x as u64 * h as u64 / w.max(1) as u64);
            let kbps = px * self.fps as u64 * (36 - self.quality.min(35)) as u64 / 72_000;
            cmd.args(["-b:v", &format!("{}k", kbps.max(2000)), "-allow_sw", "1"]);
        }
        if encoder.starts_with("hevc") || encoder == "libx265" {
            // QuickTime and browsers play H.265 tagged so.
            cmd.args(["-tag:v", "hvc1"]);
        }
        let log = std::fs::File::create(self.path.with_extension("ffmpeg.log"))?;
        cmd.arg(&self.path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log));
        no_window(&mut cmd);
        let mut child = cmd.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("no stdin"))?;
        log::info!("capture: ffmpeg {encoder} {w}x{h} at {} fps (q {q}) to {}", self.fps, self.path.display());
        Ok((child, stdin))
    }

    /// Takes frames off the renderer's readback buffers into memory at once (a queue of up to
    /// `queue` frames), so ffmpeg starting its encoder or a slow moment of it costs no frame; the
    /// writer runs on a thread of its own and starts ffmpeg at `hint`, the window's size, while
    /// the first frames wait here.
    fn run(self, rx: Receiver<(u64, FrameGrab)>, st: Arc<Stats>, hint: (u32, u32), queue: usize) {
        let (tx, wrx) = sync_channel::<Raw>(queue.max(2));
        // At 4K each packed frame is ~32 MiB. Hand the previous frame's
        // allocation back once the writer no longer needs it to fill gaps.
        // Never wait for a spare while holding a renderer readback buffer.
        let (recycle, spares) = sync_channel(2);
        let wst = st.clone();
        let writer = std::thread::Builder::new()
            .name("capture ffmpeg".into())
            .spawn(move || self.write(wrx, &wst, hint, recycle));
        let Ok(writer) = writer else {
            st.failed.store(true, Ordering::Relaxed);
            return;
        };
        while let Ok((index, g)) = rx.recv() {
            let px = packed(&g, spares.try_recv().unwrap_or_default());
            let raw = Raw { index, w: g.width, h: g.height, bgra: g.bgra, px };
            // The readback buffer back to the ring at once.
            drop(g);
            if tx.send(raw).is_err() {
                break;
            }
        }
        drop(tx);
        let _ = writer.join();
    }

    fn write(self, rx: Receiver<Raw>, st: &Stats, hint: (u32, u32), recycle: SyncSender<Vec<u8>>) {
        let (mut encoder, software) = choose_encoder(&self.exe, &self.codec);
        let mut ff: Option<(Child, ChildStdin)> = None;
        // The swapchain is blue first nearly everywhere; the first frame says for sure.
        let mut format = (hint.0, hint.1, true);
        if hint.0 > 0 && hint.1 > 0 {
            match self.spawn(&encoder, hint.0, hint.1, true) {
                Ok(f) => ff = Some(f),
                Err(e) => log::error!("capture: starting {}: {e}", self.exe.display()),
            }
        }
        let mut last: Option<Raw> = None;
        let mut next = 0u64;
        while let Ok(f) = rx.recv() {
            if st.failed.load(Ordering::Relaxed) {
                continue;
            }
            if last.is_some() && f.index < next {
                continue;
            }
            if ff.is_none() || format != (f.w, f.h, f.bgra) {
                if last.is_some() {
                    // The window changed size: raw frames of another size can't go on in one file.
                    log::warn!("capture: the window changed size; the clip ends here");
                    st.failed.store(true, Ordering::Relaxed);
                    continue;
                }
                // Started for another size or order before the first frame: started again.
                if let Some((mut child, stdin)) = ff.take() {
                    drop(stdin);
                    let _ = child.wait();
                }
                format = (f.w, f.h, f.bgra);
                match self.spawn(&encoder, f.w, f.h, f.bgra) {
                    Ok(x) => ff = Some(x),
                    Err(e) => {
                        log::error!("capture: starting {}: {e}", self.exe.display());
                        st.failed.store(true, Ordering::Relaxed);
                        continue;
                    }
                }
            }
            if last.is_none() {
                next = f.index;
            }
            let t = Instant::now();
            // Gaps filled with the frame before, so the clip keeps real time.
            let mut ok = true;
            while next < f.index {
                let Some(prev) = &last else { break };
                ok &= write_frame(ff.as_mut(), &prev.px);
                st.repeated.fetch_add(1, Ordering::Relaxed);
                st.written.fetch_add(1, Ordering::Relaxed);
                next += 1;
            }
            next = f.index;
            ok &= write_frame(ff.as_mut(), &f.px);
            if !ok && st.written.load(Ordering::Relaxed) == 0 && encoder != software {
                // A GPU encoder that wouldn't start after all: software.
                if let Some((mut child, stdin)) = ff.take() {
                    drop(stdin);
                    let _ = child.wait();
                }
                log::warn!(
                    "capture: ffmpeg's {encoder} failed (see {}); {software} instead",
                    self.path.with_extension("ffmpeg.log").display()
                );
                encoder = software.clone();
                match self.spawn(&encoder, f.w, f.h, f.bgra) {
                    Ok(x) => ff = Some(x),
                    Err(e) => {
                        log::error!("capture: starting {}: {e}", self.exe.display());
                        st.failed.store(true, Ordering::Relaxed);
                        continue;
                    }
                }
                ok = write_frame(ff.as_mut(), &f.px);
            }
            if !ok {
                log::error!("capture: ffmpeg stopped taking frames (see {})", self.path.with_extension("ffmpeg.log").display());
                st.failed.store(true, Ordering::Relaxed);
                continue;
            }
            st.write_ns
                .fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
            st.written.fetch_add(1, Ordering::Relaxed);
            next += 1;
            if let Some(prev) = last.replace(f) {
                let _ = recycle.try_send(prev.px);
            }
        }
        if let Some((mut child, stdin)) = ff {
            drop(stdin);
            match child.wait() {
                Ok(s) if s.success() => {}
                Ok(s) if last.is_none() => log::info!("capture: no frames came; ffmpeg ended with {s}"),
                Ok(s) => {
                    log::error!("capture: ffmpeg ended with {s} (see {})", self.path.with_extension("ffmpeg.log").display());
                    st.failed.store(true, Ordering::Relaxed);
                }
                Err(e) => log::error!("capture: ffmpeg: {e}"),
            }
        }
    }
}

/// A frame copied out of its readback buffer, rows packed.
struct Raw {
    index: u64,
    w: u32,
    h: u32,
    bgra: bool,
    px: Vec<u8>,
}

/// The frame's rows packed tightly, in its own order.
fn packed(g: &FrameGrab, mut out: Vec<u8>) -> Vec<u8> {
    out.clear();
    let row = g.width as usize * 4;
    let b = g.bytes();
    if g.stride as usize == row {
        out.extend_from_slice(&b[..row * g.height as usize]);
        return out;
    }
    out.reserve(row * g.height as usize);
    for y in 0..g.height as usize {
        out.extend_from_slice(&b[y * g.stride as usize..][..row]);
    }
    out
}

fn write_frame(ff: Option<&mut (Child, ChildStdin)>, px: &[u8]) -> bool {
    let Some((_, stdin)) = ff else { return false };
    stdin.write_all(px).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_software_when_no_gpu_encoder() {
        let have = vec!["libx264".to_string(), "libx265".to_string()];
        assert_eq!(pick_encoder("h264", &have), ("libx264".into(), "libx264".into()));
        assert_eq!(pick_encoder("libx265", &have).0, "libx265");
    }

    #[test]
    fn sequence_frames_are_red_first() {
        let g = FrameGrab::owned(1, 1, 4, true, 0, vec![1, 2, 3, 4]);
        assert_eq!(rgba(&g), vec![3, 2, 1, 255]);
    }
}
