//! Birds on the ground and in the air (`notes/ECOLOGY.md`, the living world's simple creatures):
//! what the raven (`raven.rs`), the small birds (`small_bird.rs`), the owls (`owl.rs`), the eagle
//! (`eagle.rs`), the vulture (`vulture.rs`) and the gull (`gull.rs`) share. Wild, never tamed. On
//! the ground a bird walks or hops about, foraging, and a hunter or a scavenger takes what it can
//! (`hunt::hunt`); a walker or a hunter near, or just now and then, it takes off (`fly`): up a few
//! blocks, a stretch through the air with its wings open (its flying model, a look of its own),
//! and down again somewhere else. They lay in nests at their kind of site (`eggs::lay_in_nest`,
//! `animals_core::nests`), and their young hatch there.

use goals::Goals;
use goals::GoalsExt as _;
use weft_sdk::*;

use crate::ModelFile;
use crate::choose::{Band, Need, WithBand};
use crate::prof::Timed;

use crate::dist2;

use crate::taming::TAMING;

/// One bird's body, for every species on its model.
pub struct Wings {
    /// Its model and animation files on the ground (`<model>`) and in the air (`<model>_fly`), and
    /// its texture.
    pub model: &'static str,
    pub texture: &'static str,
    /// Its box in the air, width and height in blocks (on the ground its model's:
    /// `animals_core::bodies`).
    pub fly_size: (f32, f32),
    /// Its speed on the ground, and in the air as a multiple of it.
    pub speed: f32,
    pub air: f32,
    pub wander: f32,
    /// Whether its bite or talons hurt; how much, and its health, come from its species
    /// (`animals_core::danger::body`).
    pub bites: bool,
    /// How high it climbs (blocks above where it took off, and a random share as much again), how
    /// far it flies (blocks, and as much again at random) and the ticks a flight may last.
    pub height: f64,
    pub reach: f64,
    pub flight: u32,
    /// One in how many ticks it takes off unprovoked.
    pub restless: u32,
}

value! {
    #[derive(Default)]
    /// A bird's flight (not saved: one loaded in the air falls and lands).
    pub struct Flight {
        pub flying: bool,
        /// Coming down (it lands when it touches the ground).
        pub landing: bool,
        /// Where it flies to, and the height it keeps until it gets there.
        pub to: [f32; 3],
        pub cruise: f32,
        /// Ticks left in the air.
        pub left: u32,
    }
}

static STATE: Component<Flight> = Component::named("bird_flight");

pub fn init(r: &mut Registry) {
    r.entity_component(&STATE, Flight::default(), 0);
}

fn fly_look(wings: &Wings) -> String {
    format!("{}_fly", wings.model)
}

