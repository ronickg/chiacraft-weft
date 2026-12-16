//! Player-chosen client packs. Resource packs (`resourcepacks/<id>/`) are laid out like mod assets
//! per namespace (`<ns>/textures/...`, `<ns>/lang/...`, `.ctm`, GUI textures) and stack in the order the
//! player picks. A shader pack (`shaderpacks/<id>/`) replaces engine shaders file by file
//! (`world.wgsl`, `entity.wgsl`, `model.wgsl`, `particle.wgsl`, `sky.wgsl`, `post.wgsl`, `ui.wgsl`) and has
//! to keep their entry points (structs and bindings come from the prelude); a file that fails to
//! compile falls back to the engine's own, an asset under `core:shaders/`.
//! Snippets mods ship (`shaders/<kind>/`, see `shaders.rs`) are assets, overridden by resource
//! packs like textures. Both may have a `pack.cfg` with
//! `name = ...` and `description = ...`.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::RwLock;

use crate::assets::Assets;

use weft_render::{Shader, ShaderError};

use crate::app::{Ctx, Request};
use crate::screens::{BuildCx, Screen, back_button, button, field_label, group_gap, label, window, window_list};
use crate::ui::{Justify, Kind, Style, Ui};

pub struct PackInfo {
    pub id: String,
    pub name: String,
    pub description: String,
}

pub fn list(dir: &Path) -> Vec<PackInfo> {
    let mut out: Vec<PackInfo> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let id = e.file_name().to_string_lossy().into_owned();
            let cfg = std::fs::read_to_string(e.path().join("pack.cfg")).unwrap_or_default();
            let get = |key: &str| crate::kv::get(&cfg, key).map(str::to_string);
            PackInfo { name: get("name").unwrap_or_else(|| id.clone()), description: get("description").unwrap_or_default(), id }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn resource_dir(run_dir: &Path) -> PathBuf {
    run_dir.join("resourcepacks")
}

pub fn shader_dir(run_dir: &Path) -> PathBuf {
    run_dir.join("shaderpacks")
}

/// Folders of the enabled resource packs that exist, highest priority first.
pub fn enabled(run_dir: &Path, ids: &[String]) -> Vec<PathBuf> {
    let found: Vec<PathBuf> = ids
        .iter()
        .map(|id| resource_dir(run_dir).join(id))
        .filter(|p| {
            // chiacraft (lod-ab, 11-28): a named pack with no folder was dropped silently (Weft bug).
            let found = p.is_dir();
            if !found {
                log::warn!("resource pack not found, skipped: {}", p.display());
            }
            found
        })
        .collect();
    // The packs a comparison run drew with, proven in its log ("Same content, proven").
    let names: Vec<_> = found
        .iter()
        .filter_map(|p| p.file_name())
        .map(|n| n.to_string_lossy())
        .collect();
    log::info!("resource packs loaded: {}", if names.is_empty() { "none".into() } else { names.join(", ") });
    found
}

struct Pack {
    dir: PathBuf,
    flags: Vec<String>,
    snow_line_sea_level: Option<f32>,
    options: Vec<String>,
    ids: Vec<Option<u32>>,
    catalog: usize,
    bake: Vec<usize>,
    stamp: Option<std::time::SystemTime>,
    checked: std::time::Instant,
}

static SHADER_PACK: RwLock<Option<Pack>> = RwLock::new(None);

fn catalog_key() -> usize {
    crate::content::try_content().map_or(0, |c| std::ptr::from_ref(c) as usize)
}

impl Pack {
    fn load(dir: PathBuf) -> Self {
        let path = dir.join("pack.cfg");
        let stamp = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let (options, bake) = parse_options(&text);
        let flags = text.lines().filter_map(|line| {
            let (name, value) = line.split_once('=')?;
            (value.trim() == "true").then(|| name.trim().to_string())
        }).collect();
        let ids = options.iter().map(|n| crate::config::try_by_name(n)).collect();
        let snow_line_sea_level = text.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            if key.trim() != "snow_line_sea_level" {
                return None;
            }
            value.trim().parse::<f32>().ok().filter(|y| y.is_finite())
        });
        Self { dir, flags, snow_line_sea_level, options, ids, catalog: catalog_key(), bake, stamp, checked: std::time::Instant::now() }
    }

    fn value(&self, i: usize) -> f64 {
        self.ids[i].map_or(0.0, crate::config::get)
    }
}

