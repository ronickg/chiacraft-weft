//! landmarks-column (12-06): what base's `landmarks` decoration asks for a cube column (the arches,
//! crater meteorites and waterfalls near it, the lists `landmarks_column` keeps), first fresh (sites
//! and river regions not yet kept) then again: what each further cube of the column cost before
//! the lists were kept per cube column.
//!
//! With `<workers>` (> 1), that many threads first ask the same fresh cube columns at once, each
//! from its own start (as a join's workers do), and the wall time is shown.
//!
//!     nice -n 15 cargo run --release -p base_api --example landmarks_time -- <seed> <side> [workers]

use base_api::land as l;
use std::time::Instant;

fn main() {
    let mut a = std::env::args().skip(1);
    let seed: u64 = a.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let side: i32 = a.next().and_then(|s| s.parse().ok()).unwrap_or(40);
    let workers: usize = a.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let f = l::fields(seed);
    let reach = 8 + (l::CRATER_RADIUS.1 as f64 * l::CRATER_METEORITE_SPREAD) as i32 + 1;
    if workers > 1 {
        // A place none of the passes below asks: fresh for every worker.
        let cols: Vec<(i32, i32)> = (0..side * side)
            .map(|k| ((k % side + 300) * 16, (k / side - 200) * 16))
            .collect();
        let t = Instant::now();
        std::thread::scope(|s| {
            for w in 0..workers {
                let (f, cols) = (&f, &cols);
                s.spawn(move || {
                    let n = cols.len();
                    for k in 0..n {
                        let (ox, oz) = cols[(k + w * 7) % n];
                        let _ = l::landmarks::arches_near(f, ox + 8, oz + 8, 9);
                        let _ = l::crater_meteorites(f, ox + 8, oz + 8, reach);
                        let _ = l::landmarks::waterfalls_near(f, ox + 8, oz + 8, 9);
                    }
                });
            }
        });
        println!("  {workers} workers on the same {} fresh cube columns: {:.0} ms wall", cols.len(), t.elapsed().as_secs_f64() * 1e3);
    }
    // Cube columns round the spawn and round the old-growth spot (the 5090 join's two places).
    for (name, (bx, bz)) in [("spawn", (0, 0)), ("old growth", (-4232, -392))] {
        let cols: Vec<(i32, i32)> = (0..side * side)
            .map(|k| ((bx >> 4) + k % side - side / 2, (bz >> 4) + k / side - side / 2))
            .map(|(cx, cz)| (cx * 16, cz * 16))
            .collect();
        let mut found = 0usize;
        for pass in ["fresh", "again"] {
            let (mut arch, mut met, mut fall) = (0f64, 0f64, 0f64);
            found = 0;
            for &(ox, oz) in &cols {
                let t = Instant::now();
                let x = l::landmarks::arches_near(&f, ox + 8, oz + 8, 9);
                arch += t.elapsed().as_secs_f64();
                let t = Instant::now();
                let y = l::crater_meteorites(&f, ox + 8, oz + 8, reach);
                met += t.elapsed().as_secs_f64();
                let t = Instant::now();
                let z = l::landmarks::waterfalls_near(&f, ox + 8, oz + 8, 9);
                fall += t.elapsed().as_secs_f64();
                found += (!x.is_empty() || !y.is_empty() || !z.is_empty()) as usize;
            }
            let n = cols.len() as f64;
            println!(
                "  {name:10} {pass}: {:7.1} us a cube column (arches {:.1}, meteorites {:.1}, waterfalls {:.1})",
                (arch + met + fall) * 1e6 / n,
                arch * 1e6 / n,
                met * 1e6 / n,
                fall * 1e6 / n
            );
        }
        println!("  {name:10} {} cube columns, {found} with a landmark near", cols.len());
    }
}
