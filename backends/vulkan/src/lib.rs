//! Vulkan 1.1 backend with descriptor indexing, which phones have too: render passes, bindless
//! sampled images, a descriptor set for each draw's buffers. Draws many at once and with a count
//! a shader wrote where the GPU can, one by one and compacted where it can't.

use std::collections::HashMap;
use std::ffi::{CString, c_char, c_void};
use std::mem::ManuallyDrop;

use ash::{ext, khr, vk};
use gpu_allocator::MemoryLocation;
use gpu_allocator::vulkan::{Allocation, AllocationCreateDesc, AllocationScheme, Allocator, AllocatorCreateDesc};
use weft_render::*;

mod bc1;
// chiacraft: compiles kept within the machine's memory (shader-compile, 11-29).
mod compile_gate;
mod host_alloc;
#[cfg(feature = "ngx")]
mod ngx;
mod rt;
mod stream;
#[cfg(feature = "streamline")]
mod streamline;
mod upscale;
// chiacraft (no-bindless-phones): textures in pages and rewritten shaders where descriptor indexing is missing.
pub mod nobindless;
mod pages;
#[doc(hidden)]
pub mod prerotate;

const FRAMES: usize = 2;
/// Set 0 has the textures, 1 each draw's buffers, this one the samplers.
const SAMPLER_SET: u32 = 2;
/// Start, uploads, frame marks, optional detailed probes and end. Leave
/// space for the translucent breakdown even with the sky and bloom probes.
const MAX_MARKS: u32 = 80;
const DEPTH_FORMAT: vk::Format = vk::Format::D32_SFLOAT;
/// chiacraft (no-bindless-phones): the low slots a varying page read switches over on Arm.
const ARM_SWITCHED: u32 = 32;

struct Buffer {
    raw: vk::Buffer,
    alloc: Allocation,
    size: u64,
}

struct Texture {
    image: vk::Image,
    view: vk::ImageView,
    alloc: Allocation,
    desc: TextureDesc,
    layout: vk::ImageLayout,
    /// Index into the matching bindless array (depth too: screen effects read it).
    index: u32,
    /// What it was made for (an upscaler is told: `upscale`).
    usage: vk::ImageUsageFlags,
    /// chiacraft (no-bindless-phones): its layer of `image`, which is a shared page's when
    /// `shared` (its `view` then that layer's alone, its `alloc` the page's, held there); a page of
    /// its own has `array_view`, the view its page slot shows (null otherwise).
    layer: u32,
    shared: bool,
    array_view: vk::ImageView,
}

struct Pipeline {
    raw: vk::Pipeline,
    layout: vk::PipelineLayout,
    set_layout: vk::DescriptorSetLayout,
    bind_point: vk::PipelineBindPoint,
    buffers: Vec<(u32, vk::DescriptorType)>,
}

enum Deferred {
    Buffer(vk::Buffer, Allocation),
    Texture(vk::Image, vk::ImageView, Allocation, u32),
    /// chiacraft (no-bindless-phones): a texture's layer view, and the page slot and layer it frees.
    Layer(vk::ImageView, u32, u32),
    /// A page of its own: image, view, array view, memory, slot.
    OwnPage(vk::Image, vk::ImageView, vk::ImageView, Allocation, u32),
    Pipeline(vk::Pipeline, vk::PipelineLayout, vk::DescriptorSetLayout),
    Accel(vk::AccelerationStructureKHR, vk::Buffer, Allocation),
}

/// Upload memory of one frame slot: a list of chunks filled in order. When a chunk is full the
/// next one is used (made if needed) instead of growing and copying: reading back mapped upload
/// memory is very slow (write-combined), a 100 MB copy took half a second.
struct Staging {
    chunks: Vec<(vk::Buffer, Allocation, u64)>,
    current: usize,
    used: u64,
}

struct Frame {
    pool: vk::CommandPool,
    cmd: vk::CommandBuffer,
    acquired: vk::Semaphore,
    fence: vk::Fence,
    staging: Staging,
    deferred: Vec<Deferred>,
    /// Sets for the buffers of draws, all freed at once when the slot comes round; a new pool
    /// when the last is full.
    set_pools: Vec<vk::DescriptorPool>,
    set_pool: usize,
    framebuffers: Vec<vk::Framebuffer>,
    /// Compacted draw records, where draws with a count don't work: (buffer, size).
    compacted: Option<(BufferId, u64)>,
    waited: bool,
    /// Timestamps written by the frame now in flight in this slot.
    marks: u32,
    markers: GpuMarkers,
}

/// What makes render passes differ: the color formats (the color, then the motion image and the
/// extra images, `Cmd::BeginPass::motion` and `Cmd::PassExtras`) and how each attachment starts.
type PassKey = (Vec<(vk::Format, vk::AttachmentLoadOp)>, Option<vk::AttachmentLoadOp>);

/// Where a write kept on the CPU before the slot was ready goes (`VulkanBackend::early`).
enum Early {
    Buffer { dst: u32, offset: u64 },
    Texture { dst: u32, mip: u32 },
}

/// Small buffer writes share a reusable CPU scratch buffer until the
/// frame fence signals. Large writes and texture payloads stay independent.
enum EarlyData {
    Shared(std::ops::Range<usize>),
    Owned(Vec<u8>),
}

enum Upload {
    Buffer {
        src: (u32, u64),
        dst: u32,
        offset: u64,
        size: u64,
    },
    Texture {
        src: (u32, u64),
        dst: u32,
        mip: u32,
    },
    InitTexture(u32),
    /// chiacraft (no-bindless-phones): a new page's layers (and mips) made readable.
    InitPage {
        image: vk::Image,
        layers: u32,
        mips: u32,
    },
}

struct Swapchain {
    raw: vk::SwapchainKHR,
    images: Vec<vk::Image>,
    views: Vec<vk::ImageView>,
    rendered: Vec<vk::Semaphore>,
    layouts: Vec<vk::ImageLayout>,
    format: vk::Format,
    extent: vk::Extent2D,
    mode: vk::PresentModeKHR,
    transform: vk::SurfaceTransformFlagsKHR,
    /// chiacraft (a22-fixes): quarter turns the game draws turned by (`prerotate`), 0 upright.
    quarter: u32,
}

/// chiacraft (a22-fixes): what a pipeline drawn into the swapchain needs to make its turned copy
/// (`prerotate`), kept only while pre-rotation may turn it (`core:pre_rotate`).
struct SurfaceSrc {
    shader: std::sync::Arc<SrcShader>,
    label: String,
    vertex: String,
    fragment: Option<String>,
    color: Option<Format>,
    depth: Option<weft_render::DepthState>,
    blend: weft_render::Blend,
    cull_back: bool,
    topology: weft_render::Topology,
    motion: bool,
    extra: Vec<Format>,
}

/// A shader's module, kept once for its turned copies.
struct SrcShader {
    module: naga::Module,
    hash: u64,
    push_constant_size: u32,
    buffers: Vec<(u32, weft_render::BufferKind)>,
}

pub struct VulkanBackend {
    _entry: ash::Entry,
    instance: ash::Instance,
    debug: Option<(ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>,
    surface_fn: khr::surface::Instance,
    surface: vk::SurfaceKHR,
    pdev: vk::PhysicalDevice,
    device: ash::Device,
    queue: vk::Queue,
    swapchain_fn: khr::swapchain::Device,
    /// Draws with a count a shader wrote; without them, `compaction` zeroes the records past it.
    mesh_fn: Option<ext::mesh_shader::Device>,
    draw_count_fn: Option<khr::draw_indirect_count::Device>,
    compaction: Option<PipelineId>,
    /// Several indirect draws in one call.
    bc1_albedo: bool,
    multi_draw: bool,
    passes: HashMap<PassKey, vk::RenderPass>,
    /// Compiled pipelines, kept in `cache_file` between runs; `cache_dirty` once one was added.
    pipeline_cache: vk::PipelineCache,
    cache_file: Option<std::path::PathBuf>,
    /// The cache started from nothing: its size is written as `clean_size` with each save.
    cache_fresh: bool,
    /// chiacraft: a warm's thread caches start from the kept one's data (not on MoltenVK, where
    /// that recompiles every library in it: see `cache_file`).
    seed_warms: bool,
    /// chiacraft: `Backend::take_make_stats`.
    make_stats: (u32, f32, f32),
    /// chiacraft: SPIR-V written for (the shader's content hash, stage, entry point), kept so a
    /// reload or a warm doesn't write a big pack shader again per pipeline (73 pipelines' modules
    /// took 277 ms of an M3 Max's pack swap). Emptied past `SPIRV_KEEP` bytes.
    spirv_kept: std::sync::Arc<std::sync::Mutex<(SpirvKept, usize)>>,
    /// chiacraft (first-compile-4): `compile_gate::inlined_size` by (shader hash, entry point),
    /// for the warm guesses; made ahead with the SPIR-V by `WarmPrep::prep`.
    sizes_kept: std::sync::Arc<std::sync::Mutex<HashMap<(u64, String), u64>>>,
    /// chiacraft (first-compile-4): the thread writing the pipeline cache to disk
    /// (`save_pipeline_cache`), off the main thread.
    cache_saver: Option<std::thread::JoinHandle<()>>,
    cache_dirty: bool,
    /// chiacraft: caches `reset_pipeline_cache` replaced, still possibly read by a compile
    /// thread: destroyed with the device.
    retired_caches: Vec<vk::PipelineCache>,
    warm_wait_said: bool,
    /// chiacraft: `Backend::set_warm_quiet`.
    warm_quiet: Option<fn()>,
    /// `precompile`'s threads, how many are still at it, and whether one finished since the
    /// cache was last written.
    compile_threads: Vec<std::thread::JoinHandle<()>>,
    /// `warm_pipelines_behind`'s batches, merged into the kept cache by `warming` once done.
    /// Each with its own stop flag (`cancel_warm`, and all on drop): a batch stopped starts no
    /// further pipeline.
    warm_behind: Vec<(u64, std::thread::JoinHandle<WarmDone>, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    /// chiacraft: each batch warming behind's pipelines compiled so far, of how many
    /// (`warm_progress`).
    warm_counts: Vec<(u64, std::sync::Arc<std::sync::atomic::AtomicUsize>, usize)>,
    /// chiacraft (first-compile-3): the pipelines batches warming behind built, kept for
    /// `create_pipeline` to take instead of building them again from the cache on the main thread
    /// (a world shader's 29 took 315 ms there on the 5090, a 504 ms frame at a settings change).
    /// One not taken within `MADE_BEHIND_KEEP` is let go.
    made_behind: Vec<MadeBehind>,
    warm_next: u64,
    compiling: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    compiled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// chiacraft (first-compile-5): the cache `precompile`'s threads compile into, seeded from the
    /// kept one, and whether any of them compiled something new: merged into the kept cache on the
    /// main thread once they are all done (`merge_compute_cache`), so a warm batch finished meanwhile
    /// merges at once instead of waiting for them (the kept cache's merge is not internally
    /// synchronized). None on MoltenVK (no seeds there: they compile into the kept one, as before).
    compute_cache: Option<(vk::PipelineCache, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    allocator: ManuallyDrop<Allocator>,
    /// The memory types outside the GPU's own heaps (system memory), where a GPU-only allocation goes
    /// when the GPU's memory is full (`allocate`). None on a GPU that shares the system's memory.
    spill: u32,
    swapchain: Option<Swapchain>,
    frames: Vec<Frame>,
    slot: usize,
    image_index: Option<u32>,
    want_size: (u32, u32),
    vsync: bool,
    dirty_swapchain: bool,
    /// Drawn upright on a turned phone: Android calls every frame suboptimal then, which is no
    /// reason to make the swapchain again (resizes still come as out of date and `resize`).
    turned: bool,
    /// chiacraft (a22-fixes): surface pre-rotation (`BackendDesc::pre_rotate`): 0 off, 1 on, 2 on
    /// with 90° and 270° swapped (should a driver name them the other way), 3 a check on any
    /// machine: the picture drawn upside down (180°) into an upright swapchain, a capture turned
    /// back, so it matches one drawn plainly.
    pre_rotate: u32,
    /// chiacraft: `BackendDesc::swapchain_images` (0 the surface's least + 1).
    swapchain_images: u32,
    /// Pipelines that draw into the swapchain, for their turned copies, and those copies by
    /// (pipeline, quarter turns, native width, height).
    surface_src: std::collections::HashMap<u32, SurfaceSrc>,
    src_shaders: std::collections::HashMap<u64, std::sync::Arc<SrcShader>>,
    turned_pipes: std::collections::HashMap<(u32, u32, u32, u32), u32>,
    buffers: Slab<Buffer>,
    /// (chiacraft) Each buffer slot's last label, kept after the buffer goes, so a command still
    /// naming it says which (`stale_buffer`; remix-gap row 50).
    buffer_names: Vec<String>,
    textures: Slab<Texture>,
    pipelines: Slab<Pipeline>,
    uploads: Vec<Upload>,
    /// Writes made before this frame slot's fence was waited on, kept on the CPU and staged right
    /// after that wait, in order (`ensure_slot_ready`). Staging them waited for the GPU at the
    /// first write of a frame, in the middle of the game's update, which then could not overlap
    /// the GPU's work (perf review: it showed as 3-15 ms of "solid cells" on the Mac).
    /// `WEFT_EARLY_WAIT=1` waits at the first write again, to compare.
    early: Vec<(Early, EarlyData)>,
    early_bytes: Vec<u8>,
    global_layout: vk::DescriptorSetLayout,
    global_pool: vk::DescriptorPool,
    global_set: vk::DescriptorSet,
    /// chiacraft (no-bindless-phones): the textures' pages, where the GPU has no descriptor
    /// indexing; `global_set` is then the set of the frame being recorded.
    pages: Option<pages::Pages>,
    sampler_layout: vk::DescriptorSetLayout,
    sampler_pool: vk::DescriptorPool,
    sampler_set: vk::DescriptorSet,
    samplers: [vk::Sampler; 4],
    free_tex: Vec<u32>,
    next_tex: u32,
    /// What a freed texture's slot shows until it is taken again: whoever still has its number
    /// samples nothing rather than freed memory (a lost device on Intel, garbage elsewhere).
    blank_view: vk::ImageView,
    capture_requested: bool,
    capture: Option<(vk::Buffer, Allocation, u32, u32, vk::Format, u32)>,
    /// chiacraft: streamed capture's readback ring (`stream.rs`).
    stream: stream::Stream,
    device_name: String,
    /// The driver's own version number (`VkPhysicalDeviceProperties::driverVersion`).
    driver_version: u32,
    /// `Backend::device_class` and `device_memory_mb`.
    device_class: u32,
    device_memory_mb: u64,
    queries: vk::QueryPool,
    ts_period: f32,
    /// chiacraft (no-bindless-phones): the device's limit on a compute workgroup's invocations
    /// (384 on the Mali-G52), checked when a compute pipeline is made.
    max_invocations: u32,
    profile: GpuProfile,
    slot_timing: Option<weft_render::SlotTiming>,
    /// Where `begin_frame`'s and `end_frame`'s time goes (waiting for the GPU, `vkAcquireNextImageKHR`,
    /// recording, `vkQueueSubmit`, `vkQueuePresentKHR`), logged each second (`log_submit`):
    /// whether the frame waits for the GPU, for the display or works.
    submit_split: SubmitSplit,
    /// What `Cmd::Upscale` runs (`upscale.rs`); none without one (the game's own TAA then).
    upscaler: Option<Box<dyn upscale::Upscaler>>,
    /// Ray queries and acceleration structures, where the device has them (`rt::wanted`).
    rt: Option<rt::Rt>,
}

#[derive(Default)]
struct SubmitSplit {
    /// This frame's `begin_frame`: waiting for the slot's last frame on the GPU, and the acquire.
    begun: [f32; 2],
    sum: [f64; 5],
    max: [f32; 5],
    frames: u32,
    since: Option<std::time::Instant>,
    mode: i32,
}

// Raw Vulkan handles are plain integers/pointers that may be used from any thread as long as access
// is externally synchronized, which `&mut self` guarantees.
unsafe impl Send for VulkanBackend {}

unsafe extern "system" fn debug_callback(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _ty: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _user: *mut c_void,
) -> vk::Bool32 {
    let msg = unsafe { (*data).message_as_c_str() }
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
        log::error!(target: "vulkan", "{msg}");
    } else if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::WARNING) {
        log::warn!(target: "vulkan", "{msg}");
    } else {
        log::debug!(target: "vulkan", "{msg}");
    }
    vk::FALSE
}

fn err<E: std::fmt::Debug>(what: &str) -> impl FnOnce(E) -> Error + '_ {
    move |e| Error(format!("{what}: {e:?}"))
}

/// The system's Vulkan loader. macOS has none of its own: a release carries MoltenVK beside the
/// game, which stands in for the loader and goes first, since a loader found without a driver
/// fails only later. Built from source, the loader is also looked for by path, as Homebrew's
/// prefix is not searched.
/// With Streamline (the `streamline` feature and its files present), its interposer stands in for
/// the loader, so it can add what DLSS needs to the instance and device (`streamline.rs`).
unsafe fn load_vulkan(early: &upscale::Early) -> Result<ash::Entry, Error> {
    #[cfg(feature = "streamline")]
    if let upscale::Early::Streamline(sl) = early {
        match unsafe { ash::Entry::load_from(&sl.interposer) } {
            Ok(entry) => return Ok(entry),
            Err(e) => log::warn!("streamline: Vulkan from {}: {e:?}", sl.interposer.display()),
        }
    }
    let _ = early;
    if cfg!(target_os = "macos") {
        let beside = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join("libMoltenVK.dylib")));
        if let Some(path) = beside.filter(|p| p.is_file()) {
            match unsafe { ash::Entry::load_from(&path) } {
                Ok(entry) => return Ok(entry),
                Err(e) => log::warn!("{}: {e:?}", path.display()),
            }
        }
    }
    let first = match unsafe { ash::Entry::load() } {
        Ok(entry) => return Ok(entry),
        Err(e) => e,
    };
    if cfg!(target_os = "macos") {
        for dir in ["", "/opt/homebrew/lib/", "/usr/local/lib/"] {
            for lib in ["libvulkan.1.dylib", "libvulkan.dylib", "libMoltenVK.dylib"] {
                if let Ok(entry) = unsafe { ash::Entry::load_from(format!("{dir}{lib}")) } {
                    return Ok(entry);
                }
            }
        }
        return Err(Error(format!("loading Vulkan: {first:?}. On macOS it comes from MoltenVK: brew install molten-vk vulkan-loader")));
    }
    Err(Error(format!("loading Vulkan: {first:?}")))
}

impl VulkanBackend {
    /// (chiacraft) A buffer a recorded command names, or a panic that says which: its label, the
    /// binding and the pipeline slot, where `Slab::get`'s "stale render handle" said nothing
    /// (remix-gap row 50: a reload freed a buffer a pass still bound).
    fn buffer_raw(&self, id: BufferId, binding: Option<u32>, pipeline: Option<u32>) -> vk::Buffer {
        match self.buffers.try_get(id.0) {
            Some(b) => b.raw,
            None => panic!(
                "stale render handle: buffer {} ({:?}, freed) at binding {:?} under pipeline {:?}",
                id.0,
                self.buffer_names
                    .get(id.0 as usize)
                    .map_or("unnamed", |n| n.as_str()),
                binding,
                pipeline
            ),
        }
    }
    pub fn new(desc: &BackendDesc) -> Result<VulkanBackend, Error> {
        unsafe { Self::create(desc) }
    }