/// Preserve live edits. Check once per half second, never in individual draw calls.
/// Explicit reloads (including reselecting the same directory) take effect immediately.
pub fn refresh_config() {
    let pack = SHADER_PACK.read().unwrap();
    let Some(p) = pack.as_ref() else { return };
    if p.catalog == catalog_key() && p.checked.elapsed().as_millis() < 500 {
        return;
    }
    drop(pack);
    let mut pack = SHADER_PACK.write().unwrap();
    if let Some(p) = pack.as_mut() {
        p.checked = std::time::Instant::now();
        let stamp = std::fs::metadata(p.dir.join("pack.cfg")).and_then(|m| m.modified()).ok();
        if stamp != p.stamp || p.catalog != catalog_key() {
            *p = Pack::load(p.dir.clone());
        }
    }
}

pub fn set_shader_pack(dir: Option<PathBuf>) {
    let pack = dir.map(Pack::load);
    *SHADER_PACK.write().unwrap() = pack;
}

/// chiacraft: the shader pack in use now (None while one is held back or left out).
pub fn shader_pack_in_use() -> Option<PathBuf> {
    SHADER_PACK.read().unwrap().as_ref().map(|p| p.dir.clone())
}

/// chiacraft: a pack (or the built-in shaders) was clicked in the Shader Packs screen, even the one
/// already chosen: once the screen closes, a pack left out after a crash is tried again
/// (`Running::packs_changed`).
pub static PICKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// chiacraft: "Recompile shaders" was pressed in the Shader Packs screen (`Running::recompile_shaders`).
pub static RECOMPILE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// chiacraft: the chosen shader pack is not in use: held back while it compiles, or left out after
/// a crash compiling it (`Running::set_pack_held`, `Running::pack_crashed`). The screen effects
/// mods ask for with it wait meanwhile (`Client::update_environment`).
pub static CHOSEN_OUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Packs that turn rain into snow over a twelve-block band specify
/// the world Y from which their shader measures the snow line.
/// Other packs and the plain renderer use only the biome phase.
pub(crate) fn snow_line_sea_level() -> Option<f32> {
    SHADER_PACK.read().unwrap().as_ref().and_then(|p| p.snow_line_sea_level)
}

/// chiacraft: whether a shader pack is in use now (none while one is held back to compile,
/// `Running::hold_pack_if_warming`).
pub fn in_use() -> bool {
    SHADER_PACK.read().unwrap().is_some()
}

/// The chosen pack's `pack.cfg` says `translucent_depth = true`: see-through blocks (water,
/// glass) write depth, so screen effects find the water's surface (reflections), at the price of
/// hiding blended particles behind them.
pub fn translucent_depth() -> bool {
    pack_flag("translucent_depth")
}

/// The chosen pack's `pack.cfg` says `sun_shadows = true`: the engine draws the terrain from the
/// sun into a shadow map each frame (`scene.shadow`), and the pack's `world.wgsl` has the
/// `fs_shadow` entry that pass uses.
pub fn sun_shadows() -> bool {
    pack_flag("sun_shadows")
}

/// The chosen pack's `pack.cfg` says `water_behind = true`: the world is copied before what is seen
/// through it is drawn, for water that bends and tints what lies under it (`scene.behind`).
/// Without a pack too (chiacraft): the engine's own water blends over it as vanilla's does (`world.wgsl`'s
/// `fs_translucent`).
pub fn water_behind() -> bool {
    pack_flag("water_behind") || SHADER_PACK.read().unwrap().is_none()
}

/// The chosen pack's `pack.cfg` says `moon_opposite_sun = true`: the night's light, and so its
/// shadow map, comes from straight opposite the sun, as Minecraft's shader packs light it (chiacraft's
/// Bliss parity, 11-26), not from where the moon is drawn (`Scene::moon`, which lags by its phase).
pub fn moon_opposite_sun() -> bool {
    pack_flag("moon_opposite_sun")
}

