//! What one terrain column worked out on its own costs on the CPU (`Terrain::compute` in the
//! engine), asked as a finish worker asks the unmade neighbours of the cubes at the edge of the
//! load: a strip of cube columns walked outwards (sites and river regions fresh as they come), for
//! each cube column the four columns round it on each side, one at a time.
//!
//! Its two halves: base's custom heights (`land::customs`, one point a call; fresh, then the same
//! columns again), and the engine's own, run here as the engine runs them (`server::terrain`'s
//! `Expr::eval`, copied): every field of the terrain (`land::rule_fields`), each feature's mask,
//! and each feature's height where its mask is above 0. Each field and mask timed apart too.
//!
//!     cargo run --release -p base_api --example column_time -- <seed> [rounds] [x] [z] [along z]
//!
//! popQ's 20x leg: `1 4 -327 0 1` (x -327, z 0 down to -4582).
//!
//! column-cheap (12-03): nc92/nc93, cave mouths' heights were 80 % of their time, nearly all
//! single columns worked out on the CPU (~20 us each in the game's warm profile, about half of
//! it base's customs).

use base_api::land as l;
use std::time::Instant;
use weft_sdk::abi::{ExprStep, expr as ek};
use weft_sdk::noise::fixed::{div_floor, fbm, ramp, seed32, site};

/// The engine's (`server::terrain::Expr`): names turned into field indices.
struct Expr(Vec<ExprStep>, Vec<i32>);

const MUL_LIMIT: i32 = 46340;

impl Expr {
    fn new(e: &weft_sdk::terrain::Expr, names: &[&str]) -> Expr {
        Expr::of(e.steps().to_vec(), names)
    }

    fn of(steps: Vec<ExprStep>, names: &[&str]) -> Expr {
        let idx = steps
            .iter()
            .map(|s| {
                if s.kind == ek::FIELD {
                    names
                        .iter()
                        .position(|n| *n == s.name)
                        .unwrap_or_else(|| panic!("no field {} in {names:?}", s.name)) as i32
                } else {
                    s.a
                }
            })
            .collect();
        Expr(steps, idx)
    }

    /// The engine's `Expr::eval`, step for step.
    fn eval(&self, fields: &[i32], seed: u64, x: i32, z: i32) -> i32 {
        let mut st = [0i32; 16];
        let mut sp = 0usize;
        for (s, &a) in self.0.iter().zip(&self.1) {
            let v = match s.kind {
                ek::CONST => s.a,
                ek::X => x,
                ek::Z => z,
                ek::FIELD => fields[a as usize],
                ek::ABS => {
                    sp -= 1;
                    st[sp].wrapping_abs()
                }
                ek::RAMP => {
                    sp -= 1;
                    ramp(st[sp], s.a, s.b)
                }
                ek::NOISE => {
                    sp -= 2;
                    fbm(seed32(seed, s.salt), st[sp], st[sp + 1], s.a, s.b as u32)
                }
                ek::SITE => {
                    sp -= 2;
                    site(seed32(seed, s.salt), st[sp], st[sp + 1], s.a, s.b, s.c)
                }
                kind => {
                    sp -= 2;
                    let (l, r) = (st[sp], st[sp + 1]);
                    match kind {
                        ek::ADD => l.wrapping_add(r),
                        ek::SUB => l.wrapping_sub(r),
                        ek::MUL => (l.clamp(-MUL_LIMIT, MUL_LIMIT) * r.clamp(-MUL_LIMIT, MUL_LIMIT)) >> 12,
                        ek::DIV if r == 0 => 0,
                        ek::DIV => l.wrapping_div(r),
                        ek::REM => div_floor(l, r.max(1)).1,
                        ek::MIN => l.min(r),
                        _ => l.max(r),
                    }
                }
            };
            st[sp] = v;
            sp += 1;
        }
        if sp == 0 { 0 } else { st[0] }
    }

    /// Its noise octaves (what most of its time is).
    fn octaves(&self) -> u32 {
        self.0
            .iter()
            .filter(|s| s.kind == ek::NOISE)
            .map(|s| s.b as u32)
            .sum()
    }
}