    unsafe fn create(desc: &BackendDesc) -> Result<VulkanBackend, Error> {
        unsafe {
            let mut early = upscale::early();
            let entry = load_vulkan(&early)?;
            let display = desc
                .window
                .display_handle()
                .map_err(err("display handle"))?
                .as_raw();
            let window = desc
                .window
                .window_handle()
                .map_err(err("window handle"))?
                .as_raw();

            let mut exts: Vec<*const c_char> = ash_window::enumerate_required_extensions(display)
                .map_err(err("surface extensions"))?
                .to_vec();
            let mut layers: Vec<*const c_char> = Vec::new();
            let validation = c"VK_LAYER_KHRONOS_validation";
            let debug = desc.debug
                && entry
                    .enumerate_instance_layer_properties()
                    .unwrap_or_default()
                    .iter()
                    .any(|l| l.layer_name_as_c_str() == Ok(validation));
            if debug {
                layers.push(validation.as_ptr());
                exts.push(ext::debug_utils::NAME.as_ptr());
            } else if desc.debug {
                log::warn!("validation layer requested but not installed");
            }
            // macOS: MoltenVK's own errors in our log (a pipeline Metal would not build says why
            // only there: `calm world pipelines: ... ERROR_INITIALIZATION_FAILED` came with no
            // reason, 11-06), through a messenger for errors alone, no validation layer.
            let mvk_errors = !debug
                && cfg!(target_os = "macos")
                && entry
                    .enumerate_instance_extension_properties(None)
                    .unwrap_or_default()
                    .iter()
                    .any(|e| e.extension_name_as_c_str() == Ok(ext::debug_utils::NAME));
            if mvk_errors {
                exts.push(ext::debug_utils::NAME.as_ptr());
            }

            // MoltenVK is a portability driver: the loader hides those unless asked to list them.
            let portability = cfg!(target_os = "macos")
                && entry
                    .enumerate_instance_extension_properties(None)
                    .unwrap_or_default()
                    .iter()
                    .any(|e| e.extension_name_as_c_str() == Ok(khr::portability_enumeration::NAME));
            if portability {
                exts.push(khr::portability_enumeration::NAME.as_ptr());
            }
            // What the upscaler asks for (NGX), of what the loader has.
            for e in early.instance_extensions(
                &entry
                    .enumerate_instance_extension_properties(None)
                    .unwrap_or_default(),
            ) {
                if !exts
                    .iter()
                    .any(|x| std::ffi::CStr::from_ptr(*x) == std::ffi::CStr::from_ptr(e))
                {
                    exts.push(e);
                }
            }
            // The newest Vulkan the loader has, up to 1.3: the device still only needs 1.1, but ray
            // queries (`rt.rs`) and DLSS use what 1.2 brought where the GPU has it.
            let loader = entry
                .try_enumerate_instance_version()
                .ok()
                .flatten()
                .unwrap_or(vk::API_VERSION_1_0);
            let api = if loader >= vk::API_VERSION_1_3 {
                vk::API_VERSION_1_3
            } else if loader >= vk::API_VERSION_1_2 {
                vk::API_VERSION_1_2
            } else {
                vk::API_VERSION_1_1
            };
            // chiacraft (host-alloc, 12-07): the driver's CPU memory counted (`core:vk_host_alloc`).
            if desc.host_alloc_report {
                host_alloc::enable();
                log::info!("vk host memory: counting the driver's CPU memory (core:vk_host_alloc)");
            }
            let app = vk::ApplicationInfo::default()
                .application_name(c"Weft")
                .engine_name(c"Weft")
                .api_version(api);
            let instance = entry
                .create_instance(
                    &vk::InstanceCreateInfo::default()
                        .flags(if portability {
                            vk::InstanceCreateFlags::ENUMERATE_PORTABILITY_KHR
                        } else {
                            vk::InstanceCreateFlags::empty()
                        })
                        .application_info(&app)
                        .enabled_extension_names(&exts)
                        .enabled_layer_names(&layers),
                    host_alloc::callbacks(),
                )
                .map_err(err("vkCreateInstance"))?;

            let debug = if debug || mvk_errors {
                let f = ext::debug_utils::Instance::new(&entry, &instance);
                let severity = if debug {
                    vk::DebugUtilsMessageSeverityFlagsEXT::ERROR | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING
                } else {
                    vk::DebugUtilsMessageSeverityFlagsEXT::ERROR
                };
                let info = vk::DebugUtilsMessengerCreateInfoEXT::default()
                    .message_severity(severity)
                    .message_type(
                        vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                            | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                            | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
                    )
                    .pfn_user_callback(Some(debug_callback));
                let m = f
                    .create_debug_utils_messenger(&info, None)
                    .map_err(err("debug messenger"))?;
                Some((f, m))
            } else {
                None
            };

            let surface_fn = khr::surface::Instance::new(&entry, &instance);
            let surface = ash_window::create_surface(&entry, &instance, display, window, None).map_err(err("creating surface"))?;

            let mut best = None;
            for pdev in instance
                .enumerate_physical_devices()
                .map_err(err("enumerating GPUs"))?
            {
                let props = instance.get_physical_device_properties(pdev);
                if props.api_version < vk::API_VERSION_1_1 {
                    continue;
                }
                let families = instance.get_physical_device_queue_family_properties(pdev);
                let Some(qf) = families.iter().enumerate().position(|(i, f)| {
                    f.queue_flags
                        .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
                        && surface_fn
                            .get_physical_device_surface_support(pdev, i as u32, surface)
                            .unwrap_or(false)
                }) else {
                    continue;
                };
                let score = match props.device_type {
                    vk::PhysicalDeviceType::DISCRETE_GPU => 3,
                    vk::PhysicalDeviceType::INTEGRATED_GPU => 2,
                    _ => 1,
                };
                if best.map_or(true, |(_, _, s)| score > s) {
                    best = Some((pdev, qf as u32, score));
                }
            }
            let (pdev, queue_family, _) = best.ok_or_else(|| Error("no Vulkan 1.1 GPU with presentation".into()))?;
            let props = instance.get_physical_device_properties(pdev);
            let driver_version = props.driver_version;
            let device_name = props
                .device_name_as_c_str()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let device_class = match props.device_type {
                vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
                vk::PhysicalDeviceType::DISCRETE_GPU => 2,
                vk::PhysicalDeviceType::VIRTUAL_GPU | vk::PhysicalDeviceType::CPU => 3,
                _ => 0,
            };
            let memory = instance.get_physical_device_memory_properties(pdev);
            let device_memory_mb = memory.memory_heaps[..memory.memory_heap_count as usize]
                .iter()
                .filter(|h| h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
                .map(|h| h.size)
                .max()
                .unwrap_or(0)
                / (1024 * 1024);
            let available: Vec<_> = instance
                .enumerate_device_extension_properties(pdev)
                .unwrap_or_default()
                .iter()
                .filter_map(|e| e.extension_name_as_c_str().ok().map(|n| n.to_owned()))
                .collect();
            let has_ext = |name: &std::ffi::CStr| available.iter().any(|e| e.as_c_str() == name);
            let mut required = vec![khr::swapchain::NAME];
            // chiacraft (no-bindless-phones): descriptor indexing is asked for only where the GPU
            // has it; without it the textures go in pages (`pages.rs`).
            let old_api = api.min(props.api_version) < vk::API_VERSION_1_2;
            if old_api {
                required.push(ext::scalar_block_layout::NAME);
                if has_ext(ext::descriptor_indexing::NAME) {
                    required.push(ext::descriptor_indexing::NAME);
                }
            }
            let missing: Vec<_> = required
                .iter()
                .filter(|&&e| !has_ext(e))
                .map(|e| e.to_string_lossy())
                .collect();
            if !missing.is_empty() {
                return Err(Error(format!("{device_name} lacks what the game needs: {}", missing.join(", "))));
            }
            let mut indexing = vk::PhysicalDeviceDescriptorIndexingProperties::default();
            let mut driver = vk::PhysicalDeviceDriverProperties::default();
            // The driver's name where the GPU can say it (1.2, or the extension).
            let says_driver =
                (api >= vk::API_VERSION_1_2 && props.api_version >= vk::API_VERSION_1_2) || has_ext(khr::driver_properties::NAME);
            let mut props2 = vk::PhysicalDeviceProperties2::default().push_next(&mut indexing);
            if says_driver {
                props2 = props2.push_next(&mut driver);
            }
            instance.get_physical_device_properties2(pdev, &mut props2);
            // Which driver too: on a Mac MoltenVK or Mesa's KosmicKrisp can stand behind the
            // same GPU, and runs comparing them must say which they had.
            let text = |s: Result<&std::ffi::CStr, _>| {
                s.map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            };
            log::info!(
                "GPU: {device_name}, driver {} {} ({:?})",
                text(driver.driver_name_as_c_str()),
                text(driver.driver_info_as_c_str()),
                driver.driver_id
            );
            // chiacraft: MoltenVK turns every shader library in a pipeline cache's data back into a
            // Metal library when the cache is made from it (MVKPipelineCache::readData), on the
            // calling thread: a kept 15 MB file hung the start 300 s (crumbw, 11-29), and each warm
            // thread seeded with the kept data paid it again. Metal keeps its own compiled shaders
            // across runs, so on MoltenVK no file is kept and no warm is seeded.
            let moltenvk = driver.driver_id == vk::DriverId::MOLTENVK;
            let images = indexing
                .max_per_stage_descriptor_update_after_bind_sampled_images
                .min(indexing.max_descriptor_set_update_after_bind_sampled_images);

            let mut has16 = vk::PhysicalDevice16BitStorageFeatures::default();
            let mut has_indexing = vk::PhysicalDeviceDescriptorIndexingFeatures::default();
            let mut has_scalar = vk::PhysicalDeviceScalarBlockLayoutFeatures::default();
            let mut has = vk::PhysicalDeviceFeatures2::default()
                .push_next(&mut has16)
                .push_next(&mut has_indexing)
                .push_next(&mut has_scalar);
            instance.get_physical_device_features2(pdev, &mut has);
            let base = has.features;
            // chiacraft (no-bindless-phones): the bindless table where the GPU can hold it,
            // pages otherwise (Mali-G52, Adreno 610: Vulkan 1.1 with no descriptor indexing).
            let bindless = (!old_api || has_ext(ext::descriptor_indexing::NAME))
                && images >= MAX_TEXTURES
                && [
                    has_indexing.runtime_descriptor_array,
                    has_indexing.descriptor_binding_partially_bound,
                    has_indexing.descriptor_binding_sampled_image_update_after_bind,
                    has_indexing.shader_sampled_image_array_non_uniform_indexing,
                ]
                .iter()
                .all(|&f| f != vk::FALSE)
                && std::env::var("WEFT_PAGED_TEXTURES").is_err();
            let mut needed = vec![
                ("drawIndirectFirstInstance", base.draw_indirect_first_instance),
                ("samplerAnisotropy", base.sampler_anisotropy),
                ("shaderInt16", base.shader_int16),
                ("storageBuffer16BitAccess", has16.storage_buffer16_bit_access),
                ("scalarBlockLayout", has_scalar.scalar_block_layout),
            ];
            if !bindless {
                needed.push(("shaderSampledImageArrayDynamicIndexing", base.shader_sampled_image_array_dynamic_indexing));
            }
            let missing: Vec<&str> = needed
                .into_iter()
                .filter(|f| f.1 == vk::FALSE)
                .map(|f| f.0)
                .collect();
            if !missing.is_empty() {
                return Err(Error(format!("{device_name} lacks what the game needs: {}", missing.join(", "))));
            }
            let paged = (!bindless).then(|| {
                let limits = &props.limits;
                let mut sub = vk::PhysicalDeviceSubgroupProperties::default();
                let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut sub);
                instance.get_physical_device_properties2(pdev, &mut p2);
                let ballot = sub
                    .supported_operations
                    .contains(vk::SubgroupFeatureFlags::BALLOT);
                // The pages, and a few slots spare for what else a stage samples (none today).
                let pages = limits
                    .max_per_stage_descriptor_sampled_images
                    .min(limits.max_descriptor_set_sampled_images)
                    .min(limits.max_per_stage_resources.saturating_sub(48))
                    .saturating_sub(8)
                    .clamp(16, nobindless::BLOCK_SLOT);
                // Arm's Mali (Bifrost) reads a texture array at an index it can't prove constant
                // very slowly, a broadcast index from a subgroup loop included: the A22's world
                // frames took ~1 s either way, ~140 ms with every read at one constant slot (12-04,
                // Mali-G52 MC2). There a varying read switches over the shared pages' slots, each
                // case at a constant one.
                let loops = props.vendor_id != 0x13B5;
                let paged = nobindless::Paged {
                    pages,
                    switched: if loops { 0 } else { ARM_SWITCHED.min(pages) },
                    fragment_subgroups: loops
                        && ballot
                        && sub
                            .supported_stages
                            .contains(vk::ShaderStageFlags::FRAGMENT),
                    compute_subgroups: loops && ballot && sub.supported_stages.contains(vk::ShaderStageFlags::COMPUTE),
                    // Off: on the Galaxy A22 the block page drew terrain right but every frame
                    // took ~276 ms against 55 ms without it, and the clouds streaked (12-04).
                    // chiacraft (a22-fixes): `core:block_page` turns it on, to time it again.
                    blocks: desc.block_page,
                };
                log::info!(
                    "{device_name}: no descriptor indexing, textures in pages ({paged:?}, {} layers at most, subgroup size {})",
                    limits.max_image_array_layers,
                    sub.subgroup_size
                );
                (paged, limits.max_image_array_layers)
            });
            let multi_draw = base.multi_draw_indirect != vk::FALSE && props.limits.max_draw_indirect_count > 1;
            // Some drivers have the extension and still draw one at a time.
            let draw_count = multi_draw && has_ext(khr::draw_indirect_count::NAME);
            log::info!("multi-draw: {multi_draw}, draw counts: {draw_count}");

            let bc1_albedo = bindless
                && !old_api
                && base.texture_compression_bc != vk::FALSE
                && std::env::var("WEFT_BC1_ALBEDO").as_deref() == Ok("1")
                && instance
                    .get_physical_device_format_properties(pdev, vk::Format::BC1_RGB_SRGB_BLOCK)
                    .optimal_tiling_features
                    .contains(
                        vk::FormatFeatureFlags::SAMPLED_IMAGE
                            | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR
                            | vk::FormatFeatureFlags::TRANSFER_DST,
                    );
            log::info!("BC1 albedo enabled: {bc1_albedo}");
            let features = vk::PhysicalDeviceFeatures::default()
                .texture_compression_bc(bc1_albedo)
                .multi_draw_indirect(multi_draw)
                .draw_indirect_first_instance(true)
                .sampler_anisotropy(true)
                .shader_int16(true)
                .shader_sampled_image_array_dynamic_indexing(paged.is_some());
            let mut f16 = vk::PhysicalDevice16BitStorageFeatures::default().storage_buffer16_bit_access(true);
            // Texture slots are written while the frame before may still be drawing, which only
            // this makes legal; where it is missing, it was so before too.
            let unused_while_pending = has_indexing.descriptor_binding_update_unused_while_pending != vk::FALSE;
            let mut f_indexing = vk::PhysicalDeviceDescriptorIndexingFeatures::default()
                .runtime_descriptor_array(true)
                .descriptor_binding_partially_bound(true)
                .descriptor_binding_sampled_image_update_after_bind(true)
                .descriptor_binding_update_unused_while_pending(unused_while_pending)
                .shader_sampled_image_array_non_uniform_indexing(true);
            let mut f_scalar = vk::PhysicalDeviceScalarBlockLayoutFeatures::default().scalar_block_layout(true);
            let mut f2 = vk::PhysicalDeviceFeatures2::default()
                .features(features)
                .push_next(&mut f16)
                .push_next(&mut f_scalar);
            if bindless {
                f2 = f2.push_next(&mut f_indexing);
            }
            let mut dev_exts: Vec<_> = required.iter().map(|e| e.as_ptr()).collect();
            if draw_count {
                dev_exts.push(khr::draw_indirect_count::NAME.as_ptr());
            }
            // Mesh draws are opt-in, require real indirect counts and use DrawIndex.
            let mut mesh = vk::PhysicalDeviceMeshShaderFeaturesEXT::default();
            let mut draw_params = vk::PhysicalDeviceShaderDrawParametersFeatures::default();
            let use_mesh = std::env::var("WEFT_FAR_MESH").as_deref() == Ok("1")
                && !old_api && bindless && draw_count && has_ext(ext::mesh_shader::NAME) && {
                    let mut query = vk::PhysicalDeviceFeatures2::default().push_next(&mut mesh).push_next(&mut draw_params);
                    instance.get_physical_device_features2(pdev, &mut query);
                    mesh.mesh_shader != 0 && draw_params.shader_draw_parameters != 0
                };
            if use_mesh {
                dev_exts.push(ext::mesh_shader::NAME.as_ptr());
                mesh = vk::PhysicalDeviceMeshShaderFeaturesEXT::default().mesh_shader(true);
                draw_params = vk::PhysicalDeviceShaderDrawParametersFeatures::default().shader_draw_parameters(true);
                f2 = f2.push_next(&mut mesh).push_next(&mut draw_params);
                log::info!("VK_EXT_mesh_shader enabled for experimental far terrain");
            }
            // Ray queries (`rt.rs`): Vulkan 1.2's device addresses and both extensions, on the
            // platforms `rt::wanted` allows. The TLAS is bound like the buffers, in each draw's set.
            let mut has_bda = vk::PhysicalDeviceBufferDeviceAddressFeatures::default();
            let mut has_accel = vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default();
            let mut has_query = vk::PhysicalDeviceRayQueryFeaturesKHR::default();
            let ray_query = rt::wanted()
                && api >= vk::API_VERSION_1_2
                && props.api_version >= vk::API_VERSION_1_2
                && has_ext(khr::acceleration_structure::NAME)
                && has_ext(khr::ray_query::NAME)
                && has_ext(khr::deferred_host_operations::NAME)
                && {
                    let mut f = vk::PhysicalDeviceFeatures2::default()
                        .push_next(&mut has_bda)
                        .push_next(&mut has_accel)
                        .push_next(&mut has_query);
                    instance.get_physical_device_features2(pdev, &mut f);
                    has_bda.buffer_device_address != vk::FALSE
                        && has_accel.acceleration_structure != vk::FALSE
                        && has_query.ray_query != vk::FALSE
                };
            let mut bda_features = vk::PhysicalDeviceBufferDeviceAddressFeatures::default().buffer_device_address(true);
            let mut accel_features = vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default().acceleration_structure(true);
            let mut query_features = vk::PhysicalDeviceRayQueryFeaturesKHR::default().ray_query(true);
            // chiacraft (gate-cache-probe, 12-07): a pipeline asked only of the cache
            // (`FAIL_ON_PIPELINE_COMPILE_REQUIRED`), so a warm finds what the driver already has
            // without a compile_gate ticket (`warm_batch`). Vulkan 1.3, or its extension before.
            let cache_core = api >= vk::API_VERSION_1_3 && props.api_version >= vk::API_VERSION_1_3;
            let cache_ext = !cache_core && has_ext(ext::pipeline_creation_cache_control::NAME);
            let cache_control = (cache_core || cache_ext) && {
                let mut c = vk::PhysicalDevicePipelineCreationCacheControlFeatures::default();
                let mut f = vk::PhysicalDeviceFeatures2::default().push_next(&mut c);
                instance.get_physical_device_features2(pdev, &mut f);
                c.pipeline_creation_cache_control != vk::FALSE
            };
            let mut cache_features =
                vk::PhysicalDevicePipelineCreationCacheControlFeatures::default().pipeline_creation_cache_control(true);
            if cache_ext && cache_control {
                dev_exts.push(ext::pipeline_creation_cache_control::NAME.as_ptr());
            }
            CACHE_CONTROL.store(cache_control, std::sync::atomic::Ordering::Relaxed);
            log::info!("{device_name}: pipelines asked of the cache alone: {cache_control}");
            if ray_query {
                dev_exts.push(khr::acceleration_structure::NAME.as_ptr());
                dev_exts.push(khr::ray_query::NAME.as_ptr());
                dev_exts.push(khr::deferred_host_operations::NAME.as_ptr());
                log::info!("{device_name}: ray queries");
            }
            // A driver that has this extension requires it to be enabled.
            if has_ext(khr::portability_subset::NAME) {
                dev_exts.push(khr::portability_subset::NAME.as_ptr());
            }
            // What the upscaler asks for (NGX), of what the GPU has.
            let more = early.device_extensions(&instance, pdev, &dev_exts);
            dev_exts.extend(more);
            let prio = [1.0];
            let qinfo = [vk::DeviceQueueCreateInfo::default()
                .queue_family_index(queue_family)
                .queue_priorities(&prio)];
            let mut device_info = vk::DeviceCreateInfo::default()
                .queue_create_infos(&qinfo)
                .enabled_extension_names(&dev_exts)
                .push_next(&mut f2);
            if ray_query {
                device_info = device_info
                    .push_next(&mut bda_features)
                    .push_next(&mut accel_features)
                    .push_next(&mut query_features);
            }
            if cache_control {
                device_info = device_info.push_next(&mut cache_features);
            }
            let device = instance
                .create_device(pdev, &device_info, host_alloc::callbacks())
                .map_err(err("vkCreateDevice"))?;
            let queue = device.get_device_queue(queue_family, 0);

            let allocator = Allocator::new(&AllocatorCreateDesc {
                instance: instance.clone(),
                device: device.clone(),
                physical_device: pdev,
                debug_settings: Default::default(),
                buffer_device_address: ray_query,
                // On Windows the laptop's long fence waits lined up with a
                // second 64 MiB host-visible block during flight. Put both slots'
                // staging chunks and dynamic buffers in a larger initial block.
                // Keep the device-only block size and other device tiers unchanged.
                allocation_sizes: if cfg!(windows) && device_class == 2 && (4096..=8192).contains(&device_memory_mb) {
                    gpu_allocator::AllocationSizes::new(256 << 20, 128 << 20)
                } else {
                    Default::default()
                },
            })
            .map_err(err("GPU allocator"))?;
            let spill = spill_types(&instance.get_physical_device_memory_properties(pdev));

            let swapchain_fn = khr::swapchain::Device::new(&instance, &device);
            let mesh_fn = use_mesh.then(|| ext::mesh_shader::Device::new(&instance, &device));
            let draw_count_fn = draw_count.then(|| khr::draw_indirect_count::Device::new(&instance, &device));
            // The driver checks the data is its own and starts empty otherwise.
            let cache_file = desc
                .cache
                .filter(|_| !moltenvk)
                .map(|d| d.join("vulkan_pipelines.bin"));
            let mut cached = cache_file
                .as_ref()
                .and_then(|f| std::fs::read(f).ok())
                .unwrap_or_default();
            // The driver's data only grows: every pipeline ever compiled stays, each shader edit
            // and setting adding a set (the 3060 laptop's reached 545 MB, a Mac's 172 MB hung in
            // vkCreatePipelineCache). Past `CACHE_GROWTH` times what a start from nothing kept
            // (`clean_size`), or with no such size known, it starts from nothing again; never under
            // `CACHE_FLOOR`.
            let clean = cache_file.as_ref().and_then(|f| clean_size(f));
            if cached.len() as u64 > CACHE_FLOOR && clean.is_none_or(|c| cached.len() as u64 > CACHE_GROWTH * c.max(1 << 20)) {
                log::info!(
                    "pipeline cache {} MB (from nothing: {}), started again",
                    cached.len() >> 20,
                    clean.map_or("unknown".into(), |c| format!("{} MB", c >> 20))
                );
                cached = Vec::new();
            }
            let cache_fresh = cached.is_empty();
            let pipeline_cache = device
                .create_pipeline_cache(&vk::PipelineCacheCreateInfo::default().initial_data(&cached), None)
                .or_else(|_| device.create_pipeline_cache(&Default::default(), None))
                .map_err(err("pipeline cache"))?;

            let mut frames = Vec::new();
            for _ in 0..FRAMES {
                let pool = device
                    .create_command_pool(
                        &vk::CommandPoolCreateInfo::default()
                            .queue_family_index(queue_family)
                            .flags(vk::CommandPoolCreateFlags::TRANSIENT),
                        None,
                    )
                    .map_err(err("command pool"))?;
                let cmd = device
                    .allocate_command_buffers(
                        &vk::CommandBufferAllocateInfo::default()
                            .command_pool(pool)
                            .command_buffer_count(1),
                    )
                    .map_err(err("command buffer"))?[0];
                frames.push(Frame {
                    pool,
                    cmd,
                    acquired: device
                        .create_semaphore(&Default::default(), None)
                        .map_err(err("semaphore"))?,
                    fence: device
                        .create_fence(&vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED), None)
                        .map_err(err("fence"))?,
                    staging: Staging { chunks: Vec::new(), current: 0, used: 0 },
                    deferred: Vec::new(),
                    set_pools: Vec::new(),
                    set_pool: 0,
                    framebuffers: Vec::new(),
                    compacted: None,
                    waited: false,
                    marks: 0,
                    markers: GpuMarkers::default(),
                });
            }

            // chiacraft (new-settings, 12-05): its anisotropy and mip levels are settings
            // (`BackendDesc::anisotropy`, `mip_levels`), the anisotropy within what the GPU takes.
            // chiacraft (a22-fixes): compact samplers (`BackendDesc::compact_samplers`): Arm's Mali
            // keeps a sampler's descriptor small only with the same address mode on U, V and W, no
            // anisotropy, LOD bias and min 0 and max LOD unclamped (Arm GPU Best Practices,
            // "Buffers and textures"); a full one filters slower. The mip-less samplers then leave
            // the LOD unclamped too: every read through them passes level 0 (`textureSampleLevel`
            // .., 0), the entity and model shaders included), so they still read the top level.
            // Compact wins over the two settings (no anisotropy, no mip clamp).
            // chiacraft (phone-samplers, 12-06): only where textures are paged (no descriptor indexing,
            // the Mali-G52 class it was meant for): on a bindless Mali-G57 (Infinix X6725) it won nothing
            // (p50 48.77 vs 48.88 ms at the horizon) and lost anisotropy on grazing slopes.
            let compact = desc.compact_samplers && !bindless;
            log::info!(
                "samplers: {}",
                match (compact, desc.compact_samplers) {
                    (true, _) => "compact (no anisotropy; textures paged)",
                    (false, true) => "anisotropic (compact asked, but the GPU is bindless)",
                    (false, false) => "anisotropic",
                }
            );
            let aniso_max = desc
                .anisotropy
                .clamp(1.0, props.limits.max_sampler_anisotropy.max(1.0));
            let sampler = |filter: vk::Filter, mode: vk::SamplerAddressMode, mips: bool| {
                // The filtered sampler gets anisotropy: block faces at grazing angles stay sharp.
                let filtered = filter == vk::Filter::LINEAR && mips;
                let aniso = filtered && aniso_max > 1.0 && !compact;
                device.create_sampler(
                    &vk::SamplerCreateInfo::default()
                        .mag_filter(filter)
                        .min_filter(filter)
                        .mipmap_mode(if mips { vk::SamplerMipmapMode::LINEAR } else { vk::SamplerMipmapMode::NEAREST })
                        .address_mode_u(mode)
                        .address_mode_v(mode)
                        .address_mode_w(mode)
                        .anisotropy_enable(aniso)
                        .max_anisotropy(if aniso { aniso_max } else { 1.0 })
                        .max_lod(match (mips, filtered.then_some(desc.mip_levels).flatten()) {
                            _ if compact => vk::LOD_CLAMP_NONE,
                            (false, _) => 0.0,
                            (true, Some(n)) => n,
                            (true, None) => vk::LOD_CLAMP_NONE,
                        }),
                    None,
                )
            };
            let samplers = [
                sampler(vk::Filter::NEAREST, vk::SamplerAddressMode::CLAMP_TO_EDGE, false).map_err(err("sampler"))?,
                sampler(vk::Filter::LINEAR, vk::SamplerAddressMode::CLAMP_TO_EDGE, false).map_err(err("sampler"))?,
                sampler(vk::Filter::NEAREST, vk::SamplerAddressMode::CLAMP_TO_EDGE, true).map_err(err("sampler"))?,
                sampler(vk::Filter::LINEAR, vk::SamplerAddressMode::CLAMP_TO_EDGE, true).map_err(err("sampler"))?,
            ];

            let mut pages = None;
            let (global_layout, global_pool, global_set) = if let Some((paged, max_layers)) = paged {
                let p = pages::Pages::new(&device, paged, max_layers, FRAMES).map_err(err("texture pages"))?;
                let r = (p.layout, p.pool, p.sets[0]);
                nobindless::set_paged(paged);
                pages = Some(p);
                r
            } else {
                let mut flags = vk::DescriptorBindingFlags::PARTIALLY_BOUND | vk::DescriptorBindingFlags::UPDATE_AFTER_BIND;
                if unused_while_pending {
                    flags |= vk::DescriptorBindingFlags::UPDATE_UNUSED_WHILE_PENDING;
                }
                let binding_flags = [flags];
                let bindings = [vk::DescriptorSetLayoutBinding::default()
                    .binding(0)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .descriptor_count(MAX_TEXTURES)
                    .stage_flags(vk::ShaderStageFlags::ALL)];
                let mut flag_info = vk::DescriptorSetLayoutBindingFlagsCreateInfo::default().binding_flags(&binding_flags);
                let global_layout = device
                    .create_descriptor_set_layout(
                        &vk::DescriptorSetLayoutCreateInfo::default()
                            .bindings(&bindings)
                            .flags(vk::DescriptorSetLayoutCreateFlags::UPDATE_AFTER_BIND_POOL)
                            .push_next(&mut flag_info),
                        None,
                    )
                    .map_err(err("global set layout"))?;
                let sizes = [vk::DescriptorPoolSize { ty: vk::DescriptorType::SAMPLED_IMAGE, descriptor_count: MAX_TEXTURES }];
                let global_pool = device
                    .create_descriptor_pool(
                        &vk::DescriptorPoolCreateInfo::default()
                            .pool_sizes(&sizes)
                            .max_sets(1)
                            .flags(vk::DescriptorPoolCreateFlags::UPDATE_AFTER_BIND),
                        None,
                    )
                    .map_err(err("descriptor pool"))?;
                let layouts = [global_layout];
                let global_set = device
                    .allocate_descriptor_sets(
                        &vk::DescriptorSetAllocateInfo::default()
                            .descriptor_pool(global_pool)
                            .set_layouts(&layouts),
                    )
                    .map_err(err("global set"))?[0];
                (global_layout, global_pool, global_set)
            };

            // The samplers, a set of their own (`SAMPLER_SET`): in the textures' set, Mali's driver
            // samples nothing through them. Fixed in the layout, as they never change.
            let sampler_bindings: Vec<_> = samplers
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(i as u32)
                        .descriptor_type(vk::DescriptorType::SAMPLER)
                        .stage_flags(vk::ShaderStageFlags::ALL)
                        .immutable_samplers(std::slice::from_ref(s))
                })
                .collect();
            let sampler_layout = device
                .create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&sampler_bindings), None)
                .map_err(err("sampler set layout"))?;
            let sizes = [vk::DescriptorPoolSize { ty: vk::DescriptorType::SAMPLER, descriptor_count: samplers.len() as u32 }];
            let sampler_pool = device
                .create_descriptor_pool(
                    &vk::DescriptorPoolCreateInfo::default()
                        .pool_sizes(&sizes)
                        .max_sets(1),
                    None,
                )
                .map_err(err("sampler pool"))?;
            let layouts = [sampler_layout];
            let sampler_set = device
                .allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(sampler_pool)
                        .set_layouts(&layouts),
                )
                .map_err(err("sampler set"))?[0];

            let queries = device
                .create_query_pool(
                    &vk::QueryPoolCreateInfo::default()
                        .query_type(vk::QueryType::TIMESTAMP)
                        .query_count(MAX_MARKS * FRAMES as u32),
                    None,
                )
                .map_err(err("query pool"))?;
            let upscaler =
                upscale::ready(early, &upscale::Made { entry: &entry, instance: &instance, pdev, device: &device }, desc.upscale_standin);
            let mut backend = VulkanBackend {
                _entry: entry,
                instance,
                debug,
                surface_fn,
                surface,
                pdev,
                device,
                queue,
                swapchain_fn,
                mesh_fn,
                draw_count_fn,
                compaction: None,
                bc1_albedo,
                multi_draw,
                passes: HashMap::new(),
                pipeline_cache,
                cache_file,
                seed_warms: !moltenvk,
                make_stats: (0, 0.0, 0.0),
                spirv_kept: Default::default(),
                sizes_kept: Default::default(),
                cache_saver: None,
                cache_fresh,
                cache_dirty: false,
                retired_caches: Vec::new(),
                warm_wait_said: false,
                warm_quiet: None,
                compile_threads: Vec::new(),
                warm_behind: Vec::new(),
                warm_counts: Vec::new(),
                made_behind: Vec::new(),
                warm_next: 0,
                compiling: Default::default(),
                compiled: Default::default(),
                compute_cache: None,
                allocator: ManuallyDrop::new(allocator),
                spill,
                swapchain: None,
                frames,
                slot: 0,
                image_index: None,
                want_size: (desc.width, desc.height),
                vsync: desc.vsync,
                dirty_swapchain: true,
                turned: false,
                pre_rotate: desc.pre_rotate,
                swapchain_images: desc.swapchain_images,
                surface_src: Default::default(),
                src_shaders: Default::default(),
                turned_pipes: Default::default(),
                buffers: Slab::default(),
                buffer_names: Vec::new(),
                textures: Slab::default(),
                pipelines: Slab::default(),
                uploads: Vec::new(),
                early: Vec::new(),
                early_bytes: Vec::new(),
                global_layout,
                global_pool,
                global_set,
                pages,
                sampler_layout,
                sampler_pool,
                sampler_set,
                samplers,
                free_tex: Vec::new(),
                next_tex: 0,
                blank_view: vk::ImageView::null(),
                capture_requested: false,
                capture: None,
                stream: Default::default(),
                device_name,
                driver_version,
                device_class,
                device_memory_mb,
                queries,
                ts_period: props.limits.timestamp_period,
                max_invocations: props.limits.max_compute_work_group_invocations,
                profile: GpuProfile::default(),
                slot_timing: None,
                submit_split: SubmitSplit::default(),
                upscaler,
                rt: None,
            };
            if ray_query {
                backend.rt = Some(rt::Rt::new(&backend.instance, &backend.device, backend.pdev)?);
            }
            backend.recreate_swapchain()?;
            // chiacraft (no-bindless-phones): with pages, a page of its own, shown by every slot
            // nothing else takes.
            let extra = if backend.pages.is_some() { vk::ImageUsageFlags::TRANSFER_SRC } else { vk::ImageUsageFlags::empty() };
            let blank = backend.make_texture(
                &TextureDesc { width: 1, height: 1, mips: 1, format: Format::Rgba8Srgb, render_target: false },
                "freed slot",
                extra,
            );
            backend.write_texture(blank, 0, &[0; 4]);
            backend.blank_view = backend.textures.get(blank.0).view;
            let t = backend.textures.get(blank.0);
            let (array_view, slot) = (t.array_view, t.index >> nobindless::LAYER_BITS);
            if let Some(pages) = backend.pages.as_mut() {
                pages.blank_slot = slot;
                pages.fill(&backend.device, array_view);
            }
            if backend.draw_count_fn.is_none() {
                let shader = Shader::from_wgsl("draw compaction", DRAW_COMPACTION).map_err(|e| Error(e.0))?;
                backend.compaction =
                    Some(backend.create_compute(&ComputeDesc { label: "draw compaction", shader: &shader, entry: "main" })?);
            }
            Ok(backend)
        }
    }

    /// Adds a frame to `submit_split`; once a second, with `--log frame=debug`, a line of where
    /// the frame's GPU calls spent it: in `begin_frame` (the app's "acquire") waiting for this
    /// slot's frame before last to finish on the GPU (long when the GPU is the bottleneck: the
    /// 3456 x 2234 rows, 11-04) and acquiring an image; in `end_frame` (the app's "submit")
    /// recording our commands, `vkQueueSubmit` (on MoltenVK the Metal encoding, and waiting for a
    /// drawable to draw into: the display) and `vkQueuePresentKHR`.
    fn log_submit(&mut self, began: std::time::Instant, queued: std::time::Instant, submitted: std::time::Instant) {
        let now = std::time::Instant::now();
        let s = &mut self.submit_split;
        let ends = [queued - began, submitted - queued, now - submitted].map(|d| d.as_secs_f32() * 1000.0);
        let parts = [s.begun[0], s.begun[1], ends[0], ends[1], ends[2]];
        for ((sum, max), p) in s.sum.iter_mut().zip(&mut s.max).zip(parts) {
            *sum += p as f64;
            *max = max.max(p);
        }
        s.frames += 1;
        let since = *s.since.get_or_insert(began);
        if now - since < std::time::Duration::from_secs(1) {
            return;
        }
        let n = s.frames.max(1) as f64;
        log::debug!(
            target: "frame",
            "submit split: gpu wait {:.2} (max {:.2}), acquire {:.2} (max {:.2}), record {:.2} (max {:.2}), queue {:.2} (max {:.2}), present {:.2} (max {:.2}) ms over {} frames, {:?}",
            s.sum[0] / n,
            s.max[0],
            s.sum[1] / n,
            s.max[1],
            s.sum[2] / n,
            s.max[2],
            s.sum[3] / n,
            s.max[3],
            s.sum[4] / n,
            s.max[4],
            s.frames,
            vk::PresentModeKHR::from_raw(s.mode)
        );
        *s = SubmitSplit { mode: s.mode, since: Some(now), ..SubmitSplit::default() };
    }

    unsafe fn recreate_swapchain(&mut self) -> Result<(), Error> {
        unsafe {
            let caps = self
                .surface_fn
                .get_physical_device_surface_capabilities(self.pdev, self.surface)
                .map_err(err("surface caps"))?;
            let extent = if caps.current_extent.width != u32::MAX {
                caps.current_extent
            } else {
                vk::Extent2D {
                    width: self
                        .want_size
                        .0
                        .clamp(caps.min_image_extent.width, caps.max_image_extent.width),
                    height: self
                        .want_size
                        .1
                        .clamp(caps.min_image_extent.height, caps.max_image_extent.height),
                }
            };
            // Drawn upright (`transform` below), the picture is the window's way round, whichever
            // way a phone held sideways gives its size.
            let upright = caps
                .supported_transforms
                .contains(vk::SurfaceTransformFlagsKHR::IDENTITY);
            let quarter = caps
                .current_transform
                .intersects(vk::SurfaceTransformFlagsKHR::ROTATE_90 | vk::SurfaceTransformFlagsKHR::ROTATE_270);
            // chiacraft (a22-fixes): pre-rotated (`prerotate`, `core:pre_rotate`): the swapchain
            // at the screen's own size and way round, the game drawing turned into it.
            let turn = {
                use vk::SurfaceTransformFlagsKHR as T;
                let q = match caps.current_transform {
                    t if t == T::ROTATE_90 => 1,
                    t if t == T::ROTATE_180 => 2,
                    t if t == T::ROTATE_270 => 3,
                    _ => 0,
                };
                match self.pre_rotate {
                    1 | 2 if q != 0 && caps.supported_transforms.contains(caps.current_transform) => {
                        Some(if self.pre_rotate == 2 && q != 2 { 4 - q } else { q })
                    }
                    _ => None,
                }
            };
            let (w, h) = self.want_size;
            // Upright, the window's way round; turned a quarter (`prerotate`), the screen's own
            // (native) way round, the other one: Android reports `currentExtent` the window's way
            // round even then (its pre-rotation guide swaps it). Kept the window's way round, a
            // Galaxy A22 drew a portrait layout upside down into a quarter of the screen (12-05).
            let odd = matches!(turn, Some(1 | 3));
            let fix = match turn {
                None => upright && quarter,
                Some(q) => q % 2 == 1,
            };
            let extent = if fix && w > 0 && h > 0 && ((w > h) != (extent.width > extent.height)) != odd {
                vk::Extent2D { width: extent.height, height: extent.width }
            } else {
                extent
            };
            if extent.width == 0 || extent.height == 0 {
                return Ok(());
            }
            self.device.device_wait_idle().ok();

            let formats = self
                .surface_fn
                .get_physical_device_surface_formats(self.pdev, self.surface)
                .map_err(err("surface formats"))?;
            let format = formats
                .iter()
                .find(|f| f.format == vk::Format::B8G8R8A8_SRGB && f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR)
                .or_else(|| {
                    formats
                        .iter()
                        .find(|f| f.format == vk::Format::R8G8B8A8_SRGB)
                })
                .unwrap_or(&formats[0]);
            let modes = self
                .surface_fn
                .get_physical_device_surface_present_modes(self.pdev, self.surface)
                .map_err(err("present modes"))?;
            // Off is as many frames as come: mailbox caps them at the refresh rate on some drivers.
            use vk::PresentModeKHR as P;
            let want = if self.vsync { [P::FIFO; 2] } else { [P::IMMEDIATE, P::MAILBOX] };
            let mode = want
                .into_iter()
                .find(|m| modes.contains(m))
                .unwrap_or(P::FIFO);
            // Drawn upright: a phone held sideways has the compositor turn it, rather than the
            // picture coming out turned (`current_transform` there is a quarter turn).
            let transform = if turn.is_some() || !upright { caps.current_transform } else { vk::SurfaceTransformFlagsKHR::IDENTITY };
            // The check on any machine (`pre_rotate` 3): upside down into an upright swapchain.
            let quarter = turn.unwrap_or(if self.pre_rotate == 3 { 2 } else { 0 });
            // Android's surfaces may offer only `INHERIT`.
            let alpha = [vk::CompositeAlphaFlagsKHR::OPAQUE, vk::CompositeAlphaFlagsKHR::INHERIT]
                .into_iter()
                .find(|&a| caps.supported_composite_alpha.contains(a))
                .unwrap_or(vk::CompositeAlphaFlagsKHR::OPAQUE);
            let mut count =
                if self.swapchain_images > 0 { self.swapchain_images.max(caps.min_image_count) } else { caps.min_image_count + 1 };
            if caps.max_image_count > 0 {
                count = count.min(caps.max_image_count);
            }
            // A resize to the size it already has: remaking it for nothing crashed Intel Arc's driver at start.
            if let Some(sc) = &self.swapchain
                && sc.extent == extent
                && sc.format == format.format
                && sc.mode == mode
                && sc.transform == transform
                && sc.quarter == quarter
            {
                self.dirty_swapchain = false;
                return Ok(());
            }
            self.turned = transform != caps.current_transform;
            // Destroyed before the new one instead of handed over as `old_swapchain`: nothing is in flight after the wait above.
            if let Some(old) = self.swapchain.take() {
                self.destroy_swapchain(old);
            }
            let raw = self
                .swapchain_fn
                .create_swapchain(
                    &vk::SwapchainCreateInfoKHR::default()
                        .surface(self.surface)
                        .min_image_count(count)
                        .image_format(format.format)
                        .image_color_space(format.color_space)
                        .image_extent(extent)
                        .image_array_layers(1)
                        .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC)
                        .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
                        .pre_transform(transform)
                        .composite_alpha(alpha)
                        .present_mode(mode)
                        .clipped(true),
                    None,
                )
                .map_err(err("vkCreateSwapchainKHR"))?;
            let images = self
                .swapchain_fn
                .get_swapchain_images(raw)
                .map_err(err("swapchain images"))?;
            let mut views = Vec::new();
            let mut rendered = Vec::new();
            for &image in &images {
                views.push(
                    self.device
                        .create_image_view(
                            &vk::ImageViewCreateInfo::default()
                                .image(image)
                                .view_type(vk::ImageViewType::TYPE_2D)
                                .format(format.format)
                                .subresource_range(color_range(1)),
                            None,
                        )
                        .map_err(err("swapchain view"))?,
                );
                rendered.push(
                    self.device
                        .create_semaphore(&Default::default(), None)
                        .map_err(err("semaphore"))?,
                );
            }
            log::info!(
                "swapchain {}x{} {:?} {:?} ({} images asked, {} made, the surface's least {}), {:?} on a {:?} screen, drawn turned {} quarter(s)",
                extent.width,
                extent.height,
                format.format,
                mode,
                count,
                images.len(),
                caps.min_image_count,
                transform,
                caps.current_transform,
                quarter
            );
            self.submit_split.mode = mode.as_raw();
            self.swapchain = Some(Swapchain {
                raw,
                layouts: vec![vk::ImageLayout::UNDEFINED; images.len()],
                images,
                views,
                rendered,
                format: format.format,
                extent,
                mode,
                transform,
                quarter,
            });
            self.dirty_swapchain = false;
            Ok(())
        }
    }

    unsafe fn destroy_swapchain(&mut self, sc: Swapchain) {
        unsafe {
            for v in sc.views {
                self.device.destroy_image_view(v, None);
            }
            for s in sc.rendered {
                self.device.destroy_semaphore(s, None);
            }
            self.swapchain_fn.destroy_swapchain(sc.raw, None);
        }
    }

    fn vk_format(&self, f: Format) -> vk::Format {
        match f {
            Format::Rgba8Srgb => vk::Format::R8G8B8A8_SRGB,
            Format::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
            Format::R8Unorm => vk::Format::R8_UNORM,
            Format::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
            Format::Depth32 => DEPTH_FORMAT,
            Format::Surface => self
                .swapchain
                .as_ref()
                .map_or(vk::Format::B8G8R8A8_SRGB, |s| s.format),
        }
    }

    /// The slot's previous submission must be finished before its staging memory or command
    /// buffer is reused. Called lazily so uploads before `begin_frame` are safe too.
    fn ensure_slot_ready(&mut self) {
        let frame = &mut self.frames[self.slot];
        if frame.waited {
            return;
        }
        let started = std::time::Instant::now();
        unsafe {
            self.device
                .wait_for_fences(&[frame.fence], true, u64::MAX)
                .expect("Vulkan frame slot fence wait failed");
        }
        let ready = std::time::Instant::now();
        frame.waited = true;
        frame.staging.current = 0;
        frame.staging.used = 0;
        let early = self.early.len();
        let mut writes = std::mem::take(&mut self.early);
        let mut bytes = std::mem::take(&mut self.early_bytes);
        for (to, payload) in writes.drain(..) {
            let data = match &payload {
                EarlyData::Shared(range) => &bytes[range.clone()],
                EarlyData::Owned(v) => v.as_slice(),
            };
            let src = self.stage(data);
            self.uploads.push(match to {
                Early::Buffer { dst, offset } => Upload::Buffer { src, dst, offset, size: data.len() as u64 },
                Early::Texture { dst, mip } => Upload::Texture { src, dst, mip },
            });
        }
        bytes.clear();
        self.early_bytes = bytes;
        self.early = writes;
        let staged = std::time::Instant::now();
        let frame = &mut self.frames[self.slot];
        self.profile.clear();
        if frame.marks > 1 {
            let mut ts = vec![0u64; frame.marks as usize];
            let first = self.slot as u32 * MAX_MARKS;
            if unsafe {
                self.device
                    .get_query_pool_results(self.queries, first, &mut ts, vk::QueryResultFlags::TYPE_64)
            }
            .is_ok()
            {
                let period = self.ts_period as f64 / 1e6;
                self.profile.resolve(&frame.markers, &ts, period);
            }
        }
        for &pool in &frame.set_pools {
            unsafe {
                self.device
                    .reset_descriptor_pool(pool, vk::DescriptorPoolResetFlags::empty())
            }
            .ok();
        }
        frame.set_pool = 0;
        for f in frame.framebuffers.drain(..) {
            unsafe { self.device.destroy_framebuffer(f, None) };
        }
        let reset = std::time::Instant::now();
        let deferred = std::mem::take(&mut frame.deferred);
        let retired = deferred.len();
        for d in deferred {
            self.destroy_now(d);
        }
        self.rt_slot_ready();
        let finished = std::time::Instant::now();
        self.slot_timing = Some(weft_render::SlotTiming {
            slot: self.slot,
            previous_id: self.profile.id,
            fence_us: (ready - started).as_micros(),
            stage_us: (staged - ready).as_micros(),
            reset_us: (reset - staged).as_micros(),
            retire_us: (finished - reset).as_micros(),
            early_writes: early,
        });
        if finished - started >= std::time::Duration::from_millis(4) {
            let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
            log::debug!(target: "frame", "Vulkan slot {}: fence {:.2} ms, stage {:.2} ms ({early} writes), reset {:.2} ms, retire {:.2} ms ({retired} resources)",
                self.slot, ms(ready - started), ms(staged - ready), ms(reset - staged), ms(finished - reset));
        }
    }

    /// Writes the compiled pipelines out, if any were added: once a frame at most, as a phone's
    /// app may be ended without notice.
    fn save_pipeline_cache(&mut self) {
        // chiacraft (first-compile-4): the last write still going: what was added waits for the
        // next call (its flags left as they are; setting them here saved again every frame).
        if self.cache_saver.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        if let Some(t) = self.cache_saver.take() {
            let _ = t.join();
        }
        let added = std::mem::take(&mut self.cache_dirty)
            | self
                .compiled
                .swap(false, std::sync::atomic::Ordering::Relaxed);
        let Some(file) = self.cache_file.clone().filter(|_| added) else { return };
        let started = std::time::Instant::now();
        let Ok(data) = (unsafe { self.device.get_pipeline_cache_data(self.pipeline_cache) }) else { return };
        let got_ms = started.elapsed().as_secs_f32() * 1000.0;
        let fresh = self.cache_fresh;
        // chiacraft (first-compile-4): written on a thread of its own: 100-200 MB on the frame's
        // thread was most of a warm batch's 50-90 ms merge on the 3060 laptop (fc3ct, 12-04).
        let write = move || {
            let part = file.with_extension("part");
            let written = file
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|_| std::fs::write(&part, &data))
                .and_then(|_| std::fs::rename(&part, &file))
                .and_then(|_| match fresh {
                    true => std::fs::write(file.with_extension("clean"), data.len().to_string()),
                    false => Ok(()),
                });
            if let Err(e) = written {
                log::warn!("{}: {e}", file.display());
            }
        };
        match std::thread::Builder::new()
            .name("pipeline cache".into())
            .spawn(write)
        {
            Ok(t) => self.cache_saver = Some(t),
            Err(e) => log::warn!("pipeline cache not written: {e}"),
        }
        if got_ms > 5.0 {
            log::info!("pipeline cache data taken in {got_ms:.0} ms, written behind");
        }
    }

    /// A set of `layout` from this frame's pools.
    unsafe fn buffer_set(&mut self, layout: vk::DescriptorSetLayout) -> vk::DescriptorSet {
        let layouts = [layout];
        loop {
            let frame = &mut self.frames[self.slot];
            if frame.set_pool == frame.set_pools.len() {
                let mut sizes = vec![
                    vk::DescriptorPoolSize { ty: vk::DescriptorType::STORAGE_BUFFER, descriptor_count: 8192 },
                    vk::DescriptorPoolSize { ty: vk::DescriptorType::UNIFORM_BUFFER, descriptor_count: 1024 },
                ];
                // The TLAS of ray queries (`Cmd::BindAccel`), where the device has them.
                if self.rt.is_some() {
                    sizes.push(vk::DescriptorPoolSize { ty: vk::DescriptorType::ACCELERATION_STRUCTURE_KHR, descriptor_count: 256 });
                }
                let pool = unsafe {
                    self.device.create_descriptor_pool(
                        &vk::DescriptorPoolCreateInfo::default()
                            .pool_sizes(&sizes)
                            .max_sets(2048),
                        None,
                    )
                }
                .expect("descriptor pool");
                frame.set_pools.push(pool);
            }
            let info = vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(frame.set_pools[frame.set_pool])
                .set_layouts(&layouts);
            match unsafe { self.device.allocate_descriptor_sets(&info) } {
                Ok(sets) => return sets[0],
                Err(vk::Result::ERROR_OUT_OF_POOL_MEMORY | vk::Result::ERROR_FRAGMENTED_POOL) => frame.set_pool += 1,
                Err(e) => panic!("allocating a descriptor set: {e:?}"),
            }
        }
    }

    /// Binds the buffers `bound` to pipeline `p`'s set 1, those of its bindings that have one, and
    /// the acceleration structures `accels` (ray queries, `Cmd::BindAccel`) likewise.
    unsafe fn bind_buffers(
        &mut self,
        cmd: vk::CommandBuffer,
        p: u32,
        bound: &[(u32, vk::DescriptorBufferInfo)],
        accels: &[(u32, vk::AccelerationStructureKHR)],
    ) {
        let pl = self.pipelines.get(p);
        if pl.buffers.is_empty() {
            return;
        }
        let (layout, set_layout, bind_point) = (pl.layout, pl.set_layout, pl.bind_point);
        let set = unsafe { self.buffer_set(set_layout) };
        let pl = self.pipelines.get(p);
        let accel = vk::DescriptorType::ACCELERATION_STRUCTURE_KHR;
        // Common raster/compute path. Borrow the live buffer infos until
        // vkUpdateDescriptorSets returns. No temporary heap arrays per draw.
        // Keep the general path for acceleration structures and large layouts.
        if pl.buffers.len() <= 32 && !pl.buffers.iter().any(|&(_, ty)| ty == accel) {
            let mut writes = [vk::WriteDescriptorSet::default(); 32];
            let mut n = 0;
            for &(binding, ty) in &pl.buffers {
                if let Some((_, info)) = bound.iter().find(|x| x.0 == binding) {
                    writes[n] = vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(binding)
                        .descriptor_type(ty)
                        .buffer_info(std::slice::from_ref(info));
                    n += 1;
                }
            }
            unsafe {
                self.device.update_descriptor_sets(&writes[..n], &[]);
                self.device.cmd_bind_descriptor_sets(cmd, bind_point, layout, 1, &[set], &[]);
            }
            return;
        }
        let infos: Vec<_> = pl
            .buffers
            .iter()
            .filter(|&&(_, ty)| ty != accel)
            .filter_map(|&(b, ty)| bound.iter().find(|x| x.0 == b).map(|x| (b, ty, [x.1])))
            .collect();
        let raws: Vec<_> = pl
            .buffers
            .iter()
            .filter(|&&(_, ty)| ty == accel)
            .filter_map(|&(b, _)| accels.iter().find(|x| x.0 == b).map(|x| (b, [x.1])))
            .collect();
        let mut accel_writes: Vec<_> = raws
            .iter()
            .map(|(_, raw)| vk::WriteDescriptorSetAccelerationStructureKHR::default().acceleration_structures(raw))
            .collect();
        let mut writes: Vec<_> = infos
            .iter()
            .map(|(b, ty, info)| {
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(*b)
                    .descriptor_type(*ty)
                    .buffer_info(info)
            })
            .collect();
        for ((b, _), w) in raws.iter().zip(&mut accel_writes) {
            writes.push(
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(*b)
                    .descriptor_type(accel)
                    .descriptor_count(1)
                    .push_next(w),
            );
        }
        unsafe {
            self.device.update_descriptor_sets(&writes, &[]);
            self.device
                .cmd_bind_descriptor_sets(cmd, bind_point, layout, 1, &[set], &[]);
        }
    }

    /// A render pass of these attachments, which stay in their attachment layouts throughout:
    /// barriers around the pass move them.
    fn render_pass(&mut self, key: PassKey) -> vk::RenderPass {
        if let Some(&p) = self.passes.get(&key) {
            return p;
        }
        let mut attachments = Vec::new();
        let mut color_ref = Vec::new();
        for &(format, load) in &key.0 {
            color_ref
                .push(vk::AttachmentReference { attachment: attachments.len() as u32, layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL });
            attachments.push(
                vk::AttachmentDescription::default()
                    .format(format)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .load_op(load)
                    .store_op(vk::AttachmentStoreOp::STORE)
                    .initial_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .final_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL),
            );
        }
        let depth_ref =
            vk::AttachmentReference { attachment: attachments.len() as u32, layout: vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL };
        if let Some(load) = key.1 {
            attachments.push(
                vk::AttachmentDescription::default()
                    .format(DEPTH_FORMAT)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .load_op(load)
                    .store_op(vk::AttachmentStoreOp::STORE)
                    .stencil_load_op(vk::AttachmentLoadOp::DONT_CARE)
                    .stencil_store_op(vk::AttachmentStoreOp::DONT_CARE)
                    .initial_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                    .final_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL),
            );
        }
        let mut subpass = vk::SubpassDescription::default()
            .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
            .color_attachments(&color_ref);
        if key.1.is_some() {
            subpass = subpass.depth_stencil_attachment(&depth_ref);
        }
        let subpasses = [subpass];
        let pass = unsafe {
            self.device.create_render_pass(
                &vk::RenderPassCreateInfo::default()
                    .attachments(&attachments)
                    .subpasses(&subpasses),
                None,
            )
        }
        .expect("vkCreateRenderPass");
        self.passes.insert(key, pass);
        pass
    }

    /// Draws `count` indirect records from `offset`, in one call where the GPU can.
    unsafe fn draw_indirect(&self, cmd: vk::CommandBuffer, buffer: vk::Buffer, offset: u64, count: u32, indexed: bool) {
        let stride = if indexed { size_of::<DrawIndexedArgs>() } else { size_of::<DrawArgs>() } as u32;
        let (calls, per_call) = if self.multi_draw || count <= 1 { (1, count) } else { (count, 1) };
        for i in 0..calls {
            let at = offset + (i * stride) as u64;
            unsafe {
                if indexed {
                    self.device
                        .cmd_draw_indexed_indirect(cmd, buffer, at, per_call, stride);
                } else {
                    self.device
                        .cmd_draw_indirect(cmd, buffer, at, per_call, stride);
                }
            }
        }
    }

    /// Without draws with a count: copies the records of the count draws in the pass starting at
    /// `cmds[0]` into this frame's compacted buffer, zeroing those past their count. Where each
    /// one's copy starts, in order.
    unsafe fn compact_draws(&mut self, cmd: vk::CommandBuffer, cmds: &[Cmd]) -> Vec<u64> {
        let Some(compaction) = self.compaction else { return Vec::new() };
        let (draws, total) = count_draws(cmds);
        if draws.is_empty() {
            return Vec::new();
        }
        let scratch = match self.frames[self.slot].compacted {
            Some((b, size)) if size >= total => b,
            old => {
                if let Some((b, _)) = old {
                    self.destroy_buffer(b);
                }
                let size = total.max(16).next_power_of_two();
                let b = self.create_buffer(size, usage::STORAGE | usage::INDIRECT, "compacted draws");
                self.frames[self.slot].compacted = Some((b, size));
                b
            }
        };
        let pl = self.pipelines.get(compaction.0);
        let (raw, layout) = (pl.raw, pl.layout);
        unsafe {
            // What wrote the counts is done, and so is any draw still reading the copies.
            self.memory_barrier(cmd);
            self.device
                .cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, raw);
            self.device
                .cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::COMPUTE, layout, 0, &[self.global_set], &[]);
            for d in &draws {
                let info = |b: BufferId| vk::DescriptorBufferInfo { buffer: self.buffers.get(b.0).raw, offset: 0, range: vk::WHOLE_SIZE };
                let bound = [(0, info(d.buffer)), (1, info(d.count_buffer)), (2, info(scratch))];
                self.bind_buffers(cmd, compaction.0, &bound, &[]);
                let bytes: Vec<u8> = d.args.iter().flat_map(|a| a.to_ne_bytes()).collect();
                self.device
                    .cmd_push_constants(cmd, layout, vk::ShaderStageFlags::ALL, 0, &bytes);
                self.device.cmd_dispatch(cmd, d.max.div_ceil(64), 1, 1);
            }
            self.memory_barrier(cmd);
        }
        draws.iter().map(|d| d.at).collect()
    }

    /// Frees `d` once the GPU is done with it: after the next wait on this slot's fence. That wait
    /// must not be one still to come for the submission before (a destroy between `end_frame` and
    /// `begin_frame`, like an asset reload's): it would only cover the frame two back, and the one
    /// just submitted could still be drawing with `d` when it goes (a GPU fault, which hangs the
    /// whole screen on Apple GPUs). So the slot is made ready first, as uploads do.
    fn defer(&mut self, d: Deferred) {
        self.ensure_slot_ready();
        self.frames[self.slot].deferred.push(d);
    }

    fn destroy_now(&mut self, d: Deferred) {
        unsafe {
            match d {
                Deferred::Buffer(b, a) => {
                    self.device.destroy_buffer(b, None);
                    self.allocator.free(a).ok();
                }
                Deferred::Texture(image, view, a, index) => {
                    if index != u32::MAX {
                        let info = [vk::DescriptorImageInfo::default()
                            .image_view(self.blank_view)
                            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
                        let write = vk::WriteDescriptorSet::default()
                            .dst_set(self.global_set)
                            .dst_binding(0)
                            .dst_array_element(index)
                            .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                            .image_info(&info);
                        self.device.update_descriptor_sets(&[write], &[]);
                        self.free_tex.push(index);
                    }
                    self.device.destroy_image_view(view, None);
                    self.device.destroy_image(image, None);
                    self.allocator.free(a).ok();
                }
                Deferred::Layer(view, slot, layer) => {
                    self.device.destroy_image_view(view, None);
                    let page = self
                        .pages
                        .as_mut()
                        .and_then(|p| if slot == nobindless::BLOCK_SLOT { p.blocks.as_mut() } else { p.shared.get_mut(&slot) });
                    if let Some(p) = page {
                        p.free.push(layer);
                    }
                }
                Deferred::OwnPage(image, view, array_view, a, slot) => {
                    self.device.destroy_image_view(array_view, None);
                    self.device.destroy_image_view(view, None);
                    self.device.destroy_image(image, None);
                    self.allocator.free(a).ok();
                    if let Some(p) = self.pages.as_mut() {
                        p.free_slots.push(slot);
                    }
                }
                Deferred::Pipeline(p, l, s) => {
                    self.device.destroy_pipeline(p, None);
                    self.device.destroy_pipeline_layout(l, None);
                    self.device.destroy_descriptor_set_layout(s, None);
                }
                Deferred::Accel(raw, buffer, alloc) => self.destroy_accel_now(raw, buffer, alloc),
            }
        }
    }

    /// Copies `data` into this frame's upload memory: (chunk, offset).
    fn stage(&mut self, data: &[u8]) -> (u32, u64) {
        self.ensure_slot_ready();
        let size = data.len() as u64;
        let frame = &mut self.frames[self.slot];
        let st = &mut frame.staging;
        let mut offset = (st.used + 15) & !15;
        if st
            .chunks
            .get(st.current)
            .is_none_or(|c| offset + size > c.2)
        {
            // Move on to the next chunk that fits, making one if none does.
            if !st.chunks.is_empty() {
                st.current += 1;
            }
            while st.chunks.get(st.current).is_some_and(|c| size > c.2) {
                st.current += 1;
            }
            if st.current >= st.chunks.len() {
                let chunk = size.max(st.chunks.last().map_or(8 << 20, |c| c.2 * 2));
                let (buffer, alloc) = raw_buffer(
                    &self.device,
                    &mut self.allocator,
                    self.spill,
                    chunk,
                    vk::BufferUsageFlags::TRANSFER_SRC,
                    MemoryLocation::CpuToGpu,
                    "staging",
                );
                st.chunks.push((buffer, alloc, chunk));
                st.current = st.chunks.len() - 1;
            }
            offset = 0;
        }
        let c = &mut st.chunks[st.current];
        c.1.mapped_slice_mut().unwrap()[offset as usize..(offset + size) as usize].copy_from_slice(data);
        st.used = offset + size;
        (st.current as u32, offset)
    }

    unsafe fn barrier_image(
        &self,
        cmd: vk::CommandBuffer,
        image: vk::Image,
        range: vk::ImageSubresourceRange,
        old: vk::ImageLayout,
        new: vk::ImageLayout,
    ) {
        let ((src_stage, src_access), (dst_stage, dst_access)) = (layout_stages(old, true), layout_stages(new, false));
        let b = [vk::ImageMemoryBarrier::default()
            .src_access_mask(src_access)
            .dst_access_mask(dst_access)
            .old_layout(old)
            .new_layout(new)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image)
            .subresource_range(range)];
        unsafe {
            self.device
                .cmd_pipeline_barrier(cmd, src_stage, dst_stage, vk::DependencyFlags::empty(), &[], &[], &b)
        };
    }

    unsafe fn memory_barrier(&self, cmd: vk::CommandBuffer) {
        let b = [vk::MemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
            .dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE | vk::AccessFlags::HOST_READ)];
        unsafe {
            self.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::PipelineStageFlags::ALL_COMMANDS | vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &b,
                &[],
                &[],
            )
        };
    }

    /// Orders copies: those recorded after it start once those before it are written.
    unsafe fn copy_barrier(&self, cmd: vk::CommandBuffer) {
        let b = [vk::MemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)];
        let copy = vk::PipelineStageFlags::TRANSFER;
        unsafe {
            self.device
                .cmd_pipeline_barrier(cmd, copy, copy, vk::DependencyFlags::empty(), &b, &[], &[])
        };
    }

    unsafe fn record_uploads(&mut self, cmd: vk::CommandBuffer) {
        if self.uploads.is_empty() {
            return;
        }
        unsafe {
            self.memory_barrier(cmd);
            let chunks: Vec<vk::Buffer> = self.frames[self.slot]
                .staging
                .chunks
                .iter()
                .map(|c| c.0)
                .collect();
            let mut uploads = std::mem::take(&mut self.uploads);
            // Byte ranges copied into each buffer since the last barrier. Copies are unordered
            // without one, so a later write to the same bytes could land first and be overwritten
            // by the older data; a copy that overlaps one of these waits for them. Keyed by
            // (buffer, start) to the end; the ranges never overlap, so only the one starting
            // last before a copy's end can overlap it.
            let mut written: std::collections::BTreeMap<(u32, u64), u64> = Default::default();
            // Batch consecutive, independent regions for one pair of buffers.
            // Flush before any overlapping write, texture operation or source
            // chunk change. Keep the range history across batches.
            let mut regions = [vk::BufferCopy::default(); 64];
            let mut pending = uploads.drain(..).peekable();
            while let Some(u) = pending.next() {
                match u {
                    Upload::Buffer { src, dst, offset, size } => {
                        let Some(Some(b)) = self.buffers.items.get(dst as usize) else { continue };
                        let staging = chunks[src.0 as usize];
                        let mut n = 0;
                        let mut next = (src.1, offset, size);
                        loop {
                            let (src_offset, dst_offset, size) = next;
                            let end = dst_offset + size;
                            if written.range(..(dst, end)).next_back()
                                .is_some_and(|(&(d, _), &e)| d == dst && e > dst_offset)
                            {
                                if n > 0 {
                                    self.device.cmd_copy_buffer(cmd, staging, b.raw, &regions[..n]);
                                    n = 0;
                                }
                                self.copy_barrier(cmd);
                                written.clear();
                            }
                            written.insert((dst, dst_offset), end);
                            regions[n] = vk::BufferCopy { src_offset, dst_offset, size };
                            n += 1;
                            let Some(Upload::Buffer { src: from, dst: to, offset, size }) = pending.peek() else { break };
                            if n == regions.len() || *to != dst || from.0 != src.0 {
                                break;
                            }
                            next = (from.1, *offset, *size);
                            pending.next();
                        }
                        self.device.cmd_copy_buffer(cmd, staging, b.raw, &regions[..n]);
                    }
                    Upload::Texture { src, dst, mip } => {
                        let staging = chunks[src.0 as usize];
                        let src = src.1;
                        let Some(Some(t)) = self.textures.items.get(dst as usize) else { continue };
                        let mut range = color_range(t.desc.mips);
                        range.base_array_layer = t.layer;
                        let (image, layout) = (t.image, t.layout);
                        self.barrier_image(cmd, image, range, layout, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
                        let region = [vk::BufferImageCopy::default()
                            .buffer_offset(src)
                            .image_subresource(vk::ImageSubresourceLayers {
                                aspect_mask: vk::ImageAspectFlags::COLOR,
                                mip_level: mip,
                                base_array_layer: t.layer,
                                layer_count: 1,
                            })
                            .image_extent(vk::Extent3D {
                                width: (t.desc.width >> mip).max(1),
                                height: (t.desc.height >> mip).max(1),
                                depth: 1,
                            })];
                        self.device
                            .cmd_copy_buffer_to_image(cmd, staging, image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &region);
                        self.barrier_image(
                            cmd,
                            image,
                            range,
                            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                        );
                        self.textures.get_mut(dst).layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
                    }
                    Upload::InitTexture(id) => {
                        let Some(Some(t)) = self.textures.items.get(id as usize) else { continue };
                        if t.layout != vk::ImageLayout::UNDEFINED {
                            continue;
                        }
                        let depth = t.desc.format == Format::Depth32;
                        let (range, new) = if depth {
                            (depth_range(), vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                        } else {
                            (color_range(t.desc.mips), vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                        };
                        let image = t.image;
                        self.barrier_image(cmd, image, range, vk::ImageLayout::UNDEFINED, new);
                        self.textures.get_mut(id).layout = new;
                    }
                    Upload::InitPage { image, layers, mips } => {
                        let mut range = color_range(mips);
                        range.layer_count = layers;
                        self.barrier_image(cmd, image, range, vk::ImageLayout::UNDEFINED, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                    }
                }
            }
            drop(pending);
            // Keep ordinary streaming capacity without pinning a loading spike.
            if uploads.capacity() <= 16384 {
                self.uploads = uploads;
            }
            self.memory_barrier(cmd);
        }
    }
}

fn color_range(mips: u32) -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: mips,
        base_array_layer: 0,
        layer_count: 1,
    }
}

fn depth_range() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::DEPTH,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: 1,
    }
}