/// The chosen pack's `pack.cfg` says `shadow_warp = true` (chiacraft's Bliss parity, 11-26): its near
/// sun shadow map may be drawn bent toward the player (`core:shadow_warp`, common.wgsl's
/// `shadow_warp`), and its lookups bend alike. Without it the map stays flat.
pub fn shadow_warp() -> bool {
    pack_flag("shadow_warp")
}

/// The chosen pack's `pack.cfg` says `merge_effects = true`: the screen effects run in one pass,
/// each on the color the one before it left at its own pixel; what one reads elsewhere on the
/// screen (`scene_at`) is the image before them all. On tile-based GPUs that saves storing and
/// loading the whole image between effects (`Post::apply`).
pub fn merge_effects() -> bool {
    pack_flag("merge_effects")
}

/// The most settings a pack's `options` line can name (`Scene::options`, four to a row).
pub const MAX_OPTIONS: usize = 192;

/// The settings the chosen pack reads (`options = a, b, ...` in its `pack.cfg`, at most
/// `MAX_OPTIONS`; past it the rest are dropped with an error naming each one):
/// their values reach every pack shader as `scene.options` (`Client::scene`), in that order, so a
/// pack's look can be tuned in the game's settings and swept with `--config` without editing
/// shaders. Read again when the file changes.
pub fn pack_options() -> Vec<String> {
    SHADER_PACK.read().unwrap().as_ref().map(|p| p.options.clone()).unwrap_or_default()
}

/// IDs are stable within a content catalog. Values remain live atomic reads.
pub fn for_each_option(mut visit: impl FnMut(usize, f64)) {
    if let Some(p) = SHADER_PACK.read().unwrap().as_ref() {
        for i in 0..p.ids.len() {
            visit(i, p.value(i));
        }
    }
}

/// chiacraft: the slots in `pack_options` of the settings the chosen pack bakes into its world
/// shader (`bake = a, b, ...` in its `pack.cfg`, each also in `options`): the world shader is
/// composed with their values as constants (`gpu_layout::Bake`, `BAKE_OPT_<slot>`), so the code a
/// switch leaves out is not in its pipelines at all, and is compiled again behind when one changes
/// (`WorldRenderer::bake_switch`). A uniform branch still weighs on NVIDIA's compiler: chiacraft's
/// `base:look_chain` and `base:look_sky_phys` as uniforms left 1.05 M live words in the 3060
/// laptop's translucent shader, as constants 0.43 M (first-compile-3, 12-04).
pub fn bake_slots() -> Vec<usize> {
    SHADER_PACK.read().unwrap().as_ref().map(|p| p.bake.clone()).unwrap_or_default()
}

pub fn parse_options(text: &str) -> (Vec<String>, Vec<usize>) {
    let list = |key: &str| -> Vec<String> {
        text.lines()
            .filter_map(|l| l.split_once('='))
            .filter(|(k, _)| k.trim() == key)
            .flat_map(|(_, v)| {
                v.split(',')
                    .map(|n| n.trim().to_string())
                    .collect::<Vec<_>>()
            })
            .filter(|n| !n.is_empty())
            .collect()
    };
    let names = list("options");
    if names.len() > MAX_OPTIONS {
        // A silent drop left settings reading 0 in the shaders (96 used to be the cap): say which.
        log::error!(
            "shader pack: {} options, only the first {MAX_OPTIONS} reach the shaders; dropped: {}",
            names.len(),
            names[MAX_OPTIONS..].join(", ")
        );
    }
    let names: Vec<String> = names.into_iter().take(MAX_OPTIONS).collect();
    let mut bake = Vec::new();
    for b in list("bake") {
        match names.iter().position(|n| *n == b) {
            Some(i) => bake.push(i),
            None => log::error!("shader pack: bakes {b}, which is not in its options"),
        }
    }
    (names, bake)
}

