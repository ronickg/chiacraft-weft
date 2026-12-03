//! What base's terrain features cost on the CPU: each mod feature's time a column, and a chunk
//! column's (281 columns: 256 and the 25 corners the engine asks for).
//!
//!     cargo run -p base_api --example land_time -- <seed>

use base_api::land as l;

fn main() {
    let seed = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let f = l::fields(seed);
    l::erosion::set_on(true);
    // The river network, a region at a time (each worked out once and kept): fresh regions far
    // from the columns timed below.
    let region = l::RIVER_REGION * l::RIVER_NODE;
    let t = std::time::Instant::now();
    let regions = 6;
    for i in 0..regions {
        l::river_region_stats(&f, (40 + i) * region, 40 * region);
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0 / regions as f64;
    let chunks = (region / 16) * (region / 16);
    println!(
        "  river network: {ms:.0} ms a region ({region} blocks square), {:.1} us a chunk column spread over it",
        ms * 1000.0 / chunks as f64
    );
    let n = 400_000;
    let at = |i: i32| ((i % 800) * 16 * 3, (i / 800) * 16 * 3);
    let mut sum = 0i64;
    let mut time = |name: &str, g: &dyn Fn(i32, i32) -> i32| {
        let t = std::time::Instant::now();
        for i in 0..n {
            let (x, z) = at(i);
            sum += g(x, z) as i64;
        }
        let ns = t.elapsed().as_nanos() as f64 / n as f64;
        println!("  {name:8} {ns:6.0} ns a column, {:.2} ms a chunk column", ns * 281.0 / 1e6);
        ns
    };
    println!("seed {seed}, {n} columns 3 blocks apart");
    let mesa = time("mesas", &|x, z| l::mesa(&f, x, z));
    let lakes = time("lakes", &|x, z| l::lakes(&f, x, z));
    let rivers = time("rivers", &|x, z| l::rivers(&f, x, z));
    time("karst", &|x, z| l::karst(&f, x, z)); // towers and sinkholes
    time("canyons", &|x, z| l::canyons(&f, x, z));
    time("craters", &|x, z| l::craters(&f, x, z));
    time("reefs", &|x, z| l::reefs(&f, x, z));
    time("bank", &|x, z| l::bank(&f, x, z).map_or(0, |b| b.wet));
    time("edge", &|x, z| l::biome_edge(&f, x, z, 80).map_or(0, |e| e.near));
    time("fray", &|x, z| l::fray(&f, x, z, 70).map_or(0, |g| g.0.len() as i32));
    // terrain-wins (12-02): the snow's rule fields (the ridges 6 blocks each way, the aspect and
    // the steepness), as the engine works them out once a column; their mirrors here do the same
    // noise (`snow_cold` and `snow_steep` each read the four ridges, so half of this is the fields').
    let snow = time("snow", &|x, z| {
        let h = l::Here::new(&f, x, z);
        l::snow_cold(&h) + l::snow_steep(&h)
    });
    println!("  snow fields: about {:.2} ms a chunk column (half the line above)", snow * 281.0 / 2e6);
    // terrain-wins (12-02): the erosion filter (`land::erosion`), a custom term each column asks
    // once: the base slope from four relief samples, then three octaves of 16 cells each.
    time("erosion", &|x, z| l::erosion(&f, x, z));
    // terrain-wins (12-02): the trees' shares, asked once per tree site (a 5 x 5 grid: about 10 a
    // chunk column per scatter), near and on far tiles: the treeline's mask, the woods' edges,
    // slopes and dips, and the riverside scatter's banks.
    let tl = time("treeline", &|x, z| l::treeline_share(&f, x >> 4, z >> 4, 120));
    let ts = time("woods", &|x, z| l::tree_share(&f, x >> 4, z >> 4, 80));
    let rs = time("riverside", &|x, z| l::riverside_share(&f, x >> 4, z >> 4, 70));
    println!(
        "  tree shares: {:.0} us a chunk column for one scatter's ~10 sites, {:.0} us for the riverside's",
        (tl + ts) * 10.24 / 1e3,
        (tl + rs) * 10.24 / 1e3
    );
    println!(
        "  mods' features: {:.2} ms a chunk column, the lakes {:.0}% of it ({sum})",
        (mesa + lakes + rivers) * 281.0 / 1e6,
        lakes * 100.0 / (mesa + lakes + rivers)
    );
}