/// Whether the fragment entry `entry` of `shader` has an output at `@location(location)`.
fn writes_location(shader: &Shader, entry: &str, location: u32) -> bool {
    let m = &shader.module;
    let Some(ep) = m
        .entry_points
        .iter()
        .find(|e| e.name == entry && e.stage == naga::ShaderStage::Fragment)
    else {
        return false;
    };
    let Some(result) = &ep.function.result else { return false };
    let at = |b: &Option<naga::Binding>| matches!(b, Some(naga::Binding::Location { location: l, .. }) if *l == location);
    if at(&result.binding) {
        return true;
    }
    match &m.types[result.ty].inner {
        naga::TypeInner::Struct { members, .. } => members.iter().any(|mb| at(&mb.binding)),
        _ => false,
    }
}

/// The memory types off the GPU's own heaps, as a mask of their indices: system memory on a
/// discrete GPU, none where the GPU shares the system's memory.
fn spill_types(mem: &vk::PhysicalDeviceMemoryProperties) -> u32 {
    (0..mem.memory_type_count)
        .filter(|&i| {
            let heap = mem.memory_heaps[mem.memory_types[i as usize].heap_index as usize];
            !heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL)
        })
        .fold(0, |m, i| m | 1 << i)
}

/// Allocates for `desc`. When the GPU's memory is full, a GPU-only allocation goes to system memory
/// (`spill`), which the GPU reads over the bus: slower, but the game goes on instead of stopping.
fn allocate(allocator: &mut Allocator, desc: &AllocationCreateDesc, spill: u32) -> gpu_allocator::Result<Allocation> {
    match allocator.allocate(desc) {
        Err(gpu_allocator::AllocationError::OutOfMemory)
            if desc.location == MemoryLocation::GpuOnly && desc.requirements.memory_type_bits & spill != 0 =>
        {
            log::warn!(
                target: "vulkan",
                "GPU memory is full: {} ({} bytes) goes to system memory",
                desc.name,
                desc.requirements.size
            );
            let mut desc = desc.clone();
            desc.requirements.memory_type_bits &= spill;
            desc.location = MemoryLocation::Unknown;
            allocator.allocate(&desc)
        }
        r => r,
    }
}

