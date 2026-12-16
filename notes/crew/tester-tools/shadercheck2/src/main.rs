//! Validates the chiacraft shader pack (mods/base/shaderpack) offline, composed as the engine does:
//! the shader's prelude and common.wgsl, then MIST_TOP, TINT_SNOW (any kind: base's shared_numbers), look.wgsl and the file, then hook dispatch.
//! Each shader that validates then goes the game's Mac path: naga -> SPIR-V (the Vulkan backend's
//! options) -> SPIRV-Cross MSL (as MoltenVK runs it) -> Apple's `metal` compiler.
//! Usage: shadercheck2 <repo> [--no-msl]. Never runs the game.
use shaders::Hook;
use spirv_cross2::compile::msl::{ArgumentBuffersTier, MslVersion};
use spirv_cross2::compile::CompilableTarget;
use spirv_cross2::targets::Msl;
use spirv_cross2::{Compiler, Module};
use weft_engine::{client, gpu_layout as g, packs, post, shaders};
#[path = "../../../../../mods/base/src/pack_recipe.rs"]
mod recipe;
use weft_render::Shader;

/// The same SPIR-V options as `backends/vulkan` (`spirv`): SPIR-V 1.3, the prelude's samplers in set 2.
fn spirv(shader: &Shader, stage: naga::ShaderStage, entry: &str) -> Result<Vec<u32>, String> {
    let mut options = naga::back::spv::Options::default();
    options.lang_version = (1, 3);
    for binding in 1..5 {
        options.binding_map.insert(
            naga::ResourceBinding { group: 0, binding },
            naga::back::spv::BindingInfo { descriptor_set: 2, binding: binding - 1, binding_array_size: None },
        );
    }
    options.force_loop_bounding = false;
    let pipeline = naga::back::spv::PipelineOptions { shader_stage: stage, entry_point: entry.to_string() };
    naga::back::spv::write_vec(&shader.module, &shader.info, &options, Some(&pipeline)).map_err(|e| format!("SPIR-V: {e}"))
}