/// chiacraft: the values the chosen pack's baked options have now (`bake_slots`), by slot.
pub fn bake_options() -> Vec<(usize, f32)> {
    let pack = SHADER_PACK.read().unwrap();
    let Some(p) = pack.as_ref() else { return Vec::new() };
    p.bake.iter().map(|&i| (i, p.value(i) as f32)).collect()
}

pub fn bake_matches(opts: &[(usize, f32)]) -> bool {
    let pack = SHADER_PACK.read().unwrap();
    let Some(p) = pack.as_ref() else { return opts.is_empty() };
    p.bake.iter().map(|&i| (i, p.value(i) as f32)).eq(opts.iter().copied())
}

/// chiacraft: what the world shader composed now bakes (`gpu_layout::set_bake_prelude`): the HDR
/// world (set once at start), whether the pack's sky works the look out once a frame
/// (`fs_frame_look`, so `scene.frame_look.x` is set in the world's passes), and `bake_options`.
pub fn bake_wanted() -> crate::gpu_layout::Bake {
    crate::gpu_layout::Bake { hdr: crate::post::hdr(), frame_look: pack_uses("sky.wgsl", "fn fs_frame_look"), opts: bake_options() }
}

/// `name = true` in the chosen shader pack's `pack.cfg`.
fn pack_flag(name: &str) -> bool {
    SHADER_PACK.read().unwrap().as_ref().is_some_and(|p| p.flags.iter().any(|f| f == name))
}

/// The chosen pack's `name` mentions `what` (features the engine only pays for when used).
pub fn pack_uses(name: &str, what: &str) -> bool {
    pack_source(name).is_some_and(|s| s.contains(what))
}

pub(crate) fn pack_source(name: &str) -> Option<String> {
    let path = SHADER_PACK.read().unwrap().as_ref().map(|p| p.dir.join(name))?;
    std::fs::read_to_string(path)
        .ok()
        .map(|s| without_bom(&s).to_string())
}

/// Windows editors may save a file with a byte order mark, which WGSL has no place for.
fn without_bom(src: &str) -> &str {
    src.strip_prefix('\u{feff}').unwrap_or(src)
}

/// An engine shader as an asset (`core:shaders/<name>`) like everything else: development runs
/// read the source tree, so edits show after a reload.
fn engine_source(assets: &Assets, name: &str) -> String {
    let asset = format!("core:{}", name.trim_end_matches(".wgsl"));
    assets
        .read(&asset, "shaders", "wgsl")
        .map(|b| without_bom(&String::from_utf8_lossy(&b)).to_string())
        .unwrap_or_else(|| {
            log::error!("engine shader {name} is missing from the assets");
            String::new()
        })
}

/// An engine shader no pack replaces, after `prelude`.
pub fn engine_shader(assets: &Assets, name: &str, prelude: &str) -> Result<Shader, ShaderError> {
    Shader::from_wgsl(name, &format!("{prelude}{}", engine_source(assets, name)))
}

/// What every engine shader starts with: its prelude (structs, bindings, constants) and
/// `common.wgsl` (the lightmap, fog, the structs snippets get), so a shader only writes functions.
pub(crate) fn with_common(assets: &Assets, name: &str, src: &str) -> String {
    assemble(name, &engine_source(assets, "common.wgsl"), "", src, &bake_slots())
}

/// Same inputs and ordering for live pipelines and offline shader validation.
pub fn assemble(name: &str, common: &str, extra: &str, src: &str, slots: &[usize]) -> String {
    let mut source = crate::gpu_layout::prelude_with_slots(name, common, slots);
    source.push_str(extra);
    source.push_str(without_bom(src));
    source
}

/// `name` from the shader pack if it has a valid one, else the engine's.
pub fn shader(assets: &Assets, name: &str) -> Result<Shader, ShaderError> {
    if let Some(src) = pack_source(name) {
        match Shader::from_wgsl(name, &with_common(assets, name, &src)) {
            Ok(s) => return Ok(s),
            Err(e) => log::error!("shader pack {name}: {}", e.0),
        }
    }
    Shader::from_wgsl(name, &with_common(assets, name, &engine_source(assets, name)))
}