fn raw_buffer(
    device: &ash::Device,
    allocator: &mut Allocator,
    spill: u32,
    size: u64,
    usage: vk::BufferUsageFlags,
    location: MemoryLocation,
    name: &str,
) -> (vk::Buffer, Allocation) {
    try_raw_buffer(device, allocator, spill, size, usage, location, name)
        .unwrap_or_else(|e| panic!("allocating {size} bytes for {name}: {e}"))
}

fn try_raw_buffer(
    device: &ash::Device,
    allocator: &mut Allocator,
    spill: u32,
    size: u64,
    usage: vk::BufferUsageFlags,
    location: MemoryLocation,
    name: &str,
) -> Result<(vk::Buffer, Allocation), String> {
    unsafe {
        let buffer = device
            .create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(size.max(16))
                    .usage(usage),
                None,
            )
            .map_err(|e| e.to_string())?;
        let requirements = device.get_buffer_memory_requirements(buffer);
        let desc =
            AllocationCreateDesc { name, requirements, location, linear: true, allocation_scheme: AllocationScheme::GpuAllocatorManaged };
        let alloc = match allocate(allocator, &desc, spill) {
            Ok(alloc) => alloc,
            Err(e) => {
                device.destroy_buffer(buffer, None);
                return Err(e.to_string());
            }
        };
        if let Err(e) = device.bind_buffer_memory(buffer, alloc.memory(), alloc.offset()) {
            device.destroy_buffer(buffer, None);
            let _ = allocator.free(alloc);
            return Err(e.to_string());
        }
        Ok((buffer, alloc))
    }
}

/// Marks `NonUniform` each sampled image made of a texture that is: naga 30 marks only the texture,
/// and the rule wants the operand the sampling reads. NVIDIA doesn't mind; Mali samples zeros.
/// chiacraft (shader-compile, 11-29): `WEFT_SPIRV_SALT=<text>` puts an `OpSourceExtension "salt <text>"`
/// (debug information: nothing the GPU runs changes) into every module, so the driver's own
/// shader cache misses and a timing run compiles cold. NVIDIA's Vulkan cache on Windows ignores
/// `__GL_SHADER_DISK_CACHE_PATH` and its folder is held open, so this is the one way to time a
/// cold compile of shaders it has already seen. Unset, nothing changes.
fn spirv_salt(words: &mut Vec<u32>) {
    static SALT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let Some(salt) = SALT.get_or_init(|| {
        std::env::var("WEFT_SPIRV_SALT")
            .ok()
            .filter(|s| !s.is_empty())
    }) else {
        return;
    };
    // The debug section starts after the capabilities, extensions, imports, memory model, entry
    // points and execution modes.
    const HEAD: [u32; 7] = [17, 10, 11, 14, 15, 16, 331];
    let mut at = 5;
    while at < words.len() && HEAD.contains(&(words[at] & 0xffff)) {
        let count = (words[at] >> 16) as usize;
        if count == 0 {
            return;
        }
        at += count;
    }
    let mut text = format!("salt {salt}").into_bytes();
    text.push(0);
    text.resize(text.len().div_ceil(4) * 4, 0);
    let mut inst = vec![(((1 + text.len() / 4) as u32) << 16) | 4];
    inst.extend(
        text.chunks(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])),
    );
    words.splice(at..at, inst);
}

fn non_uniform_samples(words: &mut Vec<u32>) {
    const DECORATE: u32 = 71;
    const SAMPLED_IMAGE: u32 = 86;
    const NON_UNIFORM: u32 = 5300;
    // After the five words of the header: (word count << 16 | opcode) and the operands.
    let mut marked = Vec::new();
    let mut add = Vec::new();
    let mut first_decoration = None;
    let mut at = 5;
    while at < words.len() {
        let (count, op) = ((words[at] >> 16) as usize, words[at] & 0xffff);
        if count == 0 {
            return;
        }
        let operands = &words[at + 1..(at + count).min(words.len())];
        match op {
            DECORATE => {
                first_decoration.get_or_insert(at);
                if operands.get(1) == Some(&NON_UNIFORM) {
                    marked.push(operands[0]);
                }
            }
            // Result type, result, image, sampler.
            SAMPLED_IMAGE if operands.len() == 4 && marked.contains(&operands[2]) => add.push(operands[1]),
            _ => {}
        }
        at += count;
    }
    let Some(first) = first_decoration else { return };
    let new: Vec<u32> = add
        .iter()
        .flat_map(|&id| [3 << 16 | DECORATE, id, NON_UNIFORM])
        .collect();
    words.splice(first..first, new);
}

fn compare_op(c: Compare) -> vk::CompareOp {
    match c {
        Compare::Always => vk::CompareOp::ALWAYS,
        Compare::Greater => vk::CompareOp::GREATER,
        Compare::GreaterEqual => vk::CompareOp::GREATER_OR_EQUAL,
        Compare::Less => vk::CompareOp::LESS,
        Compare::LessEqual => vk::CompareOp::LESS_OR_EQUAL,
        Compare::Equal => vk::CompareOp::EQUAL,
    }
}

impl VulkanBackend {
    /// `Cmd::Upscale`: the inputs made shader-readable, the output `GENERAL` (DLSS writes it as a
    /// storage image), the upscaler run, or the colour scaled up plainly if it could not, and the
    /// output left shader-readable for the effects.
    unsafe fn record_upscale(&mut self, cmd: vk::CommandBuffer, images: [TextureId; 4], guides: [TextureId; 4], params: &UpscaleParams) {
        let readable = |b: &mut Self, t: TextureId| {
            let tex = b.textures.get(t.0);
            let (image, was, depth) = (tex.image, tex.layout, tex.desc.format == Format::Depth32);
            if was != vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL {
                let range = if depth { depth_range() } else { color_range(1) };
                unsafe { b.barrier_image(cmd, image, range, was, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL) };
                b.textures.get_mut(t.0).layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
            }
        };
        let [color, depth, motion, output] = images;
        for t in [color, depth, motion]
            .into_iter()
            .chain(guides.into_iter().filter(|g| *g != NO_TEXTURE))
        {
            readable(self, t);
        }
        let out = self.textures.get(output.0);
        let (out_image, out_was) = (out.image, out.layout);
        // The whole output is written: what was in it doesn't matter.
        unsafe { self.barrier_image(cmd, out_image, color_range(1), vk::ImageLayout::UNDEFINED, vk::ImageLayout::GENERAL) };
        let _ = out_was;
        self.textures.get_mut(output.0).layout = vk::ImageLayout::GENERAL;
        let describe = |b: &Self, t: TextureId| {
            let tex = b.textures.get(t.0);
            upscale::Image {
                image: tex.image,
                view: tex.view,
                memory: unsafe { tex.alloc.memory() },
                layout: tex.layout,
                format: b.vk_format(tex.desc.format),
                width: tex.desc.width,
                height: tex.desc.height,
                usage: tex.usage,
            }
        };
        let guide = |b: &Self, t: TextureId| (t != NO_TEXTURE).then(|| describe(b, t));
        let inputs = upscale::Inputs {
            color: describe(self, color),
            depth: describe(self, depth),
            motion: describe(self, motion),
            output: describe(self, output),
            normals: guide(self, guides[0]),
            albedo: guide(self, guides[1]),
            specular: guide(self, guides[2]),
            hit_distance: guide(self, guides[3]),
        };
        let done = match self.upscaler.as_mut() {
            Some(u) => unsafe { u.record(cmd, &inputs, params) },
            None => false,
        };
        if !done {
            // The colour scaled up to the output, filtered: the frame still has its picture.
            let (src, sw, sh) = (inputs.color.image, inputs.color.width, inputs.color.height);
            let (dw, dh) = (inputs.output.width, inputs.output.height);
            unsafe {
                self.barrier_image(
                    cmd,
                    src,
                    color_range(1),
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                );
                self.barrier_image(cmd, out_image, color_range(1), vk::ImageLayout::GENERAL, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
                let layers = vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                };
                let region = vk::ImageBlit {
                    src_subresource: layers,
                    src_offsets: [vk::Offset3D::default(), vk::Offset3D { x: sw as i32, y: sh as i32, z: 1 }],
                    dst_subresource: layers,
                    dst_offsets: [vk::Offset3D::default(), vk::Offset3D { x: dw as i32, y: dh as i32, z: 1 }],
                };
                self.device.cmd_blit_image(
                    cmd,
                    src,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    out_image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[region],
                    vk::Filter::LINEAR,
                );
                self.barrier_image(
                    cmd,
                    src,
                    color_range(1),
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                );
                self.barrier_image(
                    cmd,
                    out_image,
                    color_range(1),
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                );
            }
        } else {
            // DLSS's compute writes, then the effects sample it.
            unsafe {
                self.barrier_image(cmd, out_image, color_range(1), vk::ImageLayout::GENERAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            };
        }
        self.textures.get_mut(output.0).layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
    }

    fn make_texture(&mut self, desc: &TextureDesc, label: &str, extra: vk::ImageUsageFlags) -> TextureId {
        self.make_texture_format(desc, label, extra, self.vk_format(desc.format))
    }

    fn make_texture_format(&mut self, desc: &TextureDesc, label: &str, extra: vk::ImageUsageFlags, format: vk::Format) -> TextureId {
        let depth = desc.format == Format::Depth32;
        // Depth is also sampled: screen effects read how far each pixel is (it stays bindless,
        // read in SHADER_READ_ONLY_OPTIMAL between the passes that draw into it).
        let usage = if depth {
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_SRC
        } else {
            let mut u = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
            if desc.render_target {
                u |= vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC;
            }
            u | extra
        };
        if self.pages.is_some() && !depth && !desc.render_target && extra.is_empty() {
            return self.make_layer(desc, label, format, usage);
        }
        unsafe {
            let image = self
                .device
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(format)
                        .extent(vk::Extent3D { width: desc.width, height: desc.height, depth: 1 })
                        .mip_levels(desc.mips)
                        .array_layers(1)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .tiling(vk::ImageTiling::OPTIMAL)
                        .usage(usage),
                    None,
                )
                .expect("vkCreateImage");
            let requirements = self.device.get_image_memory_requirements(image);
            let alloc_desc = AllocationCreateDesc {
                name: label,
                requirements,
                location: MemoryLocation::GpuOnly,
                linear: false,
                allocation_scheme: AllocationScheme::GpuAllocatorManaged,
            };
            let alloc =
                allocate(&mut self.allocator, &alloc_desc, self.spill).unwrap_or_else(|e| panic!("allocating texture {label}: {e}"));
            self.device
                .bind_image_memory(image, alloc.memory(), alloc.offset())
                .expect("bind image memory");
            let range = if depth { depth_range() } else { color_range(desc.mips) };
            let view = self
                .device
                .create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .format(format)
                        .subresource_range(range),
                    None,
                )
                .expect("vkCreateImageView");

            let mut array_view = vk::ImageView::null();
            let index = if let Some(pages) = self.pages.as_mut() {
                match pages.take_slot(label, pages::SlotKind::Own) {
                    Some(slot) => {
                        array_view = self
                            .device
                            .create_image_view(
                                &vk::ImageViewCreateInfo::default()
                                    .image(image)
                                    .view_type(vk::ImageViewType::TYPE_2D_ARRAY)
                                    .format(format)
                                    .subresource_range(range),
                                None,
                            )
                            .expect("vkCreateImageView");
                        pages.show(slot, array_view);
                        pages::Pages::index(slot, 0)
                    }
                    None => pages::Pages::index(pages.blank_slot, 0),
                }
            } else {
                let index = self.free_tex.pop().unwrap_or_else(|| {
                    self.next_tex += 1;
                    self.next_tex - 1
                });
                assert!(index < MAX_TEXTURES, "more than {MAX_TEXTURES} textures");
                let info = [vk::DescriptorImageInfo::default()
                    .image_view(view)
                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
                let write = vk::WriteDescriptorSet::default()
                    .dst_set(self.global_set)
                    .dst_binding(0)
                    .dst_array_element(index)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .image_info(&info);
                self.device.update_descriptor_sets(&[write], &[]);
                index
            };
            let id = self.textures.insert(Texture {
                image,
                view,
                alloc,
                desc: desc.clone(),
                layout: vk::ImageLayout::UNDEFINED,
                index,
                usage,
                layer: 0,
                shared: false,
                array_view,
            });
            self.uploads.push(Upload::InitTexture(id));
            TextureId(id)
        }
    }