/// `--paged`: the entry rewritten for texture pages (GPUs without descriptor indexing,
/// `weft_vulkan::nobindless`), with and without subgroups, through `spirv-val` for Vulkan 1.1.
fn paged(shader: &Shader, stage: naga::ShaderStage, entry: &str, out: &std::path::Path) -> Result<(), String> {
    use weft_vulkan::nobindless as nb;
    // `SHADERCHECK_DUMP=<dir>`: also the Mali-G52's variant (no subgroups, 32 switched slots) with the
    // block page off and on, kept as <dir>/<file>.<entry>.{switch,block}.spv for `malioc` (12-05).
    let dump = std::env::var_os("SHADERCHECK_DUMP").map(std::path::PathBuf::from);
    if let (Some(dir), Ok(w)) = (&dump, spirv(shader, stage, entry)) {
        let name = out.file_name().and_then(|n| n.to_str()).unwrap_or("x").replace(".paged.spv", ".plain.spv");
        let bytes: Vec<u8> = w.iter().flat_map(|w| w.to_le_bytes()).collect();
        let _ = std::fs::write(dir.join(name), &bytes);
    }
    let variants: Vec<(bool, bool, &str)> = match &dump {
        Some(_) => vec![(true, true, ""), (false, false, "switch"), (false, true, "block")],
        None => vec![(true, true, ""), (false, true, "")],
    };
    for (subgroups, blocks, tag) in variants {
        let p = nb::Paged { pages: 248, switched: if subgroups { 0 } else { 32 }, fragment_subgroups: subgroups, compute_subgroups: subgroups, blocks };
        let started = std::time::Instant::now();
        let (module, info, direct) = nb::rewrite(&shader.module, &shader.info, stage, p)?;
        let rewrite_ms = started.elapsed().as_secs_f64() * 1000.0;
        if direct != [0; 2] && !subgroups && std::env::var_os("SHADERCHECK_DIRECT").is_some() {
            println!("     DIRECT {entry} ({stage:?}): {direct:?} varying reads (samples, queries) indexed directly in the switch variant");
        }
        if direct != [0; 2] && subgroups {
            println!("     {entry} ({stage:?}): {direct:?} varying reads (samples, queries) indexed directly (stage without subgroups)");
        }
        let mut options = naga::back::spv::Options::default();
        options.lang_version = (1, 3);
        for binding in 1..5 {
            options.binding_map.insert(
                naga::ResourceBinding { group: 0, binding },
                naga::back::spv::BindingInfo { descriptor_set: 2, binding: binding - 1, binding_array_size: None },
            );
        }
        nb::block_binding(&mut options.binding_map);
        options.force_loop_bounding = false;
        let pipeline = naga::back::spv::PipelineOptions { shader_stage: stage, entry_point: entry.to_string() };
        let mut words = naga::back::spv::write_vec(&module, &info, &options, Some(&pipeline)).map_err(|e| format!("SPIR-V (paged): {e}"))?;
        nb::strip_non_uniform(&mut words);
        // `SHADERCHECK_SIZES=1`: what the rewrite costs, CPU time and code, against the plain SPIR-V.
        if std::env::var_os("SHADERCHECK_SIZES").is_some() {
            let plain = spirv(shader, stage, entry).map(|w| w.len()).unwrap_or(0);
            let loops = |w: &[u32]| {
                let (mut i, mut n) = (5, 0);
                while i < w.len() {
                    let len = (w[i] >> 16) as usize;
                    if w[i] & 0xffff == 246 {
                        n += 1;
                    }
                    i += len.max(1);
                }
                n
            };
            let plain_loops = spirv(shader, stage, entry).map(|w| loops(&w)).unwrap_or(0);
            println!(
                "size {entry} ({stage:?}, {}): plain {} words {} loops, paged {} words {} loops, rewrite {rewrite_ms:.1} ms",
                if subgroups { "loop" } else { "switch" },
                plain, plain_loops, words.len(), loops(&words)
            );
        }
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        if let (Some(dir), false) = (&dump, tag.is_empty()) {
            let name = out.file_name().and_then(|n| n.to_str()).unwrap_or("x").replace(".paged.spv", &format!(".{tag}.spv"));
            std::fs::write(dir.join(name), &bytes).map_err(|e| e.to_string())?;
        }
        std::fs::write(out, &bytes).map_err(|e| e.to_string())?;
        let run = std::process::Command::new("spirv-val")
            .args(["--target-env", "vulkan1.1"])
            .arg(out)
            .output()
            .map_err(|e| format!("spirv-val: {e}"))?;
        if !run.status.success() {
            return Err(format!("spirv-val (subgroups {subgroups}, {}): {}", out.display(), String::from_utf8_lossy(&run.stderr).lines().take(3).collect::<Vec<_>>().join(" | ")));
        }
    }
    Ok(())
}

/// SPIR-V to MSL with SPIRV-Cross, then compiled by `xcrun metal`. Returns the first error lines.
fn metal(words: &[u32], out: &std::path::Path) -> Result<(), String> {
    let compiler = Compiler::<Msl>::new(Module::from_words(words)).map_err(|e| format!("SPIRV-Cross: {e}"))?;
    let mut options = Msl::options();
    options.version = MslVersion::new(3, 0, 0);
    options.argument_buffers = true;
    options.argument_buffers_tier = ArgumentBuffersTier::Tier2;
    let msl = compiler.compile(&options).map_err(|e| format!("SPIRV-Cross MSL: {e}"))?;
    std::fs::write(out, msl.to_string()).map_err(|e| e.to_string())?;
    let run = std::process::Command::new("xcrun")
        .args(["-sdk", "macosx", "metal", "-std=metal3.0", "-c", "-o", "/dev/null"])
        .arg(out)
        .output()
        .map_err(|e| format!("xcrun metal: {e}"))?;
    if run.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&run.stderr);
    let lines: Vec<&str> = err.lines().filter(|l| l.contains("error")).take(4).collect();
    Err(format!("metal ({}):\n       {}", out.display(), lines.join("\n       ")))
}