/// Registers `kinds` (each a species' entity kind) on one body.
pub fn register(r: &mut Registry, kinds: &[&'static EntityKind], wings: &'static Wings) {
    // In the air: the wings open and beating.
    let look = fly_look(wings);
    drop(
        r.entity(EntityKind::generated(look.clone()))
            .size(wings.fly_size.0, wings.fly_size.1)
            .passive()
            .model_file(&look)
            .animations(&look)
            .texture(wings.texture),
    );
    let (bw, bh) = animals_core::bodies::of(wings.model);
    for &kind in kinds {
        let index = crate::species::of(kind);
        r.entity(kind)
            .size(bw, bh)
            .max_health(crate::animal::health(index))
            .walk_speed(wings.speed)
            .attack_damage(if wings.bites { crate::animal::hit(index) } else { 0.0 })
            .passive()
            .model_file(wings.model)
            .animations(wings.model)
            .texture(wings.texture)
            .attach(&STATE)
            .on_interact(|e| {
                let (w, id, player) = (e.world(), e.entity(), e.other());
                crate::screen::interact(&w, id, player);
                false
            })
            .goals(
                Goals::new()
                    .timed("upkeep", crate::animal::upkeep(index))
                    .timed("fly", move |w: &World, id: u64, st: &EntityState| fly(w, id, st, wings))
                    .timed("taming", crate::taming::behave(index))
                    .timed("wary", move |w: &World, id: u64, st: &EntityState| crate::hunt::wary(w, id, st) && take_off(w, id, st, wings))
                    .timed("hunt", crate::hunt::hunt)
                    // What it does when nothing is after it, the most pressing first
                    // (`choose.rs`).
                    .band(
                        "needs",
                        Band::new()
                            .with(Need::Love, crate::breeding::behave(index))
                            .with(Need::Comfort, crate::comfort::seek)
                            .with(Need::Drink, crate::drink::drink)
                            .with(Need::Eat, crate::forage::eat)
                            .with(Need::Wander, goals::wander(wings.wander, 8.0)),
                    ),
            )
            .on_hurt(|w, h| crate::taming::hurt(w, h.entity, h.source, h.cause));
    }
}

fn random(w: &World) -> f64 {
    w.random_below(10_000) as f64 / 10_000.0
}

/// Up into the air, away from the nearest player (if one is near, else anywhere).
fn take_off(w: &World, id: u64, st: &EntityState, wings: &Wings) -> bool {
    let from = w
        .players()
        .into_iter()
        .filter_map(|p| w.entity(p))
        .map(|p| p.pos)
        .min_by(|a, b| dist2(*a, st.pos).total_cmp(&dist2(*b, st.pos)))
        .filter(|p| dist2(*p, st.pos) < 24.0 * 24.0);
    let a = match from {
        Some(p) if dist2(p, st.pos) > 0.01 => (st.pos.z - p.z).atan2(st.pos.x - p.x) + (random(w) - 0.5),
        _ => random(w) * std::f64::consts::TAU,
    };
    let r = wings.reach * (1.0 + random(w));
    lift(w, id, st, wings, [st.pos.x + a.cos() * r, st.pos.y, st.pos.z + a.sin() * r])
}

/// Up into the air, flying to `to`.
fn lift(w: &World, id: u64, st: &EntityState, wings: &Wings, to: [f64; 3]) -> bool {
    set(
        w,
        id,
        Flight {
            flying: true,
            landing: false,
            to: to.map(|v| v as f32),
            cruise: (st.pos.y + wings.height * (1.0 + random(w))) as f32,
            left: wings.flight,
        },
    );
    crate::anim::take_off(w, id);
    w.set_appearance(id, Some(&format!("animals:{}", fly_look(wings))));
    if let Some(t) = w.component_mut(id, &TAMING) {
        t.scared = 0;
    }
    w.navigate(id, st.pos, 0.0);
    true
}

/// Every tick: take off when scared or now and then; in the air, fly to where it's going at its
/// height, then come down and land.
fn fly(w: &World, id: u64, st: &EntityState, wings: &Wings) -> bool {
    let Some(mut f) = w.component(id, &STATE) else { return false };
    let smelled = scent(w, id, st);
    if !f.flying {
        // A nestling stays in the nest: it neither flies nor flees until it is past a baby
        // (Tester 2, 11-06: raven chicks hatched and flew off at once, the nest left empty).
        if w.component(id, &crate::animal::ANIMAL)
            .is_some_and(|a| a.stage == crate::animal::BABY)
        {
            return false;
        }
        if let Some(at) = smelled {
            weft_sdk::info!("bird {id} smells carrion {:.0} blocks off", dist2(at, st.pos).sqrt());
            return lift(w, id, st, wings, at);
        }
        // A hungry bird of prey hunts from the air: at prey it sees, else up to look for some.
        if hungry_hunter(w, id) {
            use animals_core::roles::{SOAR_SEARCH, STOOP_FROM};
            if let Some((_, at)) = prey_seen(w, id, st) {
                let d = dist2(at, st.pos).sqrt();
                if d > STOOP_FROM {
                    weft_sdk::info!("bird {id} flies at its prey {d:.0} blocks off");
                    return lift(w, id, st, wings, at);
                }
            } else if w.random_below(SOAR_SEARCH) == 0 {
                weft_sdk::info!("bird {id} soars to look for prey");
                return take_off(w, id, st, wings);
            }
        }
        let scared = w.component(id, &TAMING).is_some_and(|t| t.scared > 0);
        if scared || (!w.navigating(id) && !crate::forage::busy(w, id) && w.random_below(wings.restless) == 0) {
            return take_off(w, id, st, wings);
        }
        return false;
    }
    if f.landing && st.on_ground != 0 {
        // Down; in water it takes off again (only the gull swims, and not here).
        if st.in_liquid != 0 {
            return take_off(w, id, st, wings);
        }
        set(w, id, Flight::default());
        w.set_appearance(id, None);
        return false;
    }
    if let Some(at) = smelled.filter(|_| !f.landing) {
        f.to = at.map(|v| v as f32);
    }
    // A hungry bird of prey that sees prey from the air stoops on it: low over it from
    // `roles::STOOP_LOW` out, and strikes it within `roles::STRIKE` (the kill is `hunt.rs`'s, as
    // on foot: it lands and eats).
    let mut stooping = false;
    if !f.landing
        && hungry_hunter(w, id)
        && let Some((prey, at)) = prey_seen(w, id, st)
    {
        use animals_core::roles::{STOOP_LOW, STRIKE};
        f.to = at.map(|v| v as f32);
        let flat = (at[0] - st.pos.x).hypot(at[2] - st.pos.z);
        f.cruise = at[1] as f32 + if flat < STOOP_LOW { 0.3 } else { 2.0 };
        stooping = true;
        if dist2(at, st.pos) <= STRIKE * STRIKE && (w.game_time() + id).is_multiple_of(20) {
            let index = w
                .component(id, &crate::animal::ANIMAL)
                .map_or(0, |a| a.species as usize - 1);
            w.damage(prey, Damage::new(crate::animal::hit(index), damage_cause::ATTACK).by(id));
            weft_sdk::info!("bird {id} strikes {prey} from the air");
            if w.entity(prey).is_none_or(|e| e.health <= 0.0) {
                f.landing = true;
            }
        }
    }
    f.left = f.left.saturating_sub(w.tick_elapsed(id));
    let (dx, dz) = (f.to[0] as f64 - st.pos.x, f.to[2] as f64 - st.pos.z);
    let flat = (dx * dx + dz * dz).sqrt();
    if f.left == 0 || (flat < 2.0 && !stooping) {
        f.landing = true;
    }
    let dir = if f.landing {
        // Gliding down, a little forward.
        let n = flat.max(1.0);
        [(dx / n * 0.3) as f32, -0.7, (dz / n * 0.3) as f32]
    } else {
        // Climbing to its height (straight up where something holds it back), then level.
        let blocked = f.left < wings.flight.saturating_sub(20) && st.vel.x.hypot(st.vel.z) < 0.05;
        let climb = if blocked { 1.5 } else { ((f.cruise as f64 - st.pos.y) / 4.0).clamp(if stooping { -1.2 } else { -0.4 }, 0.8) };
        let n = (1.0 + climb * climb).sqrt();
        let flat = flat.max(0.1);
        [(dx / flat / n) as f32, (climb / n) as f32, (dz / flat / n) as f32]
    };
    w.fly(id, dir, if f.landing { wings.air * 0.5 } else { wings.air });
    set(w, id, f);
    true
}

/// A wild hunter under `needs::HUNTS_AT` (it hunts at any hour).
fn hungry_hunter(w: &World, id: u64) -> bool {
    !crate::animal::tamed(w, id)
        && w.component(id, &crate::animal::ANIMAL).is_some_and(|a| {
            a.species().is_some_and(|s| s.hunts()) && (a.food as f32) < a.stat(crate::species::FOOD) * animals_core::needs::HUNTS_AT
        })
}

/// The prey it sees and where it is now (`senses`: its look round, every `senses::EVERY` ticks).
fn prey_seen(w: &World, id: u64, st: &EntityState) -> Option<(u64, [f64; 3])> {
    let seen = crate::senses::sense(w, id, st, |sight| crate::hunt::watch(w, sight));
    let e = (seen.prey != 0).then(|| w.entity(seen.prey)).flatten()?;
    Some((seen.prey, [e.pos.x, e.pos.y, e.pos.z]))
}

/// A hungry scavenger (`Species::scavenges`) smells carrion within `needs::SCENT` beyond its
/// foraging reach (inside it, it walks there, `forage.rs`): where it lies. Looked for every two
/// seconds.
fn scent(w: &World, id: u64, st: &EntityState) -> Option<[f64; 3]> {
    if !(w.game_time() + id).is_multiple_of(40) || crate::animal::tamed(w, id) {
        return None;
    }
    let a = w.component(id, &crate::animal::ANIMAL)?;
    let s = a.species()?;
    if !s.scavenges() || a.food as f32 >= a.stat(crate::species::FOOD) * animals_core::needs::HUNGRY {
        return None;
    }
    let (_, at) = crate::forage::ground_food(w, s, st.pos.to_array(), animals_core::needs::SCENT)?;
    (dist2(at, st.pos) > crate::forage::ITEM_LOOK * crate::forage::ITEM_LOOK).then_some(at)
}

/// Whether `id` is a bird in the air (drawn as its flying look).
pub fn flying(w: &World, id: u64) -> bool {
    w.component(id, &STATE).is_some_and(|f| f.flying)
}

fn set(w: &World, id: u64, f: Flight) {
    if let Some(c) = w.component_mut(id, &STATE) {
        *c = f;
    }
}
