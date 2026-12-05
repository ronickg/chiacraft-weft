//! Every joined player, spectators too, for what only their own HUD reads: today's date and
//! calendar (`survival`) and the ley seed for the minimap (`ley`). The engine leaves spectators out
//! of `w.players()` so nothing in the world reacts to them (snow, lake ice, waterhole visits,
//! mobs); that list stays the one for gameplay. A player who joined and switched to spectator
//! within the first second had neither, and the season line and the minimap never came (rs_plat,
//! 12-05).

use std::collections::BTreeSet;
use std::sync::Mutex;

use weft_sdk::*;

/// Ids from `PLAYER_JOINED`. Entity ids aren't reused, so one that left only costs a failed
/// `component_mut`; a player in another dimension is not there either.
static JOINED: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

pub fn register(r: &mut Registry) {
    r.on_event(&PLAYER_JOINED, |b| {
        let mut joined = JOINED.lock().unwrap_or_else(|e| e.into_inner());
        joined.extend(b.iter().map(|p| p.player));
    });
}

/// The players of `w.players()` and every joined one besides (spectators). Only for writing what
/// a player's own client shows: never for gameplay.
pub fn all(w: &World) -> Vec<u64> {
    let mut ids = w.players();
    let joined = JOINED.lock().unwrap_or_else(|e| e.into_inner());
    let more: Vec<u64> = joined
        .iter()
        .copied()
        .filter(|id| !ids.contains(id))
        .collect();
    ids.extend(more);
    ids
}
