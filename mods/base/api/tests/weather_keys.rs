//! Weather is keyed by a biome's name, never its numeric id (`base_api::rain_key`, `biome_key`).
//! Biome ids go in name order and shift whenever a biome is added: four import-only biomes once
//! rolled every later biome's rain and snow again (lod-ab, 11-28: lying snow at the seed-1 spawn
//! in summer, wall-foot wf7). This reads the mods' sources: `rain_key` must go through
//! `biome_key`, `biome_key` through the biome's name, and no source that seeds weather, soil water
//! or forage may turn a biome id into a number to hash.

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if name != "target" && !name.starts_with('.') {
                sources(&p, out);
            }
        } else if name.ends_with(".rs") {
            out.push(p);
        }
    }
}

/// The body of `fn <name>` in `src`, up to the next line that starts a top-level item.
fn body<'a>(src: &'a str, name: &str) -> &'a str {
    let start = src
        .find(&format!("pub fn {name}("))
        .unwrap_or_else(|| panic!("base_api has no `pub fn {name}`"));
    let rest = &src[start..];
    let end = rest.find("\n}\n").map_or(rest.len(), |e| e + 3);
    &rest[..end]
}

#[test]
fn rain_key_goes_by_the_biome_name() {
    let src = include_str!("../src/lib.rs");
    let rain = body(src, "rain_key");
    assert!(rain.contains("biome_key("), "rain_key must key by `biome_key`, not the id:\n{rain}");
    assert!(!rain.contains("biome as u64"), "rain_key reads the numeric biome id:\n{rain}");
    let key = body(src, "biome_key");
    assert!(key.contains("name_of(abi::entry_kind::BIOME"), "biome_key must hash the biome's name:\n{key}");
}

#[test]
fn no_weather_key_reads_a_numeric_biome_id() {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    sources(&mods, &mut files);
    assert!(files.len() > 50, "found only {} sources under {}", files.len(), mods.display());
    // A source that seeds anything by the weather's schedule.
    let weather = ["rain_key", "climate::spell", "climate::rains", "climate::thunders", "soil_water", "snow_lying", "air::wind"];
    // A biome's id turned into a number to hash or mix.
    let numeric = ["biome as u64", "biome as i64", "biome) as u64", "biome as u128", " id as u64", "(id as u64", " id as i64"];
    let mut bad = Vec::new();
    for f in &files {
        // This check names the patterns it looks for.
        if f.ends_with("weather_keys.rs") {
            continue;
        }
        let Ok(src) = std::fs::read_to_string(f) else { continue };
        if !weather.iter().any(|w| src.contains(w)) {
            continue;
        }
        for (i, line) in src.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if numeric.iter().any(|n| code.contains(n)) {
                bad.push(format!("{}:{}: {}", f.display(), i + 1, line.trim()));
            }
        }
    }
    assert!(bad.is_empty(), "weather keyed by a numeric biome id (use base_api::biome_key):\n{}", bad.join("\n"));
}