/// The size of `entry` with every function it calls inlined, in naga expressions (as
/// `backends/vulkan/src/compile_gate.rs` counts it).
fn inlined_size(module: &naga::Module, entry: &str) -> u64 {
    fn calls(block: &naga::Block, out: &mut Vec<naga::Handle<naga::Function>>) {
        for s in block.iter() {
            match s {
                naga::Statement::Call { function, .. } => out.push(*function),
                naga::Statement::Block(b) => calls(b, out),
                naga::Statement::If { accept, reject, .. } => {
                    calls(accept, out);
                    calls(reject, out);
                }
                naga::Statement::Loop { body, continuing, .. } => {
                    calls(body, out);
                    calls(continuing, out);
                }
                naga::Statement::Switch { cases, .. } => cases.iter().for_each(|c| calls(&c.body, out)),
                _ => {}
            }
        }
    }
    fn size(f: &naga::Function, m: &naga::Module, memo: &mut std::collections::HashMap<naga::Handle<naga::Function>, u64>) -> u64 {
        let mut out = Vec::new();
        calls(&f.body, &mut out);
        let mut n = f.expressions.len() as u64;
        for h in out {
            let v = match memo.get(&h) {
                Some(&v) => v,
                None => {
                    let v = size(&m.functions[h], m, memo);
                    memo.insert(h, v);
                    v
                }
            };
            n += v;
        }
        n
    }
    module.entry_points.iter().find(|e| e.name == entry).map_or(0, |e| size(&e.function, module, &mut Default::default()))
}

/// The functions `entry` inlines, with how many copies of each and its own size: the biggest
/// shares first (copies x own expressions).
fn inlined_copies(module: &naga::Module, entry: &str) -> Vec<(String, u64, u64)> {
    fn calls(block: &naga::Block, out: &mut Vec<naga::Handle<naga::Function>>) {
        for s in block.iter() {
            match s {
                naga::Statement::Call { function, .. } => out.push(*function),
                naga::Statement::Block(b) => calls(b, out),
                naga::Statement::If { accept, reject, .. } => {
                    calls(accept, out);
                    calls(reject, out);
                }
                naga::Statement::Loop { body, continuing, .. } => {
                    calls(body, out);
                    calls(continuing, out);
                }
                naga::Statement::Switch { cases, .. } => cases.iter().for_each(|c| calls(&c.body, out)),
                _ => {}
            }
        }
    }
    fn walk(f: &naga::Function, m: &naga::Module, times: u64, copies: &mut std::collections::HashMap<naga::Handle<naga::Function>, u64>) {
        let mut out = Vec::new();
        calls(&f.body, &mut out);
        for h in out {
            *copies.entry(h).or_default() += times;
            walk(&m.functions[h], m, times, copies);
        }
    }
    let Some(ep) = module.entry_points.iter().find(|e| e.name == entry) else { return Vec::new() };
    let mut copies = std::collections::HashMap::new();
    walk(&ep.function, module, 1, &mut copies);
    // `SHADERCHECK_INCLUSIVE`: each function's size with its callees inlined, not its own.
    let inclusive = std::env::var_os("SHADERCHECK_INCLUSIVE").is_some();
    let mut v: Vec<(String, u64, u64)> = copies
        .into_iter()
        .map(|(h, c)| {
            let f = &module.functions[h];
            let n = if inclusive {
                let name = f.name.clone().unwrap_or_default();
                let mut m = module.clone();
                m.entry_points[0].function = f.clone();
                let ep = m.entry_points[0].name.clone();
                let _ = name;
                inlined_size(&m, &ep)
            } else {
                f.expressions.len() as u64
            };
            (f.name.clone().unwrap_or_default(), c, n)
        })
        .collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.1 * x.2));
    v
}

/// The entry points that reach `palette` but do not call `look_init` first (None: all do).
fn init_missing(module: &naga::Module) -> Option<String> {
    let find = |name: &str| module.functions.iter().find(|(_, f)| f.name.as_deref() == Some(name)).map(|(h, _)| h);
    let (palette, init) = (find("palette")?, find("look_init")?);
    fn reaches(b: &[naga::Statement], m: &naga::Module, to: naga::Handle<naga::Function>, seen: &mut std::collections::HashSet<naga::Handle<naga::Function>>) -> bool {
        b.iter().any(|s| match s {
            naga::Statement::Call { function, .. } => {
                *function == to || (seen.insert(*function) && reaches(&m.functions[*function].body, m, to, seen))
            }
            naga::Statement::Block(b) => reaches(b, m, to, seen),
            naga::Statement::If { accept, reject, .. } => reaches(accept, m, to, seen) || reaches(reject, m, to, seen),
            naga::Statement::Loop { body, continuing, .. } => reaches(body, m, to, seen) || reaches(continuing, m, to, seen),
            naga::Statement::Switch { cases, .. } => cases.iter().any(|c| reaches(&c.body, m, to, seen)),
            _ => false,
        })
    }
    let missing: Vec<String> = module
        .entry_points
        .iter()
        .filter(|e| {
            // An early return may never need lighting (e.g. fog upsampling).
            // Only a top-level init dominates all subsequent statements. Search
            // every branch and callee before it, or the entire body if absent.
            let body = &e.function.body;
            let before = body.iter().position(|s| {
                matches!(s, naga::Statement::Call { function, .. } if *function == init)
            }).unwrap_or(body.len());
            reaches(&body[..before], module, palette, &mut Default::default())
        })
        .map(|e| e.name.clone())
        .collect();
    (!missing.is_empty()).then(|| missing.join(", "))
}