    /// chiacraft (no-bindless-phones): a page's image of `layers` layers and its 2D array view,
    /// every layer made readable before any write to it (`Upload::InitPage`).
    unsafe fn make_page(
        &mut self,
        desc: &TextureDesc,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
        layers: u32,
        label: &str,
    ) -> (vk::Image, vk::ImageView, Allocation) {
        unsafe {
            let image = self
                .device
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(format)
                        .extent(vk::Extent3D { width: desc.width, height: desc.height, depth: 1 })
                        .mip_levels(desc.mips)
                        .array_layers(layers)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .tiling(vk::ImageTiling::OPTIMAL)
                        .usage(usage),
                    None,
                )
                .expect("vkCreateImage");
            let requirements = self.device.get_image_memory_requirements(image);
            let name = format!("page {}x{} ({label})", desc.width, desc.height);
            let alloc_desc = AllocationCreateDesc {
                name: &name,
                requirements,
                location: MemoryLocation::GpuOnly,
                linear: false,
                allocation_scheme: AllocationScheme::GpuAllocatorManaged,
            };
            let alloc =
                allocate(&mut self.allocator, &alloc_desc, self.spill).unwrap_or_else(|e| panic!("allocating texture page {name}: {e}"));
            self.device
                .bind_image_memory(image, alloc.memory(), alloc.offset())
                .expect("bind image memory");
            let mut range = color_range(desc.mips);
            range.layer_count = layers;
            let view = self
                .device
                .create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(vk::ImageViewType::TYPE_2D_ARRAY)
                        .format(format)
                        .subresource_range(range),
                    None,
                )
                .expect("vkCreateImageView");
            self.uploads
                .push(Upload::InitPage { image, layers, mips: desc.mips });
            (image, view, alloc)
        }
    }

    /// chiacraft (no-bindless-phones): a texture as a layer of a page of its size (`pages.rs`), a
    /// new page made when its size's are full.
    fn make_layer(&mut self, desc: &TextureDesc, label: &str, format: vk::Format, usage: vk::ImageUsageFlags) -> TextureId {
        let key = (desc.width, desc.height, desc.mips, format);
        let texel = match desc.format {
            Format::R8Unorm => 1,
            Format::Rgba16Float => 8,
            _ => 4,
        };
        let pages = self.pages.as_mut().unwrap();
        // The block page first (`Paged::blocks`), made with the first block texture.
        let in_blocks = pages.wants_block(label, key);
        if in_blocks && pages.blocks.is_none() {
            let layers = pages.block_layers();
            let (image, view, alloc) = unsafe { self.make_page(desc, format, usage, layers, label) };
            let pages = self.pages.as_mut().unwrap();
            pages.blocks = Some(pages::Page { image, view, alloc, free: (0..layers).rev().collect() });
            pages.block_key = Some(key);
            pages.show(nobindless::BLOCK_SLOT, view);
            log::info!("texture pages: block page {}x{} x{} mips, {layers} layers ({label})", desc.width, desc.height, desc.mips);
        }
        let pages = self.pages.as_mut().unwrap();
        let block_layer = if in_blocks { pages.blocks.as_mut().and_then(|p| p.free.pop()) } else { None };
        let (slot, layer) = match block_layer
            .map(|l| (nobindless::BLOCK_SLOT, l))
            .or_else(|| pages.free_layer(key))
        {
            Some(at) => at,
            None => {
                let layers = pages.layers_for(key, texel);
                let kind = if desc.mips > 1 { pages::SlotKind::World } else { pages::SlotKind::Gui };
                let Some(slot) = pages.take_slot(label, kind) else {
                    // No slot left: a texture of its own that draws as the blank.
                    let t = self.make_texture(desc, label, vk::ImageUsageFlags::TRANSFER_SRC);
                    return t;
                };
                let (image, view, alloc) = unsafe { self.make_page(desc, format, usage, layers, label) };
                let pages = self.pages.as_mut().unwrap();
                pages
                    .shared
                    .insert(slot, pages::Page { image, view, alloc, free: (1..layers).rev().collect() });
                pages.by_key.entry(key).or_default().push(slot);
                pages.show(slot, view);
                log::debug!("texture page {slot}: {}x{} x{} mips, {layers} layers", desc.width, desc.height, desc.mips);
                (slot, 0)
            }
        };
        let pages = self.pages.as_ref().unwrap();
        let image = if slot == nobindless::BLOCK_SLOT { pages.blocks.as_ref().unwrap().image } else { pages.shared[&slot].image };
        let mut range = color_range(desc.mips);
        range.base_array_layer = layer;
        let view = unsafe {
            self.device
                .create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .format(format)
                        .subresource_range(range),
                    None,
                )
                .expect("vkCreateImageView")
        };
        let id = self.textures.insert(Texture {
            image,
            view,
            alloc: Allocation::default(),
            desc: desc.clone(),
            // `InitPage` (queued before any write to it) made every layer readable.
            layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            index: pages::Pages::index(slot, layer),
            usage,
            layer,
            shared: true,
            array_view: vk::ImageView::null(),
        });
        TextureId(id)
    }

    /// `create_pipeline`, with `extra` color images after the motion image (`create_pipeline_mrt`).
    fn create_pipeline_with(&mut self, desc: &PipelineDesc, extra: &[Format]) -> Result<PipelineId, Error> {
        let id = self.create_pipeline_plain(desc, extra)?;
        // chiacraft (a22-fixes): one that may draw into the swapchain keeps what its turned copy
        // needs (`prerotate`), only while pre-rotation is on.
        if self.pre_rotate != 0 && desc.color == Some(Format::Surface) {
            let shader = self
                .src_shaders
                .entry(desc.shader.hash)
                .or_insert_with(|| {
                    std::sync::Arc::new(SrcShader {
                        module: desc.shader.module.clone(),
                        hash: desc.shader.hash,
                        push_constant_size: desc.shader.push_constant_size,
                        buffers: desc.shader.buffers.clone(),
                    })
                })
                .clone();
            self.surface_src.insert(
                id.0,
                SurfaceSrc {
                    shader,
                    label: desc.label.to_string(),
                    vertex: desc.vertex.to_string(),
                    fragment: desc.fragment.map(str::to_string),
                    color: desc.color,
                    depth: desc.depth,
                    blend: desc.blend,
                    cull_back: desc.cull_back,
                    topology: desc.topology,
                    motion: desc.motion,
                    extra: extra.to_vec(),
                },
            );
        }
        Ok(id)
    }

    /// chiacraft (a22-fixes): pipeline `p`'s copy turned `quarter` quarter turns for a swapchain
    /// of `native` pixels (`prerotate`), made the first time it is asked for; `p` itself where it
    /// has none (it doesn't draw into the swapchain) or the copy can't be made.
    fn turned_pipeline(&mut self, p: u32, quarter: u32, native: (u32, u32)) -> u32 {
        let key = (p, quarter, native.0, native.1);
        if let Some(&t) = self.turned_pipes.get(&key) {
            return t;
        }
        let Some(src) = self.surface_src.get(&p) else { return p };
        let made = prerotate::rotate(&src.shader.module, &src.vertex, src.fragment.as_deref(), quarter, native).and_then(|module| {
            let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                .validate(&module)
                .map_err(|e| format!("{e:?}"))?;
            Ok(Shader {
                mesh_variant: None,
                module,
                info,
                hash: src.shader.hash ^ (0x7072_6572_6f74_0000 | (u64::from(quarter) << 32) | u64::from(native.0 ^ (native.1 << 16))),
                push_constant_size: src.shader.push_constant_size,
                buffers: src.shader.buffers.clone(),
            })
        });
        let label = format!("{} (turned {quarter})", src.label);
        let t = match made {
            Ok(shader) => {
                let (vertex, fragment, extra) = (src.vertex.clone(), src.fragment.clone(), src.extra.clone());
                let desc = PipelineDesc {
                    label: &label,
                    shader: &shader,
                    vertex: &vertex,
                    fragment: fragment.as_deref(),
                    color: src.color,
                    depth: src.depth,
                    blend: src.blend,
                    cull_back: src.cull_back,
                    topology: src.topology,
                    motion: src.motion,
                };
                match self.create_pipeline_plain(&desc, &extra) {
                    Ok(id) => id.0,
                    Err(e) => {
                        log::warn!("{label}: {}; drawn unturned", e.0);
                        p
                    }
                }
            }
            Err(e) => {
                log::warn!("{label}: {e}; drawn unturned");
                p
            }
        };
        self.turned_pipes.insert(key, t);
        t
    }

    fn create_pipeline_plain(&mut self, desc: &PipelineDesc, extra: &[Format]) -> Result<PipelineId, Error> {
        // chiacraft (first-compile-3): built behind already: taken as it is.
        if !self.made_behind.is_empty() {
            let ident = pipeline_ident(desc, extra);
            if let Some(i) = self.made_behind.iter().position(|m| m.ident == ident) {
                let m = self.made_behind.swap_remove(i);
                self.make_stats.0 += 1;
                return Ok(PipelineId(self.pipelines.insert(Pipeline {
                    raw: m.raw,
                    layout: m.layout,
                    set_layout: m.set_layout,
                    bind_point: vk::PipelineBindPoint::GRAPHICS,
                    buffers: m.buffers,
                })));
            }
        }
        weft_render::compiling(&desc.label);
        let prep = std::time::Instant::now();
        let p = self.prepare_pipeline(desc, extra);
        let p = p.inspect_err(|_| weft_render::compiling(""))?;
        let made = std::time::Instant::now();
        let result = unsafe { build_pipeline(&self.device, self.pipeline_cache, &p) };
        weft_render::compiling("");
        slow_make(&desc.label, made);
        self.make_stats.0 += 1;
        self.make_stats.1 += (made - prep).as_secs_f32();
        self.make_stats.2 += made.elapsed().as_secs_f32();
        unsafe { p.destroy_modules(&self.device) };
        let raw = result.map_err(|e| Error(format!("pipeline {}: {e:?}", desc.label)))?;
        self.cache_dirty = true;
        Ok(PipelineId(self.pipelines.insert(Pipeline {
            raw,
            layout: p.layout,
            set_layout: p.set_layout,
            bind_point: vk::PipelineBindPoint::GRAPHICS,
            buffers: p.buffers,
        })))
    }

    /// What a graphics pipeline needs from the backend (SPIR-V, layout, render pass), made here so
    /// that `build_pipeline` can run on any thread.
    /// `descs` made ready for `warm_batch`; one that fails is left out (it compiles when made).
    /// chiacraft: each one tagged with its set (`weft_render::crumb::tag_next`, one per desc or
    /// one for all), for the crash breadcrumb.
    fn prepare_warm(&mut self, descs: &[PipelineDesc], extras: &[&[Format]]) -> Vec<PreparedPipeline> {
        let tags = weft_render::crumb::take_tags();
        let t0 = std::time::Instant::now();
        self.spirv_ahead(descs);
        let spirv_ms = t0.elapsed().as_secs_f32() * 1000.0;
        // chiacraft (first-compile): each fragment's guess, once (`compile_gate::enter` keys it).
        let mut guesses = std::collections::HashMap::new();
        let prepared = descs
            .iter()
            .enumerate()
            .filter_map(|(i, d)| {
                let mut p = self
                    .prepare_pipeline(d, extras.get(i).copied().unwrap_or(&[]))
                    .map_err(|e| log::warn!("warming {}: {}", d.label, e.0))
                    .ok()?;
                p.tag = if tags.len() == descs.len() { tags.get(i) } else { tags.first() }.cloned();
                p.ident = pipeline_ident(d, extras.get(i).copied().unwrap_or(&[]));
                // chiacraft: its memory guess for `compile_gate`, and its fragment's key there: the
                // first pipeline of a fragment to start carries the guess, whichever it is (a second
                // one waits for the driver's compile or finds it cached).
                // chiacraft (joinclient, 12-05): keyed by the fragment's SPIR-V where it is kept, not
                // the shader's source hash. A rescan that changes the source but not the SPIR-V (the
                // engine's own set again when a cold pack is held) made the same fragments new to the
                // gate: jc_c's 39 engine pipelines, all found in the driver's cache (0.0 s of
                // compiling), waited 9.4 s for memory behind the pack's first compile, the join too.
                let main = d.fragment.unwrap_or(d.vertex);
                let stage = if d.fragment.is_some() { naga::ShaderStage::Fragment } else { naga::ShaderStage::Vertex };
                let words = self
                    .spirv_kept
                    .lock()
                    .unwrap()
                    .0
                    .get(&(d.shader.hash, stage, main.to_string()))
                    .cloned();
                p.key = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    match &words {
                        Some(w) => (w.as_slice(), main).hash(&mut h),
                        None => (d.shader.hash, main).hash(&mut h),
                    }
                    h.finish().max(1)
                };
                p.guess = *guesses.entry(p.key).or_insert_with(|| {
                    std::iter::once(d.vertex)
                        .chain(d.fragment)
                        .map(|e| entry_size(&self.sizes_kept, d.shader, e))
                        .sum::<u64>()
                        * compile_gate::BYTES_PER_EXPRESSION
                });
                Some(p)
            })
            .collect::<Vec<_>>();
        // chiacraft (first-compile-4): what preparing costs the thread that asks (the frame).
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        if ms > 5.0 {
            log::info!("warm of {} pipelines prepared in {ms:.0} ms (SPIR-V {spirv_ms:.0} ms)", descs.len());
        }
        prepared
    }

    /// After `warm_batch`: its caches merged into the kept one, what it took logged, its parts
    /// destroyed.
    fn finish_warm(&mut self, done: WarmDone) {
        let WarmDone { own, made, mut took, prepared, threads, started } = done;
        let merge = std::time::Instant::now();
        if !own.is_empty() {
            if let Err(e) = unsafe { self.device.merge_pipeline_caches(self.pipeline_cache, &own) } {
                log::warn!("merging the warmed pipelines: {e:?}");
            }
            for c in &own {
                unsafe { self.device.destroy_pipeline_cache(*c, None) };
            }
            let ms = merge.elapsed().as_secs_f32() * 1000.0;
            if ms > 5.0 {
                log::info!("{} thread caches merged in {ms:.0} ms", own.len());
            }
        }
        if !prepared.is_empty() {
            self.cache_dirty = true;
            took.sort_by(|a, b| b.0.total_cmp(&a.0));
            let name = |i: usize| prepared[i].name();
            // chiacraft: the sets the batch held (`weft_render::crumb::WarmTag`).
            let mut sets: Vec<String> = Vec::new();
            for t in prepared.iter().filter_map(|p| p.tag.as_ref()) {
                let t = t.to_string();
                if !sets.contains(&t) {
                    sets.push(t);
                }
            }
            let sets = if sets.is_empty() { String::new() } else { format!(" [{}]", sets.join("; ")) };
            let slowest: Vec<String> = took
                .iter()
                .take(5)
                .map(|&(t, i)| format!("{} {t:.1} s", name(i)))
                .collect();
            log::info!(
                "warmed {} pipelines{sets} in {:.1} s on {} threads ({:.1} s of compiling; slowest {})",
                prepared.len(),
                started.elapsed().as_secs_f32(),
                threads,
                took.iter().map(|t| t.0).sum::<f32>(),
                slowest.join(", ")
            );
            // Every pipeline over a second, in the order asked (for finding what a driver is slow
            // to compile).
            let mut all: Vec<_> = took.iter().filter(|t| t.0 >= 1.0).collect();
            all.sort_by_key(|t| t.1);
            let all: Vec<String> = all
                .iter()
                .map(|&&(t, i)| format!("#{i} {} {t:.1}", name(i)))
                .collect();
            if !all.is_empty() {
                log::info!("warmed pipelines over 1 s: {}", all.join(", "));
            }
            // chiacraft: what `compile_gate` saw: the biggest guesses, the commit, the starts it held.
            let compile_gate::Stats { held, peak, peak_guessed, ceiling, idle } = compile_gate::take_stats();
            // chiacraft (gate-cache-probe): those of this warm found without a ticket, and the rest.
            let (hits, misses) = probe_stats();
            let mut guesses: Vec<(u64, usize)> = prepared
                .iter()
                .enumerate()
                .map(|(i, p)| (p.guess, i))
                .collect();
            guesses.sort_by_key(|a| std::cmp::Reverse(a.0));
            let biggest: Vec<String> = guesses
                .iter()
                .take(3)
                .map(|&(g, i)| format!("{} ~{:.1} GB", name(i), compile_gate::gb(g)))
                .collect();
            // chiacraft (first-compile): what the compiles really took against their guesses at
            // the peak (the guess's calibration on this machine's driver).
            log::info!(
                "warm memory: peak commit {:.1} GB under a {:.1} GB ceiling ({:.1} GB over the idle {:.1} GB, ~{:.1} GB guessed in flight then), {held} starts held, {hits} found in the cache alone and {misses} compiled; biggest guesses {}",
                compile_gate::gb(peak),
                compile_gate::gb(ceiling),
                compile_gate::gb(peak.saturating_sub(idle)),
                compile_gate::gb(idle),
                compile_gate::gb(peak_guessed),
                biggest.join(", ")
            );
        }
        let now = std::time::Instant::now();
        for (i, p) in prepared.into_iter().enumerate() {
            unsafe { p.destroy_modules(&self.device) };
            // chiacraft (first-compile-3): one it built is kept with its layouts (`made_behind`).
            if let Some(&(_, raw)) = made.iter().find(|m| m.0 == i) {
                self.made_behind.push(MadeBehind {
                    ident: p.ident,
                    raw,
                    layout: p.layout,
                    set_layout: p.set_layout,
                    buffers: p.buffers,
                    at: now,
                });
                continue;
            }
            unsafe {
                self.device.destroy_pipeline_layout(p.layout, None);
                self.device
                    .destroy_descriptor_set_layout(p.set_layout, None);
            }
        }
        // chiacraft: on disk now, not at the next present: a driver that crashes compiling the
        // next batch (NVIDIA's compiler on a fresh RTX 3070, 11-29) keeps what this one compiled.
        self.save_pipeline_cache();
    }

    /// The kept pipeline cache's data, for a warm's thread caches to start from (none for an empty
    /// batch, or on MoltenVK: `seed_warms`).
    /// chiacraft (first-compile-5): the cache a `precompile` thread compiles into (`compute_cache`,
    /// made seeded from the kept one when none is), with the flag it sets when it compiled
    /// something new; the kept cache itself on MoltenVK (no seeds) or if none could be made.
    fn compute_cache_for_precompile(&mut self) -> (vk::PipelineCache, Option<std::sync::Arc<std::sync::atomic::AtomicBool>>) {
        if let Some((c, new)) = &self.compute_cache {
            return (*c, Some(new.clone()));
        }
        // With one running in the kept cache, the rest go there too (merged by nobody).
        if !self.seed_warms || self.compiling.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            return (self.pipeline_cache, None);
        }
        let seeded = std::time::Instant::now();
        let seed = self.pipeline_cache_seed(1);
        let info = vk::PipelineCacheCreateInfo::default().initial_data(&seed);
        let Ok(c) = (unsafe { self.device.create_pipeline_cache(&info, None) }) else {
            return (self.pipeline_cache, None);
        };
        let ms = seeded.elapsed().as_secs_f32() * 1000.0;
        if ms > 5.0 {
            log::info!("compute cache seeded with {:.0} MB in {ms:.0} ms", seed.len() as f32 / 1e6);
        }
        let new = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.compute_cache = Some((c, new.clone()));
        (c, Some(new))
    }

    /// chiacraft (first-compile-5): `compute_cache` into the kept cache once no `precompile` thread
    /// is at it, if they compiled anything new (all found in the seed: nothing to add). Main thread.
    fn merge_compute_cache(&mut self) {
        if self.compute_cache.is_none() || self.compiling.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            return;
        }
        let (c, new) = self.compute_cache.take().unwrap();
        if new.load(std::sync::atomic::Ordering::Relaxed) {
            let merge = std::time::Instant::now();
            if let Err(e) = unsafe { self.device.merge_pipeline_caches(self.pipeline_cache, &[c]) } {
                log::warn!("merging the computes compiled ahead: {e:?}");
            }
            self.cache_dirty = true;
            log::info!("computes compiled ahead merged into the kept cache in {:.0} ms", merge.elapsed().as_secs_f32() * 1000.0);
        }
        unsafe { self.device.destroy_pipeline_cache(c, None) };
    }

    fn pipeline_cache_seed(&self, pipelines: usize) -> Vec<u8> {
        if pipelines == 0 || !self.seed_warms {
            return Vec::new();
        }
        unsafe { self.device.get_pipeline_cache_data(self.pipeline_cache) }.unwrap_or_default()
    }

    fn prepare_pipeline(&mut self, desc: &PipelineDesc, extra: &[Format]) -> Result<PreparedPipeline, Error> {
        let mesh = desc.shader.module.entry_points.iter().any(|e| e.name == desc.vertex && e.stage == naga::ShaderStage::Mesh);
        if mesh && self.mesh_fn.is_none() {
            return Err(Error("mesh shaders unavailable".into()));
        }
        let stage = if mesh { naga::ShaderStage::Mesh } else { naga::ShaderStage::Vertex };
        let vs = self.spirv(desc.shader, stage, desc.vertex)?;
        let fs = match desc.fragment {
            Some(f) => match self.spirv(desc.shader, naga::ShaderStage::Fragment, f) {
                Ok(m) => Some(m),
                Err(e) => {
                    unsafe { self.device.destroy_shader_module(vs, None) };
                    return Err(e);
                }
            },
            None => None,
        };
        let (layout, set_layout, buffers) = self.layout_for(desc.shader)?;
        let blend_attachment = {
            let a = vk::PipelineColorBlendAttachmentState::default().color_write_mask(vk::ColorComponentFlags::RGBA);
            match desc.blend {
                Blend::None => a,
                Blend::Alpha => a
                    .blend_enable(true)
                    .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
                    .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                    .color_blend_op(vk::BlendOp::ADD)
                    .src_alpha_blend_factor(vk::BlendFactor::ONE)
                    .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                    .alpha_blend_op(vk::BlendOp::ADD),
                Blend::Premultiplied => a
                    .blend_enable(true)
                    .src_color_blend_factor(vk::BlendFactor::ONE)
                    .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                    .color_blend_op(vk::BlendOp::ADD)
                    .src_alpha_blend_factor(vk::BlendFactor::ONE)
                    .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                    .alpha_blend_op(vk::BlendOp::ADD),
                Blend::Additive => a
                    .blend_enable(true)
                    .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
                    .dst_color_blend_factor(vk::BlendFactor::ONE)
                    .color_blend_op(vk::BlendOp::ADD)
                    .src_alpha_blend_factor(vk::BlendFactor::ZERO)
                    .dst_alpha_blend_factor(vk::BlendFactor::ONE)
                    .alpha_blend_op(vk::BlendOp::ADD),
                Blend::AlphaOver => a
                    .blend_enable(true)
                    .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
                    .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                    .color_blend_op(vk::BlendOp::ADD)
                    .src_alpha_blend_factor(vk::BlendFactor::ZERO)
                    .dst_alpha_blend_factor(vk::BlendFactor::ONE)
                    .alpha_blend_op(vk::BlendOp::ADD),
                Blend::NoColor => a.color_write_mask(vk::ColorComponentFlags::empty()),
            }
        };
        // The motion image (`PipelineDesc::motion`): written, never blended, by a fragment entry
        // with a `@location(1)` output; left as it is by the rest.
        let written = |location: u32| {
            if desc
                .fragment
                .is_some_and(|f| writes_location(desc.shader, f, location))
            {
                vk::ColorComponentFlags::RGBA
            } else {
                vk::ColorComponentFlags::empty()
            }
        };
        let mut attachments = vec![blend_attachment, vk::PipelineColorBlendAttachmentState::default().color_write_mask(written(1))];
        // The extra color images (`create_pipeline_mrt`) after the motion image, at location 2 on:
        // written by a fragment entry with that output, never blended.
        for i in 0..extra.len() {
            attachments.push(vk::PipelineColorBlendAttachmentState::default().color_write_mask(written(2 + i as u32)));
        }
        let count = match (desc.color.is_some(), desc.motion) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => 2 + extra.len(),
        };
        attachments.truncate(count);
        // Any pass of the same formats will do for drawing with it.
        let load = vk::AttachmentLoadOp::LOAD;
        let colors: Vec<_> = desc
            .color
            .into_iter()
            .chain(desc.motion.then_some(MOTION_FORMAT))
            .chain(extra.iter().copied())
            .take(count)
            .map(|f| (self.vk_format(f), load))
            .collect();
        let pass = self.render_pass((colors, desc.depth.map(|_| load)));
        Ok(PreparedPipeline {
            mesh,
            vs,
            fs,
            vs_name: CString::new(desc.vertex).unwrap(),
            fs_name: CString::new(desc.fragment.unwrap_or("main")).unwrap(),
            topology: desc.topology,
            cull_back: desc.cull_back,
            depth: desc.depth,
            attachments,
            layout,
            set_layout,
            buffers,
            pass,
            guess: 0,
            key: 0,
            ident: 0,
            tag: None,
        })
    }

    fn spirv(&self, shader: &Shader, stage: naga::ShaderStage, entry: &str) -> Result<vk::ShaderModule, Error> {
        let key = (shader.hash, stage, entry.to_string());
        let kept = self.spirv_kept.lock().unwrap().0.get(&key).cloned();
        let words = match kept {
            Some(w) => w,
            None => {
                let w = std::sync::Arc::new(Self::spirv_words(shader, stage, entry)?);
                let mut k = self.spirv_kept.lock().unwrap();
                if k.1 > SPIRV_KEEP {
                    *k = Default::default();
                }
                k.1 += w.len() * 4;
                k.0.insert(key, w.clone());
                w
            }
        };
        unsafe {
            self.device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
                .map_err(err("shader module"))
        }
    }

    /// chiacraft: the SPIR-V `descs` need and `spirv_kept` lacks, written on several threads at
    /// once (each a whole pack shader's walk) and kept, so preparing a warm on the main thread
    /// only finds it: an RT or preset switch spent 335-490 ms there on the 5090 (s1, 11-29).
    fn spirv_ahead(&self, descs: &[PipelineDesc]) {
        let mut todo: Vec<(&Shader, naga::ShaderStage, &str)> = Vec::new();
        for d in descs {
            todo.push((d.shader, naga::ShaderStage::Vertex, d.vertex));
            if let Some(f) = d.fragment {
                todo.push((d.shader, naga::ShaderStage::Fragment, f));
            }
        }
        spirv_ahead_into(&self.spirv_kept, todo);
    }

    fn spirv_words(shader: &Shader, stage: naga::ShaderStage, entry: &str) -> Result<Vec<u32>, Error> {
        let mut options = naga::back::spv::Options::default();
        options.lang_version = if shader.module.entry_points.iter().any(|e| e.stage == naga::ShaderStage::Mesh) {
            (1, 5)
        } else {
            (1, 3)
        };
        // The prelude's samplers, group 0 bindings 1 to 4, are a set of their own here.
        for binding in 1..5 {
            options.binding_map.insert(
                naga::ResourceBinding { group: 0, binding },
                naga::back::spv::BindingInfo { descriptor_set: SAMPLER_SET, binding: binding - 1, binding_array_size: None },
            );
        }
        options.force_loop_bounding = false;
        let pipeline = naga::back::spv::PipelineOptions { shader_stage: stage, entry_point: entry.to_string() };
        // chiacraft (no-bindless-phones): rewritten for texture pages where the GPU has no
        // descriptor indexing (`nobindless.rs`).
        if let Some(paged) = nobindless::paged() {
            nobindless::block_binding(&mut options.binding_map);
            let (module, info, direct) =
                nobindless::rewrite(&shader.module, &shader.info, stage, paged).map_err(|e| Error(format!("pages for {entry}: {e}")))?;
            if direct != [0; 2] {
                log::debug!("pages for {entry} ({stage:?}): {direct:?} reads (samples, queries) with a varying index read directly");
            }
            let mut words = naga::back::spv::write_vec(&module, &info, &options, Some(&pipeline))
                .map_err(|e| Error(format!("SPIR-V for {entry}: {e}")))?;
            nobindless::strip_non_uniform(&mut words);
            spirv_salt(&mut words);
            return Ok(words);
        }
        let mut words = naga::back::spv::write_vec(&shader.module, &shader.info, &options, Some(&pipeline))
            .map_err(|e| Error(format!("SPIR-V for {entry}: {e}")))?;
        non_uniform_samples(&mut words);
        spirv_salt(&mut words);
        Ok(words)
    }

    fn layout_for(&self, shader: &Shader) -> Result<(vk::PipelineLayout, vk::DescriptorSetLayout, Vec<(u32, vk::DescriptorType)>), Error> {
        let buffers: Vec<(u32, vk::DescriptorType)> = shader
            .buffers
            .iter()
            .map(|&(b, kind)| {
                let ty = match kind {
                    BufferKind::Uniform => vk::DescriptorType::UNIFORM_BUFFER,
                    BufferKind::Accel => vk::DescriptorType::ACCELERATION_STRUCTURE_KHR,
                    _ => vk::DescriptorType::STORAGE_BUFFER,
                };
                (b, ty)
            })
            .collect();
        let bindings: Vec<_> = buffers
            .iter()
            .map(|&(b, ty)| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(b)
                    .descriptor_type(ty)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::ALL)
            })
            .collect();
        unsafe {
            let set_layout = self
                .device
                .create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None)
                .map_err(err("buffer set layout"))?;
            let sets = [self.global_layout, set_layout, self.sampler_layout];
            let ranges = [vk::PushConstantRange { stage_flags: vk::ShaderStageFlags::ALL, offset: 0, size: shader.push_constant_size }];
            let mut info = vk::PipelineLayoutCreateInfo::default().set_layouts(&sets);
            if shader.push_constant_size > 0 {
                info = info.push_constant_ranges(&ranges);
            }
            let layout = self
                .device
                .create_pipeline_layout(&info, None)
                .map_err(err("pipeline layout"))?;
            Ok((layout, set_layout, buffers))
        }
    }
}

/// A graphics pipeline's parts made by `VulkanBackend::prepare_pipeline`: plain handles and data,
/// so `build_pipeline` can run on another thread (`warm_pipelines`).
struct PreparedPipeline {
    mesh: bool,
    vs: vk::ShaderModule,
    fs: Option<vk::ShaderModule>,
    vs_name: CString,
    fs_name: CString,
    topology: Topology,
    cull_back: bool,
    depth: Option<DepthState>,
    attachments: Vec<vk::PipelineColorBlendAttachmentState>,
    layout: vk::PipelineLayout,
    set_layout: vk::DescriptorSetLayout,
    buffers: Vec<(u32, vk::DescriptorType)>,
    pass: vk::RenderPass,
    /// chiacraft: what compiling it is guessed to commit (`compile_gate`); 0 outside a warm.
    guess: u64,
    /// chiacraft (first-compile): its fragment's key for `compile_gate` (the driver compiles a
    /// fragment once and a second pipeline with it waits for it); 0 outside a warm.
    key: u64,
    /// chiacraft (first-compile-3): `pipeline_ident` of its desc; 0 outside a warm.
    ident: u64,
    /// chiacraft: the set it was warmed for (`weft_render::crumb::tag_next`), for the crash
    /// breadcrumb.
    tag: Option<weft_render::crumb::WarmTag>,
}

impl PreparedPipeline {
    /// `vs/fs`, as the warm logs name it.
    fn name(&self) -> String {
        format!(
            "{}/{}",
            self.vs_name.to_string_lossy(),
            self.fs
                .map_or("-".into(), |_| self.fs_name.to_string_lossy())
        )
    }

    unsafe fn destroy_modules(&self, device: &ash::Device) {
        unsafe {
            device.destroy_shader_module(self.vs, None);
            if let Some(fs) = self.fs {
                device.destroy_shader_module(fs, None);
            }
        }
    }
}

/// How many times the size it had from nothing the pipeline cache may grow before a start begins
/// it again.
const CACHE_GROWTH: u64 = 3;

/// A pipeline cache this size or smaller is always kept (`CACHE_GROWTH`). A start from nothing that
/// left a shader pack out keeps only the engine's sets, so the pack's growth past it looked like
/// waste: a Pixel 10 (12-03) dropped its 17 MB cache (5 MB from nothing) and compiled the pack's
/// 15 minutes again at every start. The cases the growth rule is for were 172 and 545 MB.
const CACHE_FLOOR: u64 = 64 << 20;

