//! Cooking and keeping food (`vitals::meals`, `vitals::preserve`):
//!
//! - **The cooking pot**: two to four foods and a bowl over its own fire make a stew, which is what
//!   went into it (a stack component), hot off the fire. Eating it puts each ingredient into the
//!   stomach, stronger together (`base_api::eat_meal`), and leaves the bowl.
//! - **The drying rack**: dries meat, apples and berries by the air where it stands (`air_at`: warm,
//!   dry, breezy, not in the rain), or smokes the meat over a fire below it, in any weather.
//! - **Salt**, boiled out of a water bucket in a furnace, salts raw meat at the crafting table.
//!
//! What the pot and the rack make is stamped with its day as it's made, so it ages wherever it is
//! kept (`survival/food.rs` for the rest of food).

use base_api::components::FUEL;

/// The pot's bowl filter (`#bowl`, a tag; `#food` and `#fuel` are components), for
/// `crafts::push_out`.
static BOWL_TAG: Tag = Tag::named("bowl");

fn is_food(item: u32) -> bool {
    base_api::components::FOOD.on_item(item).is_some()
}
use base_api::{BOWL, FRESHNESS, HOT, MADE, MEAL, MEAL_NUTRITION, Nutrition, freshness};
use vitals::food;
use vitals::meals;
use vitals::preserve::{self, Method};
use weft_sdk::*;

pub use base_api::recipes::{CRAFTING, SMELTING};

pub static COOKING_POT: Block = Block::named("cooking_pot");
pub static DRYING_RACK: Block = Block::named("drying_rack");
/// Logs and sticks burning, no stone needed: a fire to warm by (`base_api::heat_of`, +20 °C
/// beside it), to rest by (`survival::camp`) and to smoke over (Research round 3, B1).
pub static CAMPFIRE: Block = Block::named("campfire");
/// A lit campfire's flame planes: the fire on the two sides of a plane across x (`FLAMES_X`) or z.
/// Its own flame (`campfire_flame`, 6 frames looping, game-art 11-28): a wide flame with a
/// near-white core, its body in each frame's rows 10-31 and its tongues' tips and embers up to row
/// 4 (v 2-16), on planes from the 7 px box's top (`FLAME_LOW`) to `FLAME_TOP`, a texel a pixel high,
/// on the block's diagonals as Minecraft's (`FLAME_HALF`).
/// The engine's fire (its flames in its lower 9 rows, mostly dark red) read as a small lit pot
/// beside Remix's campfire, 4-5x fewer bright pixels (remix-gap row 44, d92).
const FIRE: (&str, [f32; 4]) = ("campfire_flame", [0.0, 2.0, 16.0, 16.0]);
const FLAME_LOW: f32 = 7.0;
const FLAME_TOP: f32 = 21.0;
/// Half a flame plane's width: half the block's diagonal less a texel's margin (7.5 x sqrt 2).
const FLAME_HALF: f32 = 10.6;
const NO_FACE: (&str, [f32; 4]) = ("", weft_sdk::abi::UV_NO_FACE);
/// The campfire's light's picture (the engine fire's), on a box of no size (`register`).
const LIGHT_PICTURE: [(&str, [f32; 4]); 6] = [NO_FACE, NO_FACE, ("core:fire", [0.0, 0.0, 16.0, 16.0]), NO_FACE, NO_FACE, NO_FACE];
const FLAMES_X: [(&str, [f32; 4]); 6] = [FIRE, FIRE, NO_FACE, NO_FACE, NO_FACE, NO_FACE];
const FLAMES_Z: [(&str, [f32; 4]); 6] = [NO_FACE, NO_FACE, NO_FACE, NO_FACE, FIRE, FIRE];
pub static POT_MENU: Menu = Menu::named("cooking_pot");
pub static RACK_MENU: Menu = Menu::named("drying_rack");
pub static CAMPFIRE_MENU: Menu = Menu::named("campfire");
/// A lit campfire's smoke, as vanilla's cosy campfire smoke: big puffs rising 1.4 blocks a second
/// for 4-6.5 s, shown at any distance the campfire is drawn (`far_particles`). The RTX demo's
/// braziers send them up 4-5 blocks, lit red by the flame, where ours showed none (d103a).
pub static CAMPFIRE_SMOKE: Particle = Particle::named("campfire_smoke");
/// Its pictures, a dense puff breaking into wisps over its life (game-art 11-28, our own: 16 frames
/// of 16 x 16 in light greys, tinted by the particle's colour).
pub(crate) const CAMPFIRE_SMOKE_FRAMES: [&str; 16] = [
    "campfire_smoke_0",
    "campfire_smoke_1",
    "campfire_smoke_2",
    "campfire_smoke_3",
    "campfire_smoke_4",
    "campfire_smoke_5",
    "campfire_smoke_6",
    "campfire_smoke_7",
    "campfire_smoke_8",
    "campfire_smoke_9",
    "campfire_smoke_10",
    "campfire_smoke_11",
    "campfire_smoke_12",
    "campfire_smoke_13",
    "campfire_smoke_14",
    "campfire_smoke_15",
];
pub static STEW: Item = Item::named("stew");
pub static SALT: Item = Item::named("salt");

