//! Frame, GPU and server statistics over a time window (`client_op::BENCH`), logged as one line.

use std::time::{Duration, Instant};

/// CPU parts of a frame, in the order `Running::prof` records them.
pub const CPU_PARTS: [&str; 5] = ["update", "ui", "acquire", "record", "submit"];
/// GPU parts, split by the marks the renderer places: uploads; terrain made on the GPU and
/// particles simulated; the sun's shadow map; the opaque world with entities; sky, weather and
/// what is seen through; the screen effects (shader packs'); the UI; the rest of the frame.
pub const GPU_PARTS: [&str; GPU_N] = ["upload", "compute", "pre_world", "world", "translucent", "effects", "ui", "rest"];
pub const GPU_N: usize = 8;

pub struct Bench {
    label: String,
    until: Instant,
    frames: Vec<f32>,
    cpu: [f64; 5],
    gpu: [f64; GPU_N],
    gpu_frames: u32,
    server: Vec<f32>,
    phases: [f64; 6],
    start: Instant,
    mods: crate::diag::ModWindow,
    /// Per frame sums: GPU draws (indirect records counted), draw commands, pipeline binds.
    calls: [u64; 3],
    /// Each probe's GPU ms summed (`Cmd::Probe`, `core:gpu_probes`), in the order first seen.
    probes: Vec<(&'static str, f64)>,
    /// chiacraft: `diag::TERRAIN_GPU_ALL` at the start, for the cubes the GPU made in the bench.
    gpu_cubes: u64,
    gpu_columns: u64,
}

impl Bench {
    pub fn new(label: &str, secs: f32) -> Bench {
        let mut mods = crate::diag::ModWindow::default();
        mods.take();
        Bench {
            mods,
            start: Instant::now(),
            label: label.to_string(),
            until: Instant::now() + Duration::from_secs_f32(secs),
            frames: Vec::new(),
            cpu: [0.0; 5],
            gpu: [0.0; GPU_N],
            gpu_frames: 0,
            server: Vec::new(),
            phases: [0.0; 6],
            calls: [0; 3],
            probes: Vec::new(),
            gpu_cubes: crate::diag::TERRAIN_GPU_ALL.load(std::sync::atomic::Ordering::Relaxed),
            gpu_columns: crate::diag::TERRAIN_GPU_COLUMNS_ALL.load(std::sync::atomic::Ordering::Relaxed),
        }
    }

    pub fn sample(
        &mut self,
        frame_ms: f32,
        cpu: &[f32; 5],
        gpu: &[f32],
        server_ms: f32,
        phases: [f32; 6],
        list: &weft_render::CommandList,
    ) {
        use weft_render::Cmd;
        for c in &list.cmds {
            let draws = match *c {
                Cmd::Draw { .. } | Cmd::DrawIndirectCount { .. } => 1,
                Cmd::DrawIndirect { count, .. } | Cmd::DrawIndexedIndirect { count, .. } => count as u64,
                Cmd::SetPipeline(_) => {
                    self.calls[2] += 1;
                    continue;
                }
                _ => continue,
            };
            self.calls[0] += draws;
            self.calls[1] += 1;
        }
        for (s, v) in self.phases.iter_mut().zip(phases) {
            *s += v as f64;
        }
        self.frames.push(frame_ms);
        for (s, v) in self.cpu.iter_mut().zip(cpu) {
            *s += *v as f64;
        }
        // The marks and probes in this frame's list, in order: a probe's time is its own and also
        // the part the next mark ends; the times are an earlier frame's, alike while nothing changes.
        let stamps: Vec<Option<&'static str>> = list
            .cmds
            .iter()
            .filter_map(|c| match *c {
                Cmd::Mark => Some(None),
                Cmd::Probe(n) => Some(Some(n)),
                _ => None,
            })
            .collect();
        let mut folded = [0f32; GPU_N];
        let has_probes = stamps.iter().any(|s| s.is_some());
        let gpu: &[f32] = if has_probes && gpu.len() == stamps.len() + 2 {
            folded[0] = gpu[0];
            let mut part = 1;
            for (s, &t) in stamps.iter().zip(&gpu[1..]) {
                folded[part.min(GPU_N - 1)] += t;
                match s {
                    Some(n) => match self.probes.iter_mut().find(|p| p.0 == *n) {
                        Some(p) => p.1 += t as f64,
                        None => self.probes.push((n, t as f64)),
                    },
                    None => part += 1,
                }
            }
            folded[GPU_N - 1] += gpu[gpu.len() - 1];
            &folded
        } else {
            gpu
        };
        if gpu.len() >= GPU_N {
            for (s, v) in self.gpu.iter_mut().zip(gpu) {
                *s += *v as f64;
            }
            self.gpu_frames += 1;
        }
        self.server.push(server_ms);
    }

    pub fn done(&self) -> bool {
        Instant::now() >= self.until
    }

    /// fps, average and p99 frame ms, average GPU and server ms.
    pub fn summary(&self) -> [f32; 5] {
        let n = self.frames.len().max(1) as f64;
        let mut sorted = self.frames.clone();
        sorted.sort_by(f32::total_cmp);
        let p99 = sorted
            .get(((sorted.len() as f64 - 1.0) * 0.99).round() as usize)
            .copied()
            .unwrap_or(0.0);
        let avg = self.frames.iter().map(|&f| f as f64).sum::<f64>() / n;
        let gpu = self.gpu.iter().sum::<f64>() / self.gpu_frames.max(1) as f64;
        let srv = self.server.iter().map(|&s| s as f64).sum::<f64>() / self.server.len().max(1) as f64;
        [(1000.0 / avg.max(1e-3)) as f32, avg as f32, p99, gpu as f32, srv as f32]
    }