fn main() {
    let a: Vec<i32> = std::env::args()
        .skip(1)
        .filter_map(|s| s.parse().ok())
        .collect();
    let seed = a.first().copied().unwrap_or(1) as u64;
    let rounds = a.get(1).copied().unwrap_or(1);
    let (x0, z0) = (a.get(2).copied().unwrap_or(0), a.get(3).copied().unwrap_or(0));
    let along_z = a.get(4).copied().unwrap_or(0) != 0;
    let f = l::fields(seed);
    l::erosion::set_on(true);
    // A strip 3 cube columns wide, 64 long, walked towards -x (or -z); each round 64 further out.
    let mut cold = (0u128, 0usize);
    let mut warm = (0u128, 0usize);
    let mut sum = 0i64;
    let mut all = Vec::new();
    for r in 0..rounds {
        let mut asked = Vec::new();
        for s in 0..64 {
            for w in -1..=1 {
                let (along, across) = (-s - 64 * r, w);
                let (dx, dz) = if along_z { (across, along) } else { (along, across) };
                let (cx, cz) = (x0.div_euclid(16) + dx, z0.div_euclid(16) + dz);
                let (ox, oz) = (cx * 16, cz * 16);
                // The ring four wide round the cube column (cave mouths' window, decorate's and
                // rock faces' neighbours).
                for j in -4..20 {
                    for i in -4..20 {
                        if (0..16).contains(&i) && (0..16).contains(&j) {
                            continue;
                        }
                        asked.push((ox + i, oz + j));
                    }
                }
            }
        }
        let t = Instant::now();
        for &(x, z) in &asked {
            sum += l::customs(&f, x * 16, z * 16) as i64;
        }
        cold.0 += t.elapsed().as_nanos();
        cold.1 += asked.len();
        let t = Instant::now();
        for &(x, z) in &asked {
            sum += l::customs(&f, x * 16, z * 16) as i64;
        }
        warm.0 += t.elapsed().as_nanos();
        warm.1 += asked.len();
        all.extend(asked);
    }
    println!(
        "seed {seed}, {rounds} rounds from ({x0}, {z0}): {} columns, customs {:.2} us a column fresh, {:.2} us again; sum {sum}",
        cold.1,
        cold.0 as f64 / cold.1 as f64 / 1000.0,
        warm.0 as f64 / warm.1.max(1) as f64 / 1000.0
    );

    // The engine's half: the fields in order (each may read those before it; the standard three
    // first, `server::terrain::standard_fields`), the masks, the heights where the mask is above 0.
    let defs = l::rule_fields();
    let standard = |salt: u64, size: i32, octaves: i32, scale: i32, add: i32| {
        let st = |kind: u32, a: i32| ExprStep { kind, a, ..Default::default() };
        let mut v =
            vec![st(ek::X, 0), st(ek::Z, 0), ExprStep { salt, b: octaves, ..st(ek::NOISE, size) }, st(ek::CONST, scale), st(ek::MUL, 0)];
        if add != 0 {
            v.extend([st(ek::CONST, add), st(ek::ADD, 0)]);
        }
        v
    };
    use weft_sdk::noise::fixed::{q4, salt};
    let names: Vec<&str> = ["temperature", "humidity", "continent"]
        .into_iter()
        .chain(defs.iter().map(|(n, _)| *n))
        .collect();
    let mut fields = vec![
        Expr::of(standard(salt::TEMPERATURE, 1100 * 16, 3, 5734, 0), &[]),
        Expr::of(standard(salt::HUMIDITY, 800 * 16, 3, 5734, 0), &[]),
        Expr::of(standard(salt::CONTINENT, q4(l::CONTINENT_SCALE), 4, 6554, 614), &[]),
    ];
    for (i, (_, e)) in defs.iter().enumerate() {
        fields.push(Expr::new(e, &names[..i + 3]));
    }
    let feats: Vec<(Expr, Option<Expr>, bool)> = l::features()
        .iter()
        .map(|lf| {
            let (h, m, custom) = lf.parts();
            (Expr::new(h, &names), m.map(|m| Expr::new(m, &names)), custom)
        })
        .collect();
    let n = all.len();
    // noise-speed (12-06): room for every field (base has more than 16 now; 16 panicked).
    let mut v = vec![[0i32; 32]; n];
    let mut field_ns = vec![0u128; fields.len()];
    for (k, e) in fields.iter().enumerate() {
        let t = Instant::now();
        for (c, &(x, z)) in all.iter().enumerate() {
            v[c][k] = e.eval(&v[c], seed, x * 16, z * 16);
        }
        field_ns[k] = t.elapsed().as_nanos();
    }
    let (mut mask_ns, mut height_ns) = (vec![0u128; feats.len()], vec![0u128; feats.len()]);
    let mut on = vec![0usize; feats.len()];
    for (k, (h, m, custom)) in feats.iter().enumerate() {
        let mut w = vec![4096i32; n];
        if let Some(m) = m {
            let t = Instant::now();
            for (c, &(x, z)) in all.iter().enumerate() {
                w[c] = m.eval(&v[c], seed, x * 16, z * 16).min(4096);
            }
            mask_ns[k] = t.elapsed().as_nanos();
        }
        if *custom {
            continue;
        }
        let t = Instant::now();
        for (c, &(x, z)) in all.iter().enumerate() {
            if w[c] > 0 {
                on[k] += 1;
                sum += h.eval(&v[c], seed, x * 16, z * 16) as i64;
            }
        }
        height_ns[k] = t.elapsed().as_nanos();
    }
    let us = |ns: u128| ns as f64 / n as f64 / 1000.0;
    let (fs, ms, hs): (u128, u128, u128) = (field_ns.iter().sum(), mask_ns.iter().sum(), height_ns.iter().sum());
    println!(
        "engine half: {:.2} us a column (fields {:.2}, masks {:.2}, heights {:.2}); with customs fresh {:.2} us",
        us(fs + ms + hs),
        us(fs),
        us(ms),
        us(hs),
        us(fs + ms + hs) + cold.0 as f64 / cold.1 as f64 / 1000.0
    );
    for (k, name) in names.iter().enumerate() {
        println!("  field {name:<24} {:.2} us, {} octaves", us(field_ns[k]), fields[k].octaves());
    }
    for (k, (h, m, custom)) in feats.iter().enumerate() {
        println!(
            "  feature {k:<2} mask {:.2} us ({} octaves), height {:.2} us ({} octaves, on {:.0} %){}",
            us(mask_ns[k]),
            m.as_ref().map_or(0, |m| m.octaves()),
            us(height_ns[k]),
            h.octaves(),
            100.0 * on[k] as f64 / n as f64,
            if *custom { ", custom" } else { "" }
        );
    }
    println!("sum {sum}");
}