/// What preserving makes, by name (`preserve::product`).
static PRODUCTS: [Item; 5] = [
    Item::named("dried_meat"),
    Item::named("smoked_meat"),
    Item::named("salted_meat"),
    Item::named("dried_apple"),
    Item::named("dried_berries"),
];

value! {
    /// A cooking pot's fire and how far the stew is along (`cooking`: the ingredients it is for).
    pub struct Cooking { pub burn: u32, pub burn_max: u32, pub cook: u32, pub cooking: u32 }
}
value! {
    /// A drying rack: how far each slot's food is dried (0 to 1000), the item it is for, the ticks
    /// since it last looked at the air, and whether a fire below smokes it.
    pub struct Drying { pub done: [u32; 4], pub items: [u32; 4], pub wait: u32, pub smoking: u32 }
}
value! {
    /// A campfire's cooking: how far along, of how long, and the item it's for.
    pub struct Roasting { pub cook: u32, pub cook_max: u32, pub item: u32 }
}
static ROASTING: Component<Roasting> = Component::named("campfire");
static COOKING: Component<Cooking> = Component::named("cooking_pot");
static DRYING: Component<Drying> = Component::named("drying_rack");

/// The most ticks a pot or rack catches up at once when its area loads again.
const CATCH_UP: u32 = 24000;

