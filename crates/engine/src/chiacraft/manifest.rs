//! chiacraft: the run manifest, `<run dir>/run.json`, written by every scripted or test run a few
//! frames in: what ran, from the game itself, so a run's proof cannot name another build. It holds
//! the exe's sha256 and the git commit it was built from (`crates/app/build.rs`), the shader pack in
//! use and a hash of its files, the whole command line, every setting's value (and which ones a
//! launch option held for the run), the GPU and its driver, and the mods loaded. Hand-written
//! `proof.txt` files were written after a rebuild and named the wrong exe (11-29).
//!
//! The hashing goes on a thread (the exe is a few hundred MB); a log line `run manifest: ...` says
//! where it went and the two hashes once it is written.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

static BUILD: OnceLock<(&'static str, &'static str)> = OnceLock::new();

/// The commit the exe was built from and whether the tree had changes then (`crates/app/build.rs`
/// bakes them); the game's `main` passes them before the engine starts.
pub fn set_build(git_head: &'static str, git_dirty: &'static str) {
    let _ = BUILD.set((git_head, git_dirty));
}

/// The GPU as the renderer found it.
pub struct Gpu {
    pub renderer: String,
    pub device: String,
    pub driver_version: u32,
}

/// Gathers what the main thread knows now and writes `run.json` from a thread.
pub fn write(run_dir: &Path, gpu: Gpu) {
    let args: Vec<String> = std::env::args().collect();
    let settings = crate::config::snapshot();
    let pack = crate::settings::shader_pack();
    let pack_dir = pack
        .as_ref()
        .map(|p| crate::packs::shader_dir(run_dir).join(p));
    let pack_in_use = crate::packs::in_use();
    let mods: Vec<(String, String, PathBuf)> = crate::content::content()
        .mods
        .iter()
        .map(|m| (m.id.clone(), m.version.clone(), m.source.clone()))
        .collect();
    let (git_head, git_dirty) = BUILD.get().copied().unwrap_or(("unknown", "unknown"));
    let out = run_dir.join("run.json");
    let launched = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let _ = std::thread::Builder::new()
        .name("run-manifest".into())
        .spawn(move || {
            let exe = std::env::current_exe().ok();
            let exe_sha = exe.as_deref().map_or_else(|| "unknown".to_string(), file_sha);
            let pack_sha = pack_dir.as_deref().map(tree_sha);
            let json = serde_json::json!({
                "written_by": "weft (chiacraft::manifest)",
                "unix_time": launched,
                "exe": exe.as_ref().map(|p| p.display().to_string()),
                "exe_sha256": exe_sha,
                "git_head": git_head,
                "git_dirty_at_build": git_dirty,
                "args": args,
                "run_dir": run_dir_text(&out),
                "gpu": {
                    "renderer": gpu.renderer,
                    "device": gpu.device,
                    "driver_version": gpu.driver_version,
                    "driver_version_text": driver_text(&gpu.device, gpu.driver_version),
                },
                "shader_pack": pack,
                "shader_pack_in_use_at_write": pack_in_use,
                "shader_pack_dir": pack_dir.as_ref().map(|p| p.display().to_string()),
                "shader_pack_tree_sha256": pack_sha,
                "pinned_for_run": settings.iter().filter(|s| s.2).map(|s| (s.0.clone(), serde_json::Value::String(s.1.clone()))).collect::<serde_json::Map<_, _>>(),
                "settings": settings.iter().map(|s| (s.0.clone(), serde_json::Value::String(s.1.clone()))).collect::<serde_json::Map<_, _>>(),
                "mods": mods.iter().map(|(id, v, src)| serde_json::json!({
                    "id": id,
                    "version": v,
                    "source": src.display().to_string(),
                    "sha256": src.is_file().then(|| file_sha(src)),
                })).collect::<Vec<_>>(),
            });
            let text = serde_json::to_string_pretty(&json).unwrap_or_default();
            match std::fs::write(&out, text + "\n") {
                Ok(()) => log::info!(
                    "run manifest: {} (exe sha256 {}, git {git_head}{}, pack {} tree {})",
                    out.display(),
                    exe_sha,
                    if git_dirty == "dirty" { " dirty" } else { "" },
                    json["shader_pack"].as_str().unwrap_or("none"),
                    json["shader_pack_tree_sha256"].as_str().unwrap_or("-"),
                ),
                Err(e) => log::warn!("run manifest: {}: {e}", out.display()),
            }
        });
}

fn run_dir_text(out: &Path) -> String {
    out.parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

/// A file's sha256 in hex, `unreadable: ...` if it can't be read.
fn file_sha(path: &Path) -> String {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return format!("unreadable: {}", path.display());
    };
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => h.update(&buf[..n]),
            Err(e) => return format!("unreadable: {e}"),
        }
    }
    hex(&h.finalize())
}

/// One sha256 over a folder: each file's path below it and its bytes, in path order.
fn tree_sha(dir: &Path) -> String {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                files.push(p);
            }
        }
    }
    files.sort();
    let mut h = Sha256::new();
    for f in &files {
        let rel = f
            .strip_prefix(dir)
            .unwrap_or(f)
            .to_string_lossy()
            .replace('\\', "/");
        h.update(rel.as_bytes());
        h.update([0]);
        h.update(std::fs::read(f).unwrap_or_default());
        h.update([0]);
    }
    format!("{} ({} files)", hex(&h.finalize()), files.len())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The driver version as its maker writes it: NVIDIA packs 10.8.8.6 bits, the others Vulkan's.
fn driver_text(device: &str, v: u32) -> String {
    if v == 0 {
        return String::new();
    }
    if device.to_lowercase().contains("nvidia") || device.contains("GeForce") || device.contains("RTX") {
        format!("{}.{}.{}.{}", v >> 22, (v >> 14) & 0xff, (v >> 6) & 0xff, v & 0x3f)
    } else {
        format!("{}.{}.{}", v >> 22, (v >> 12) & 0x3ff, v & 0xfff)
    }
}