/// The pipeline cache's size when it was last written by a start that began it from nothing
/// (`vulkan_pipelines.clean` beside `file`).
fn clean_size(file: &std::path::Path) -> Option<u64> {
    std::fs::read_to_string(file.with_extension("clean"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// A batch `warm_batch` compiled: the caches it compiled into (to merge into the kept one),
/// each pipeline's seconds by its place in `prepared`, and `prepared` (destroyed by
/// `VulkanBackend::finish_warm`).
/// chiacraft (first-compile-3): a pipeline a batch warming behind built (`VulkanBackend::made_behind`).
struct MadeBehind {
    ident: u64,
    raw: vk::Pipeline,
    layout: vk::PipelineLayout,
    set_layout: vk::DescriptorSetLayout,
    buffers: Vec<(u32, vk::DescriptorType)>,
    at: std::time::Instant,
}

/// How long a pipeline built behind waits to be taken (`VulkanBackend::made_behind`).
const MADE_BEHIND_KEEP: std::time::Duration = std::time::Duration::from_secs(180);

/// chiacraft (first-compile-3): everything a graphics pipeline is made from, so one built behind
/// is handed out only for the very same.
fn pipeline_ident(desc: &PipelineDesc, extra: &[Format]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (desc.shader.hash, desc.vertex, desc.fragment, desc.cull_back, desc.motion).hash(&mut h);
    format!("{:?} {:?} {:?} {:?} {:?}", desc.color, desc.depth, desc.blend, desc.topology, extra).hash(&mut h);
    h.finish()
}

struct WarmDone {
    own: Vec<vk::PipelineCache>,
    /// chiacraft (first-compile-3): what a batch warming behind built, by its index in `prepared`.
    made: Vec<(usize, vk::Pipeline)>,
    took: Vec<(f32, usize)>,
    prepared: Vec<PreparedPipeline>,
    threads: usize,
    started: std::time::Instant,
}

/// chiacraft: SPIR-V kept by (shader hash, stage, entry point): `VulkanBackend::spirv_kept`.
type SpirvKept = HashMap<(u64, naga::ShaderStage, String), std::sync::Arc<Vec<u32>>>;

/// chiacraft: the SPIR-V of `todo` (shader, stage, entry point) that `kept` lacks, written on
/// several threads at once (each a whole pack shader's walk) and kept, so preparing a warm on the
/// main thread only finds it: an RT or preset switch spent 335-490 ms there on the 5090 (s1,
/// 11-29). `VulkanBackend::spirv_ahead`, and `WarmPrep::prep` on a thread of the caller's
/// (first-compile-4).
fn spirv_ahead_into(kept: &std::sync::Mutex<(SpirvKept, usize)>, todo: Vec<(&Shader, naga::ShaderStage, &str)>) {
    let todo: Vec<_> = {
        let kept = kept.lock().unwrap();
        let mut left: Vec<(&Shader, naga::ShaderStage, &str)> = Vec::new();
        for (shader, stage, entry) in todo {
            let key = (shader.hash, stage, entry.to_string());
            if !kept.0.contains_key(&key)
                && !left
                    .iter()
                    .any(|t| t.0.hash == shader.hash && t.1 == stage && t.2 == entry)
            {
                left.push((shader, stage, entry));
            }
        }
        left
    };
    if todo.is_empty() {
        return;
    }
    let threads = warm_threads(todo.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let written = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(&(shader, stage, entry)) = todo.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    if let Ok(w) = VulkanBackend::spirv_words(shader, stage, entry) {
                        written
                            .lock()
                            .unwrap()
                            .push(((shader.hash, stage, entry.to_string()), std::sync::Arc::new(w)));
                    }
                }
            });
        }
    });
    let mut k = kept.lock().unwrap();
    for (key, w) in written.into_inner().unwrap() {
        if k.1 > SPIRV_KEEP {
            *k = Default::default();
        }
        k.1 += w.len() * 4;
        k.0.insert(key, w);
    }
}

/// chiacraft (first-compile-4): `compile_gate::inlined_size` of `shader`'s `entry`, kept in `kept`
/// (a walk of a pack's whole fragment entry each time a warm guessed it).
fn entry_size(kept: &std::sync::Mutex<HashMap<(u64, String), u64>>, shader: &Shader, entry: &str) -> u64 {
    let key = (shader.hash, entry.to_string());
    if let Some(&n) = kept.lock().unwrap().get(&key) {
        return n;
    }
    let n = compile_gate::inlined_size(&shader.module, entry);
    let mut k = kept.lock().unwrap();
    if k.len() > 4096 {
        k.clear();
    }
    k.insert(key, n);
    n
}

/// chiacraft (first-compile-4): `Backend::warm_prep` here: the SPIR-V and the guesses' sizes of
/// a shader's entries, made on the caller's thread into the backend's kept ones.
struct VkWarmPrep {
    spirv: std::sync::Arc<std::sync::Mutex<(SpirvKept, usize)>>,
    sizes: std::sync::Arc<std::sync::Mutex<HashMap<(u64, String), u64>>>,
}

impl weft_render::WarmPrep for VkWarmPrep {
    fn prep(&self, shader: &Shader, entries: &[&str]) {
        let todo: Vec<(&Shader, naga::ShaderStage, &str)> = entries
            .iter()
            .filter_map(|&e| {
                shader
                    .module
                    .entry_points
                    .iter()
                    .find(|p| p.name == e)
                    .map(|p| (shader, p.stage, e))
            })
            .collect();
        for &(_, _, e) in &todo {
            entry_size(&self.sizes, shader, e);
        }
        spirv_ahead_into(&self.spirv, todo);
    }
}

/// chiacraft: how many bytes of SPIR-V `VulkanBackend::spirv_kept` keeps before starting again.
const SPIRV_KEEP: usize = 96 << 20;

fn warm_threads(n: usize) -> usize {
    std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 16)
        .min(n.max(1))
}

/// Compiles `prepared` on `threads` threads, each into a pipeline cache of its own, keeping no
/// pipeline: what stays is the driver's compiled code in those caches. MoltenVK holds a pipeline
/// cache's lock while it compiles into it, so threads sharing one compiled one at a time (the
/// Mac: 63 s to 44 s only). Without caches of their own the threads share `shared` (none when
/// null).
/// chiacraft: a pipeline made where it is asked for (the main thread, not a warm) that took over
/// 0.3 s, logged by name: what a swap or a reload still compiles cold, to be warmed ahead.
fn slow_make(label: &str, made: std::time::Instant) {
    let took = made.elapsed().as_secs_f32();
    if took > 0.3 {
        log::info!("pipeline {label} made in {took:.1} s (not warmed)");
    }
}

#[allow(clippy::too_many_arguments)]
fn warm_batch(
    device: &ash::Device,
    shared: vk::PipelineCache,
    seed: &[u8],
    prepared: Vec<PreparedPipeline>,
    threads: usize,
    started: std::time::Instant,
    stop: Option<&std::sync::atomic::AtomicBool>,
    count: Option<&std::sync::atomic::AtomicUsize>,
    quiet: Option<fn()>,
    keep: bool,
) -> WarmDone {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let took = std::sync::Mutex::new(Vec::new());
    let made = std::sync::Mutex::new(Vec::new());
    // chiacraft: each thread's cache starts from the kept one's data (`seed`), else a warm never
    // finds what is already compiled and recompiles all of it (11-29: a pack swap on the 5090
    // compiled its 22 pipelines again for 276 s, on the main thread, after warming them behind).
    let own: Vec<vk::PipelineCache> = (0..threads.min(prepared.len()))
        .filter_map(|_| {
            let info = vk::PipelineCacheCreateInfo::default().initial_data(seed);
            unsafe { device.create_pipeline_cache(&info, None) }
                .or_else(|_| unsafe { device.create_pipeline_cache(&Default::default(), None) })
                .ok()
        })
        .collect();
    let caches = if own.is_empty() && !prepared.is_empty() { vec![shared] } else { own.clone() };
    std::thread::scope(|scope| {
        for &cache in &caches {
            let (next, took, prepared, made) = (&next, &took, &prepared, &made);
            scope.spawn(move || {
                if let Some(start) = quiet {
                    start();
                }
                loop {
                    if stop.is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed)) {
                        break;
                    }
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(p) = prepared.get(i) else { break };
                    // chiacraft: the crash breadcrumb (`weft_render::crumb`): a driver compiler
                    // that faults here is named in the report, and its set left out next start.
                    // Behind, a pack's or a traced set's pipelines are logged as they start too.
                    let name = p.name();
                    // chiacraft: only as many at once as the memory holds (`compile_gate`).
                    // The engine's own world set (a world opens on it) before a pack's.
                    let first = p
                        .tag
                        .as_ref()
                        .is_none_or(|t| t.shaders == "engine" && t.set == weft_render::crumb::SET_PLAIN);
                    let lane = if first { compile_gate::Lane::World } else { compile_gate::Lane::Rest };
                    // chiacraft (gate-cache-probe, 12-07): first asked of the cache alone; found, it
                    // needs no ticket (it commits next to nothing). The gate charged every one its
                    // full compile: on the laptop lodall's 31 world pipelines, all in the cache
                    // (3.0 s of work), waited 8.4 s for memory after a preset change (12-07, la2).
                    let one = std::time::Instant::now();
                    let probed = if weft_render::crumb::cache_probe() && CACHE_CONTROL.load(std::sync::atomic::Ordering::Relaxed) {
                        weft_render::crumb::compiling(&name, p.tag.as_ref());
                        let r =
                            unsafe { build_pipeline_with(device, cache, p, vk::PipelineCreateFlags::FAIL_ON_PIPELINE_COMPILE_REQUIRED) };
                        weft_render::crumb::done();
                        match r {
                            Ok(raw) if raw != vk::Pipeline::null() => {
                                PROBE_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                Some(raw)
                            }
                            _ => {
                                PROBE_MISSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                None
                            }
                        }
                    } else {
                        None
                    };
                    if let Some(raw) = probed {
                        took.lock().unwrap().push((one.elapsed().as_secs_f32(), i));
                        if let Some(c) = count {
                            c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        if keep {
                            made.lock().unwrap().push((i, raw));
                        } else {
                            unsafe { device.destroy_pipeline(raw, None) };
                        }
                        continue;
                    }
                    let Some(_ticket) = compile_gate::enter(p.guess, p.key, lane, &name, stop) else { break };
                    // Flushed: a driver that aborts (LLVM out of memory, a fail-fast no handler sees,
                    // 3060 Laptop 11-29) still leaves the line in logs/latest.log.
                    if stop.is_some()
                        && let Some(t) = p
                            .tag
                            .as_ref()
                            .filter(|t| t.set != weft_render::crumb::SET_PLAIN || t.shaders != "engine")
                    {
                        log::info!("compiling #{i} {name} [{t}] behind");
                        log::logger().flush();
                    }
                    weft_render::crumb::compiling(&name, p.tag.as_ref());
                    let fail = weft_render::crumb::test_fault(&name, p.tag.as_ref());
                    let one = std::time::Instant::now();
                    let built = if fail { Err(vk::Result::ERROR_UNKNOWN) } else { unsafe { build_pipeline(device, cache, p) } };
                    weft_render::crumb::done();
                    took.lock().unwrap().push((one.elapsed().as_secs_f32(), i));
                    if let Some(c) = count {
                        c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    match built {
                        Ok(raw) if keep => made.lock().unwrap().push((i, raw)),
                        Ok(raw) => unsafe { device.destroy_pipeline(raw, None) },
                        Err(e) => {
                            log::warn!("warming a pipeline: {e:?} ({name})");
                            // chiacraft: the driver gave up on this set: the engine leaves it out.
                            if let Some(t) = p
                                .tag
                                .as_ref()
                                .filter(|_| weft_render::crumb::gave_up(e.as_raw()))
                            {
                                weft_render::crumb::failed(t, &format!("{e:?} compiling {name}"));
                            }
                        }
                    }
                }
            });
        }
    });
    WarmDone { own, made: made.into_inner().unwrap(), took: took.into_inner().unwrap(), prepared, threads: caches.len(), started }
}

/// `vkCreateGraphicsPipelines` for `p`: where the driver compiles (MoltenVK: SPIRV-Cross to MSL,
/// then Metal's compiler, seconds for a big shader pack). The pipeline cache is internally
/// synchronized, so this may run on several threads at once.
unsafe fn build_pipeline(device: &ash::Device, cache: vk::PipelineCache, p: &PreparedPipeline) -> Result<vk::Pipeline, vk::Result> {
    unsafe { build_pipeline_with(device, cache, p, vk::PipelineCreateFlags::empty()) }
}

/// chiacraft (gate-cache-probe): the device has `pipelineCreationCacheControl` on.
static CACHE_CONTROL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// chiacraft (gate-cache-probe): warm pipelines found in the cache alone, and those that needed a
/// compile, since the last `probe_stats`.
static PROBE_HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static PROBE_MISSES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn probe_stats() -> (u32, u32) {
    (PROBE_HITS.swap(0, std::sync::atomic::Ordering::Relaxed), PROBE_MISSES.swap(0, std::sync::atomic::Ordering::Relaxed))
}

/// `build_pipeline` with `flags` (`FAIL_ON_PIPELINE_COMPILE_REQUIRED`: the cache's, or null).
unsafe fn build_pipeline_with(
    device: &ash::Device,
    cache: vk::PipelineCache,
    p: &PreparedPipeline,
    flags: vk::PipelineCreateFlags,
) -> Result<vk::Pipeline, vk::Result> {
    let mut stages = vec![
        vk::PipelineShaderStageCreateInfo::default()
            .stage(if p.mesh { vk::ShaderStageFlags::MESH_EXT } else { vk::ShaderStageFlags::VERTEX })
            .module(p.vs)
            .name(&p.vs_name),
    ];
    if let Some(fs) = p.fs {
        stages.push(
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(fs)
                .name(&p.fs_name),
        );
    }
    let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
    let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(match p.topology {
        Topology::Triangles => vk::PrimitiveTopology::TRIANGLE_LIST,
        Topology::Lines => vk::PrimitiveTopology::LINE_LIST,
    });
    let viewport = vk::PipelineViewportStateCreateInfo::default()
        .viewport_count(1)
        .scissor_count(1);
    let raster = vk::PipelineRasterizationStateCreateInfo::default()
        .polygon_mode(vk::PolygonMode::FILL)
        .cull_mode(if p.cull_back { vk::CullModeFlags::BACK } else { vk::CullModeFlags::NONE })
        .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
        .line_width(1.0);
    let multisample = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let depth = match p.depth {
        Some(d) => vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(true)
            .depth_write_enable(d.write)
            .depth_compare_op(compare_op(d.compare)),
        None => vk::PipelineDepthStencilStateCreateInfo::default(),
    };
    let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&p.attachments);
    let dynamic = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
    let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic);
    let info = vk::GraphicsPipelineCreateInfo::default()
        .flags(flags)
        .stages(&stages)
        .vertex_input_state(&vertex_input)
        .input_assembly_state(&assembly)
        .viewport_state(&viewport)
        .rasterization_state(&raster)
        .multisample_state(&multisample)
        .depth_stencil_state(&depth)
        .color_blend_state(&blend)
        .dynamic_state(&dynamic)
        .layout(p.layout)
        .render_pass(p.pass);
    unsafe { device.create_graphics_pipelines(cache, &[info], None) }
        .map(|v| v[0])
        .map_err(|(_, e)| e)
}

impl Backend for VulkanBackend {
    fn name(&self) -> &str {
        "vulkan"
    }

    fn device_name(&self) -> &str {
        &self.device_name
    }

    fn driver_version(&self) -> u32 {
        self.driver_version
    }

    fn device_class(&self) -> u32 {
        self.device_class
    }

    fn device_memory_mb(&self) -> u64 {
        self.device_memory_mb
    }

    fn frames_in_flight(&self) -> usize {
        FRAMES
    }