/// A shader pack's file composed with the world shader's prelude and the engine's `extra` after it
/// (the path tracer, `pathtrace.wgsl`); None when the pack has no such file.
pub fn world_side_shader(assets: &Assets, name: &str, extra: &str) -> Option<Result<Shader, ShaderError>> {
    let src = pack_source(name)?;
    let common = engine_source(assets, "common.wgsl");
    Some(Shader::from_wgsl(name, &assemble("world.wgsl", &common, extra, &src, &bake_slots())))
}

/// `shader` for engine shaders that take mod snippets (`shaders::compose`).
pub fn compose(
    assets: &Assets,
    name: &str,
    parts: &[(&crate::shaders::Hook, &[(String, String)])],
) -> Result<(Shader, Vec<crate::shaders::Slots>), ShaderError> {
    if let Some(src) = pack_source(name) {
        match crate::shaders::compose(name, &with_common(assets, name, &src), parts) {
            Ok(made) => return Ok(made),
            Err(e) => log::error!("shader pack {name}: {}", e.0),
        }
    }
    compose_engine(assets, name, parts)
}

/// chiacraft (first-compile-4): `compose`'s sources, made with the prelude as set now; the parse
/// (`ComposeSrc::compose`, the slow part: 30-60 ms for a pack's world shader) can run on any
/// thread after.
pub struct ComposeSrc {
    name: String,
    pack: Option<String>,
    engine: Option<String>,
}

/// `compose`'s sources (`ComposeSrc`). The engine's is made too where the pack has the file,
/// in case the pack's fails.
pub fn compose_src(assets: &Assets, name: &str) -> ComposeSrc {
    ComposeSrc {
        name: name.to_string(),
        pack: pack_source(name).map(|src| with_common(assets, name, &src)),
        engine: Some(with_common(assets, name, &engine_source(assets, name))),
    }
}

/// `compose_calm`'s source (`ComposeSrc`): None where the pack's `name` doesn't use them.
pub fn compose_calm_src(assets: &Assets, name: &str, dry: bool) -> Option<ComposeSrc> {
    let src = pack_source(name).filter(|s| s.contains("CALM") && (!dry || s.contains("DRY")))?;
    let calm = calm_variant(&with_common(assets, name, &src), dry);
    Some(ComposeSrc { name: name.to_string(), pack: Some(calm), engine: None })
}

pub fn calm_variant(source: &str, dry: bool) -> String {
    use crate::gpu_layout::{CALM_OFF, CALM_ON, DRY_OFF, DRY_ON};
    let calm = source.replacen(CALM_OFF, CALM_ON, 1);
    if dry { calm.replacen(DRY_OFF, DRY_ON, 1) } else { calm }
}

impl ComposeSrc {
    /// The shader parsed: the pack's, or where it fails (or there is none) the engine's; a calm
    /// source (no engine one) gives the pack's error.
    pub fn compose(
        &self,
        parts: &[(&crate::shaders::Hook, &[(String, String)])],
    ) -> Result<(Shader, Vec<crate::shaders::Slots>), ShaderError> {
        let name = &self.name;
        if let Some(src) = &self.pack {
            match crate::shaders::compose(name, src, parts) {
                Ok(made) => return Ok(made),
                Err(e) if self.engine.is_none() => return Err(e),
                Err(e) => log::error!("shader pack {name}: {}", e.0),
            }
        }
        crate::shaders::compose(name, self.engine.as_deref().unwrap_or_default(), parts)
    }

    /// `compose` for a calm source: the shader or None, its error logged.
    pub fn compose_calm(&self, parts: &[(&crate::shaders::Hook, &[(String, String)])]) -> Option<Shader> {
        match self.compose(parts) {
            Ok((s, _)) => Some(s),
            Err(e) => {
                log::error!("shader pack {} (calm): {}", self.name, e.0);
                None
            }
        }
    }
}

/// Use the engine's entry points for a pass an older shader pack predates.
pub(crate) fn compose_engine(
    assets: &Assets,
    name: &str,
    parts: &[(&crate::shaders::Hook, &[(String, String)])],
) -> Result<(Shader, Vec<crate::shaders::Slots>), ShaderError> {
    crate::shaders::compose(name, &with_common(assets, name, &engine_source(assets, name)), parts)
}

