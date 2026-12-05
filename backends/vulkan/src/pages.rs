//! chiacraft (no-bindless-phones, 12-04): textures in pages, for GPUs without descriptor indexing
//! (`nobindless.rs` has the shader side). Set 0 holds a fixed array of 2D array views, one a page:
//! textures of one size, mip count and format share pages, a layer each; a render target, depth
//! or storage image is a page of its own (its image seen as a one-layer array). A texture's index
//! is `page << LAYER_BITS | layer`. Every slot of the array must be a valid view (no partially
//! bound sets): unused ones show a 1x1 blank. Without update-after-bind a set may not change while
//! a frame that bound it is still on the GPU, so there is one set per frame slot, each brought up
//! to date just before its frame is recorded.

use std::collections::HashMap;

use ash::vk;
use gpu_allocator::vulkan::Allocation;

use crate::nobindless::{BLOCK_LAYERS, BLOCK_SLOT, LAYER_BITS, LAYERS, Paged};

/// What a page holds, which decides its slot (`Pages::take_slot`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlotKind {
    World,
    Gui,
    Own,
}

/// A shared page: the image and its 2D array view, its layers' use.
pub struct Page {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub alloc: Allocation,
    pub free: Vec<u32>,
}

/// Textures that may share a page: width, height, mips, format.
pub type Key = (u32, u32, u32, vk::Format);

pub struct Pages {
    pub paged: Paged,
    pub max_layers: u32,
    pub layout: vk::DescriptorSetLayout,
    pub pool: vk::DescriptorPool,
    pub sets: Vec<vk::DescriptorSet>,
    /// Writes each set still needs: (slot, view).
    pub pending: Vec<Vec<(u32, vk::ImageView)>>,
    /// Slot per page; shared pages are in `shared`, a page of its own has none here.
    pub shared: HashMap<u32, Page>,
    /// Shared pages of each key, in the order made.
    pub by_key: HashMap<Key, Vec<u32>>,
    pub free_slots: Vec<u32>,
    pub blank: vk::ImageView,
    /// The blank's slot: what a texture that found no slot shows.
    pub blank_slot: u32,
    /// Whether running out of slots was logged.
    pub full_logged: bool,
    /// The block page (`Paged::blocks`, binding 1), made with the first block texture, and the
    /// size, mips and format it holds; its writes go through `show` as slot `BLOCK_SLOT`.
    pub blocks: Option<Page>,
    pub block_key: Option<Key>,
    /// The device's most layers an image may have (`max_layers` is a shared page's).
    pub device_layers: u32,
}

