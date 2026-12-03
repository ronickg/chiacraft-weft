//! Utahraptors: the biggest raptors, 1.5 m at the hip and nearly 5 m long, feathered, heavily
//! built ambush hunters, alone or in pairs on grassland and rarer than anything else here. They
//! wander, now and then lie down like birds, and sometimes go after a sheep, pig or cow; hurt one
//! and the others of its kind nearby join in. Tamed by knocking out (`knockout.rs`) and the mount
//! of this mod: saddled, it is ridden (`riding.rs`). A pose is a look (`World::set_look`), as the
//! chihuahua's. The model, its animations and texture are built from `source/utahraptor` (see
//! `docs/creatures.md`).

use goals::GoalsExt as _;
use crate::choose::{Band, Need, Stops, WithBand};
use goals::Goals;
use weft_sdk::*;

use crate::ModelFile;

pub(crate) static UTAHRAPTOR: EntityKind = EntityKind::named("utahraptor");
const TEXTURE: &str = "utahraptor/utahraptor";

pub fn init(r: &mut Registry) {
    let index = crate::species::of(&UTAHRAPTOR);
    // Settling down: its poses, drawn in place of it (`rest.rs`).
    crate::rest::register(
        r,
        &UTAHRAPTOR,
        crate::rest::Settle { chance: 400, ticks: (600, 1600), lie_after: 0 },
        "utahraptor",
        TEXTURE,
        animals_core::bodies::of("utahraptor"),
        &[("_rest", "utahraptor_rest")],
    );
    crate::riding::rideable(r.entity(&UTAHRAPTOR), index)
        .size(animals_core::bodies::of("utahraptor").0, animals_core::bodies::of("utahraptor").1)
        .max_health(crate::animal::health(index))
        .walk_speed(3.6)
        .attack_damage(crate::animal::hit(index))
        .passive()
        .model_file("utahraptor")
        .animations("utahraptor")
        .texture(TEXTURE)
        .on_interact(|e| {
            let (w, id, player) = (e.world(), e.entity(), e.other());
            if !crate::screen::interact(&w, id, player)
                && !crate::knockout::feed(&w, id, player)
                && !crate::riding::interact(&w, id, player)
            {
                crate::commands::interact(&w, id, player);
            }
            false
        })
        .goals(
            Goals::new()
                .then(crate::animal::upkeep(index))
                .then(crate::riding::ridden(index))
                .then(crate::knockout::behave(index))
                .then(crate::hunt::wary)
                .then(crate::hunt::hunt)
                .then(crate::commands::act(index))
                .then(crate::eggs::nest(index))
                // What it does when nothing is after it or ordered, the most pressing first (`choose.rs`).
                .band(
                    "needs",
                    Band::new()
                        .with(Need::Love, crate::breeding::behave(index))
                        .with(Need::Rest, Stops { goal: crate::rest::settle, stop: crate::rest::stop })
                        .with(Need::Hold, crate::commands::hold)
                        .with(Need::Comfort, crate::comfort::seek)
                        .with(Need::Drink, crate::drink::drink)
                        .with(Need::Eat, crate::forage::eat)
                        .with(Need::Wander, crate::group::or_follow(0.5, goals::wander(0.5, 12.0))),
                ),
        )
        .on_hurt(|w, h| {
            crate::taming::hurt(w, h.entity, h.source, h.cause);
            crate::rest::stop(w, h.entity);
        });
}
