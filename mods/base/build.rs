// The launch tool reads the same numeric preset table. Keep parsing out of
// the game and reject duplicate entries or accidental tracing overrides.
use std::{collections::HashSet, env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=video_presets.csv");
    let mut lines = include_str!("video_presets.csv").lines();
    assert_eq!(lines.next(), Some("group,row,config,low,medium,high,max,ultra"));
    let mut rows = HashSet::new();
    let mut keys = HashSet::new();
    let mut player = Vec::new();
    let mut features = Vec::new();
    let mut parts = String::new();
    let mut code = String::new();
    for line in lines {
        let cols: Vec<_> = line.split(',').collect();
        let [group, row, key, rest @ ..] = cols.as_slice() else { panic!("bad preset row {line}") };
        let (group, row, key) = (*group, *row, *key);
        assert!(rows.insert(row) && keys.insert(key), "duplicate preset row {line}");
        assert!(!key.starts_with("core:rt_") && key != "core:path_traced");
        let values: [f64; 5] = std::array::from_fn(|i| rest[i].parse().expect("numeric preset"));
        assert!(rest.len() == 5 && values.iter().all(|x| x.is_finite()));
        match group {
            "player" => player.push((row, values)),
            "detail" => code.push_str(&format!("const {}: [f64; 5] = {values:?};\n", row.to_uppercase() + "_STEPS")),
            _ => {
                if !features.contains(&group) {
                    features.push(group);
                }
                parts.push_str(&format!("({group:?}, {row:?}, {values:?}),\n"));
            }
        }
    }
    assert_eq!(player.iter().map(|p| p.0).collect::<Vec<_>>(), ["render_scale", "view", "lod", "vsync", "fps_cap"]);
    let presets: [[f64; 5]; 5] = std::array::from_fn(|i| std::array::from_fn(|j| player[j].1[i]));
    code.push_str(&format!("const PRESETS: [[f64; 5]; 5] = {presets:?};\n"));
    code.push_str(&format!("const QUALITY_PARTS: &[(&str, &str, [f64; 5])] = &[{parts}];\n"));
    code.push_str("const FEATURES: [Feature; 7] = [");
    for key in features {
        code.push_str(&format!("Feature {{ key: {key:?} }},"));
    }
    code.push_str("];\n");
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("presets.rs"), code).unwrap();
}