pub fn register(r: &mut Registry) {
    r.stack_component(&MEAL, 0);
    r.stack_component(&MEAL_NUTRITION, 0);
    r.item(&BOWL)
        .tag("bowl")
        .max_stack(16)
        .tab(&crate::tabs::FOOD);
    r.item(&STEW)
        .tag("stew")
        .max_stack(1)
        .set_text(&REMAINDER, "base:bowl")
        .set(&FRESHNESS, freshness::FRESH)
        .use_ticks(32)
        .on_use(base_api::eat_meal)
        .tab(&crate::tabs::FOOD);
    r.item(&SALT).tag("salt").tab(&crate::tabs::INGREDIENTS);
    r.shaped(&CRAFTING, "bowl", 4, &["p p", " p "], &[('p', "#planks")]);
    // Sea water boiled dry; the bucket comes back (`consume_one` in the furnace).
    r.shapeless(&SMELTING, "salt", 1, &["water_bucket"], preserve::SALT_TICKS);
    r.shapeless(&CRAFTING, "salted_meat", 1, &["#raw_meat", "#salt"], 0);
    // A clay pot (the Stone Age's, Ronald, 11-07: "move them to fit"; it hardens on its first
    // fire), not iron.
    r.shaped(&CRAFTING, "cooking_pot", 1, &["c c", "c c", "ccc"], &[('c', "#clay")]);
    r.shaped(&CRAFTING, "drying_rack", 1, &["sss", "s s"], &[('s', "#stick")]);
    // In the inventory's own grid: a fire comes before a crafting table (Research round 4).
    // Laid unlit, and lit with a drill like a fire bed (`firebed.rs`; Planner, 11-05, from Ronald's
    // "Fire bed + bow drill": one rule for fire). Broken, it gives the laid one back.
    r.shaped(&CRAFTING, "campfire_laid", 1, &["ss", "ll"], &[('s', "#stick"), ('l', "#logs")]);
    r.loot(&CAMPFIRE).pool(Pool::new().item("campfire_laid"));
    r.instance_component(&ROASTING, Roasting { cook: 0, cook_max: 0, item: 0 }, component_flags::SAVE | component_flags::SYNC_MENU);
    r.system(&ROASTING, tick_campfires);
    // It cooks what a furnace cooks of food, a little slower, with no fuel.
    r.particle(&CAMPFIRE_SMOKE)
        .textures(&CAMPFIRE_SMOKE_FRAMES)
        .life(4.0, 6.5)
        .size(0.6, 1.2)
        .gravity(0.0)
        .drag(1.0)
        .color(0x9a9a9af2, 0x80808000)
        .translucent();
    r.block(&CAMPFIRE)
        .sound_group("wood")
        .far_particles(&["campfire_smoke"])
        .texture("campfire_side")
        .top("campfire_top")
        .bottom("campfire_side")
        .model_box([0.0, 0.0, 0.0], [16.0, 7.0, 16.0])
        // Its flames: two planes crossing at its middle, its animated flame on both sides
        // (`campfire_flame`), unshaded, so a lit campfire shows its fire as Minecraft's does (its
        // crossed flame planes) and the path tracer's glow lights them (its own block gives light).
        // The RTX demo's wall braziers are campfires, orange flames on both sides in Remix where
        // ours showed only the ember top (remix-gap row 44). Its shape stays the 7 px box.
        // Its light's colour first: the path tracer lights a block in its first flat box's picture
        // (the engine's `light_texture`). A box of no size, drawing nothing, in the engine fire's
        // picture: its dark-red rows gave Remix's glow on the pillars (r/g 2.44 against 2.46 at
        // 40-80 px, d92), where our own flame's yellow-white core turned it yellow (1.56, d96). Remix
        // too lights its campfires apart from their flame's picture.
        .model_box_faces([8.0, 1.0, 8.0], [8.0, 1.0, 8.0], LIGHT_PICTURE)
        .unshaded()
        // The flame planes cross on the diagonals, corner to corner (21.2 px), as Minecraft's
        // campfire's do (its 14.4 px planes turned 45 degrees and stretched to the corners): along the
        // axes they showed about half a block's width of flame from the nave (d96).
        .model_box_faces([8.0, FLAME_LOW, 8.0 - FLAME_HALF], [8.0, FLAME_TOP, 8.0 + FLAME_HALF], FLAMES_X)
        .tilted([8.0, 8.0, 8.0], Dir::Up, 45.0)
        .unshaded()
        .model_box_faces([8.0 - FLAME_HALF, FLAME_LOW, 8.0], [8.0 + FLAME_HALF, FLAME_TOP, 8.0], FLAMES_Z)
        .tilted([8.0, 8.0, 8.0], Dir::Up, 45.0)
        .unshaded()
        .hitbox([0.0, 0.0, 0.0], [16.0, 7.0, 16.0])
        .light_rgb(15, 11, 6)
        // Its traced light half the engine's default for fires (2.5): over the shade both share, ours
        // lit the pillar beside the nave's braziers 1.6-1.9 times Remix's at 40-140 px (d98, at the
        // same colour), the whole pillar warm where Remix's stays grey past 80 px (remix-gap row 44).
        .set(&LIGHT_STRENGTH, 1.25)
        .hardness(2.0)
        .mined_by("axe", weft_sdk::abi::tool_tier::HAND)
        .item_texture("campfire")
        .tag("campfires")
        .tab(&crate::tabs::FUNCTIONAL)
        .attach(&ROASTING)
        .inventory(2)
        .opens(&CAMPFIRE_MENU);
    r.menu(&CAMPFIRE_MENU)
        .group("input", Slots::single().accepts("#food").holder())
        .group("output", Slots::single().output().holder())
        .player_inventory()
        .screen(|ui| {
            crate::window::window(
                ui,
                S::column()
                    .pad(crate::window::WINDOW_PAD)
                    .gap(4.0)
                    .stretch(),
                &[],
                |ui| {
                    ui.row(S::row().gap(8.0), |ui| {
                        ui.spacer();
                        ui.group("input");
                        ui.recipe_arrow_bind(|c| {
                            c.menu_component(&ROASTING)
                                .map_or(0.0, |s| ratio(s.cook, s.cook_max))
                        });
                        ui.group("output");
                        ui.spacer();
                    });
                    ui.player_inventory(true);
                },
            );
        });

    r.instance_component(
        &COOKING,
        Cooking { burn: 0, burn_max: 0, cook: 0, cooking: 0 },
        component_flags::SAVE | component_flags::SYNC_MENU,
    );
    r.entity_component(
        &DRYING,
        Drying { done: [0; 4], items: [0; 4], wait: 0, smoking: 0 },
        component_flags::SAVE | component_flags::SYNC_MENU,
    );
    r.system(&COOKING, tick_pots);
    r.system(&DRYING, tick_racks);

    r.block(&COOKING_POT)
        .sound_group("stone")
        .texture("cooking_pot_side")
        .bottom("cooking_pot_top")
        .model_box([2.0, 0.0, 2.0], [14.0, 10.0, 14.0])
        .hardness(3.0)
        .mined_by("pickaxe", weft_sdk::abi::tool_tier::HAND)
        .item_texture("cooking_pot")
        .tab(&crate::tabs::FUNCTIONAL)
        .attach(&COOKING)
        .inventory(7)
        .opens(&POT_MENU);
    r.menu(&POT_MENU)
        .group("ingredients", Slots::grid(2, 2).accepts("#food").holder())
        .group("bowl", Slots::single().accepts("#bowl").holder())
        .group("fuel", Slots::single().accepts("#fuel").holder())
        .group("output", Slots::single().output().holder())
        .player_inventory()
        .screen(|ui| {
            crate::window::window(
                ui,
                S::column()
                    .pad(crate::window::WINDOW_PAD)
                    .gap(4.0)
                    .stretch(),
                &[],
                |ui| {
                    ui.row(S::row().gap(8.0), |ui| {
                        ui.spacer();
                        ui.group("ingredients");
                        ui.column(S::column().gap(2.0), |ui| {
                            ui.group("bowl");
                            ui.progress_bind_dir("flame", S::default().size(14.0, 14.0), abi::ui_dir::UP, |c| {
                                c.menu_component(&COOKING)
                                    .map_or(0.0, |s| ratio(s.burn, s.burn_max))
                            });
                            ui.group("fuel");
                        });
                        ui.recipe_arrow_bind(|c| {
                            c.menu_component(&COOKING)
                                .map_or(0.0, |s| ratio(s.cook, meals::COOK_TICKS))
                        });
                        ui.group("output");
                        ui.spacer();
                    });
                    ui.player_inventory(true);
                },
            );
        });

    r.block(&DRYING_RACK)
        .sound_group("wood")
        .texture("drying_rack")
        // A frame of sticks: the texture's gaps are see-through.
        .cutout()
        .model_box([0.0, 0.0, 0.0], [16.0, 14.0, 16.0])
        .hardness(1.5)
        .mined_by("axe", weft_sdk::abi::tool_tier::HAND)
        .item_texture("drying_rack")
        .set(&base_api::components::FLAMMABLE, 20)
        .tab(&crate::tabs::FUNCTIONAL)
        .attach(&DRYING)
        .inventory(4)
        .opens(&RACK_MENU);
    r.menu(&RACK_MENU)
        .group("rack", Slots::row(4).accepts("#food").holder())
        .player_inventory()
        .screen(|ui| {
            crate::window::window(
                ui,
                S::column()
                    .pad(crate::window::WINDOW_PAD)
                    .gap(4.0)
                    .stretch(),
                &[],
                |ui| {
                    ui.row(S::row().gap(8.0), |ui| {
                        ui.spacer();
                        ui.column(S::column().gap(2.0), |ui| {
                            ui.group("rack");
                            ui.progress_bind("attack_bar", S::default().size(72.0, 4.0), |c| {
                                c.menu_component(&DRYING)
                                    .map_or(0.0, |s| *s.done.iter().max().unwrap_or(&0) as f32 / 1000.0)
                            });
                        });
                        ui.spacer();
                    });
                    ui.player_inventory(true);
                },
            );
        });
}

