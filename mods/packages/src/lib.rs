//! Registers data-only content packages (chiacraft plan, phase 2; the format is
//! `chiacraft-packages`). Packages go through the same SDK calls a code mod makes, so a block from
//! a package behaves like one from a mod: same components, sounds, drops, tags and recipes.
//!
//! The engine gives every package its own mod slot (its namespace and `assets/`) and calls
//! [`chiacraft_register_package`] once per package after the code mods have registered. The mod's
//! own `init` registers one block: `packages:unknown`, what a saved block shows as while the mod or
//! package it came from is missing (the save keeps its real name).
//!
//! A package may also carry a sandboxed server half, `code/server.wasm` (phase 6): see
//! `sandboxed`.

mod client_half;
mod personal;
mod sandboxed;

use std::collections::VecDeque;
use std::sync::Mutex;

use chiacraft_packages::{BlockDef, Drops, ItemDef, Package, RecipeDef, Render};
use weft_sdk::abi::{Host, ModId, Registrar, Str};
use weft_sdk::*;

declare_mod!(deps: [], init: init);

static UNKNOWN: Block = Block::named("unknown");

/// Lines from sandboxed mods waiting to be shown (`sandboxed::SAY`).
static LINES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

fn init(r: &mut Registry) {
    r.block(&UNKNOWN).hardness(0.5).drops_nothing().no_item();
    chiacraft_sandbox::set_logger(sandboxed::logger);
    // A sandboxed mod's line for this player goes through a command of this mod's own, whose
    // reply the client shows in its own language.
    r.client_packet(&sandboxed::SAY, show_line);
    // Personal mods (slice 5): the world rule and the shared slots their parts and keys use.
    personal::register(r);
    // `/mods` (slice 6), and `/client_mods`: what client halves cost the player's game a frame.
    sandboxed::register_command(r);
    client_half::register(r);
    // Anyone's: the mod itself runs it to word its lines in the player's language.
    r.client_command("packages_say", "", |cmd| {
        let Some(text) = LINES.lock().unwrap_or_else(|e| e.into_inner()).pop_front() else { return };
        sandboxed::with_line(&text, |key, args| cmd.reply(key, args));
    })
    .permission(permission::EVERYONE);
}

/// Shows a line (`sandboxed::line_text`) in the player's chat, in their language: through
/// `/packages_say`, whose reply the client words.
fn show_line(c: &Client, text: String) {
    {
        let mut lines = LINES.lock().unwrap_or_else(|e| e.into_inner());
        if lines.len() >= 64 {
            return;
        }
        lines.push_back(text);
    }
    // The lock is let go first: the command may run right here, and it takes the lock.
    c.say("/packages_say");
}

// ------------------------------------------------------------------ the engine's bridge

chiacraft_bridge::install!();
use chiacraft_bridge::ask;

/// What registering the current package's sandboxed half found wrong, for the engine as load errors.
static CODE_ERROR: Mutex<Option<String>> = Mutex::new(None);

/// The package being registered: `__init` takes a plain function.
static CURRENT: Mutex<Option<Package>> = Mutex::new(None);

/// Registers the package in folder `dir` into `reg`, the engine's slot `me` for it. Mistakes are
/// load errors. Returns nonzero if the registration panicked.
///
/// # Safety
/// The engine's host table and a live registrar, as for a mod's `init`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn chiacraft_register_package(host: *const Host, me: ModId, reg: *mut Registrar, dir: Str) -> u32 {
    let dir = std::path::PathBuf::from(unsafe { dir.as_str() });
    sandboxed::CURRENT_SLOT.store(me.0, std::sync::atomic::Ordering::Relaxed);
    // Someone else's files must not take the game down, and a panic may not cross into the engine.
    let loaded =
        std::panic::catch_unwind(|| chiacraft_packages::load(&dir)).unwrap_or_else(|_| Err(vec!["reading the package failed".into()]));
    let pkg = match loaded {
        Ok(p) => p,
        Err(errors) => {
            for e in errors {
                unsafe { ((*host).reg_mistake)(reg, Str::new(&e)) };
            }
            return 0;
        }
    };
    let id: &'static str = Box::leak(pkg.id().to_string().into_boxed_str());
    *CURRENT.lock().unwrap() = Some(pkg);
    let r = unsafe { weft_sdk::__init(host, me, reg, id, register_current) };
    if let Some(e) = CODE_ERROR.lock().unwrap().take() {
        unsafe { ((*host).reg_mistake)(reg, Str::new(&e)) };
    }
    r
}

