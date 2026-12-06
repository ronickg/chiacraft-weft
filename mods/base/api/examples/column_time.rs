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
use weft_sdk::noise::expr::{ALL, Batch, Compiled, LANES, Op};
use weft_sdk::noise::fixed::{div_floor, erode, fbm, ramp, seed32, site};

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
                // cpu-terrain (12-06): the engine's erode step, missing from this copy.
                ek::ERODE => {
                    sp -= 3;
                    erode(seed32(seed, s.salt), st[sp], st[sp + 1], st[sp + 2], s.a, s.b, s.c)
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

    /// cpu-terrain (12-06): its steps as the CPU compiler's (`weft_noise::expr`).
    fn ops(&self) -> Vec<Op> {
        self.0
            .iter()
            .zip(&self.1)
            .map(|(s, &a)| match s.kind {
                ek::CONST => Op::Const(s.a),
                ek::X => Op::X,
                ek::Z => Op::Z,
                ek::FIELD => Op::Field(a as usize),
                ek::ADD => Op::Add,
                ek::SUB => Op::Sub,
                ek::MUL => Op::Mul,
                ek::DIV => Op::Div,
                ek::REM => Op::Rem,
                ek::MIN => Op::Min,
                ek::ABS => Op::Abs,
                ek::RAMP => Op::Ramp(s.a, s.b),
                ek::NOISE => Op::Noise { salt: s.salt, scale: s.a, octaves: s.b as u32 },
                ek::SITE => Op::Site { salt: s.salt, spacing: s.a, chance: s.b, radius: s.c },
                ek::ERODE => Op::Erode { salt: s.salt, scale: s.a, strength: s.b, gully: s.c },
                _ => Op::Max,
            })
            .collect()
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
    // cpu-terrain (12-06): the same half compiled (`weft_noise::expr`), one point at a time over
    // the same columns, then whole cube columns as batches; each checked against the interpreter.
    let t = Instant::now();
    let cf: Vec<Compiled> = fields
        .iter()
        .map(|e| Compiled::new(&e.ops(), seed))
        .collect();
    let cm: Vec<Option<Compiled>> = feats
        .iter()
        .map(|(_, m, _)| m.as_ref().map(|m| Compiled::new(&m.ops(), seed)))
        .collect();
    let ch: Vec<Compiled> = feats
        .iter()
        .map(|(h, _, _)| Compiled::new(&h.ops(), seed))
        .collect();
    let compile_us = t.elapsed().as_secs_f64() * 1e6;
    let (mut csum, mut isum) = (0i64, 0i64);
    let t = Instant::now();
    let mut cv = [0i32; 32];
    for &(x, z) in &all {
        let (x, z) = (x * 16, z * 16);
        for (k, e) in cf.iter().enumerate() {
            cv[k] = e.eval(&cv, x, z);
        }
        for (k, (_, _, custom)) in feats.iter().enumerate() {
            let w = cm[k].as_ref().map_or(4096, |m| m.eval(&cv, x, z).min(4096));
            if !*custom && w > 0 {
                csum += ch[k].eval(&cv, x, z) as i64;
            }
        }
    }
    let one_ns = t.elapsed().as_nanos();
    for (c, _) in all.iter().enumerate() {
        for (k, (_, _, custom)) in feats.iter().enumerate() {
            let (x, z) = (all[c].0 * 16, all[c].1 * 16);
            let w = feats[k]
                .1
                .as_ref()
                .map_or(4096, |m| m.eval(&v[c], seed, x, z).min(4096));
            if !*custom && w > 0 {
                isum += feats[k].0.eval(&v[c], seed, x, z) as i64;
            }
        }
    }
    println!(
        "compiled, one at a time: {:.2} us a column (interpreted {:.2}), {} ({compile_us:.0} us to compile)",
        us(one_ns),
        us(fs + ms + hs),
        if csum == isum { "the same heights" } else { "HEIGHTS DIFFER" }
    );
    // Whole cube columns (the strip's own, as `Terrain::columns` works them out): the interpreter
    // per point, then the batch, fields in order, masks, heights where the mask is above 0.
    let mut cubes = Vec::new();
    for r in 0..rounds {
        for s in 0..64 {
            for w in -1..=1 {
                let (along, across) = (-s - 64 * r, w);
                let (dx, dz) = if along_z { (across, along) } else { (along, across) };
                cubes.push((x0.div_euclid(16) + dx, z0.div_euclid(16) + dz));
            }
        }
    }
    let (mut psum, mut bsum) = (0i64, 0i64);
    let t = Instant::now();
    let mut pv = [0i32; 32];
    for &(cx, cz) in &cubes {
        for i in 0..LANES {
            let (x, z) = ((cx * 16 + (i % 16) as i32) * 16, (cz * 16 + (i / 16) as i32) * 16);
            for (k, e) in fields.iter().enumerate() {
                pv[k] = e.eval(&pv, seed, x, z);
            }
            for (h, m, custom) in &feats {
                let w = m
                    .as_ref()
                    .map_or(4096, |m| m.eval(&pv, seed, x, z).min(4096));
                if !*custom && w > 0 {
                    psum += h.eval(&pv, seed, x, z) as i64;
                }
            }
        }
    }
    let per_ns = t.elapsed().as_nanos();
    let t = Instant::now();
    let mut fv = vec![[0i32; LANES]; cf.len()];
    let (mut xs, mut zs) = ([0i32; LANES], [0i32; LANES]);
    let (mut w, mut hs, mut idx) = ([0i32; LANES], [0i32; LANES], [0u8; LANES]);
    for &(cx, cz) in &cubes {
        for i in 0..LANES {
            xs[i] = (cx * 16 + (i % 16) as i32) * 16;
            zs[i] = (cz * 16 + (i / 16) as i32) * 16;
        }
        for k in 0..cf.len() {
            let mut out = [0i32; LANES];
            cf[k].batch(&Batch { xs: &xs, zs: &zs, fields: &fv[..k], idx: &ALL, grid: Some((cx * 256, cz * 256, 16)) }, &mut out);
            fv[k] = out;
        }
        for (k, (_, _, custom)) in feats.iter().enumerate() {
            let b = Batch { xs: &xs, zs: &zs, fields: &fv, idx: &ALL, grid: Some((cx * 256, cz * 256, 16)) };
            match &cm[k] {
                Some(m) => {
                    m.batch(&b, &mut w);
                    for v in w.iter_mut() {
                        *v = (*v).min(4096);
                    }
                }
                None => w.fill(4096),
            }
            if *custom {
                continue;
            }
            let mut n = 0;
            for (i, &v) in w.iter().enumerate() {
                if v > 0 {
                    idx[n] = i as u8;
                    n += 1;
                }
            }
            if n == 0 {
                continue;
            }
            ch[k].batch(&Batch { idx: &idx[..n], ..b }, &mut hs[..n]);
            bsum += hs[..n].iter().map(|&h| h as i64).sum::<i64>();
        }
    }
    let batch_ns = t.elapsed().as_nanos();
    let per_col = |ns: u128| ns as f64 / (cubes.len() * LANES) as f64 / 1000.0;
    println!(
        "cube columns ({} of 256): interpreted {:.2} us a column, compiled batch {:.2} us, {}",
        cubes.len(),
        per_col(per_ns),
        per_col(batch_ns),
        if psum == bsum { "the same heights" } else { "HEIGHTS DIFFER" }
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