fn main() {
    let repo = std::path::PathBuf::from(std::env::args().nth(1).expect("repo"));
    let msl = !std::env::args().any(|a| a == "--no-msl");
    let paged_pass = std::env::args().any(|a| a == "--paged");
    let sizes = std::env::args().any(|a| a == "--sizes");
    // `--only <label>` checks the shaders whose label is exactly that; `--entry <name>` only that
    // entry point's Metal pass. Each Metal pass then prints its time (to find what is slow to compile).
    let arg = |flag: &str| {
        let a: Vec<String> = std::env::args().collect();
        a.iter().position(|x| x == flag).and_then(|i| a.get(i + 1).cloned())
    };
    let (only, entry) = (arg("--only"), arg("--entry"));
    let timed = only.is_some() || entry.is_some();
    let out_dir = std::env::temp_dir().join("shadercheck2-msl");
    let _ = std::fs::create_dir_all(&out_dir);
    let rd = |p: &str| std::fs::read_to_string(repo.join(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
    let common = rd("crates/engine/assets/shaders/common.wgsl");
    let look = rd("mods/base/shaderpack/look.wgsl");
    let installed = arg("--pack-dir").map(std::path::PathBuf::from);
    let cfg = installed.as_ref().map_or_else(recipe::cfg, |dir| std::fs::read_to_string(dir.join("pack.cfg")).unwrap());
    let (_, slots) = packs::parse_options(&cfg);
    let bake = |on: bool| g::Bake {
        hdr: on, frame_look: on,
        opts: slots.iter().map(|&i| (i, if on { 1.0 } else { 0.0 })).collect(),
    };
    g::set_bake_prelude(bake(true));
    // `METAL` (pack-lod-metal, 12-05): the Mac's source where the Metal check runs, the other
    // platforms' with `--no-msl` (the sizes); `SHADERCHECK_METAL=0|1` picks either.
    g::set_metal_prelude(match std::env::var("SHADERCHECK_METAL").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => msl,
    });
    // The effects' shader baked the same, for the half-size parts (Low, Medium, Phone), as the
    // game composes it (post-spill); `SHADERCHECK_POST_BAKE=0` reads the uniforms, as before.
    if std::env::var("SHADERCHECK_POST_BAKE").as_deref() == Ok("0") {
        g::set_post_bake(g::PostBake { bake: None, low_only: false });
    } else {
        g::set_post_bake(g::PostBake { bake: Some(bake(true)), low_only: true });
    }
    let pack = |f: &str| match &installed {
        Some(dir) => std::fs::read_to_string(dir.join(f)).unwrap(),
        // A standalone checkout has no frozen biome registry. Use --pack-dir for exact IDs.
        None => recipe::source(&look, &rd(&format!("mods/base/shaderpack/{f}")), 4),
    };
    let assemble = |name: &str, extra: &str, source: &str| packs::assemble(name, &common, extra, source, &slots);
    let read_effects = |kind: &str| -> Vec<(String, String)> {
        // `SHADERCHECK_NO_EFFECTS=1`: post.wgsl composed with no effects, as the plain last pass is (12-06).
        if std::env::var("SHADERCHECK_NO_EFFECTS").as_deref() == Ok("1") && kind.starts_with("post") {
            return Vec::new();
        }
        let dir = repo.join(format!("mods/base/assets/shaders/{kind}"));
        let mut v: Vec<(String, String)> = std::fs::read_dir(&dir)
            .map(|d| d.flatten().filter_map(|e| {
                let p = e.path();
                (p.extension()? == "wgsl").then(|| (format!("base:{}", p.file_stem().unwrap().to_string_lossy()), std::fs::read_to_string(&p).unwrap()))
            }).collect())
            .unwrap_or_default();
        v.sort();
        v
    };
    let (post_fx, post_low_fx) = (read_effects("post"), read_effects("post_low"));
    let block_fx = read_effects("block");
    let effects = |kind: &str| -> &[(String, String)] { if kind == "post" { &post_fx } else { &post_low_fx } };
    let mut bad = 0;
    let mut checked = 0;
    let mut check = |label: &str, src: String, hooks: &[&Hook]| {
        if only.as_ref().is_some_and(|o| o != label) {
            return;
        }
        checked += 1;
        // post.wgsl with base's effects (`mods/base/assets/shaders/post*/`) as the game composes it.
        // The world shaders with base's block snippets (`mods/base/assets/shaders/block/`): every one
        // composed, or waived by its `// needs:` line (the engine's own shader, the pack off), never
        // left out with an error (living fire's flame snippets, 12-04).
        let parts: Vec<(&Hook, &[(String, String)])> = hooks
            .iter()
            .map(|h| {
                (*h, if label.starts_with("post.wgsl") {
                    effects(h.kind)
                } else if h.kind == "block" {
                    &block_fx[..]
                } else {
                    &[][..]
                })
            })
            .collect();
        let shader = match shaders::compose(label, &src, &parts) {
            Ok((shader, slots)) => {
                let given: usize = parts.iter().map(|p| p.1.len()).sum();
                let kept: usize = slots.iter().map(|s| s.names.len() + s.waived.len()).sum();
                let waived: Vec<&String> = slots.iter().flat_map(|s| s.waived.iter()).collect();
                if kept < given {
                    bad += 1;
                    println!("FAIL {label}: {} of {given} snippets left out (see the errors above)", given - kept);
                    return;
                }
                // The pack's world shader has look.wgsl: nothing of base's may be waived there.
                if !waived.is_empty() && !label.starts_with("engine ") {
                    bad += 1;
                    println!("FAIL {label}: waived {waived:?}, though the pack is on");
                    return;
                }
                if !waived.is_empty() {
                    println!("     {label}: waived (pack off, as meant) {waived:?}");
                }
                shader
            }
            Err(e) => {
                bad += 1;
                println!("FAIL {label}: {}", e.0);
                return;
            }
        };
        // `--sizes`: each entry point's size with every call inlined (naga expressions, what the
        // backend's compile_gate guesses memory from, and what a driver that inlines everything
        // compiles) and its SPIR-V words.
        // `SHADERCHECK_READS=<entry>,<entry>`: what those entries read of `scene` (members and byte
        // ranges), which globals and which texture-reading functions they reach (sky-on-change: the
        // frame look's key, `client::frame_look::struct_reads`).
        if let Ok(list) = std::env::var("SHADERCHECK_READS") {
            let entries: Vec<&str> = list.split(',').collect();
            if shader.module.entry_points.iter().any(|e| entries.contains(&e.name.as_str())) {
                let m = &shader.module;
                match client::frame_look::struct_reads(m, &entries, "scene") {
                    Some(r) => println!(
                        "     {label} reads scene: {}",
                        r.iter()
                            .map(|(n, p, b)| format!("{n}{} {}..{}", p.map_or(String::new(), |p| format!(".{p}")), b.start, b.end))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    None => println!("     {label} reads scene: all of it"),
                }
                println!("     {label} globals: {}", client::frame_look::globals_used(m, &entries).join(", "));
                println!("     {label} texture readers: {}", client::frame_look::texture_readers(m, &entries).join(", "));
            }
        }
        if sizes {
            for ep in shader.module.entry_points.iter() {
                if entry.as_ref().is_some_and(|e| *e != ep.name) {
                    continue;
                }
                let spv = spirv(&shader, ep.stage, &ep.name).unwrap_or_default();
                let words = spv.len();
                // `SHADERCHECK_SPV=<dir>`: each entry's SPIR-V written there (for spirv-opt).
                if let Some(dir) = std::env::var_os("SHADERCHECK_SPV") {
                    let bytes: Vec<u8> = spv.iter().flat_map(|w| w.to_le_bytes()).collect();
                    let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{}.{}.spv", label.replace([' ', '(', ')', ','], "_"), ep.name)), bytes);
                }
                println!("     {label} {}: {} inlined expressions, {} SPIR-V words", ep.name, inlined_size(&shader.module, &ep.name), words);
                // `SHADERCHECK_PATHS=<fn>`: every call path from the entry to that function.
                if let Ok(to) = std::env::var("SHADERCHECK_PATHS") {
                    fn walk(b: &naga::Block, m: &naga::Module, to: &str, path: &mut Vec<String>) {
                        for s in b.iter() {
                            match s {
                                naga::Statement::Call { function, .. } => {
                                    let f = &m.functions[*function];
                                    let name = f.name.clone().unwrap_or_default();
                                    if name == to {
                                        println!("         {}", path.join(" > "));
                                    } else {
                                        path.push(name);
                                        walk(&f.body, m, to, path);
                                        path.pop();
                                    }
                                }
                                naga::Statement::Block(b) => walk(b, m, to, path),
                                naga::Statement::If { accept, reject, .. } => {
                                    walk(accept, m, to, path);
                                    walk(reject, m, to, path);
                                }
                                naga::Statement::Loop { body, continuing, .. } => {
                                    walk(body, m, to, path);
                                    walk(continuing, m, to, path);
                                }
                                naga::Statement::Switch { cases, .. } => cases.iter().for_each(|c| walk(&c.body, m, to, path)),
                                _ => {}
                            }
                        }
                    }
                    walk(&ep.function.body, &shader.module, &to, &mut vec![ep.name.clone()]);
                }
                if timed {
                    for (name, copies, own) in inlined_copies(&shader.module, &ep.name).into_iter().take(25) {
                        println!("         {name}: {copies} copies x {own} = {}", copies * own);
                    }
                }
            }
        }
        // The pack's per-invocation values (`look_init` in look.wgsl): an entry that reads them
        // must initialize them before the first palette read.
        if let Some(missing) = init_missing(&shader.module) {
            bad += 1;
            println!("FAIL {label}: entry points that read the palette without `look_init();` first: {missing}");
            return;
        }
        // `SC_SIZES=1`: each entry's SPIR-V size, to see what makes a shader heavy to compile.
        if std::env::var("SC_SIZES").is_ok() {
            for ep in shader.module.entry_points.iter() {
                if let Ok(w) = spirv(&shader, ep.stage, &ep.name) {
                    println!("     {label} {} {} words", ep.name, w.len());
                }
            }
        }
        if paged_pass {
            let mut errors = Vec::new();
            for ep in shader.module.entry_points.iter() {
                let file = out_dir.join(format!("{}.{}.paged.spv", label.replace([' ', '(', ')', ','], "_"), ep.name));
                if let Err(e) = paged(&shader, ep.stage, &ep.name, &file) {
                    errors.push(format!("{}: {e}", ep.name));
                }
                // `SHADERCHECK_TURN=1` (12-05): the entry as a turned copy for a pre-rotated
                // swapchain (`weft_vulkan::prerotate`, a quarter turn at the A22's 720x1600),
                // validated, then the same paged path (dumped as <file>.<entry>.turn.*.spv).
                if std::env::var_os("SHADERCHECK_TURN").is_some()
                    && matches!(ep.stage, naga::ShaderStage::Vertex | naga::ShaderStage::Fragment)
                {
                    let turned = weft_vulkan::prerotate::rotate_entry(&shader.module, ep.stage, &ep.name, 1, (720, 1600))
                        .and_then(|module| {
                            let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                                .validate(&module)
                                .map_err(|e| format!("turned module invalid: {e:?}"))?;
                            Ok(Shader { mesh_variant: None, module, info, hash: shader.hash ^ 1, push_constant_size: shader.push_constant_size, buffers: shader.buffers.clone() })
                        })
                        .and_then(|t| {
                            spirv(&t, ep.stage, &ep.name)?;
                            paged(&t, ep.stage, &ep.name, &file.with_file_name(file.file_name().unwrap().to_string_lossy().replace(".paged.spv", ".turn.paged.spv")))
                        });
                    if let Err(e) = turned {
                        errors.push(format!("{} (turned): {e}", ep.name));
                    }
                }
            }
            if errors.is_empty() {
                println!("ok   {label} (paged)");
            } else {
                bad += 1;
                println!("FAIL {label} (paged): {}", errors.join("\n     "));
            }
        }
        if !msl {
            println!("ok   {label}");
            return;
        }
        // Ray queries never run on a Mac (MoltenVK has no ray tracing, so the game never composes
        // the traced variants there), and SPIRV-Cross can't write their `BindingTableRecordOffset`
        // as MSL: their naga and SPIR-V passes above still run, the Metal pass is left out (12-05).
        if label.contains("(traced") {
            println!("ok   {label} (naga; no Metal pass: ray queries never run on a Mac)");
            return;
        }
        let mut errors = Vec::new();
        for ep in shader.module.entry_points.iter() {
            if entry.as_ref().is_some_and(|e| *e != ep.name) {
                continue;
            }
            let started = std::time::Instant::now();
            let file = out_dir.join(format!("{}.{}.metal", label.replace([' ', '(', ')', ','], "_"), ep.name));
            if let Err(e) = spirv(&shader, ep.stage, &ep.name).and_then(|w| metal(&w, &file)) {
                errors.push(format!("{}: {e}", ep.name));
            }
            if timed {
                println!("     {} {:.2} s ({} bytes of MSL)", ep.name, started.elapsed().as_secs_f32(), std::fs::metadata(&file).map_or(0, |m| m.len()));
            }
        }
        if errors.is_empty() {
            println!("ok   {label} (naga, metal)");
        } else {
            bad += 1;
            println!("FAIL {label}: {}", errors.join("\n     "));
        }
    };
    let with = |name: &str, f: &str| assemble(name, "", &pack(f));
    for &(f, _) in &recipe::FILES {
        let hooks: &[&Hook] = match f {
            "world.wgsl" => &[&client::world_render::HOOK],
            "sky.wgsl" => &[&client::sky::HOOK],
            "model.wgsl" => &[&client::entity_render::HOOK, &client::entity_render::EFFECT_HOOK],
            "particle.wgsl" => &[&client::particles::HOOK],
            "post.wgsl" => &[&post::HOOK, &post::HOOK_LOW],
            "pathtrace.wgsl" => continue, // World bindings and PT_DECLS below.
            "weather.wgsl" | "entity.wgsl" => &[],
            _ => panic!("declare the hooks of {f}"),
        };
        let mut src = with(f, f);
        // `SHADERCHECK_ENGINE_POST=1`: the engine's own post.wgsl (no pack, the Minecraft look) in the pack's place.
        if f == "post.wgsl" && std::env::var("SHADERCHECK_ENGINE_POST").as_deref() == Ok("1") {
            src = assemble(f, "", &rd("crates/engine/assets/shaders/post.wgsl"));
        }
        check(f, src.clone(), hooks);
        if f == "world.wgsl" {
            check("world.wgsl (no ground map)", src.replacen(g::GROUND_MAP_ON, g::GROUND_MAP_OFF, 1), hooks);
            // Baked with every switch off (`BAKE_HDR` false, the options 0).
            g::set_bake_prelude(bake(false));
            let off = with(f, f);
            g::set_bake_prelude(bake(true));
            check("world.wgsl (baked off)", off, hooks);
        }
        if src.contains("CALM") {
            let calm = packs::calm_variant(&src, false);
            check(&format!("{f} (calm)"), calm.clone(), hooks);
            if src.contains("DRY") {
                check(&format!("{f} (calm, dry)"), packs::calm_variant(&src, true), hooks);
            }
        }
    }
    // The engine's own world shader (the plain look), which carries chiacraft's face flags too.
    let builtin = assemble("world.wgsl", "", &rd("crates/engine/assets/shaders/world.wgsl"));
    check("engine world.wgsl", builtin, &[&client::world_render::HOOK]);
    let pt = assemble("world.wgsl", g::PT_DECLS, &pack("pathtrace.wgsl"));
    check("pathtrace.wgsl", pt, &[]);
    // The traced variants, as the game composes them under `core:rt_shadows` / `core:path_traced`
    // (`world_render.rs`: `set_rt_prelude(true)` before the world shader and the path tracer), with
    // the scene's ray-query bindings (11-29, rtx-parity: d126's DEVICE_LOST hunt).
    g::set_rt_prelude(true);
    let traced = with("world.wgsl", "world.wgsl");
    check("world.wgsl (traced)", traced.clone(), &[&client::world_render::HOOK]);
    check("world.wgsl (traced, no ground map)", traced.replacen(g::GROUND_MAP_ON, g::GROUND_MAP_OFF, 1), &[&client::world_render::HOOK]);
    let pt = assemble("world.wgsl", g::PT_DECLS, &pack("pathtrace.wgsl"));
    check("pathtrace.wgsl (traced)", pt, &[]);
    g::set_rt_prelude(false);
    // The occlusion compute shader (the cubes' GPU cull, the pyramid, chiacraft's read-back copies), as
    // `packs::engine_shader` composes it: its prelude, then the file (lod-ab 11-29).
    let occlusion = format!("{}{}", g::occlusion_prelude(), rd("crates/engine/assets/shaders/occlusion.wgsl"));
    check("engine occlusion.wgsl", occlusion, &[]);
    // Ray tracing's scene expansion (faces, quads and distant tiles into BLAS corners), as
    // `world_render::rt` composes it (pt-resume 12-05: distant tiles back in the TLAS).
    let expand = format!("{}{}", g::rt_expand_prelude(), rd("crates/engine/assets/shaders/rt_expand.wgsl"));
    check("engine rt_expand.wgsl", expand, &[]);
    // The terrain compute shader (blocks, LOD and far tiles on the GPU), as `terrain_gpu::shader`
    // composes it without the GPU landform: its prelude and `land_wgsl_stub`, then the file
    // (terrain-wins 12-02).
    let stub = "fn gpu_landform(x: i32, z: i32, below: i32, t: u32) -> i32 {\n    return 0;\n}\n";
    // Since 12-04 (terrain-erode-guard) `TERRAIN_ERODE` follows the prelude, true or false by the
    // content (`terrain_gpu::erode_wgsl`): both are checked.
    for erode in [true, false] {
        let terrain = format!(
            "{}const TERRAIN_ERODE: bool = {erode};\n{stub}{}",
            g::terrain::prelude(),
            rd("crates/engine/assets/shaders/terrain.wgsl")
        );
        check(&format!("engine terrain.wgsl (erode {erode})"), terrain, &[]);
    }
    // The path tracer's denoiser (`denoise::Denoiser`), as `packs::shader` composes it: its prelude,
    // then the file (look-bugs 12-02).
    let denoise = assemble("denoise.wgsl", "", &rd("crates/engine/assets/shaders/denoise.wgsl"));
    check("engine denoise.wgsl", denoise, &[]);
    // The engine's own entity, model and sky shaders, as `packs::shader` composes them (weft-sync
    // 12-03: upstream's sun-shadow entry points left in entity.wgsl stopped every world opening).
    let mut engine: Vec<(&str, Vec<&Hook>)> = vec![
        ("entity.wgsl", vec![]),
        ("model.wgsl", vec![&client::entity_render::HOOK, &client::entity_render::EFFECT_HOOK]),
        ("sky.wgsl", vec![&client::sky::HOOK]),
    ];
    // `--paged`: the other engine shaders a phone runs too (no-bindless-phones 12-04).
    if paged_pass {
        engine.extend([
            ("particle.wgsl", vec![&client::particles::HOOK]),
            ("weather.wgsl", vec![]),
            ("ui.wgsl", vec![&weft_engine::ui::render::FX, &weft_engine::ui::render::GUI]),
            ("wire.wgsl", vec![]),
            ("taa.wgsl", vec![]),
            ("upscale_guides.wgsl", vec![]),
            ("post.wgsl", vec![&post::HOOK, &post::HOOK_LOW]),
        ]);
    }
    for (f, hooks) in engine {
        let src = assemble(f, "", &rd(&format!("crates/engine/assets/shaders/{f}")));
        check(&format!("engine {f}"), src, &hooks);
    }
    if checked == 0 {
        eprintln!("no shader matched {only:?}");
        std::process::exit(2);
    }
    std::process::exit(if bad > 0 { 1 } else { 0 });
}