impl Pages {
    /// The set layout, pool and one set per frame slot; their contents come with `fill`.
    pub unsafe fn new(device: &ash::Device, paged: Paged, max_layers: u32, frames: usize) -> Result<Pages, vk::Result> {
        let mut bindings = vec![
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(paged.pages)
                .stage_flags(vk::ShaderStageFlags::ALL),
        ];
        if paged.blocks {
            bindings.push(
                vk::DescriptorSetLayoutBinding::default()
                    .binding(1)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::ALL),
            );
        }
        let per_set = paged.pages + u32::from(paged.blocks);
        unsafe {
            let layout = device.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None)?;
            let sizes = [vk::DescriptorPoolSize { ty: vk::DescriptorType::SAMPLED_IMAGE, descriptor_count: per_set * frames as u32 }];
            let pool = device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .pool_sizes(&sizes)
                    .max_sets(frames as u32),
                None,
            )?;
            let layouts = vec![layout; frames];
            let sets = device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&layouts),
            )?;
            Ok(Pages {
                paged,
                max_layers: max_layers.clamp(1, LAYERS),
                layout,
                pool,
                sets,
                pending: vec![Vec::new(); frames],
                shared: HashMap::new(),
                by_key: HashMap::new(),
                free_slots: (0..paged.pages).collect(),
                blank: vk::ImageView::null(),
                blank_slot: 0,
                full_logged: false,
                blocks: None,
                block_key: None,
                device_layers: max_layers.max(1),
            })
        }
    }

    /// Every slot of every set shows `blank`, now (before any frame used them); writes already
    /// pending still come after.
    pub unsafe fn fill(&mut self, device: &ash::Device, blank: vk::ImageView) {
        self.blank = blank;
        let info: Vec<_> = (0..self.paged.pages)
            .map(|_| {
                vk::DescriptorImageInfo::default()
                    .image_view(blank)
                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            })
            .collect();
        let writes: Vec<_> = self
            .sets
            .iter()
            .map(|&s| {
                vk::WriteDescriptorSet::default()
                    .dst_set(s)
                    .dst_binding(0)
                    .dst_array_element(0)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .image_info(&info)
            })
            .collect();
        let one = [info[0]];
        let block_writes: Vec<_> = self
            .sets
            .iter()
            .filter(|_| self.paged.blocks)
            .map(|&s| {
                vk::WriteDescriptorSet::default()
                    .dst_set(s)
                    .dst_binding(1)
                    .dst_array_element(0)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .image_info(&one)
            })
            .collect();
        // Pages made before (the swapchain's depth) keep their writes, still pending.
        unsafe { device.update_descriptor_sets(&[writes, block_writes].concat(), &[]) };
    }

    /// A free slot, or None (logged once) when all are taken. Shaders switch over slots
    /// `0..switched` (`Paged::switched`) for reads whose page varies, and read the others at a
    /// varying index, which is slow on some GPUs (Mali): so a world page (mipmapped: blocks,
    /// items, distant trees) takes the lowest free slot, a GUI page (no mips) the lowest past the
    /// switch while there is one, and a page of its own (render targets, read by uniform
    /// indices) the highest.
    pub fn take_slot(&mut self, label: &str, kind: SlotKind) -> Option<u32> {
        let switched = self.paged.switched;
        let lowest = |from: u32| {
            self.free_slots
                .iter()
                .enumerate()
                .filter(|(_, s)| **s >= from)
                .min_by_key(|(_, s)| **s)
                .map(|(i, _)| i)
        };
        let at = match kind {
            SlotKind::World => lowest(0),
            SlotKind::Gui => lowest(switched).or_else(|| lowest(0)),
            SlotKind::Own => self
                .free_slots
                .iter()
                .enumerate()
                .max_by_key(|(_, s)| **s)
                .map(|(i, _)| i),
        };
        let s = at.map(|i| self.free_slots.swap_remove(i));
        if let Some(s) = s
            && kind == SlotKind::World
            && s == switched
        {
            log::warn!("texture pages: world pages past the first {switched} slots ({label}): read without the switch");
        }
        // How many the game uses, now and then (to size the table on GPUs that pay per slot).
        let used = self.paged.pages as usize - self.free_slots.len();
        if s.is_some() && used.is_multiple_of(8) {
            log::info!("texture pages: {used} of {} slots in use ({label})", self.paged.pages);
        }
        if s.is_none() && !self.full_logged {
            self.full_logged = true;
            log::error!("texture pages: all {} slots taken, {label} and later ones are drawn blank", self.paged.pages);
        }
        s
    }

    /// `slot` shows `view` in every set, from each one's next frame.
    pub fn show(&mut self, slot: u32, view: vk::ImageView) {
        for p in &mut self.pending {
            p.push((slot, view));
        }
    }

    /// Brings set `frame` up to date; it must not be in use by the GPU.
    pub unsafe fn flush(&mut self, device: &ash::Device, frame: usize) -> vk::DescriptorSet {
        let set = self.sets[frame];
        let pending = std::mem::take(&mut self.pending[frame]);
        if !pending.is_empty() {
            let infos: Vec<[vk::DescriptorImageInfo; 1]> = pending
                .iter()
                .map(|&(_, v)| {
                    [vk::DescriptorImageInfo::default()
                        .image_view(v)
                        .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)]
                })
                .collect();
            let writes: Vec<_> = pending
                .iter()
                .zip(&infos)
                .map(|(&(slot, _), info)| {
                    let (binding, element) = if slot == BLOCK_SLOT { (1, 0) } else { (0, slot) };
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(binding)
                        .dst_array_element(element)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .image_info(info)
                })
                .collect();
            unsafe { device.update_descriptor_sets(&writes, &[]) };
        }
        set
    }

    /// Layers a new page of `key` gets: about 2 MB for a key's first page, twice that for each
    /// next (to 16 MB), at least one, at most `max_layers`.
    pub fn layers_for(&self, key: Key, bytes_per_texel: u32) -> u32 {
        let (w, h, mips, _) = key;
        let mut bytes = 0u64;
        for m in 0..mips {
            bytes += ((w >> m).max(1) * (h >> m).max(1) * bytes_per_texel) as u64;
        }
        let n = self.by_key.get(&key).map_or(0, |v| v.len()) as u32;
        let budget = (2u64 << 20) << n.min(3);
        ((budget / bytes.max(1)) as u32).clamp(1, self.max_layers)
    }

    /// A free layer in one of `key`'s pages: (slot, layer).
    pub fn free_layer(&mut self, key: Key) -> Option<(u32, u32)> {
        for &slot in self.by_key.get(&key)? {
            let page = self.shared.get_mut(&slot).unwrap();
            if let Some(l) = page.free.pop() {
                return Some((slot, l));
            }
        }
        None
    }

    /// Layers the block page gets: as many as the handles and the device allow.
    pub fn block_layers(&self) -> u32 {
        BLOCK_LAYERS.min(self.device_layers)
    }

    /// Whether a texture goes in the block page: a block texture (by its label), mipmapped,
    /// square, of the page's key (the first such texture's), while the page has room.
    pub fn wants_block(&self, label: &str, key: Key) -> bool {
        let (w, h, mips, _) = key;
        self.paged.blocks
            && label.contains("block/")
            && mips > 1
            && w == h
            && self.block_key.is_none_or(|k| k == key)
            && self.blocks.as_ref().is_none_or(|p| !p.free.is_empty())
    }

    /// A handle's slot, the block page's (`BLOCK_SLOT`) for its layers.
    pub fn slot_of(index: u32) -> u32 {
        (index >> LAYER_BITS).min(BLOCK_SLOT)
    }

    pub fn index(slot: u32, layer: u32) -> u32 {
        slot << LAYER_BITS | layer
    }
}