fn ratio(a: u32, b: u32) -> f32 {
    if b == 0 { 0.0 } else { (a as f32 / b as f32).min(1.0) }
}

fn food_of(item: u32) -> Option<usize> {
    if item == 0 { None } else { food::find(item_name(item)) }
}

/// A stew of these foods (`FOODS` indexes, as they went in), hot off the fire, `used` of its life
/// gone (its stalest ingredient's share, `survival::made_for`).
pub fn stew(w: &World, foods: &[usize], used: f32) -> ItemStack {
    let packed = meals::pack(foods);
    let cooked = meals::ingredients(packed);
    let n = meals::nutrients(&cooked).map(|g| g.round() as u16);
    let nutrition = Nutrition {
        units: meals::units(&cooked).round() as u16,
        protein: n[food::PROTEIN],
        energy: n[food::ENERGY],
        fat: n[food::FAT],
        greens: n[food::GREENS],
        water: n[food::WATER],
    };
    ItemStack::new(STEW.id(), 1)
        .with(&MEAL, packed)
        .with(&MEAL_NUTRITION, nutrition)
        .with(&MADE, crate::survival::made_for(used, meals::keeps(&cooked), w.day_time()))
        .with(&HOT, (w.day_time() / 20) as u32)
        .with(&FRESHNESS, freshness::HOT)
}