    fn surface_size(&self) -> (u32, u32) {
        // chiacraft (a22-fixes): turned a quarter (`prerotate`), the picture is the other way round.
        self.swapchain.as_ref().map_or(self.want_size, |s| {
            if s.quarter % 2 == 1 { (s.extent.height, s.extent.width) } else { (s.extent.width, s.extent.height) }
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if self.want_size != (width, height) {
            self.want_size = (width, height);
            self.dirty_swapchain = true;
        }
    }

    fn set_vsync(&mut self, vsync: bool) {
        if self.vsync != vsync {
            self.vsync = vsync;
            self.dirty_swapchain = true;
        }
    }

    fn set_surface(&mut self, window: Option<&dyn Window>) {
        unsafe {
            self.device.device_wait_idle().ok();
            if let Some(sc) = self.swapchain.take() {
                self.destroy_swapchain(sc);
            }
            if self.surface != vk::SurfaceKHR::null() {
                self.surface_fn.destroy_surface(self.surface, None);
                self.surface = vk::SurfaceKHR::null();
            }
            let Some(window) = window else { return };
            let handles = window
                .display_handle()
                .and_then(|d| Ok((d.as_raw(), window.window_handle()?.as_raw())));
            match handles
                .map_err(err("window handles"))
                .and_then(|(display, window)| {
                    ash_window::create_surface(&self._entry, &self.instance, display, window, None).map_err(err("creating surface"))
                }) {
                Ok(surface) => {
                    self.surface = surface;
                    // Now, so what is made before the next frame gets the surface's format.
                    if let Err(e) = self.recreate_swapchain() {
                        log::error!("{e}");
                        self.dirty_swapchain = true;
                    }
                }
                Err(e) => log::error!("{e}"),
            }
        }
    }

    fn create_buffer(&mut self, size: u64, usage: u32, label: &str) -> BufferId {
        self.try_create_buffer(size, usage, label)
            .unwrap_or_else(|| panic!("allocating {size} bytes for {label} failed"))
    }

    fn try_create_buffer(&mut self, size: u64, usage: u32, label: &str) -> Option<BufferId> {
        let mut flags = vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::TRANSFER_SRC;
        if usage & usage::STORAGE != 0 {
            flags |= vk::BufferUsageFlags::STORAGE_BUFFER;
        }
        if usage & usage::INDEX != 0 {
            flags |= vk::BufferUsageFlags::INDEX_BUFFER;
        }
        if usage & usage::INDIRECT != 0 {
            flags |= vk::BufferUsageFlags::INDIRECT_BUFFER;
        }
        if usage & usage::UNIFORM != 0 {
            flags |= vk::BufferUsageFlags::UNIFORM_BUFFER;
        }
        if usage & usage::ACCEL_INPUT != 0 && self.rt.is_some() {
            flags |= vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        }
        let location = if usage & usage::READBACK != 0 {
            MemoryLocation::GpuToCpu
        } else if usage & usage::HOST != 0 {
            MemoryLocation::CpuToGpu
        } else {
            MemoryLocation::GpuOnly
        };
        let (raw, alloc) = try_raw_buffer(&self.device, &mut self.allocator, self.spill, size, flags, location, label)
            .inspect_err(|e| log::warn!("allocating {size} bytes for {label}: {e}"))
            .ok()?;
        let id = self.buffers.insert(Buffer { raw, alloc, size });
        if self.buffer_names.len() <= id as usize {
            self.buffer_names.resize(id as usize + 1, String::new());
        }
        self.buffer_names[id as usize] = label.to_string();
        Some(BufferId(id))
    }

    fn mapped(&mut self, buffer: BufferId) -> &mut [u8] {
        let b = self.buffers.get_mut(buffer.0);
        let size = b.size as usize;
        &mut b
            .alloc
            .mapped_slice_mut()
            .expect("buffer is not host visible")[..size]
    }

    fn write_buffer(&mut self, buffer: BufferId, offset: u64, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        debug_assert!(offset + data.len() as u64 <= self.buffers.get(buffer.0).size);
        if !self.frames[self.slot].waited && !early_wait() {
            // Reuse the common mesh upload budget. Keep a hard bound so
            // loading a world cannot permanently grow the scratch buffer.
            const CAP: usize = 2 << 20;
            let start = self.early_bytes.len();
            let payload = if data.len() <= CAP - start {
                if self.early_bytes.capacity() == 0 {
                    self.early_bytes.reserve_exact(CAP);
                }
                self.early_bytes.extend_from_slice(data);
                let end = self.early_bytes.len();
                // Adjacent layers of a mesh are one contiguous copy.
                // A cancelled write can leave a gap in the scratch data.
                if let Some((Early::Buffer { dst, offset: base }, EarlyData::Shared(range))) = self.early.last_mut()
                    && *dst == buffer.0 && range.end == start && *base + range.len() as u64 == offset
                {
                    range.end = end;
                    return;
                }
                EarlyData::Shared(start..end)
            } else {
                EarlyData::Owned(data.to_vec())
            };
            self.early.push((Early::Buffer { dst: buffer.0, offset }, payload));
            return;
        }
        let src = self.stage(data);
        self.uploads
            .push(Upload::Buffer { src, dst: buffer.0, offset, size: data.len() as u64 });
    }

    fn destroy_buffer(&mut self, buffer: BufferId) {
        if let Some(b) = self.buffers.remove(buffer.0) {
            // Writes still queued for it go with it: its slot is free at once, and a buffer made
            // before the uploads run (a reload makes many) would take them, past its end.
            self.uploads
                .retain(|u| !matches!(u, Upload::Buffer { dst, .. } if *dst == buffer.0));
            self.early
                .retain(|e| !matches!(e.0, Early::Buffer { dst, .. } if dst == buffer.0));
            self.defer(Deferred::Buffer(b.raw, b.alloc));
        }
    }

    fn try_compressed_albedo(&mut self, edge: u32, mips: &[Vec<u8>], label: &str) -> Option<TextureId> {
        if !self.bc1_albedo || self.pages.is_some() {
            return None;
        }
        let blocks = bc1::chain(edge, mips)?;
        let desc = TextureDesc { width: edge, height: edge, mips: mips.len() as u32, format: Format::Rgba8Srgb, render_target: false };
        // Only the Vulkan image and view use the compressed format. These immutable
        // sampled images never enter the render-target or page allocation paths.
        let image = self.make_texture_format(&desc, label, vk::ImageUsageFlags::empty(), vk::Format::BC1_RGB_SRGB_BLOCK);
        for (m, data) in blocks.iter().enumerate() {
            self.write_texture(image, m as u32, data);
        }
        let before: usize = mips.iter().map(Vec::len).sum();
        let after: usize = blocks.iter().map(Vec::len).sum();
        log::debug!(target: "frame", "BC1ALBEDO1 name={label} bytes={before} encoded={after}");
        Some(image)
    }

    fn create_texture(&mut self, desc: &TextureDesc, label: &str) -> TextureId {
        self.make_texture(desc, label, vk::ImageUsageFlags::empty())
    }

    fn upscaler(&self) -> UpscalerInfo {
        self.upscaler
            .as_ref()
            .map_or_else(UpscalerInfo::default, |u| u.info())
    }

    fn latency_mark(&mut self, mark: weft_render::LatencyMark) {
        if let Some(u) = self.upscaler.as_mut() {
            u.mark(match mark {
                weft_render::LatencyMark::SimulationStart => upscale::Mark::SimulationStart,
                weft_render::LatencyMark::SimulationEnd => upscale::Mark::SimulationEnd,
            });
        }
    }

    fn set_low_latency(&mut self, mode: u32) {
        if let Some(u) = self.upscaler.as_mut() {
            u.set_low_latency(mode);
        }
    }

    fn latency_ms(&self) -> Option<f32> {
        self.upscaler.as_ref()?.latency_ms()
    }

    fn upscale_render_size(&mut self, mode: UpscaleMode, reconstruct: bool, output: (u32, u32)) -> (u32, u32) {
        let s = mode.scale();
        let fallback = (((output.0 as f32 * s).round() as u32).max(1), ((output.1 as f32 * s).round() as u32).max(1));
        match &mut self.upscaler {
            Some(u) => u.render_size(mode, reconstruct, output).unwrap_or(fallback),
            None => fallback,
        }
    }

    /// Written by the upscaler's compute shaders (DLSS writes its output as a storage image).
    fn create_upscale_target(&mut self, width: u32, height: u32, label: &str) -> TextureId {
        let desc = TextureDesc { width, height, mips: 1, format: Format::Rgba16Float, render_target: true };
        self.make_texture(&desc, label, vk::ImageUsageFlags::STORAGE)
    }

    fn write_texture(&mut self, texture: TextureId, mip: u32, data: &[u8]) {
        if !self.frames[self.slot].waited && !early_wait() {
            self.early
                .push((Early::Texture { dst: texture.0, mip }, EarlyData::Owned(data.to_vec())));
            return;
        }
        let src = self.stage(data);
        self.uploads
            .push(Upload::Texture { src, dst: texture.0, mip });
    }

    fn texture_index(&self, texture: TextureId) -> u32 {
        self.textures.get(texture.0).index
    }

    fn destroy_texture(&mut self, texture: TextureId) {
        if let Some(t) = self.textures.remove(texture.0) {
            // As for buffers: uploads still queued for it must not reach a texture that takes its
            // slot.
            self.uploads.retain(|u| match u {
                Upload::Texture { dst, .. } => *dst != texture.0,
                Upload::InitTexture(id) => *id != texture.0,
                Upload::Buffer { .. } | Upload::InitPage { .. } => true,
            });
            self.early
                .retain(|e| !matches!(e.0, Early::Texture { dst, .. } if dst == texture.0));
            let slot = pages::Pages::slot_of(t.index);
            if t.shared {
                self.defer(Deferred::Layer(t.view, slot, t.layer));
            } else if t.array_view != vk::ImageView::null() {
                // Its slot shows the blank in each set before the view goes (`Pages::flush` runs at
                // each frame's recording, the destroy two frames on).
                let pages = self.pages.as_mut().unwrap();
                let blank = pages.blank;
                pages.show(slot, blank);
                self.defer(Deferred::OwnPage(t.image, t.view, t.array_view, t.alloc, slot));
            } else if self.pages.is_some() {
                self.defer(Deferred::Texture(t.image, t.view, t.alloc, u32::MAX));
            } else {
                self.defer(Deferred::Texture(t.image, t.view, t.alloc, t.index));
            }
        }
    }

    fn create_pipeline(&mut self, desc: &PipelineDesc) -> Result<PipelineId, Error> {
        self.create_pipeline_with(desc, &[])
    }

    fn create_pipeline_mrt(&mut self, desc: &PipelineDesc, extra: &[Format]) -> Result<PipelineId, Error> {
        self.create_pipeline_with(desc, extra)
    }

    fn create_compute(&mut self, desc: &ComputeDesc) -> Result<PipelineId, Error> {
        // chiacraft (no-bindless-phones): a workgroup over the device's limit is refused here, so
        // the caller can fall back, not made into a pipeline whose dispatches are undefined.
        let entry = desc
            .shader
            .module
            .entry_points
            .iter()
            .find(|e| e.name == desc.entry);
        if let Some(e) = entry.filter(|e| e.stage == naga::ShaderStage::Compute) {
            let n: u32 = e.workgroup_size.iter().product();
            if n > self.max_invocations {
                return Err(Error(format!("compute pipeline {}: workgroup of {n} over this GPU's {}", desc.label, self.max_invocations)));
            }
        }
        // chiacraft (first-compile-5): what the `precompile` threads compiled, found from here.
        self.merge_compute_cache();
        weft_render::compiling(&desc.label);
        let cs = self.spirv(desc.shader, naga::ShaderStage::Compute, desc.entry);
        let cs = cs.inspect_err(|_| weft_render::compiling(""))?;
        let (layout, set_layout, buffers) = self.layout_for(desc.shader)?;
        let name = CString::new(desc.entry).unwrap();
        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(cs)
            .name(&name);
        let info = vk::ComputePipelineCreateInfo::default()
            .stage(stage)
            .layout(layout);
        let made = std::time::Instant::now();
        let result = unsafe {
            self.device
                .create_compute_pipelines(self.pipeline_cache, &[info], None)
        };
        weft_render::compiling("");
        slow_make(&desc.label, made);
        unsafe { self.device.destroy_shader_module(cs, None) };
        let raw = result.map_err(|(_, e)| Error(format!("compute pipeline {}: {e:?}", desc.label)))?[0];
        self.cache_dirty = true;
        Ok(PipelineId(
            self.pipelines
                .insert(Pipeline { raw, layout, set_layout, bind_point: vk::PipelineBindPoint::COMPUTE, buffers }),
        ))
    }

    fn warm_pipelines(&mut self, descs: &[PipelineDesc]) {
        self.warm_pipelines_with(descs, &[], false);
    }

    fn warm_pipelines_behind(&mut self, descs: &[PipelineDesc]) -> u64 {
        self.warm_pipelines_with(descs, &[], true)
    }

    fn warm_prep(&self) -> Option<std::sync::Arc<dyn weft_render::WarmPrep>> {
        Some(std::sync::Arc::new(VkWarmPrep { spirv: self.spirv_kept.clone(), sizes: self.sizes_kept.clone() }))
    }

    fn set_warm_quiet(&mut self, quiet: Option<fn()>) {
        self.warm_quiet = quiet;
    }

    fn take_make_stats(&mut self) -> (u32, f32, f32) {
        std::mem::take(&mut self.make_stats)
    }

    fn warm_pipelines_with(&mut self, descs: &[PipelineDesc], extras: &[&[Format]], behind: bool) -> u64 {
        let started = std::time::Instant::now();
        let prepared = self.prepare_warm(descs, extras);
        if !behind {
            let threads = warm_threads(prepared.len());
            let seed = self.pipeline_cache_seed(prepared.len());
            let done = warm_batch(&self.device, self.pipeline_cache, &seed, prepared, threads, started, None, None, None, false);
            self.finish_warm(done);
            return 0;
        }
        self.warm_next += 1;
        let ticket = self.warm_next;
        if prepared.is_empty() {
            return ticket;
        }
        // Half the threads: the frame and the chunk meshers keep going meanwhile. Quiet (a warm
        // while a world is played, chiacraft): a quarter, 2 at least, below normal priority
        // (lc3, a 3060 laptop: 8 threads on the calm variants after a swap took 38-46 fps).
        let quiet = self.warm_quiet;
        let threads = match quiet {
            Some(_) => (warm_threads(usize::MAX) / 4).max(2).min(prepared.len()),
            None => warm_threads(prepared.len()).div_ceil(2),
        };
        log::info!(
            "warming {} pipelines behind on {threads} threads{} (batch {ticket})",
            prepared.len(),
            if quiet.is_some() { ", quiet" } else { "" }
        );
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (device, flag) = (self.device.clone(), stop.clone());
        let seeded = std::time::Instant::now();
        let seed = self.pipeline_cache_seed(prepared.len());
        let seed_ms = seeded.elapsed().as_secs_f32() * 1000.0;
        if seed_ms > 5.0 {
            log::info!("warm batch seed of {:.0} MB taken in {seed_ms:.0} ms", seed.len() as f32 / 1e6);
        }
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        self.warm_counts
            .push((ticket, count.clone(), prepared.len()));
        // Never the kept cache: the threads have caches of their own (else they share none, and
        // a pipeline made meanwhile compiles alone as before), merged into it by `warming`.
        let t = std::thread::spawn(move || {
            warm_batch(&device, vk::PipelineCache::null(), &seed, prepared, threads, started, Some(&flag), Some(&count), quiet, true)
        });
        self.warm_behind.push((ticket, t, stop));
        ticket
    }

    fn warming(&mut self, ticket: u64) -> bool {
        // chiacraft (first-compile-3): built behind and never asked for: let go.
        if self
            .made_behind
            .iter()
            .any(|m| m.at.elapsed() > MADE_BEHIND_KEEP)
        {
            let (old, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.made_behind)
                .into_iter()
                .partition(|m| m.at.elapsed() > MADE_BEHIND_KEEP);
            self.made_behind = kept;
            for m in old {
                self.defer(Deferred::Pipeline(m.raw, m.layout, m.set_layout));
            }
        }
        self.merge_compute_cache();
        // Merged only with no `precompile` thread in the kept cache: its merge is not internally
        // synchronized. chiacraft (first-compile-5): they have a cache of their own
        // (`compute_cache`) but on MoltenVK.
        let in_kept = self.compute_cache.is_none() && self.compiling();
        let mut i = 0;
        while i < self.warm_behind.len() {
            if self.warm_behind[i].1.is_finished() && in_kept && !self.warm_wait_said {
                self.warm_wait_said = true;
                log::info!("a warm batch is done; merged once the compiles ahead finish");
            }
            if self.warm_behind[i].1.is_finished() && !in_kept {
                let (done_ticket, t, _) = self.warm_behind.swap_remove(i);
                self.warm_counts.retain(|c| c.0 != done_ticket);
                if let Ok(done) = t.join() {
                    // chiacraft (first-compile-3): what the merge costs the frame.
                    let merge = std::time::Instant::now();
                    self.finish_warm(done);
                    log::info!("warm batch {done_ticket} merged into the kept cache in {:.0} ms", merge.elapsed().as_secs_f32() * 1000.0);
                }
            } else {
                i += 1;
            }
        }
        self.warm_behind.iter().any(|w| w.0 == ticket)
    }

    fn warm_progress(&self, ticket: u64) -> Option<(usize, usize)> {
        self.warm_counts
            .iter()
            .find(|c| c.0 == ticket)
            .map(|c| (c.1.load(std::sync::atomic::Ordering::Relaxed), c.2))
    }

    fn cancel_warm(&mut self, ticket: u64) {
        for w in self.warm_behind.iter().filter(|w| w.0 == ticket) {
            w.2.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn reset_pipeline_cache(&mut self) {
        let Ok(fresh) = (unsafe { self.device.create_pipeline_cache(&Default::default(), None) }) else {
            log::warn!("pipeline cache: no new one made, kept as it was");
            return;
        };
        // A compile or warm thread may still hold the old one.
        self.retired_caches
            .push(std::mem::replace(&mut self.pipeline_cache, fresh));
        // And `precompile`'s, seeded from the old one: what they compile is let go with it.
        if let Some((c, _)) = self.compute_cache.take() {
            self.retired_caches.push(c);
        }
        if let Some(file) = &self.cache_file {
            let _ = std::fs::remove_file(file);
            let _ = std::fs::remove_file(file.with_extension("clean"));
        }
        self.cache_fresh = true;
        self.cache_dirty = false;
        log::info!("pipeline cache dropped: shaders compile again");
    }

    fn precompile(&mut self, desc: &ComputeDesc) {
        use std::sync::atomic::Ordering;
        let Ok(cs) = self.spirv(desc.shader, naga::ShaderStage::Compute, desc.entry) else { return };
        let Ok((layout, set_layout, _)) = self.layout_for(desc.shader) else {
            unsafe { self.device.destroy_shader_module(cs, None) };
            return;
        };
        let (cache, new) = self.compute_cache_for_precompile();
        let (device, entry, label) = (self.device.clone(), CString::new(desc.entry).unwrap(), desc.label.to_string());
        // chiacraft: the path tracer's `cs_trace` is the biggest compile of all (`compile_gate`).
        let guess = compile_gate::guess(&desc.shader.module, &[desc.entry]);
        let tag = weft_render::crumb::take_tags().into_iter().next();
        let (left, done) = (self.compiling.clone(), self.compiled.clone());
        left.fetch_add(1, Ordering::SeqCst);
        // The pipeline itself goes: what stays is the driver's compiled code in the cache, which a
        // layout made alike finds again.
        self.compile_threads
            .push(std::thread::spawn(move || unsafe {
                // chiacraft (first-compile-5): the GPU terrain's (`GpuTerrain`), before a pack's; after
                // the world set, which a world opens on without these (android-shaders, `Lane`).
                let _ticket = compile_gate::enter(guess, 0, compile_gate::Lane::Compute, &label, None);
                let started = std::time::Instant::now();
                let stage = vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::COMPUTE)
                    .module(cs)
                    .name(&entry);
                let info = vk::ComputePipelineCreateInfo::default()
                    .stage(stage)
                    .layout(layout);
                if let Some(t) = &tag {
                    log::info!("compiling {label} [{t}] ahead");
                }
                weft_render::crumb::compiling(&label, tag.as_ref());
                let made = if weft_render::crumb::test_fault(&label, tag.as_ref()) {
                    Err((Vec::new(), vk::Result::ERROR_UNKNOWN))
                } else {
                    device.create_compute_pipelines(cache, &[info], None)
                };
                weft_render::crumb::done();
                match made {
                    Ok(p) => device.destroy_pipeline(p[0], None),
                    Err((_, e)) => {
                        log::warn!("compiling {label} ahead: {e:?}");
                        if let Some(t) = tag
                            .as_ref()
                            .filter(|_| weft_render::crumb::gave_up(e.as_raw()))
                        {
                            weft_render::crumb::failed(t, &format!("{e:?} compiling {label}"));
                        }
                    }
                }
                device.destroy_shader_module(cs, None);
                device.destroy_pipeline_layout(layout, None);
                device.destroy_descriptor_set_layout(set_layout, None);
                let took = started.elapsed().as_secs_f32();
                log::info!("compiled {label} in {took:.1} s");
                match &new {
                    // Found in the seed: nothing to merge for it.
                    Some(new) if took > 0.05 => new.store(true, Ordering::Relaxed),
                    Some(_) => {}
                    None => done.store(true, Ordering::Relaxed),
                }
                left.fetch_sub(1, Ordering::SeqCst);
            }));
    }

    // chiacraft (first-compile-5): the `precompile` threads still at it. Their `compute_cache`
    // is merged at the next frame or `create_compute`, not counted here: `wait_compiled` spins on
    // this without a frame (a world shader reloaded while they ran waited forever on the 5090).
    fn compiling(&self) -> bool {
        self.compiling.load(std::sync::atomic::Ordering::SeqCst) > 0
    }

    fn destroy_pipeline(&mut self, pipeline: PipelineId) {
        if let Some(p) = self.pipelines.remove(pipeline.0) {
            self.defer(Deferred::Pipeline(p.raw, p.layout, p.set_layout));
        }
        // chiacraft (a22-fixes): its turned copies (`prerotate`) go with it.
        if self.surface_src.remove(&pipeline.0).is_some() {
            let turned: Vec<_> = self
                .turned_pipes
                .iter()
                .filter(|(k, _)| k.0 == pipeline.0)
                .map(|(k, &t)| (*k, t))
                .collect();
            for (k, t) in turned {
                self.turned_pipes.remove(&k);
                if t != pipeline.0
                    && let Some(p) = self.pipelines.remove(t)
                {
                    self.defer(Deferred::Pipeline(p.raw, p.layout, p.set_layout));
                }
            }
        }
    }

    fn ray_query(&self) -> bool {
        self.rt.is_some()
    }

    fn mesh_draw_count(&self) -> bool {
        self.mesh_fn.is_some()
    }

    fn draw_count(&self) -> bool {
        self.draw_count_fn.is_some()
    }

    fn create_blas(&mut self, geometries: &[BlasGeometry], label: &str) -> AccelId {
        self.rt_create_blas(geometries, label)
    }
    fn create_blas_dynamic(&mut self, max: &[BlasGeometry], label: &str) -> AccelId {
        self.rt_create_blas_dynamic(max, label)
    }
    fn set_blas_geometries(&mut self, blas: AccelId, geometries: &[BlasGeometry]) {
        self.rt_set_blas_geometries(blas, geometries)
    }

    fn create_tlas(&mut self, max_instances: u32, label: &str) -> AccelId {
        self.rt_create_tlas(max_instances, label)
    }

    fn set_tlas_instances(&mut self, tlas: AccelId, instances: &[TlasInstance]) {
        self.rt_set_instances(tlas, instances);
    }

    fn destroy_accel(&mut self, accel: AccelId) {
        if self.rt.is_some() {
            self.rt_destroy(accel);
        }
    }

    fn accel_memory(&self) -> u64 {
        self.rt.as_ref().map_or(0, |rt| rt.memory)
    }

    fn accel_generation(&self) -> u64 {
        self.rt.as_ref().map_or(0, |rt| rt.generation)
    }

    fn prepare_stream_uploads(&mut self) {
        let frame = &self.frames[self.slot];
        if frame.waited {
            return;
        }
        // A busy slot can still accept CPU-owned early writes. Never reset
        // staging here until the fence has signalled. begin_frame, stage and
        // defer all retain the mandatory wait and drain writes in order.
        if early_wait() || unsafe { self.device.get_fence_status(frame.fence) }.unwrap_or(false) {
            self.ensure_slot_ready();
        }
    }

    fn prepare_uploads(&mut self) {
        self.ensure_slot_ready();
    }

    fn begin_frame(&mut self) -> Option<FrameInfo> {
        self.merge_compute_cache();
        let t0 = std::time::Instant::now();
        self.ensure_slot_ready();
        let t1 = std::time::Instant::now();
        if self.surface == vk::SurfaceKHR::null() {
            return None;
        }
        if self.dirty_swapchain || self.swapchain.is_none() {
            if let Err(e) = unsafe { self.recreate_swapchain() } {
                log::error!("{e}");
                return None;
            }
        }
        let sc = self.swapchain.as_ref()?;
        let acquired = self.frames[self.slot].acquired;
        let result = unsafe {
            self.swapchain_fn
                .acquire_next_image(sc.raw, u64::MAX, acquired, vk::Fence::null())
        };
        self.submit_split.begun = [t1 - t0, t1.elapsed()].map(|d| d.as_secs_f32() * 1000.0);
        match result {
            Ok((index, suboptimal)) => {
                if suboptimal && !self.turned {
                    self.dirty_swapchain = true;
                }
                self.image_index = Some(index);
                // The picture's size, as `surface_size` gives it: turned a quarter (`prerotate`),
                // the swapchain is the other way round (the UI drew squashed into half the A22's
                // screen with the native size here, 12-05).
                let (width, height) =
                    if sc.quarter % 2 == 1 { (sc.extent.height, sc.extent.width) } else { (sc.extent.width, sc.extent.height) };
                Some(FrameInfo { width, height, slot: self.slot })
            }
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.dirty_swapchain = true;
                None
            }
            Err(e) => {
                log::error!("vkAcquireNextImageKHR: {e:?}");
                None
            }
        }
    }

    fn end_frame(&mut self, list: &CommandList) -> bool {
        let Some(image_index) = self.image_index.take() else { return false };
        let began = std::time::Instant::now();
        // chiacraft (turn-stutter, 12-06): with `--log summary=debug` (or `/log summary=debug`),
        // every 20 s the allocator's live memory by label, biggest first: what fills a Max view 64
        // (14 GB on the Mac, nearly all of it graphics memory).
        if log::log_enabled!(target: "summary", log::Level::Debug) {
            static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
            let mut last = LAST.lock().unwrap();
            if last.is_none_or(|t| t.elapsed().as_secs() >= 20) {
                *last = Some(began);
                let report = self.allocator.generate_report();
                let mut by: std::collections::HashMap<&str, (u64, u32)> = std::collections::HashMap::new();
                for a in &report.allocations {
                    let e = by.entry(a.name.as_str()).or_default();
                    e.0 += a.size;
                    e.1 += 1;
                }
                let mut by: Vec<_> = by.into_iter().collect();
                by.sort_by(|a, b| b.1.0.cmp(&a.1.0));
                let top: Vec<String> = by
                    .iter()
                    .take(24)
                    .map(|(n, (b, c))| format!("{n} {:.0} MB ({c})", *b as f64 / 1048576.0))
                    .collect();
                log::debug!(
                    target: "summary",
                    "gpu memory: {:.2} GB in {} allocations, {:.2} GB in {} blocks; {}",
                    report.total_allocated_bytes as f64 / 1073741824.0,
                    report.allocations.len(),
                    report.total_capacity_bytes as f64 / 1073741824.0,
                    report.blocks.len(),
                    top.join(", ")
                );
            }
        }
        // chiacraft (memhunt, 12-07): with `--log alloc=debug`, once a second the upload memory each
        // frame slot keeps (`Staging`: chunks doubling from 8 MB, kept until the device goes) and how
        // much of it this round used: the 5090's 20x flight grew the process's 1-64 MiB blocks by
        // ~0.55 GB, never given back.
        if log::log_enabled!(target: "alloc", log::Level::Debug) {
            static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
            let mut last = LAST.lock().unwrap();
            if last.is_none_or(|t| t.elapsed().as_secs() >= 1) {
                *last = Some(began);
                let slots: Vec<String> = self
                    .frames
                    .iter()
                    .map(|f| {
                        let kept: u64 = f.staging.chunks.iter().map(|c| c.2).sum();
                        let used: u64 = f
                            .staging
                            .chunks
                            .iter()
                            .take(f.staging.current)
                            .map(|c| c.2)
                            .sum::<u64>()
                            + f.staging.used;
                        format!("{:.0}/{:.0} MB in {}", used as f64 / 1048576.0, kept as f64 / 1048576.0, f.staging.chunks.len())
                    })
                    .collect();
                let kept: u64 = self
                    .frames
                    .iter()
                    .flat_map(|f| f.staging.chunks.iter())
                    .map(|c| c.2)
                    .sum();
                log::debug!(target: "alloc", "upload memory: {:.0} MB kept over {} slots (used/kept in chunks: {})", kept as f64 / 1048576.0, self.frames.len(), slots.join(", "));
            }
        }
        host_alloc::report();
        // Reflex's markers round the submit and the present (the upscaler's own, if it has Reflex).
        if let Some(u) = self.upscaler.as_mut() {
            u.mark(upscale::Mark::RenderSubmitStart);
        }
        let queued;
        let submitted;
        // chiacraft (no-bindless-phones): this slot's texture set, up to date (its last frame is done).
        if let Some(pages) = self.pages.as_mut() {
            self.global_set = unsafe { pages.flush(&self.device, self.slot) };
        }
        let frame_cmd = self.frames[self.slot].cmd;
        let frame_pool = self.frames[self.slot].pool;
        unsafe {
            let d = &self.device;
            d.reset_command_pool(frame_pool, vk::CommandPoolResetFlags::empty())
                .ok();
            d.begin_command_buffer(frame_cmd, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))
                .ok();
        }
        // Scored flights log at info. Keep rare submit spikes attributable
        // without enabling the much noisier per-pass debug log.
        let trace = log::log_enabled!(target: "frame", log::Level::Info);
        let tick = || if trace { std::time::Instant::now() } else { began };
        let setup = tick();
        let (uploaded, replayed, ended, presenting, returned);
        let upload_count = self.uploads.len();
        let cmd = frame_cmd;
        let presented = unsafe {
            let first_query = self.slot as u32 * MAX_MARKS;
            self.device
                .cmd_reset_query_pool(cmd, self.queries, first_query, MAX_MARKS);
            self.device
                .cmd_write_timestamp(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, self.queries, first_query);
            self.record_uploads(cmd);
            self.rt_record_start(cmd);
            uploaded = tick();
            self.device
                .cmd_write_timestamp(cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, self.queries, first_query + 1);
            let mut markers = std::mem::take(&mut self.frames[self.slot].markers);
            markers.begin(list.frame_id);
            let mut marks = 2;
            let sets = [self.global_set];
            let mut current: Option<u32> = None;
            // Buffers bound since, and whether the pipeline's set has them yet.
            let mut bound: Vec<(u32, vk::DescriptorBufferInfo)> = Vec::new();
            // The TLASes bound since (`Cmd::BindAccel`), which go in the same set.
            let mut accels: Vec<(u32, vk::AccelerationStructureKHR)> = Vec::new();
            let mut stale = false;
            // The last immediates, as bytes of `list.data`.
            let mut pushed: Option<(u32, u32)> = None;
            let mut compacted: Vec<u64> = Vec::new();
            let mut in_pass_targets: Vec<u32> = Vec::new();
            let mut in_pass_depth: Option<u32> = None;
            // Consecutive BLAS builds, recorded as one batch (`rt_build_blases`).
            let mut blas_batch: Vec<u32> = Vec::new();
            // `Cmd::PassExtras`: the color images the next pass adds after its motion image.
            let mut pass_extras: [Option<(TextureId, Option<[f32; 4]>)>; 3] = [None; 3];
            let (sc_image, sc_view, sc_extent, sc_quarter) = {
                let sc = self.swapchain.as_ref().unwrap();
                (sc.images[image_index as usize], sc.views[image_index as usize], sc.extent, sc.quarter)
            };
            // chiacraft (a22-fixes): in a pass into the turned swapchain (`prerotate`), pipelines
            // are bound as their turned copies; `current_src` is the one the list asked for.
            let mut in_surface = false;
            let mut current_src: Option<u32> = None;
            for (i, cmd_item) in list.cmds.iter().enumerate() {
                if let Cmd::BuildBlas(a) = *cmd_item {
                    blas_batch.push(a.0);
                    continue;
                }
                if !blas_batch.is_empty() {
                    self.rt_build_blases(cmd, &blas_batch);
                    blas_batch.clear();
                }
                if stale
                    && matches!(
                        cmd_item,
                        Cmd::Draw { .. }
                            | Cmd::DrawIndirect { .. }
                            | Cmd::DrawIndexedIndirect { .. }
                            | Cmd::DrawMeshIndirectCount { .. }
                            | Cmd::DrawIndexedIndirectCount { .. }
                            | Cmd::DrawIndirectCount { .. }
                            | Cmd::Dispatch { .. }
                    )
                    && let Some(p) = current
                {
                    self.bind_buffers(cmd, p, &bound, &accels);
                    stale = false;
                }
                match *cmd_item {
                    Cmd::PassExtras(e) => pass_extras = e,
                    Cmd::BeginPass { color, depth, motion } => {
                        compacted = self.compact_draws(cmd, &list.cmds[i + 1..]);
                        compacted.reverse();
                        in_surface = sc_quarter != 0 && matches!(color, Some((Target::Surface, _)));
                        // The pipeline bound before the pass, turned or not as this pass wants:
                        // bound again below if that changed it.
                        let before = current;
                        if let Some(p) = current_src {
                            current =
                                Some(if in_surface { self.turned_pipeline(p, sc_quarter, (sc_extent.width, sc_extent.height)) } else { p });
                        }
                        let remapped = current != before;
                        // Its pipeline, buffers and immediates are not the list's: those come back.
                        if let (false, Some(p)) = (compacted.is_empty() && !remapped, current) {
                            let pl = self.pipelines.get(p);
                            self.device.cmd_bind_pipeline(cmd, pl.bind_point, pl.raw);
                            self.device
                                .cmd_bind_descriptor_sets(cmd, pl.bind_point, pl.layout, 0, &sets, &[]);
                            self.device
                                .cmd_bind_descriptor_sets(cmd, pl.bind_point, pl.layout, SAMPLER_SET, &[self.sampler_set], &[]);
                            if let Some((start, len)) = pushed {
                                let bytes = &list.data[start as usize..(start + len) as usize];
                                self.device
                                    .cmd_push_constants(cmd, pl.layout, vk::ShaderStageFlags::ALL, 0, bytes);
                            }
                            stale = true;
                        }
                        let mut extent = sc_extent;
                        let mut color_att = None;
                        if let Some((target, clear)) = color {
                            let (image, view, old) = match target {
                                Target::Surface => {
                                    let sc = self.swapchain.as_mut().unwrap();
                                    let old = sc.layouts[image_index as usize];
                                    sc.layouts[image_index as usize] = vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL;
                                    (sc_image, sc_view, old)
                                }
                                Target::Texture(t) => {
                                    let tex = self.textures.get_mut(t.0);
                                    extent = vk::Extent2D { width: tex.desc.width, height: tex.desc.height };
                                    let old = tex.layout;
                                    tex.layout = vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL;
                                    in_pass_targets.push(t.0);
                                    (tex.image, tex.view, old)
                                }
                            };
                            let old = if clear.is_some() { vk::ImageLayout::UNDEFINED } else { old };
                            // Also when the layout stays: a pass loading what the last one wrote.
                            self.barrier_image(cmd, image, color_range(1), old, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
                            let load = if clear.is_some() {
                                vk::AttachmentLoadOp::CLEAR
                            } else if old == vk::ImageLayout::UNDEFINED {
                                vk::AttachmentLoadOp::DONT_CARE
                            } else {
                                vk::AttachmentLoadOp::LOAD
                            };
                            let format = match target {
                                Target::Surface => self.swapchain.as_ref().unwrap().format,
                                Target::Texture(t) => self.vk_format(self.textures.get(t.0).desc.format),
                            };
                            color_att = Some((view, format, load, clear.unwrap_or_default()));
                        }
                        // The motion image, a second color attachment (`Cmd::BeginPass::motion`),
                        // then the extra ones (`Cmd::PassExtras`).
                        let mut more_atts = Vec::new();
                        for (t, clear) in motion
                            .into_iter()
                            .chain(std::mem::take(&mut pass_extras).into_iter().flatten())
                        {
                            let tex = self.textures.get_mut(t.0);
                            let old = if clear.is_some() { vk::ImageLayout::UNDEFINED } else { tex.layout };
                            tex.layout = vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL;
                            let (image, view, format) = (tex.image, tex.view, tex.desc.format);
                            in_pass_targets.push(t.0);
                            self.barrier_image(cmd, image, color_range(1), old, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
                            let load = if clear.is_some() { vk::AttachmentLoadOp::CLEAR } else { vk::AttachmentLoadOp::LOAD };
                            more_atts.push((view, self.vk_format(format), load, clear.unwrap_or_default()));
                        }
                        // Depth back to an attachment if a screen effect read it since (`EndPass`).
                        if let Some((t, clear)) = depth {
                            let tex = self.textures.get_mut(t.0);
                            let old = if clear.is_some() { vk::ImageLayout::UNDEFINED } else { tex.layout };
                            tex.layout = vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL;
                            let image = tex.image;
                            if old != vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL {
                                self.barrier_image(cmd, image, depth_range(), old, vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL);
                            }
                            in_pass_depth = Some(t.0);
                        }
                        let depth_att = depth.map(|(t, clear)| {
                            let tex = self.textures.get(t.0);
                            extent = vk::Extent2D { width: tex.desc.width, height: tex.desc.height };
                            let load = if clear.is_some() { vk::AttachmentLoadOp::CLEAR } else { vk::AttachmentLoadOp::LOAD };
                            (tex.view, load, clear.unwrap_or(0.0))
                        });
                        let colors: Vec<_> = color_att.into_iter().chain(more_atts).collect();
                        let pass = self.render_pass((colors.iter().map(|c| (c.1, c.2)).collect(), depth_att.map(|d| d.1)));
                        let views: Vec<_> = colors
                            .iter()
                            .map(|c| c.0)
                            .chain(depth_att.map(|d| d.0))
                            .collect();
                        let framebuffer = self
                            .device
                            .create_framebuffer(
                                &vk::FramebufferCreateInfo::default()
                                    .render_pass(pass)
                                    .attachments(&views)
                                    .width(extent.width)
                                    .height(extent.height)
                                    .layers(1),
                                None,
                            )
                            .expect("vkCreateFramebuffer");
                        self.frames[self.slot].framebuffers.push(framebuffer);
                        let mut clears = Vec::new();
                        for c in &colors {
                            clears.push(vk::ClearValue { color: vk::ClearColorValue { float32: c.3 } });
                        }
                        if let Some(d) = depth_att {
                            clears.push(vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: d.2, stencil: 0 } });
                        }
                        self.device.cmd_begin_render_pass(
                            cmd,
                            &vk::RenderPassBeginInfo::default()
                                .render_pass(pass)
                                .framebuffer(framebuffer)
                                .render_area(vk::Rect2D { offset: Default::default(), extent })
                                .clear_values(&clears),
                            vk::SubpassContents::INLINE,
                        );
                        self.device.cmd_set_viewport(
                            cmd,
                            0,
                            &[vk::Viewport {
                                x: 0.0,
                                y: 0.0,
                                width: extent.width as f32,
                                height: extent.height as f32,
                                min_depth: 0.0,
                                max_depth: 1.0,
                            }],
                        );
                        self.device
                            .cmd_set_scissor(cmd, 0, &[vk::Rect2D { offset: Default::default(), extent }]);
                    }
                    Cmd::EndPass => {
                        self.device.cmd_end_render_pass(cmd);
                        // What the pass drew its depth into can be read now.
                        if let Some(t) = in_pass_depth.take() {
                            let image = self.textures.get(t).image;
                            self.barrier_image(
                                cmd,
                                image,
                                depth_range(),
                                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                            );
                            self.textures.get_mut(t).layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
                        }
                        for t in in_pass_targets.drain(..) {
                            let image = self.textures.get(t).image;
                            self.barrier_image(
                                cmd,
                                image,
                                color_range(1),
                                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                            );
                            self.textures.get_mut(t).layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
                        }
                    }
                    Cmd::SetPipeline(p) => {
                        current_src = Some(p.0);
                        let p = if in_surface {
                            PipelineId(self.turned_pipeline(p.0, sc_quarter, (sc_extent.width, sc_extent.height)))
                        } else {
                            p
                        };
                        let pl = self.pipelines.get(p.0);
                        self.device.cmd_bind_pipeline(cmd, pl.bind_point, pl.raw);
                        self.device
                            .cmd_bind_descriptor_sets(cmd, pl.bind_point, pl.layout, 0, &sets, &[]);
                        self.device
                            .cmd_bind_descriptor_sets(cmd, pl.bind_point, pl.layout, SAMPLER_SET, &[self.sampler_set], &[]);
                        current = Some(p.0);
                        stale = true;
                    }
                    Cmd::BindBuffer { binding, buffer, offset, size } => {
                        // A binding the shader never reads is not in its reflection (a shader
                        // pack's that skips a buffer): it is left out when the set is made.
                        let range = if size == u64::MAX { vk::WHOLE_SIZE } else { size };
                        let info = vk::DescriptorBufferInfo { buffer: self.buffer_raw(buffer, Some(binding), current), offset, range };
                        match bound.iter_mut().find(|b| b.0 == binding) {
                            Some(b) if b.1.buffer == info.buffer && b.1.offset == offset && b.1.range == range => continue,
                            Some(b) => b.1 = info,
                            None => bound.push((binding, info)),
                        }
                        stale = true;
                    }
                    Cmd::PushConstants { start, len } => {
                        pushed = Some((start, len));
                        let Some(p) = current else { continue };
                        let pl = self.pipelines.get(p);
                        let bytes = &list.data[start as usize..(start + len) as usize];
                        self.device
                            .cmd_push_constants(cmd, pl.layout, vk::ShaderStageFlags::ALL, 0, bytes);
                    }
                    Cmd::Scissor { x, y, w, h } => {
                        let (x, y, w, h) = if in_surface {
                            prerotate::scissor(sc_quarter, (sc_extent.width, sc_extent.height), x, y, w, h)
                        } else {
                            (x, y, w, h)
                        };
                        self.device.cmd_set_scissor(
                            cmd,
                            0,
                            &[vk::Rect2D { offset: vk::Offset2D { x, y }, extent: vk::Extent2D { width: w, height: h } }],
                        );
                    }
                    Cmd::Draw { vertices, instances, first_vertex, first_instance } => {
                        self.device
                            .cmd_draw(cmd, vertices, instances, first_vertex, first_instance);
                    }
                    Cmd::DrawIndirect { buffer, offset, count } => {
                        self.draw_indirect(cmd, self.buffer_raw(buffer, None, current), offset, count, false);
                    }
                    Cmd::IndexBuffer(buffer) => {
                        let b = self.buffer_raw(buffer, None, current);
                        self.device
                            .cmd_bind_index_buffer(cmd, b, 0, vk::IndexType::UINT32);
                    }
                    Cmd::DrawIndexedIndirect { buffer, offset, count } => {
                        self.draw_indirect(cmd, self.buffer_raw(buffer, None, current), offset, count, true);
                    }
                    Cmd::DrawMeshIndirectCount { buffer, offset, count_buffer, count_offset, max } => {
                        let b = self.buffer_raw(buffer, None, current);
                        let c = self.buffer_raw(count_buffer, None, current);
                        self.mesh_fn.as_ref().expect("mesh pipeline").cmd_draw_mesh_tasks_indirect_count(
                            cmd, b, offset, c, count_offset, max, 12,
                        );
                    }
                    Cmd::DrawIndexedIndirectCount { buffer, offset, count_buffer, count_offset, max }
                    | Cmd::DrawIndirectCount { buffer, offset, count_buffer, count_offset, max } => {
                        let indexed = matches!(cmd_item, Cmd::DrawIndexedIndirectCount { .. });
                        let b = self.buffer_raw(buffer, None, current);
                        let c = self.buffer_raw(count_buffer, None, current);
                        match &self.draw_count_fn {
                            Some(f) if indexed => {
                                f.cmd_draw_indexed_indirect_count(cmd, b, offset, c, count_offset, max, size_of::<DrawIndexedArgs>() as u32)
                            }
                            Some(f) => f.cmd_draw_indirect_count(cmd, b, offset, c, count_offset, max, size_of::<DrawArgs>() as u32),
                            None => {
                                let (b, _) = self.frames[self.slot].compacted.unwrap();
                                let at = compacted.pop().unwrap();
                                self.draw_indirect(cmd, self.buffer_raw(b, None, current), at, max, indexed);
                            }
                        }
                    }
                    Cmd::Dispatch { x, y, z } => self.device.cmd_dispatch(cmd, x, y, z),
                    Cmd::Barrier => self.memory_barrier(cmd),
                    Cmd::FillBuffer { buffer, offset, size, value } => {
                        let b = self.buffer_raw(buffer, None, current);
                        self.device.cmd_fill_buffer(cmd, b, offset, size, value);
                    }
                    Cmd::CopyDepthToBuffer { depth, buffer, offset } => {
                        let t = self.textures.get(depth.0);
                        // From the layout it is in (`EndPass` leaves a sampled depth target
                        // shader-readable), and back to it: assuming the attachment layout was
                        // wrong, and left the effects sampling it in the attachment layout.
                        let (image, width, height, was) = (t.image, t.desc.width, t.desc.height, t.layout);
                        let raw = self.buffer_raw(buffer, None, current);
                        self.barrier_image(cmd, image, depth_range(), was, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
                        let region = vk::BufferImageCopy::default()
                            .buffer_offset(offset)
                            .image_subresource(vk::ImageSubresourceLayers {
                                aspect_mask: vk::ImageAspectFlags::DEPTH,
                                mip_level: 0,
                                base_array_layer: 0,
                                layer_count: 1,
                            })
                            .image_extent(vk::Extent3D { width, height, depth: 1 });
                        self.device
                            .cmd_copy_image_to_buffer(cmd, image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, raw, &[region]);
                        // An image never used yet goes back to being a depth attachment.
                        let back = if was == vk::ImageLayout::UNDEFINED { vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL } else { was };
                        self.barrier_image(cmd, image, depth_range(), vk::ImageLayout::TRANSFER_SRC_OPTIMAL, back);
                        self.textures.get_mut(depth.0).layout = back;
                    }
                    Cmd::Upscale { color, depth, motion, output, normals, albedo, specular, hit_distance, start } => {
                        let size = size_of::<UpscaleParams>();
                        let params: UpscaleParams = bytemuck::pod_read_unaligned(&list.data[start as usize..start as usize + size]);
                        self.record_upscale(cmd, [color, depth, motion, output], [normals, albedo, specular, hit_distance], &params);
                        // An upscaler leaves its own pipeline and bindings behind.
                        current = None;
                        bound.clear();
                        accels.clear();
                    }
                    // Batched above.
                    Cmd::BuildBlas(_) => {}
                    Cmd::BuildTlas(a) => self.rt_build_tlas(cmd, a.0),
                    Cmd::BindAccel { binding, accel } => {
                        let Some(raw) = self.rt_tlas_raw(accel.0) else { continue };
                        match accels.iter_mut().find(|a| a.0 == binding) {
                            Some(a) => a.1 = raw,
                            None => accels.push((binding, raw)),
                        }
                        stale = true;
                    }
                    Cmd::Mark | Cmd::Probe(_) => {
                        markers.record(cmd_item);
                        if marks < MAX_MARKS - 1 {
                            self.device
                                .cmd_write_timestamp(cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, self.queries, first_query + marks);
                            marks += 1;
                        }
                    }
                }
            }

            if !blas_batch.is_empty() {
                self.rt_build_blases(cmd, &blas_batch);
            }
            replayed = tick();
            let old = self.swapchain.as_ref().unwrap().layouts[image_index as usize];
            // chiacraft: a streamed capture's frame too (`stream.rs`).
            if self.stream_wanted() && !self.capture_requested {
                let fmt = self.swapchain.as_ref().unwrap().format;
                self.barrier_image(cmd, sc_image, color_range(1), old, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
                self.stream_record(cmd, sc_image, sc_extent, fmt);
                self.barrier_image(cmd, sc_image, color_range(1), vk::ImageLayout::TRANSFER_SRC_OPTIMAL, vk::ImageLayout::PRESENT_SRC_KHR);
            } else if self.capture_requested {
                self.capture_requested = false;
                let (w, h) = (sc_extent.width, sc_extent.height);
                let (buf, alloc) = raw_buffer(
                    &self.device,
                    &mut self.allocator,
                    self.spill,
                    (w * h * 4) as u64,
                    vk::BufferUsageFlags::TRANSFER_DST,
                    MemoryLocation::GpuToCpu,
                    "capture",
                );
                self.barrier_image(cmd, sc_image, color_range(1), old, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
                let region = [vk::BufferImageCopy::default()
                    .image_subresource(vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    })
                    .image_extent(vk::Extent3D { width: w, height: h, depth: 1 })];
                self.device
                    .cmd_copy_image_to_buffer(cmd, sc_image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, buf, &region);
                let fmt = self.swapchain.as_ref().unwrap().format;
                self.stream_record(cmd, sc_image, sc_extent, fmt);
                self.barrier_image(cmd, sc_image, color_range(1), vk::ImageLayout::TRANSFER_SRC_OPTIMAL, vk::ImageLayout::PRESENT_SRC_KHR);
                self.capture = Some((buf, alloc, w, h, fmt, sc_quarter));
            } else {
                self.barrier_image(cmd, sc_image, color_range(1), old, vk::ImageLayout::PRESENT_SRC_KHR);
            }
            self.swapchain.as_mut().unwrap().layouts[image_index as usize] = vk::ImageLayout::PRESENT_SRC_KHR;
            self.device
                .cmd_write_timestamp(cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, self.queries, first_query + marks);
            self.frames[self.slot].markers = markers;
            self.frames[self.slot].marks = marks + 1;
            self.device.end_command_buffer(cmd).ok();
            ended = tick();

            let frame = &mut self.frames[self.slot];
            let rendered = self.swapchain.as_ref().unwrap().rendered[image_index as usize];
            let waits = [frame.acquired];
            // Only drawing into the swapchain image waits for it (its barriers from UNDEFINED or
            // PRESENT start at this stage): the frame's uploads, compute and offscreen passes go first.
            let stages =
                [if all_barriers() { vk::PipelineStageFlags::ALL_COMMANDS } else { vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT }];
            let signals = [rendered];
            let cmds = [cmd];
            let submit = vk::SubmitInfo::default()
                .wait_semaphores(&waits)
                .wait_dst_stage_mask(&stages)
                .command_buffers(&cmds)
                .signal_semaphores(&signals);
            self.device.reset_fences(&[frame.fence]).ok();
            queued = std::time::Instant::now();
            if let Err(e) = self.device.queue_submit(self.queue, &[submit], frame.fence) {
                log::error!("vkQueueSubmit: {e:?}");
            }
            frame.waited = false;
            submitted = std::time::Instant::now();
            self.stream_submitted();
            if let Some(u) = self.upscaler.as_mut() {
                u.mark(upscale::Mark::RenderSubmitEnd);
                u.mark(upscale::Mark::PresentStart);
            }

            let swapchains = [self.swapchain.as_ref().unwrap().raw];
            let indices = [image_index];
            let wait = [rendered];
            let present = vk::PresentInfoKHR::default()
                .wait_semaphores(&wait)
                .swapchains(&swapchains)
                .image_indices(&indices);
            presenting = tick();
            let result = self.swapchain_fn.queue_present(self.queue, &present);
            returned = tick();
            if let Some(u) = self.upscaler.as_mut() {
                u.mark(upscale::Mark::PresentEnd);
            }
            match result {
                Ok(suboptimal) if !suboptimal || self.turned => {}
                Ok(_) | Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => self.dirty_swapchain = true,
                Err(e) => {
                    log::error!("vkQueuePresentKHR: {e:?}");
                    // chiacraft: a warm running now is blamed (`crumb::device_trouble`).
                    if matches!(e, vk::Result::ERROR_SURFACE_LOST_KHR | vk::Result::ERROR_DEVICE_LOST) {
                        weft_render::crumb::device_trouble(&format!("{e:?}"));
                    }
                }
            }
            result.is_ok()
        };
        self.slot = (self.slot + 1) % FRAMES;
        self.save_pipeline_cache();
        self.log_submit(began, queued, submitted);
        if trace && began.elapsed() >= std::time::Duration::from_millis(2) {
            log::info!(target: "frame",
                "VKSUB1 {} cmds={} uploads={} setup_us={} upload_rt_us={} replay_us={} end_us={} fence_us={} queue_us={} markers_us={} present_us={} finish_us={}",
                list.frame_id, list.cmds.len(), upload_count, (setup - began).as_micros(), (uploaded - setup).as_micros(),
                (replayed - uploaded).as_micros(), (ended - replayed).as_micros(), (queued - ended).as_micros(),
                (submitted - queued).as_micros(), (presenting - submitted).as_micros(), (returned - presenting).as_micros(),
                returned.elapsed().as_micros());
        }
        presented
    }

    fn request_capture(&mut self) {
        self.capture_requested = true;
    }

    fn take_slot_timing(&mut self) -> Option<weft_render::SlotTiming> {
        self.slot_timing.take()
    }

    fn gpu_profile(&self) -> Option<&GpuProfile> {
        (!self.profile.parts.is_empty()).then_some(&self.profile)
    }

    fn set_stream(&mut self, slots: u32) -> bool {
        self.stream_set(slots)
    }

    fn stream_frame(&mut self, tag: u64) {
        self.stream_ask(tag);
    }

    fn stream_ready(&mut self) -> bool {
        self.stream_is_ready()
    }

    fn poll_stream(&mut self) -> Option<FrameGrab> {
        self.stream_poll()
    }

    fn stream_skipped(&self) -> u64 {
        self.stream_skips()
    }

    fn take_capture(&mut self) -> Option<Capture> {
        let (buf, alloc, w, h, fmt, quarter) = self.capture.take()?;
        unsafe { self.device.device_wait_idle().ok() };
        let mut rgba = alloc.mapped_slice().unwrap()[..(w * h * 4) as usize].to_vec();
        if matches!(fmt, vk::Format::B8G8R8A8_SRGB | vk::Format::B8G8R8A8_UNORM) {
            for px in rgba.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
        }
        self.defer(Deferred::Buffer(buf, alloc));
        // chiacraft (a22-fixes): drawn turned (`prerotate`): turned back, the picture's way round.
        let (w, h, rgba) = if quarter != 0 { prerotate::unturn_rgba(quarter, (w, h), &rgba) } else { (w, h, rgba) };
        Some(Capture { width: w, height: h, rgba })
    }

    fn wait_idle(&mut self) {
        unsafe { self.device.device_wait_idle().ok() };
    }
}

impl Drop for VulkanBackend {
    fn drop(&mut self) {
        for t in self.compile_threads.drain(..) {
            let _ = t.join();
        }
        self.merge_compute_cache();
        // A batch still warming finishes the pipelines it is at and starts none more; what it
        // compiled is kept for the next start.
        for w in &self.warm_behind {
            w.2.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        // chiacraft: one pipeline of a shader pack's world shader compiled cold on MoltenVK for
        // minutes, and a quit while one was warming (the first start's world shader, warmed ahead
        // on the title) waited for it: the game closed minutes later (mmfix1, 11-29). After a short
        // grace the device is left as it is to the process's end, its threads still using it.
        let grace = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while self.warm_behind.iter().any(|w| !w.1.is_finished()) && std::time::Instant::now() < grace {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if self.warm_behind.iter().any(|w| !w.1.is_finished()) {
            log::warn!("pipelines still compiling at exit: the GPU device is left to the process's end");
            return;
        }
        for (_, t, _) in std::mem::take(&mut self.warm_behind) {
            if let Ok(done) = t.join() {
                self.finish_warm(done);
            }
        }
        unsafe {
            self.device.device_wait_idle().ok();
            for m in std::mem::take(&mut self.made_behind) {
                self.device.destroy_pipeline(m.raw, None);
                self.device.destroy_pipeline_layout(m.layout, None);
                self.device
                    .destroy_descriptor_set_layout(m.set_layout, None);
            }
            // Streamline frees its own before the device goes.
            self.upscaler = None;
            for i in 0..self.frames.len() {
                let deferred = std::mem::take(&mut self.frames[i].deferred);
                for d in deferred {
                    self.destroy_now(d);
                }
                for (buffer, alloc, _) in std::mem::take(&mut self.frames[i].staging.chunks) {
                    self.device.destroy_buffer(buffer, None);
                    self.allocator.free(alloc).ok();
                }
                let f = &self.frames[i];
                for &p in &f.set_pools {
                    self.device.destroy_descriptor_pool(p, None);
                }
                for &fb in &f.framebuffers {
                    self.device.destroy_framebuffer(fb, None);
                }
                self.device.destroy_command_pool(f.pool, None);
                self.device.destroy_semaphore(f.acquired, None);
                self.device.destroy_fence(f.fence, None);
            }
            self.rt_drop();
            self.device.destroy_query_pool(self.queries, None);
            if let Some((buf, alloc, ..)) = self.capture.take() {
                self.device.destroy_buffer(buf, None);
                self.allocator.free(alloc).ok();
            }
            self.stream_drop();
            for i in 0..self.buffers.items.len() as u32 {
                if let Some(b) = self.buffers.remove(i) {
                    self.device.destroy_buffer(b.raw, None);
                    self.allocator.free(b.alloc).ok();
                }
            }
            for i in 0..self.textures.items.len() as u32 {
                if let Some(t) = self.textures.remove(i) {
                    self.device.destroy_image_view(t.view, None);
                    if t.array_view != vk::ImageView::null() {
                        self.device.destroy_image_view(t.array_view, None);
                    }
                    if !t.shared {
                        self.device.destroy_image(t.image, None);
                        self.allocator.free(t.alloc).ok();
                    }
                }
            }
            if let Some(pages) = self.pages.take() {
                for (_, p) in pages.shared {
                    self.device.destroy_image_view(p.view, None);
                    self.device.destroy_image(p.image, None);
                    self.allocator.free(p.alloc).ok();
                }
            }
            for i in 0..self.pipelines.items.len() as u32 {
                if let Some(p) = self.pipelines.remove(i) {
                    self.device.destroy_pipeline(p.raw, None);
                    self.device.destroy_pipeline_layout(p.layout, None);
                    self.device
                        .destroy_descriptor_set_layout(p.set_layout, None);
                }
            }
            for s in self.samplers {
                self.device.destroy_sampler(s, None);
            }
            for (_, p) in self.passes.drain() {
                self.device.destroy_render_pass(p, None);
            }
            // chiacraft (first-compile-4): the last write done, this one made and waited for.
            if let Some(t) = self.cache_saver.take() {
                let _ = t.join();
            }
            self.save_pipeline_cache();
            if let Some(t) = self.cache_saver.take() {
                let _ = t.join();
            }
            self.device
                .destroy_pipeline_cache(self.pipeline_cache, None);
            for c in self.retired_caches.drain(..) {
                self.device.destroy_pipeline_cache(c, None);
            }
            self.device.destroy_descriptor_pool(self.global_pool, None);
            self.device.destroy_descriptor_pool(self.sampler_pool, None);
            self.device
                .destroy_descriptor_set_layout(self.sampler_layout, None);
            self.device
                .destroy_descriptor_set_layout(self.global_layout, None);
            if let Some(sc) = self.swapchain.take() {
                self.destroy_swapchain(sc);
            }
            ManuallyDrop::drop(&mut self.allocator);
            self.device.destroy_device(host_alloc::callbacks());
            self.surface_fn.destroy_surface(self.surface, None);
            if let Some((f, m)) = self.debug.take() {
                f.destroy_debug_utils_messenger(m, None);
            }
            self.instance.destroy_instance(host_alloc::callbacks());
        }
    }
}

/// `WEFT_EARLY_WAIT=1`: a write before the frame slot is ready waits for the GPU there and then,
/// as before (to compare with keeping it on the CPU until the slot is waited on).
fn early_wait() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("WEFT_EARLY_WAIT").is_some())
}

/// The stages and accesses an image barrier waits on (`src`, for the layout it leaves) or makes
/// wait (for the layout it enters), from how an image in that layout is used here. They were all
/// `ALL_COMMANDS` both ways: a full drain at each of a frame's 40-50 pass edges on desktop GPUs,
/// and on MoltenVK every pass's vertex stage waiting on the last one's fragments (perf review).
/// `WEFT_ALL_BARRIERS=1` puts every barrier back to `ALL_COMMANDS`, to compare.
fn layout_stages(layout: vk::ImageLayout, src: bool) -> (vk::PipelineStageFlags, vk::AccessFlags) {
    use vk::{AccessFlags as A, ImageLayout as L, PipelineStageFlags as S};
    let shaders = S::ALL_GRAPHICS | S::COMPUTE_SHADER;
    if all_barriers() {
        return if src { (S::ALL_COMMANDS, A::MEMORY_WRITE) } else { (S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE) };
    }
    match (layout, src) {
        // Contents dropped: only the work that last used the image (for writing it again after
        // it was read) and the swapchain's acquire, which waits at colour output.
        (L::UNDEFINED, true) => {
            (shaders | S::COLOR_ATTACHMENT_OUTPUT | S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS | S::TRANSFER, A::empty())
        }
        (L::COLOR_ATTACHMENT_OPTIMAL, true) => (S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_WRITE),
        (L::COLOR_ATTACHMENT_OPTIMAL, false) => (S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE),
        (L::DEPTH_STENCIL_ATTACHMENT_OPTIMAL, true) => {
            (S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS, A::DEPTH_STENCIL_ATTACHMENT_WRITE)
        }
        (L::DEPTH_STENCIL_ATTACHMENT_OPTIMAL, false) => {
            (S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS, A::DEPTH_STENCIL_ATTACHMENT_READ | A::DEPTH_STENCIL_ATTACHMENT_WRITE)
        }
        // Sampled: reads only, so what follows just waits for them to finish (no access to flush).
        (L::SHADER_READ_ONLY_OPTIMAL, true) => (shaders, A::empty()),
        (L::SHADER_READ_ONLY_OPTIMAL, false) => (shaders, A::SHADER_READ),
        (L::TRANSFER_DST_OPTIMAL, true) => (S::TRANSFER, A::TRANSFER_WRITE),
        (L::TRANSFER_DST_OPTIMAL, false) => (S::TRANSFER, A::TRANSFER_WRITE),
        (L::TRANSFER_SRC_OPTIMAL, true) => (S::TRANSFER, A::empty()),
        (L::TRANSFER_SRC_OPTIMAL, false) => (S::TRANSFER, A::TRANSFER_READ),
        // From presenting: after the acquire, which waits at colour output. To presenting: the
        // semaphore that present waits on covers it (nothing waits on the barrier itself).
        (L::PRESENT_SRC_KHR, true) => (S::COLOR_ATTACHMENT_OUTPUT, A::empty()),
        (L::PRESENT_SRC_KHR, false) => (S::BOTTOM_OF_PIPE, A::empty()),
        (_, true) => (S::ALL_COMMANDS, A::MEMORY_WRITE),
        (_, false) => (S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE),
    }
}

/// `WEFT_ALL_BARRIERS=1`: image barriers and the acquire wait at `ALL_COMMANDS`, as before.
fn all_barriers() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("WEFT_ALL_BARRIERS").is_some())
}

#[cfg(test)]
mod tests {
    /// Every sampled image of a texture picked per pixel ends up marked, whatever naga does.
    #[test]
    fn sampled_images_of_varying_textures_are_non_uniform() {
        let shader = weft_render::Shader::from_wgsl(
            "test",
            "@fragment fn fs(@location(0) @interpolate(flat) t: u32, @location(1) uv: vec2<f32>) -> @location(0) vec4<f32> {
                return textureSampleLevel(textures[t], nearest_clamp, uv, 0.0);
            }",
        )
        .unwrap();
        let options = naga::back::spv::PipelineOptions { shader_stage: naga::ShaderStage::Fragment, entry_point: "fs".into() };
        let mut words = naga::back::spv::write_vec(&shader.module, &shader.info, &Default::default(), Some(&options)).unwrap();
        super::non_uniform_samples(&mut words);
        let (mut marked, mut sampled) = (Vec::new(), Vec::new());
        let mut at = 5;
        while at < words.len() {
            let count = (words[at] >> 16) as usize;
            match words[at] & 0xffff {
                71 if words[at + 2] == 5300 => marked.push(words[at + 1]),
                86 => sampled.push(words[at + 2]),
                _ => {}
            }
            at += count;
        }
        assert!(!sampled.is_empty());
        assert!(sampled.iter().all(|s| marked.contains(s)), "sampled {sampled:?}, marked {marked:?}");
    }

