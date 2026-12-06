//! chiacraft (light-speed, 12-06): `/lightbench [radius]`, the light spread timed on real cubes: copies
//! of the loaded cubes within `radius` cubes of the player are lit from nothing (top down, one
//! lighter, as a structure is) and then get a lamp placed and taken away in some of their air cells,
//! once with the reference spread and once with the fast one (`Lighter::fast`), each the best of
//! three; every cell's light of the two is compared. Logged (`light` target) and answered.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use glam::IVec3;
use rustc_hash::FxHashMap;

use crate::content::Content;
use crate::world::Cube;
use crate::world::light::{self, CubeMap, Lighter, Sky};

struct Own(FxHashMap<IVec3, Cube>);

impl CubeMap for Own {
    fn cube(&self, c: IVec3) -> Option<&Cube> {
        self.0.get(&c)
    }
    fn cube_mut(&mut self, c: IVec3) -> Option<&mut Cube> {
        self.0.get_mut(&c)
    }
}

/// Every cube lit from nothing, top down: the time.
fn light_all(c: &Content, sky: bool, own: &mut Own, order: &[IVec3]) -> Duration {
    for cube in own.0.values_mut() {
        cube.fill_light(0);
    }
    let t = Instant::now();
    let mut lighter = Lighter::new(own, c, sky);
    for &pos in order {
        let open = !lighter.map.0.contains_key(&(pos + IVec3::Y));
        lighter.light_new(pos, open);
    }
    // The pass's end (cubes narrowed again) counts too.
    drop(lighter);
    t.elapsed()
}

/// A lamp put in each cell and taken away again, relit each time: the time.
fn lamps(c: &Content, sky: bool, own: &mut Own, cells: &[IVec3], lamp: u32) -> Duration {
    let t = Instant::now();
    let sky = Sky::local(false, sky);
    let none = FxHashMap::default();
    for &p in cells {
        let (cp, i) = (p >> 4, crate::world::local_index(p));
        let Some(cube) = own.0.get_mut(&cp) else { continue };
        let old = cube.get(i);
        cube.set(i, lamp);
        light::relight(own, c, sky, &none, p, Some(old));
        own.0.get_mut(&cp).unwrap().set(i, old);
        light::relight(own, c, sky, &none, p, Some(lamp));
    }
    t.elapsed()
}

/// Cells whose light differs between the two.
fn differ(a: &Own, b: &Own) -> usize {
    a.0.iter()
        .map(|(p, x)| {
            let y = &b.0[p];
            (0..crate::world::cube::VOLUME)
                .filter(|&i| x.light(i) != y.light(i))
                .count()
        })
        .sum()
}