/// Every campfire of a region: cooking the food in it.
fn tick_campfires(b: &mut SystemBatch<Roasting>) {
    let w = b.world();
    let check = w.day_time() % 20 == 0;
    for (id, s, ticks) in b.iter_mut() {
        // The menu's filter (`crafts::push_out`), once a second.
        if check {
            crate::crafts::push_out(&w, id, "input", is_food);
        }
        for _ in 0..ticks.clamp(1, CATCH_UP) {
            if !roast_step(&w, id, s) {
                break;
            }
        }
    }
}

/// A tick of a campfire; false when it has nothing to cook.
fn roast_step(w: &World, id: Holder, s: &mut Roasting) -> bool {
    let inv = w.inventory(id);
    let (input, output) = (inv.group("input"), inv.group("output"));
    let (st, out_now) = (input.get(0), output.get(0));
    if st.item != s.item {
        (s.item, s.cook) = (st.item, 0);
    }
    let now = w.day_time();
    let Some((out, time)) = (!st.is_empty() && !crate::survival::spoiled(&st, now))
        .then(|| recipe_process(&SMELTING, st.item))
        .flatten()
        .filter(|(out, _)| food_of(out.item).is_some())
    else {
        s.cook = 0;
        return false;
    };
    let keeps = food_of(out.item).map_or((1.0, 1.0), |f| food::FOODS[f].keeps);
    let used = crate::survival::life_used(&st, now).unwrap_or(0.0);
    let made = out
        .with(&MADE, crate::survival::made_for(used, keeps, now))
        .with(&HOT, (now / 20) as u32)
        .with(&FRESHNESS, freshness::HOT);
    // Into a slot already holding some, the new one takes the stamps there (its own, a second
    // later, would never stack: the campfire cooked one steak and stopped, integration review).
    let fits = out_now.is_empty() || (out_now.item == made.item && out_now.count + made.count <= max_stack(made.item));
    if !fits {
        return false;
    }
    s.cook_max = (time as f32 * meals::CAMPFIRE_PACE).round().max(1.0) as u32;
    s.cook += 1;
    if s.cook >= s.cook_max {
        s.cook = 0;
        input.set(0, st.shrink(1));
        // Its cook learns, and their web may make it two (`skills::cooked`), as room allows.
        let room = max_stack(made.item).saturating_sub(out_now.count);
        let made = ItemStack { count: crate::skills::cooked(w, id.entity, &made, 1).clamp(1, room.max(1)), ..made };
        output.set(0, if out_now.is_empty() { made } else { out_now.grow(made.count) });
    }
    true
}

/// Every pot of a region: burning its fuel while it has foods and a bowl to cook, then a stew.
fn tick_pots(b: &mut SystemBatch<Cooking>) {
    let w = b.world();
    let check = w.day_time() % 20 == 0;
    for (id, s, ticks) in b.iter_mut() {
        // The menu's filters (`crafts::push_out`), once a second.
        if check {
            crate::crafts::push_out(&w, id, "ingredients", is_food);
            crate::crafts::push_out(&w, id, "bowl", |i| BOWL_TAG.on_item(i));
            crate::crafts::push_out(&w, id, "fuel", |i| FUEL.on_item(i).is_some());
        }
        for _ in 0..ticks.clamp(1, CATCH_UP) {
            if !pot_step(&w, id, s) {
                break;
            }
        }
    }
}