    use ash::vk;

    fn memory(heaps: &[vk::MemoryHeapFlags], types: &[(vk::MemoryPropertyFlags, u32)]) -> vk::PhysicalDeviceMemoryProperties {
        let mut mem = vk::PhysicalDeviceMemoryProperties {
            memory_heap_count: heaps.len() as u32,
            memory_type_count: types.len() as u32,
            ..Default::default()
        };
        for (i, &flags) in heaps.iter().enumerate() {
            mem.memory_heaps[i] = vk::MemoryHeap { size: 1 << 30, flags };
        }
        for (i, &(property_flags, heap_index)) in types.iter().enumerate() {
            mem.memory_types[i] = vk::MemoryType { property_flags, heap_index };
        }
        mem
    }

    #[test]
    fn spill_goes_to_system_memory_only() {
        use vk::MemoryPropertyFlags as P;
        let host = P::HOST_VISIBLE | P::HOST_COHERENT;
        // A discrete GPU (NVIDIA's layout): its own heap, system memory, and the small BAR heap
        // that is device local too.
        let discrete = memory(
            &[vk::MemoryHeapFlags::DEVICE_LOCAL, vk::MemoryHeapFlags::empty(), vk::MemoryHeapFlags::DEVICE_LOCAL],
            &[(P::empty(), 1), (P::DEVICE_LOCAL, 0), (host, 1), (host | P::HOST_CACHED, 1), (P::DEVICE_LOCAL | host, 2)],
        );
        assert_eq!(super::spill_types(&discrete), 0b01101);
        // Shared memory (Apple): every heap is the GPU's, so nothing to spill to.
        let unified = memory(&[vk::MemoryHeapFlags::DEVICE_LOCAL], &[(P::DEVICE_LOCAL, 0), (P::DEVICE_LOCAL | host, 0)]);
        assert_eq!(super::spill_types(&unified), 0);
    }
}
