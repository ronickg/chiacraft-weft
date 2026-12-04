//! The coast redwoods' probe (variety plan D, 12-03): the redwood forest's share of the land and
//! how near spawn it first turns up on a few seeds, and the grown and young redwoods' sizes
//! (height, blocks, reach) over 24 seeds, against the giant sequoia's; and the aspen parkland's
//! share (variety C3) beside the plains, taiga and birch woods it borders.
//!
//!     cargo run --release -p base_api --example redwood_probe

use base_api::branchy::{Part, Recipe, blocks};
use base_api::land as l;
use base_api::tree_recipes::{REDWOOD, SEQUOIA, YOUNG_REDWOOD};

fn sizes(r: &Recipe) {
    let (mut top, mut most, mut wide, mut least_leaves) = (0, 0, 0, usize::MAX);
    for seed in 0..24 {
        let t = blocks(r, seed);
        top = top.max(t.iter().map(|b| b.1).max().unwrap_or(0));
        most = most.max(t.len());
        wide = wide.max(
            t.iter()
                .map(|b| b.0.abs().max(b.2.abs()))
                .max()
                .unwrap_or(0),
        );
        least_leaves = least_leaves.min(t.iter().filter(|b| b.3 == Part::Leaves).count());
    }
    println!(
        "{}: top {top} (max_height {}), most blocks {most}, widest {wide} (reach {}), fewest leaves {least_leaves}",
        r.log, r.max_height, r.reach
    );
}

fn main() {
    sizes(&REDWOOD);
    sizes(&YOUNG_REDWOOD);
    sizes(&SEQUOIA);
    for seed in [1, 2, 3, 7, 42, 1234] {
        let shares = l::biome_shares(seed, 8000, 32);
        for b in [
            "western_redwoods",
            "old_growth_forest",
            "sequoia_grove",
            "forest",
            "wooded_parkland",
            "woodland_hardwoods",
            "yorkshire_moor",
            "zz_cypress_swamp",
            "swamp",
            "plains",
            "taiga",
            "birch_forest",
        ] {
            let (share, near) = shares
                .iter()
                .find(|e| e.0 == b)
                .map_or((0.0, i32::MAX), |e| (e.1, e.2));
            println!("seed {seed} {b}: {:.2} % of the land, first {near} from spawn", share * 100.0);
        }
    }
}