/// `compose` with `CALM` true (`gpu_layout::CALM_ON`), and with `dry` `DRY` too, when the pack's
/// `name` uses them; None otherwise or when it fails (the plainer pipelines then serve).
pub fn compose_calm(assets: &Assets, name: &str, parts: &[(&crate::shaders::Hook, &[(String, String)])], dry: bool) -> Option<Shader> {
    compose_calm_src(assets, name, dry)?.compose_calm(parts)
}

pub(crate) fn open_folder(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    open_path(dir);
}

/// Opens a file or folder the way the system does (Explorer, Finder, xdg-open).
pub(crate) fn open_path(path: &Path) {
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(opener).arg(path).spawn() {
        log::warn!("opening {}: {e}", path.display());
    }
}

fn pack_text(ui: &mut Ui, cx: &BuildCx, info: &PackInfo, name_class: &str) {
    let t = ui.text(cx.rich(&info.name), name_class);
    // The name at 2x like the window's labels where it fits (style 1), what it is under it at 1x.
    if list_class(cx).1 {
        field_label(ui, cx, t);
    }
    if !info.description.is_empty() {
        ui.text(cx.rich(&info.description), "dim");
    }
}

/// A pack's row with the handle it is dragged by; `dragged` leaves it dim under the cursor's copy.
fn pack_row(ui: &mut Ui, cx: &BuildCx, info: &PackInfo, dragged: bool) {
    let row = ui.panel("button", Style::row().pad(4.0).gap(4.0).stretch(), |ui| {
        ui.container(Style::default().gap(1.0).w(198.0), |ui| pack_text(ui, cx, info, if dragged { "dim" } else { "default" }));
        ui.container(Style::default().grow(), |_| {});
        let icon = cx.look.texture("icon_drag", "");
        let handle = ui.button("button", Style::default().w(20.0).h(20.0), Rc::new(|_: &mut Ctx| {}), |ui| {
            if let Some(texture) = icon {
                ui.add(Kind::Image { texture, color: 0xFFFFFFFF }, Style::default().w(9.0).h(9.0));
            }
        });
        ui.set_id(handle, &format!("pack_handle:{}", info.id));
    });
    ui.set_id(row, &format!("pack:{}", info.id));
}

/// Where the cursor's copy of a dragged pack goes: its handle under the cursor.
fn ghost_at(cursor: glam::Vec2) -> [f32; 4] {
    [cursor.x + 16.0, cursor.y, 1.0, 0.5]
}

/// Available and selected resource packs side by side; the top selected pack wins. Packs move by
/// their handles, and the lists show where one would land while it is dragged. Put into effect
/// when the screen closes (`app::Running::apply_settings`).
#[derive(Default)]
pub struct ResourcePacks {
    dragging: Option<String>,
    cursor: glam::Vec2,
}

impl Screen for ResourcePacks {
    fn name(&self) -> &str {
        "core:resource_packs"
    }

    fn pauses(&self) -> bool {
        true
    }