/// A tick of a pot; false when there's nothing more it can do (so catching up stops).
fn pot_step(w: &World, id: Holder, s: &mut Cooking) -> bool {
    let inv = w.inventory(id);
    let (ings, bowl, fuel, output) = (inv.group("ingredients"), inv.group("bowl"), inv.group("fuel"), inv.group("output"));
    // Spoiled food doesn't go in (Research round 3, D1).
    let now = w.day_time();
    let good = |st: &ItemStack| food_of(st.item).is_some() && !crate::survival::spoiled(st, now);
    let foods: Vec<usize> = (0..ings.len())
        .map(|i| ings.get(i))
        .filter(&good)
        .filter_map(|st| food_of(st.item))
        .collect();
    let can = foods.len() >= meals::MIN && !bowl.get(0).is_empty() && output.get(0).is_empty();
    let key = meals::pack(&foods) as u32 ^ (meals::pack(&foods) >> 32) as u32;
    if key != s.cooking {
        (s.cooking, s.cook) = (key, 0);
    }
    if s.burn > 0 {
        s.burn -= 1;
    }
    if s.burn == 0 && can {
        let f = fuel.get(0);
        if let Some(t) = FUEL.on_item(f.item).filter(|_| !f.is_empty()) {
            (s.burn, s.burn_max) = (t, t);
            fuel.set(0, consume_one(f));
        }
    }
    if s.burn > 0 && can {
        s.cook += 1;
        if s.cook >= meals::COOK_TICKS {
            s.cook = 0;
            let mut used = 0.0f32;
            for i in 0..ings.len() {
                let st = ings.get(i);
                if good(&st) {
                    used = used.max(crate::survival::life_used(&st, now).unwrap_or(0.0));
                    ings.set(i, consume_one(st));
                }
            }
            bowl.set(0, consume_one(bowl.get(0)));
            let stew = stew(w, &foods, used);
            // Its cook learns (a stew teaches by what went in); a pot makes one stew a bowl.
            crate::skills::cooked(w, id.entity, &stew, foods.len() as u32);
            output.set(0, stew);
        }
        true
    } else {
        s.cook = s.cook.saturating_sub(2);
        s.burn > 0
    }
}

/// Every rack of a region, looking at the air once a second.
fn tick_racks(b: &mut SystemBatch<Drying>) {
    let w = b.world();
    for (id, s, ticks) in b.iter_mut() {
        s.wait += ticks.min(CATCH_UP);
        if s.wait < 20 {
            continue;
        }
        let secs = s.wait as f32 / 20.0;
        s.wait = 0;
        let Some(pos) = w.block_location(id.entity) else { continue };
        let smoking = (1..=preserve::SMOKE_REACH).any(|dy| base_api::heat_of(w.block([pos.x, pos.y - dy, pos.z])) >= preserve::SMOKE_HEAT);
        s.smoking = smoking as u32;
        let rate = if smoking {
            preserve::smoke_rate()
        } else {
            let air = base_api::air_at(
                &w,
                [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5],
                1.0,
                false,
                vitals::temperature::FIRE_REACH,
                |_| {},
            );
            // The still air: wind chill is a body's, food on a rack doesn't fall below the air (the
            // wind's drying is `dry_rate`'s breeze).
            preserve::dry_rate(air.still, air.humidity, air.wind, air.raining && air.open_sky)
        };
        crate::crafts::push_out(&w, id, "rack", is_food);
        let inv = w.inventory(id);
        let rack = inv.group("rack");
        for i in 0..rack.len().min(4) as usize {
            let stack = rack.get(i as u32);
            if stack.item != s.items[i] {
                (s.items[i], s.done[i]) = (stack.item, 0);
            }
            let Some(f) = food_of(stack.item) else { continue };
            let now = w.day_time();
            if crate::survival::spoiled(&stack, now) {
                continue;
            }
            // Over a fire meat smokes and fruit dries the faster; in the air both dry.
            let method = if smoking && preserve::product(Method::Smoked, f).is_some() { Method::Smoked } else { Method::Dried };
            let Some(product) = preserve::product(method, f) else { continue };
            s.done[i] = (s.done[i] as f32 + rate * secs * 1000.0).round() as u32;
            if s.done[i] >= 1000 {
                let Some(item) = PRODUCTS.iter().find(|p| item_name(p.id()) == product) else { continue };
                let used = crate::survival::life_used(&stack, now).unwrap_or(0.0);
                let keeps = food::find(product).map_or((1.0, 1.0), |p| food::FOODS[p].keeps);
                let made = ItemStack::new(item.id(), stack.count).with(&MADE, crate::survival::made_for(used, keeps, now));
                rack.set(i as u32, made);
                (s.items[i], s.done[i]) = (made.item, 0);
            }
        }
    }
}