fn register_current(r: &mut Registry) {
    let Some(p) = CURRENT.lock().unwrap().take() else { return };
    // Someone else's code: a panic while loading it is a load error, not the game's end. Loaded
    // before the package's blocks and items, which take its callbacks.
    let code = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sandboxed::load(r, p.id(), &p.dir))) {
        Ok(Ok(code)) => code,
        Ok(Err(e)) => {
            *CODE_ERROR.lock().unwrap() = Some(e);
            None
        }
        Err(_) => {
            *CODE_ERROR.lock().unwrap() = Some("loading code/server.wasm failed".into());
            None
        }
    };
    for b in &p.blocks {
        block(r, &b.id, &b.def, code.as_ref());
    }
    for i in &p.items {
        item(r, &i.id, &i.def, code.as_ref());
    }
    for rc in &p.recipes {
        recipe(r, &rc.def);
    }
    for t in &p.tags {
        let names: Vec<&str> = t.def.entries.iter().map(String::as_str).collect();
        r.tag(&t.id, &names);
    }
    if let Some(code) = &code {
        let registered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sandboxed::register(r, code)))
            .unwrap_or_else(|_| Err("registering code/server.wasm's hooks failed".into()));
        if let Err(e) = registered {
            *CODE_ERROR.lock().unwrap() = Some(e);
        }
    }
    // The client half (slice 4), in every game: the host's and each joining player's.
    let client = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| client_half::load(r, p.id(), &p.dir)))
        .unwrap_or_else(|_| Err("loading code/client.wasm failed".into()));
    if let Err(e) = client {
        *CODE_ERROR.lock().unwrap() = Some(e);
    }
}

/// An `axis = true` block lies along the face it was placed on.
fn axis_placement(p: &Place, props: &mut Props) {
    props.set(
        "axis",
        match p.face() {
            Dir::West | Dir::East => "x",
            Dir::North | Dir::South => "z",
            _ => "y",
        },
    );
}

/// `stone` is base's sound group; `othermod:stone` another mod's.
fn sound_group(group: &str) -> String {
    let (ns, g) = group.split_once(':').unwrap_or(("base", group));
    format!("{ns}:block.{g}")
}

