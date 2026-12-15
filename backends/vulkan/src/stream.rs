//! chiacraft: streamed capture (video, `Backend::stream_frame`). A small ring of readback buffers
//! the presented image is copied into at the end of a frame's commands. Nothing waits: a finished
//! copy is handed out as a `FrameGrab` reading the mapped buffer itself, and the buffer comes back
//! to the ring when the writer drops it. With no free buffer the frame is skipped and counted.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ash::vk;
use gpu_allocator::MemoryLocation;
use gpu_allocator::vulkan::Allocation;
use weft_render::FrameGrab;

use crate::{FRAMES, VulkanBackend, raw_buffer};

enum State {
    Free,
    /// Copied in end_frame number `n`, in frame slot `slot`, for `stream_frame(tag)`.
    Pending {
        n: u64,
        slot: usize,
        tag: u64,
    },
    /// Handed out; free again once the flag is set.
    Out(Arc<AtomicBool>),
}

struct Slot {
    buf: vk::Buffer,
    alloc: Allocation,
    w: u32,
    h: u32,
    bgra: bool,
    state: State,
}

#[derive(Default)]
pub(crate) struct Stream {
    slots: Vec<Slot>,
    /// How many buffers the ring may have (`set_stream`); 0: off.
    target: u32,
    /// `stream_frame(tag)` was asked for the next end_frame.
    want: Option<u64>,
    skipped: u64,
    /// end_frames that submitted, counted.
    frames: u64,
}

impl VulkanBackend {
    /// Free again what writers let go of; drop free buffers the ring no longer wants.
    fn stream_reclaim(&mut self) {
        let s = &mut self.stream;
        for slot in &mut s.slots {
            if let State::Out(flag) = &slot.state
                && flag.load(Ordering::Acquire)
            {
                slot.state = State::Free;
            }
        }
        while s.slots.len() > s.target as usize {
            let Some(i) = s.slots.iter().position(|x| matches!(x.state, State::Free)) else { break };
            let slot = s.slots.swap_remove(i);
            unsafe { self.device.destroy_buffer(slot.buf, None) };
            self.allocator.free(slot.alloc).ok();
        }
    }

    /// A free buffer of the ring sized `w` x `h`, made if there is room; none if all are busy.
    fn stream_take(&mut self, w: u32, h: u32, bgra: bool) -> Option<usize> {
        self.stream_reclaim();
        let free = self
            .stream
            .slots
            .iter()
            .position(|x| matches!(x.state, State::Free));
        if let Some(i) = free {
            let slot = &self.stream.slots[i];
            if (slot.w, slot.h) == (w, h) {
                self.stream.slots[i].bgra = bgra;
                return Some(i);
            }
            // Another size (the window changed): made again.
            let slot = self.stream.slots.swap_remove(i);
            unsafe { self.device.destroy_buffer(slot.buf, None) };
            self.allocator.free(slot.alloc).ok();
        }
        if self.stream.slots.len() >= self.stream.target as usize {
            return None;
        }
        self.stream_alloc(w, h, bgra)
    }

    fn stream_alloc(&mut self, w: u32, h: u32, bgra: bool) -> Option<usize> {
        let (buf, alloc) = raw_buffer(
            &self.device,
            &mut self.allocator,
            self.spill,
            w as u64 * h as u64 * 4,
            vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuToCpu,
            "stream capture",
        );
        if alloc.mapped_ptr().is_none() {
            log::warn!("stream capture: readback memory can't be mapped here");
            unsafe { self.device.destroy_buffer(buf, None) };
            self.allocator.free(alloc).ok();
            return None;
        }
        self.stream
            .slots
            .push(Slot { buf, alloc, w, h, bgra, state: State::Free });
        Some(self.stream.slots.len() - 1)
    }

    /// Whether `stream_frame` asked for this end_frame (the image goes to TRANSFER_SRC_OPTIMAL).
    pub(crate) fn stream_wanted(&self) -> bool {
        self.stream.want.is_some()
    }

