//! chiacraft: in-game video and frame capture for test runs (`chiacraft-capture` writes them).
//!
//! Launch options, all off unless given:
//! - `--capture <dir>[,fps]`: records the whole run into `<dir>/run-<time>.mp4`.
//! - `--capture-dir <dir>`: where a script's clips go (`capture start <name> [fps]`); else
//!   `--capture`'s folder, else `<run>/captures`.
//! - `--capture-fixed`: the game's clock steps exactly 1/fps per frame while capturing, and the
//!   game never runs ahead of real time: frame-exact, repeatable footage, whatever the real frame
//!   rate (a slower game slows down instead of dropping frames). The server keeps real time.
//! - `--ffmpeg <path>`, `--capture-format auto|mp4|png|qoi`, `--capture-codec h264|h265|<encoder>`,
//!   `--capture-quality <crf>` (18), `--capture-width <px>`, `--capture-ring <buffers>`,
//!   `--capture-buffer-mb <MB>` (256: frames waiting for ffmpeg).
//!
//! What is captured is the presented image: what the player sees, the HUD with it unless
//! `--hide-hud` (or `--record nohud`). Off, none of this runs: no buffers, no copies, no threads.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use chiacraft_capture::{Format, Recorder, Settings};
use weft_render::Backend;

use crate::app::api::launch_options;

/// The capture running, if any, and its timeline.
struct Active {
    rec: Recorder,
    fixed: bool,
    started: Instant,
    /// Frames presented since the start (the fixed clock's frame index).
    frames: u64,
    /// The last index asked of the renderer (real-time captures take one per 1/fps).
    asked: Option<u64>,
    /// `stream_skipped` at the start.
    skipped0: u64,
    /// The shader clock at the start (the fixed clock goes on from it).
    time0: f32,
    /// The shader clock was pinned (scripted runs): it runs while capturing, pinned again after.
    was_pinned: bool,
}

#[derive(Default)]
pub struct Capture {
    active: Option<Active>,
    /// `--capture` was read (it starts once, with the first frame).
    launched: bool,
    /// Timestamp used for simulation, before the variable cost of drawing the world.
    frame_time: Option<Instant>,
}

/// Captures finishing their files in the background; the renderer waits for them at exit.
static FINISHING: std::sync::Mutex<Vec<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(Vec::new());

fn option(name: &str) -> Option<&'static str> {
    launch_options().get(name).map(String::as_str)
}

fn settings(fps: Option<u32>) -> Settings {
    let mut s = Settings::default();
    if let Some(f) = option("capture")
        .and_then(|v| v.split_once(','))
        .and_then(|(_, f)| f.trim().parse().ok())
    {
        s.fps = f;
    }
    if let Some(f) = fps {
        s.fps = f;
    }
    s.ffmpeg = option("ffmpeg").map(PathBuf::from);
    if let Some(f) = option("capture-format") {
        s.format = Format::parse(f).unwrap_or_else(|| {
            log::warn!("capture: --capture-format {f}: not auto, mp4, png or qoi; auto");
            Format::Auto
        });
    }
    if let Some(c) = option("capture-codec") {
        s.codec = c.to_string();
    }
    if let Some(q) = option("capture-quality").and_then(|v| v.parse().ok()) {
        s.quality = q;
    }
    s.width = option("capture-width").and_then(|v| v.parse().ok());
    s.ring = option("capture-ring")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if let Some(mb) = option("capture-buffer-mb").and_then(|v| v.parse().ok()) {
        s.buffer_mb = mb;
    }
    s
}

/// Whether this game will capture later: `--capture-dir` given, or the testkit script has a
/// `capture` step (its encoder is then chosen at the start, not in its first clip).
fn will_capture() -> bool {
    option("capture-dir").is_some()
        || option("script")
            .and_then(|p| std::fs::read_to_string(p).ok())
            .is_some_and(|t| t.lines().any(|l| l.trim_start().starts_with("capture ")))
}

/// Where clips go.
fn clip_dir(run_dir: &std::path::Path) -> PathBuf {
    if let Some(d) = option("capture-dir") {
        return PathBuf::from(d);
    }
    match option("capture").map(|v| v.split(',').next().unwrap_or(v)) {
        Some(d) if !d.is_empty() && d != "1" => PathBuf::from(d),
        _ => run_dir.join("captures"),
    }
}

impl Capture {
    /// Whether a capture is running.
    pub fn on(&self) -> bool {
        self.active.is_some()
    }

    /// The frame's time step while a fixed-clock capture runs.
    pub fn fixed_dt(&self) -> Option<f64> {
        self.active
            .as_ref()
            .filter(|a| a.fixed)
            .map(|a| 1.0 / a.rec.fps as f64)
    }