    fn pointer(&mut self, cursor: glam::Vec2, ui: &mut Ui, ctx: &mut Ctx, _hud: &mut crate::hud::Hud) -> bool {
        let Some(id) = self.dragging.clone() else {
            let handle = ui
                .hit(cursor)
                .and_then(|h| ui.nodes[h].id.as_deref())
                .and_then(|i| i.strip_prefix("pack_handle:"));
            let Some(id) = handle.filter(|_| ctx.input.pressed_button(0)) else { return false };
            self.dragging = Some(id.to_string());
            self.cursor = cursor;
            ctx.requests.push(Request::Rebuild);
            return true;
        };
        ui.hovered = None;
        if !ctx.input.held_button(0) {
            self.dragging = None;
            ctx.requests.push(Request::Rebuild);
            return true;
        }
        if cursor != self.cursor {
            self.cursor = cursor;
            if let Some(ghost) = ui.find("pack_ghost") {
                ui.nodes[ghost].style.at = Some(ghost_at(cursor));
                ui.dirty = true;
            }
        }
        let (Some(available), Some(chosen)) = (ui.find("packs_available"), ui.find("packs_selected")) else { return true };
        let (left, right) = (ui.nodes[available].rect, ui.nodes[chosen].rect);
        let before = crate::settings::resource_packs();
        let mut packs: Vec<String> = before.iter().filter(|p| **p != id).cloned().collect();
        if cursor.x >= (left.x + left.w + right.x) / 2.0 {
            let above = packs
                .iter()
                .filter_map(|p| ui.find(&format!("pack:{p}")))
                .filter(|&n| ui.nodes[n].rect.y + ui.nodes[n].rect.h / 2.0 < cursor.y)
                .count();
            packs.insert(above, id);
        }
        if packs != before {
            crate::settings::set_resource_packs(&packs);
            ctx.requests.push(Request::Rebuild);
        }
        true
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        let dir = resource_dir(&cx.settings.run_dir);
        let all = list(&dir);
        let selected = crate::settings::resource_packs();
        let missing =
            |id: &str| PackInfo { id: id.to_string(), name: id.to_string(), description: cx.lang.get("packs.missing").to_string() };
        let dragging = self.dragging.as_deref();
        // Style 1: the menu window, each list in a sunken well under its 2x heading (2 apart), the
        // two 12 apart, the buttons a group below (`UI Style Guide.md`, "Spacing").
        let (list, framed) = list_class(cx);
        let (column_gap, head_gap) = if framed { (12.0, 2.0) } else { (8.0, 4.0) };
        window(ui, cx, "settings.resource_packs", 6.0, |ui| {
            // In style 1 the lists are a fixed height, what the screen leaves under the heading
            // and over the buttons (nothing to grow into in a window).
            let lists = Style::row().gap(column_gap).grow().h(0.0).stretch();
            let lists = if framed { lists.h((cx.size.y - 150.0).clamp(80.0, 260.0)) } else { lists };
            ui.container(window_list(lists, false), |ui| {
                ui.container(Style::default().gap(head_gap).w(260.0).stretch(), |ui| {
                    let t = label(ui, cx, "packs.available", &[], "default");
                    field_label(ui, cx, t);
                    let panel = ui.panel(
                        list,
                        Style::default()
                            .pad(6.0)
                            .gap(4.0)
                            .stretch()
                            .grow()
                            .h(0.0)
                            .scroll()
                            .snap_rows(framed),
                        |ui| {
                            let available: Vec<&PackInfo> = all.iter().filter(|p| !selected.contains(&p.id)).collect();
                            if available.is_empty() {
                                label(ui, cx, if all.is_empty() { "packs.none" } else { "packs.all_selected" }, &[], "dim");
                            }
                            for p in available {
                                pack_row(ui, cx, p, dragging == Some(p.id.as_str()));
                            }
                        },
                    );
                    ui.set_id(panel, "packs_available");
                });
                ui.container(Style::default().gap(head_gap).w(260.0).stretch(), |ui| {
                    let t = label(ui, cx, "packs.selected", &[], "default");
                    field_label(ui, cx, t);
                    let panel = ui.panel(
                        list,
                        Style::default()
                            .pad(6.0)
                            .gap(4.0)
                            .stretch()
                            .grow()
                            .h(0.0)
                            .scroll()
                            .snap_rows(framed),
                        |ui| {
                            for id in &selected {
                                let gone = missing(id);
                                pack_row(ui, cx, all.iter().find(|p| &p.id == id).unwrap_or(&gone), dragging == Some(id.as_str()));
                            }
                        },
                    );
                    ui.set_id(panel, "packs_selected");
                });
            });
            group_gap(ui, cx);
            ui.container(Style::row().gap(6.0).justify(Justify::Center), |ui| {
                button(ui, cx, "packs.open_folder", &[], 160.0, move |_| open_folder(&dir));
                back_button(ui, cx, "menu.done", &[], 160.0, |c| c.requests.push(Request::Close));
            });
        });
        if let Some(id) = dragging {
            let gone = missing(id);
            let info = all.iter().find(|p| p.id == id).unwrap_or(&gone);
            let mut style = Style::default().w(234.0).pad(4.0).gap(1.0);
            style.at = Some(ghost_at(self.cursor));
            let ghost = ui.panel("button", style, |ui| pack_text(ui, cx, info, "default"));
            ui.set_id(ghost, "pack_ghost");
        }
    }
}

