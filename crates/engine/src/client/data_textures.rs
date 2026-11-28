//! chiacraft: mods' data textures for the shader packs (`Host::reg_data_texture`, `Scene::pack_data`).
//! A mod registers a slot (0 to 3), a size and a callback that fills single-byte texels; the client
//! runs the callback on a thread of its own the first time the mod's config for it is not 0 (an
//! empty config name: at once), uploads the result as an R8 texture, and gives the pack its bindless
//! index + 1 in that slot. Nothing is built or held while the config stays 0. For tables a shader
//! can't work out per pixel (RTX Remix's 32 cloud volumes for `base:look_remix_clouds`), made from
//! code at load instead of shipped as files.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Instant;

use weft_render::*;

use crate::content::content;

/// Slots in `Scene::pack_data`.
pub const SLOTS: usize = 4;

enum State {
    /// Not asked for yet.
    Idle,
    /// Its callback is running: the texels (none if it failed), and when it started.
    Building(Receiver<Option<Vec<u8>>>, Instant),
    Ready(TextureId, u32),
    Failed,
}

#[derive(Default)]
pub struct DataTextures {
    /// By `content().game.data_textures` index.
    states: Vec<State>,
    /// What the scene gets (`Scene::pack_data`): each slot's bindless index + 1, 0 none.
    pub scene: [f32; 4],
}

impl DataTextures {
    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        for s in &mut self.states {
            if let State::Ready(t, _) = std::mem::replace(s, State::Idle) {
                gpu.destroy_texture(t);
            }
        }
        self.scene = [0.0; 4];
    }

    /// Starts the builds newly asked for, uploads those finished, and fills `scene`.
    pub fn frame(&mut self, gpu: &mut dyn Backend) {
        let defs = &content().game.data_textures;
        if defs.is_empty() {
            return;
        }
        self.states.resize_with(defs.len(), || State::Idle);
        self.scene = [0.0; 4];
        for (i, d) in defs.iter().enumerate() {
            let state = &mut self.states[i];
            if matches!(state, State::Idle) {
                let wanted = d.config.is_empty() || crate::config::by_name(&d.config).is_some_and(|id| crate::config::get(id) != 0.0);
                if !wanted {
                    continue;
                }
                if d.slot as usize >= SLOTS || d.width == 0 || d.height == 0 {
                    log::warn!("data texture {i}: slot {} or size {}x{} not usable", d.slot, d.width, d.height);
                    *state = State::Failed;
                    continue;
                }
                let (tx, rx) = channel();
                let (owner, cb, w, h) = (d.owner, d.cb, d.width, d.height);
                std::thread::spawn(move || {
                    let mut bytes = vec![0u8; w as usize * h as usize];
                    let mut args = weft_abi::DataTextureArgs { bytes: bytes.as_mut_ptr(), width: w, height: h };
                    let ok = crate::host::invoke(owner, cb, &mut args);
                    let _ = tx.send(ok.then_some(bytes));
                });
                *state = State::Building(rx, Instant::now());
            }
            let done = match state {
                State::Building(rx, start) => match rx.try_recv() {
                    Ok(bytes) => Some((bytes, start.elapsed())),
                    Err(TryRecvError::Disconnected) => Some((None, start.elapsed())),
                    Err(TryRecvError::Empty) => None,
                },
                _ => None,
            };
            match done {
                Some((Some(bytes), took)) => {
                    let t = gpu.create_texture(
                        &TextureDesc { width: d.width, height: d.height, mips: 1, format: Format::R8Unorm, render_target: false },
                        "pack data",
                    );
                    gpu.write_texture(t, 0, &bytes);
                    let index = gpu.texture_index(t);
                    log::info!(
                        "data texture slot {} ({}): {}x{} R8, {:.2} MB, built in {} ms",
                        d.slot,
                        if d.config.is_empty() { "always" } else { &d.config },
                        d.width,
                        d.height,
                        bytes.len() as f64 / 1.0e6,
                        took.as_millis()
                    );
                    *state = State::Ready(t, index);
                }
                Some((None, _)) => {
                    log::warn!("data texture slot {}: its callback failed", d.slot);
                    *state = State::Failed;
                }
                None => {}
            }
            if let State::Ready(_, index) = state {
                self.scene[d.slot as usize] = *index as f32 + 1.0;
            }
        }
    }
}