    /// At a frame's start: `--capture` begins with the first; a fixed-clock capture waits so the
    /// game never runs ahead of real time.
    pub fn frame_start(&mut self, gpu: &mut dyn Backend, run_dir: &std::path::Path, now: Instant) {
        self.frame_time = Some(now);
        if !self.launched {
            self.launched = true;
            if option("capture").is_some() {
                self.start(gpu, run_dir, &format!("run-{}", crate::saves::now_secs()), None);
            } else if will_capture() {
                chiacraft_capture::warm(&settings(None));
            }
        }
        let Some(a) = &self.active else { return };
        if a.fixed {
            crate::shaders::set_fixed_time(Some(a.time0 + a.frames as f32 / a.rec.fps as f32));
            let due = a.started + Duration::from_secs_f64(a.frames as f64 / a.rec.fps as f64);
            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            }
        }
    }

    /// Starts a capture named `name` (a script's `capture start`), ending one running first.
    pub fn start(&mut self, gpu: &mut dyn Backend, run_dir: &std::path::Path, name: &str, fps: Option<u32>) -> bool {
        self.stop(gpu);
        let fixed = option("capture-fixed").is_some();
        let mut s = settings(fps);
        s.size = gpu.surface_size();
        let rec = match Recorder::start(&clip_dir(run_dir), name, &s, fixed) {
            Ok(r) => r,
            Err(e) => {
                log::error!("capture '{name}': {e}");
                return false;
            }
        };
        if !gpu.set_stream(rec.ring()) {
            log::error!("capture '{name}': this renderer ({}) can't stream frames; use --renderer vulkan", gpu.name());
            FINISHING
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(rec.finish(0));
            return false;
        }
        // Footage moves: water, wind and animated shaders too (a scripted run pins their clock
        // for stills).
        let was_pinned = crate::shaders::pinned();
        crate::shaders::pin_time(false);
        let time0 = crate::shaders::time();
        self.active =
            Some(Active { rec, fixed, started: Instant::now(), frames: 0, asked: None, skipped0: gpu.stream_skipped(), time0, was_pinned });
        true
    }

    /// Ends the capture: frames still on the GPU are taken first, the file is finished in the
    /// background (`finish_all` waits for it).
    pub fn stop(&mut self, gpu: &mut dyn Backend) {
        let Some(mut a) = self.active.take() else { return };
        gpu.wait_idle();
        while let Some(g) = gpu.poll_stream() {
            let i = g.tag;
            a.rec.send(i, g);
        }
        let skipped = gpu.stream_skipped() - a.skipped0;
        gpu.set_stream(0);
        if a.fixed {
            crate::shaders::set_fixed_time(None);
        }
        crate::shaders::pin_time(a.was_pinned);
        FINISHING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(a.rec.finish(skipped));
    }

    /// Before the frame is submitted: asks the renderer for this frame if the clip wants it.
    pub fn before_present(&mut self, gpu: &mut dyn Backend) {
        let Some(a) = &mut self.active else { return };
        let index = if a.fixed {
            // Never a frame lost: wait for a free buffer, handing on what the GPU finished.
            let t = Instant::now();
            while !gpu.stream_ready() && t.elapsed() < Duration::from_secs(5) {
                match gpu.poll_stream() {
                    Some(g) => {
                        let i = g.tag;
                        a.rec.send(i, g);
                    }
                    None => std::thread::sleep(Duration::from_micros(200)),
                }
            }
            a.frames
        } else {
            // Anchor the clip to its first simulated frame, even for a mid-frame start.
            // Stay on successive ticks through minor scheduling jitter at the capture
            // rate. Beyond 3/4 tick, resync to wall time so real stalls stay visible.
            let now = self.frame_time.unwrap_or(a.started);
            if let Some(last) = a.asked {
                let tick = now.duration_since(a.started).as_secs_f64() * a.rec.fps as f64;
                let next = last + 1;
                if (tick - next as f64).abs() <= 0.75 {
                    next
                } else {
                    let index = tick.round() as u64;
                    if index <= last {
                        return;
                    }
                    index
                }
            } else {
                a.started = now;
                0
            }
        };
        a.asked = Some(index);
        gpu.stream_frame(index);
    }

    /// After the frame was submitted: hands what the GPU finished to the writer.
    pub fn after_present(&mut self, gpu: &mut dyn Backend) {
        let Some(a) = &mut self.active else { return };
        a.frames += 1;
        while let Some(g) = gpu.poll_stream() {
            let i = g.tag;
            a.rec.send(i, g);
        }
        if a.rec.failed() {
            log::warn!("capture: the writer failed; capture stopped");
            self.stop(gpu);
        }
    }
}

/// Waits for the captures still being written (before the renderer goes, at exit).
pub fn finish_all() {
    let jobs = std::mem::take(&mut *FINISHING.lock().unwrap_or_else(|e| e.into_inner()));
    for j in jobs {
        let _ = j.join();
    }
}