fn block(r: &mut Registry, id: &str, d: &BlockDef, code: Option<&std::sync::Arc<sandboxed::Runs>>) {
    let handle = Block::generated(id.to_string());
    let mut b = r.block(handle);
    if let Some(t) = &d.texture {
        b = b.texture(t);
    }
    if let Some(f) = &d.textures {
        let side = f.side.clone().unwrap_or_else(|| id.to_string());
        let pick = |face: &Option<String>| face.clone().unwrap_or_else(|| side.clone());
        b = b
            .west(&pick(&f.west))
            .east(&pick(&f.east))
            .bottom(&pick(&f.bottom))
            .top(&pick(&f.top))
            .north(&pick(&f.north))
            .south(&pick(&f.south));
    }
    if d.axis {
        // As base's logs: the ends' textures turn to face along x or z, the sides' run along it.
        let f = d.textures.clone().unwrap_or_default();
        let one = d.texture.clone().unwrap_or_else(|| id.to_string());
        let side = f.side.clone().unwrap_or(one);
        let top = f.top.clone().unwrap_or_else(|| side.clone());
        let bottom = f.bottom.clone().unwrap_or_else(|| top.clone());
        b = b
            .prop("axis", ["y", "x", "z"])
            .states(move |p, s| match p.get("axis") {
                "y" => s.texture(&side).top(&top).bottom(&bottom),
                "x" => s
                    .west(&top)
                    .east(&bottom)
                    .bottom(&side)
                    .top(&side)
                    .north(&side)
                    .south(&side)
                    .face_turns([0, 0, 1, 1, 1, 1]),
                _ => s
                    .west(&side)
                    .east(&side)
                    .bottom(&side)
                    .top(&side)
                    .north(&top)
                    .south(&bottom)
                    .face_turns([1, 1, 0, 0, 0, 0]),
            })
            .placement(axis_placement);
    }
    if let Some(h) = d.hardness {
        b = b.hardness(h);
    }
    if d.unbreakable {
        b = b.unbreakable();
    }
    if let Some(l) = d.light {
        b = b.light(l);
    }
    if let Some([r, g, bl]) = d.light_color {
        b = b.light_rgb(r, g, bl);
    }
    if let Some(s) = d.light_strength {
        b = b.set(&weft_sdk::LIGHT_STRENGTH, s);
    }
    if let Some(s) = &d.sound {
        b = b.sound_group(&sound_group(s));
    }
    if let Some(m) = &d.mineable {
        b = b.mined_by(m, weft_sdk::abi::tool_tier::HAND);
    }
    if let Some(l) = d.tool_level {
        b = b.set(&weft_sdk::HARVEST_LEVEL, l);
    }
    match &d.drops {
        Some(Drops::Name(n)) if n == "nothing" => b = b.drops_nothing(),
        Some(Drops::Item { item, count }) => b = b.drops(item, *count),
        _ => {}
    }
    match d.render {
        Render::Solid => {}
        Render::Cutout => b = b.cutout(),
        Render::Translucent => b = b.translucent(),
    }
    if let Some(o) = d.light_opacity {
        b = b.light_opacity(o.min(15));
    }
    if !d.solid {
        b = b.not_solid();
    }
    if d.climbable {
        b = b.climbable();
    }
    if let Some(f) = d.friction {
        b = b.friction(f);
    }
    for t in &d.tags {
        b = b.tag(t);
    }
    if !d.item {
        b = b.no_item();
    }
    if let Some(t) = &d.item_texture {
        b = b.item_texture(t);
    }
    if let Some(t) = &d.tab {
        b = b.tab(CreativeTab::generated(t.clone()));
    }
    if let Some(code) = code {
        b = sandboxed::on_block(b, code, id);
    }
    drop(b);
}

fn item(r: &mut Registry, id: &str, d: &ItemDef, code: Option<&std::sync::Arc<sandboxed::Runs>>) {
    let handle = Item::generated(id.to_string());
    let mut i = r.item(handle);
    if let Some(t) = &d.texture {
        i = i.texture(t);
    }
    if let Some(n) = d.max_stack {
        i = i.max_stack(n);
    }
    if let Some(n) = d.durability {
        i = i.durability(n);
    }
    if let Some(t) = &d.tool {
        i = i.tool(t, d.tool_level.unwrap_or(0));
    }
    if let Some(s) = d.mining_speed {
        i = i.mining_speed(s);
    }
    if let Some(a) = d.attack_damage {
        i = i.attack_damage(a);
    }
    if let Some(b) = &d.places {
        i = i.places(&Block::generated(b.clone()));
    }
    if let Some(t) = &d.tab {
        i = i.tab(CreativeTab::generated(t.clone()));
    }
    if let Some(code) = code {
        i = sandboxed::on_item(i, code, id);
    }
    drop(i);
    for t in &d.tags {
        r.tag(t, &[id]);
    }
    if let Some(ticks) = d.fuel {
        static FUEL: Component<u32> = Component::named("base:fuel");
        r.set(id, &FUEL, ticks);
    }
}

fn recipe(r: &mut Registry, d: &RecipeDef) {
    let kind = RecipeKind::generated(d.kind.clone());
    if d.pattern.is_empty() {
        let inputs: Vec<&str> = d.inputs.iter().map(String::as_str).collect();
        r.shapeless(kind, &d.result, d.count, &inputs, d.time);
    } else {
        let pattern: Vec<&str> = d.pattern.iter().map(String::as_str).collect();
        let keys: Vec<(char, &str)> = d
            .key
            .iter()
            .filter_map(|(k, v)| Some((k.chars().next()?, v.as_str())))
            .collect();
        r.shaped(kind, &d.result, d.count, &pattern, &keys);
    }
}