    /// In end_frame, with the swapchain image in TRANSFER_SRC_OPTIMAL: copies it into a free
    /// buffer of the ring, or counts the frame skipped.
    pub(crate) unsafe fn stream_record(&mut self, cmd: vk::CommandBuffer, image: vk::Image, extent: vk::Extent2D, format: vk::Format) {
        let Some(tag) = self.stream.want.take() else { return };
        let bgra = matches!(format, vk::Format::B8G8R8A8_SRGB | vk::Format::B8G8R8A8_UNORM);
        let Some(i) = self.stream_take(extent.width, extent.height, bgra) else {
            self.stream.skipped += 1;
            return;
        };
        let region = [vk::BufferImageCopy::default()
            .image_subresource(vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            })
            .image_extent(vk::Extent3D { width: extent.width, height: extent.height, depth: 1 })];
        unsafe {
            self.device
                .cmd_copy_image_to_buffer(cmd, image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, self.stream.slots[i].buf, &region)
        };
        self.stream.slots[i].state = State::Pending { n: self.stream.frames, slot: self.slot, tag };
    }

    /// After a submitted end_frame.
    pub(crate) fn stream_submitted(&mut self) {
        self.stream.frames += 1;
    }

    pub(crate) fn stream_set(&mut self, slots: u32) -> bool {
        if slots == 0 && self.stream.target != 0 {
            // Stopping: what is still being copied finishes first.
            unsafe { self.device.device_wait_idle().ok() };
            for slot in &mut self.stream.slots {
                if matches!(slot.state, State::Pending { .. }) {
                    slot.state = State::Free;
                }
            }
        }
        self.stream.target = slots;
        self.stream.want = None;
        self.stream_reclaim();
        // Allocate before the capture clock starts. A new mapped 4K buffer
        // during command recording can stall a moving shot. Limit eager memory
        // even when the caller explicitly requests a larger ring.
        if slots > 0 && let Some(sc) = &self.swapchain {
            let vk::Extent2D { width, height } = sc.extent;
            let bytes = u64::from(width) * u64::from(height) * 4;
            if bytes > 0 {
                let warm = u64::from(slots.min(6)).min((192 << 20) / bytes);
                while (self.stream.slots.len() as u64) < warm {
                    // stream_take sets the channel order when assigning the slot.
                    if self.stream_alloc(width, height, false).is_none() {
                        break;
                    }
                }
            }
        }
        true
    }

    pub(crate) fn stream_ask(&mut self, tag: u64) {
        if self.stream.target > 0 {
            self.stream.want = Some(tag);
        }
    }

    pub(crate) fn stream_is_ready(&mut self) -> bool {
        self.stream_reclaim();
        self.stream
            .slots
            .iter()
            .any(|x| matches!(x.state, State::Free))
            || self.stream.slots.len() < self.stream.target as usize
    }

    pub(crate) fn stream_poll(&mut self) -> Option<FrameGrab> {
        let frames = self.stream.frames;
        let (i, n, slot, tag) = self
            .stream
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, x)| match x.state {
                State::Pending { n, slot, tag } => Some((i, n, slot, tag)),
                _ => None,
            })
            .min_by_key(|x| x.1)?;
        // Past FRAMES more submits its frame slot was waited on; before, the slot's fence is still
        // that frame's.
        let done = frames - n > FRAMES as u64 || unsafe { self.device.get_fence_status(self.frames[slot].fence) }.unwrap_or(false);
        if !done {
            return None;
        }
        let x = &mut self.stream.slots[i];
        let flag = Arc::new(AtomicBool::new(false));
        x.state = State::Out(flag.clone());
        let ptr = x.alloc.mapped_ptr()?.as_ptr() as *const u8;
        let len = x.w as usize * x.h as usize * 4;
        Some(unsafe { FrameGrab::mapped(x.w, x.h, x.w * 4, x.bgra, tag, ptr, len, flag) })
    }

    pub(crate) fn stream_skips(&self) -> u64 {
        self.stream.skipped
    }

    /// At the device's end (after it went idle): frees the ring. A buffer a writer still reads
    /// after a short grace is left alone (its memory goes with the process).
    pub(crate) fn stream_drop(&mut self) {
        let grace = std::time::Instant::now() + std::time::Duration::from_secs(2);
        for slot in std::mem::take(&mut self.stream.slots) {
            if let State::Out(flag) = &slot.state {
                while !flag.load(Ordering::Acquire) && std::time::Instant::now() < grace {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                if !flag.load(Ordering::Acquire) {
                    log::warn!("stream capture: a frame still being written at exit; its buffer is left");
                    std::mem::forget(slot);
                    continue;
                }
            }
            unsafe { self.device.destroy_buffer(slot.buf, None) };
            self.allocator.free(slot.alloc).ok();
        }
    }
}