/// The answer line.
pub(super) fn run(c: &Content, dim: u32, cubes: FxHashMap<IVec3, Cube>) -> String {
    let sky = c.dims[dim as usize].sky_light;
    let mut order: Vec<IVec3> = cubes.keys().copied().collect();
    order.sort_unstable_by_key(|p| (std::cmp::Reverse(p.y), p.x, p.z));
    // The brightest block there is, and up to 200 air cells to put it in (the middle of cubes).
    let lamp = (0..c.tight.len())
        .filter(|&s| c.tight[s].opacity < 15)
        .max_by_key(|&s| c.tight[s].light.iter().map(|&v| v as u32).sum::<u32>())
        .unwrap_or(0) as u32;
    let cells: Vec<IVec3> = order
        .iter()
        .filter_map(|&cp| {
            let cube = &cubes[&cp];
            let i = crate::world::cube::index(8, 8, 8);
            (cube.get(i) == crate::content::AIR).then_some(cp * 16 + IVec3::splat(8))
        })
        .take(200)
        .collect();
    let mut best = [[Duration::MAX; 2]; 2];
    let mut lit: [Option<Own>; 2] = [None, None];
    for round in 0..3 {
        for (k, fast) in [false, true].into_iter().enumerate() {
            light::FORCE.store(if fast { 2 } else { 1 }, Ordering::Relaxed);
            let mut own = Own(cubes.clone());
            let a = light_all(c, sky, &mut own, &order);
            let b = lamps(c, sky, &mut own, &cells, lamp);
            best[k][0] = best[k][0].min(a);
            best[k][1] = best[k][1].min(b);
            if round == 0 {
                lit[k] = Some(own);
            }
        }
    }
    light::FORCE.store(0, Ordering::Relaxed);
    let diff = differ(lit[0].as_ref().unwrap(), lit[1].as_ref().unwrap());
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let line = format!(
        "{} cubes lit from nothing: reference {:.1} ms, fast {:.1} ms ({:.2}x); {} lamps placed and taken away: reference {:.1} ms, fast {:.1} ms ({:.2}x); cells whose light differs: {diff}",
        order.len(),
        ms(best[0][0]),
        ms(best[1][0]),
        ms(best[0][0]) / ms(best[1][0]).max(1e-9),
        cells.len(),
        ms(best[0][1]),
        ms(best[1][1]),
        ms(best[0][1]) / ms(best[1][1]).max(1e-9),
    );
    log::info!(target: "light", "light bench: {line}");
    line
}

/// `/lighthash`: the cubes' count, their lit cells (any light) and an FNV-1a hash of every cell's light
/// word in position order.
pub(super) fn hash(cubes: &[(IVec3, &Cube)]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut lit = 0usize;
    let mut eat = |v: u32| {
        for b in v.to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
    };
    for (p, cube) in cubes {
        for v in [p.x, p.y, p.z] {
            eat(v as u32);
        }
        for i in 0..crate::world::cube::VOLUME {
            let l = cube.light(i);
            lit += (l != 0) as usize;
            eat(l);
        }
    }
    format!("{} cubes, {lit} lit cells, hash {h:016x}", cubes.len())
}

/// `/lightcheck`: columns within `r` of `at` lit afresh from nothing, compared cell by cell with the
/// light they have (kept from storage or worked out as they came) in the columns within `r - 2`,
/// which light from outside the copy cannot reach.
pub(super) fn check(c: &Content, dim: u32, at: IVec3, r: i32, cubes: FxHashMap<IVec3, Cube>) -> String {
    let sky = c.dims[dim as usize].sky_light;
    let live = cubes.clone();
    let mut order: Vec<IVec3> = cubes.keys().copied().collect();
    order.sort_unstable_by_key(|p| (std::cmp::Reverse(p.y), p.x, p.z));
    let mut own = Own(cubes);
    light_all(c, sky, &mut own, &order);
    let inner = r - 2;
    let (mut n, mut cells, mut worst) = (0usize, 0usize, Vec::new());
    for (p, now) in &live {
        if (p.x - at.x).abs().max((p.z - at.z).abs()) > inner {
            continue;
        }
        n += 1;
        let afresh = &own.0[p];
        let d = (0..crate::world::cube::VOLUME)
            .filter(|&i| now.light(i) != afresh.light(i))
            .count();
        if d > 0 {
            cells += d;
            let i = (0..crate::world::cube::VOLUME)
                .find(|&i| now.light(i) != afresh.light(i))
                .unwrap();
            worst.push((d, *p, *p * 16 + crate::world::cube::offset(i), now.light(i), afresh.light(i)));
        }
    }
    worst.sort_unstable_by_key(|w| std::cmp::Reverse(w.0));
    for (d, p, cell, a, b) in worst.iter().take(12) {
        log::info!(target: "light", "light check: cube {p}: {d} cells differ, first {cell}: has {a:08x}, afresh {b:08x}");
    }
    let line = format!("{n} cubes checked, {} differ, {cells} cells differ", worst.len());
    log::info!(target: "light", "light check round {at} (radius {r}): {line}");
    line
}