/// One shader pack or the built-in shaders.
pub struct ShaderPacks;

impl Screen for ShaderPacks {
    fn name(&self) -> &str {
        "core:shader_packs"
    }

    fn pauses(&self) -> bool {
        true
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        let dir = shader_dir(&cx.settings.run_dir);
        let all = list(&dir);
        let current = crate::settings::shader_pack();
        // Style 1: the menu window, the packs as 2x menu buttons in a sunken well, the buttons a
        // group below.
        let (list, framed) = list_class(cx);
        let class = if framed { "menu_button" } else { "button" };
        window(ui, cx, "settings.shader_packs", 6.0, |ui| {
            let style = Style::default()
                .pad(if framed { 6.0 } else { 8.0 })
                .gap(4.0)
                .w(320.0)
                .h(0.0)
                .grow()
                .min_h(60.0)
                .scroll()
                .stretch();
            ui.panel(list, window_list(style, framed), |ui| {
                let choices = std::iter::once((None, cx.t("packs.shaders_off", &[]), String::new())).chain(
                    all.iter()
                        .map(|p| (Some(p.id.clone()), cx.rich(&p.name), p.description.clone())),
                );
                for (id, name, description) in choices {
                    let selected = id == current;
                    let b = ui.button(
                        "button",
                        Style::default().min_h(20.0).pad_xy(6.0, 4.0).stretch(),
                        Rc::new(move |c: &mut Ctx| {
                            crate::settings::set_text("shader_pack", id.as_deref().unwrap_or(""));
                            PICKED.store(true, std::sync::atomic::Ordering::Relaxed);
                            c.requests.push(Request::Rebuild);
                        }),
                        |ui| {
                            // The pack's name at 2x (style 1), what it is under it at 1x.
                            let t = ui.text(name, class);
                            if framed {
                                if let Some(t) = ui.text_mut(t) {
                                    t.wrap = false;
                                    t.fit = 2.0;
                                    t.center = true;
                                }
                                // Across the button, or 2x has no room to fit in.
                                ui.nodes[t].style = ui.nodes[t].style.self_align(crate::ui::Align::Stretch);
                            }
                            if !description.is_empty() {
                                ui.text(cx.rich(&description), "button");
                            }
                        },
                    );
                    if let Kind::Button { selected: sel, .. } = &mut ui.nodes[b].kind {
                        *sel = selected;
                    }
                }
            });
            // chiacraft: mods' parts under the list (base's "Shader settings": the pack's own rows,
            // as Iris and OptiFine keep them by the packs; settings-menu round 3, 12-02).
            crate::screens::menu_parts(ui, cx, "core:shader_packs", "buttons");
            group_gap(ui, cx);
            // chiacraft: the way back from a wrong look or a pack left out after a crash: the
            // kept pipelines dropped and the chosen pack compiled again behind.
            ui.container(Style::row().justify(Justify::Center), |ui| {
                let b = button(ui, cx, "packs.recompile", &[], 326.0, |c| {
                    RECOMPILE.store(true, std::sync::atomic::Ordering::Relaxed);
                    c.requests.push(Request::Rebuild);
                });
                ui.nodes[b].tooltip = Some(cx.t("packs.recompile.tooltip", &[]));
            });
            ui.container(Style::row().gap(6.0).justify(Justify::Center), |ui| {
                button(ui, cx, "packs.open_folder", &[], 160.0, move |_| open_folder(&dir));
                back_button(ui, cx, "menu.done", &[], 160.0, |c| c.requests.push(Request::Close));
            });
        });
    }
}

/// A pack list's frame: style 1's sunken `well` in its menu window, else Weft's `panel`; and
/// whether it is style 1.
fn list_class(cx: &BuildCx) -> (&'static str, bool) {
    let framed = cx.look.texture("menu_panel", "").is_some() && cx.look.texture("well", "").is_some();
    (if framed { "well" } else { "panel" }, framed)
}