    /// chiacraft (lod-ab fast flight, 11-29): the frames a player feels as hitches: the median,
    /// how many took over 33 ms (two refreshes at 60 Hz), the worst, and the frames counted.
    pub fn hitches(&self) -> String {
        let mut sorted = self.frames.clone();
        sorted.sort_by(f32::total_cmp);
        let p50 = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
        let over = self.frames.iter().filter(|&&f| f > 33.0).count();
        let worst = sorted.last().copied().unwrap_or(0.0);
        format!("HITCHES {} | p50 {p50:.2} ms, over 33 ms: {over} of {} frames, worst {worst:.1} ms", self.label, self.frames.len())
    }

    /// How evenly frames came: the share of frame times that took 1, 2, 3 and more of a 120 Hz
    /// display's refreshes (under 12.5, 12.5-20.8, 20.8-29.2 and over 29.2 ms). An average of
    /// 10.6 ms (Ronald's window, 11-04) was mostly 8.3 ms frames with a fifth at 16.7: the
    /// stutter the average hides.
    pub fn pacing(&self) -> String {
        let n = self.frames.len().max(1) as f32;
        let mut bins = [0u32; 4];
        for &f in &self.frames {
            bins[match f {
                f if f < 12.5 => 0,
                f if f < 20.8 => 1,
                f if f < 29.2 => 2,
                _ => 3,
            }] += 1;
        }
        let [a, b, c, d] = bins.map(|v| v as f32 * 100.0 / n);
        format!("PACING {} | refreshes per frame at 120 Hz: 1 {a:.1}%, 2 {b:.1}%, 3 {c:.1}%, 4+ {d:.1}%", self.label)
    }

    pub fn report(&mut self, extra: &str) -> String {
        let n = self.frames.len().max(1) as f64;
        let mut sorted = self.frames.clone();
        sorted.sort_by(f32::total_cmp);
        let pct = |p: f64| {
            sorted
                .get(((sorted.len() as f64 - 1.0) * p).round() as usize)
                .copied()
                .unwrap_or(0.0)
        };
        let avg = self.frames.iter().map(|&f| f as f64).sum::<f64>() / n;
        let cpu: Vec<String> = CPU_PARTS
            .iter()
            .zip(self.cpu)
            .map(|(k, v)| format!("{k} {:.2}", v / n))
            .collect();
        let g = self.gpu_frames.max(1) as f64;
        let gpu_total: f64 = self.gpu.iter().sum::<f64>() / g;
        let gpu: Vec<String> = GPU_PARTS
            .iter()
            .zip(self.gpu)
            .map(|(k, v)| format!("{k} {:.2}", v / g))
            .collect();
        let probes = if self.probes.is_empty() {
            String::new()
        } else {
            let p: Vec<String> = self
                .probes
                .iter()
                .map(|(k, v)| format!("{k} {:.2}", v / g))
                .collect();
            // chiacraft: with the cube dispatch's own probe, its GPU time per cube.
            let cubes = crate::diag::TERRAIN_GPU_ALL.load(std::sync::atomic::Ordering::Relaxed) - self.gpu_cubes;
            let per_cube = self
                .probes
                .iter()
                .find(|p| p.0 == "gen_cubes")
                .map_or(String::new(), |p| {
                    let columns = crate::diag::TERRAIN_GPU_COLUMNS_ALL.load(std::sync::atomic::Ordering::Relaxed) - self.gpu_columns;
                    format!(", {cubes} gpu cubes in {columns} columns, {:.2} us each", p.1 * 1000.0 / cubes.max(1) as f64)
                });
            format!(" | gpu probes ms: {}{per_cube}", p.join(", "))
        };
        let srv_avg = self.server.iter().map(|&s| s as f64).sum::<f64>() / self.server.len().max(1) as f64;
        let srv_max = self.server.iter().copied().fold(0.0f32, f32::max);
        let ticks = self.start.elapsed().as_secs_f64() * crate::world::TPS as f64;
        let mods: Vec<String> = self
            .mods
            .take()
            .0
            .into_iter()
            .map(|(id, ns, calls)| format!("{id} {:.2} ms/{:.0} calls", ns as f64 / 1e6 / ticks, calls as f64 / ticks))
            .collect();
        let phases: Vec<String> = crate::server::PHASES
            .iter()
            .zip(self.phases)
            .map(|(k, v)| format!("{k} {:.2}", v / self.server.len().max(1) as f64))
            .collect();
        // chiacraft (weft-speed, 11-29): frames over 33 ms, the hitches a player feels.
        let hitches = self.frames.iter().filter(|&&f| f > 33.0).count();
        format!(
            "BENCH {} | {} frames, {:.0} fps, frame avg {avg:.2} p50 {:.2} p99 {:.2} max {:.2} ms, {hitches} over 33 ms | cpu ms: {} | gpu {gpu_total:.2} ms: {} | per frame: {:.0} draws in {:.0} commands, {:.0} pipeline binds{probes} | server avg {srv_avg:.2} max {srv_max:.2} ms ({}) | mods per tick: {} | {extra}",
            self.label,
            self.frames.len(),
            1000.0 / avg.max(1e-3),
            pct(0.5),
            pct(0.99),
            pct(1.0),
            cpu.join(", "),
            gpu.join(", "),
            self.calls[0] as f64 / n,
            self.calls[1] as f64 / n,
            self.calls[2] as f64 / n,
            phases.join(", "),
            mods.join(", "),
        )
    }
}
