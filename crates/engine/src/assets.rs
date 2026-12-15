//! Asset lookup. A name like `base:block/stone` resolves to `textures/block/stone.png` inside the
//! `base` mod's assets, unless an enabled resource pack provides `base/textures/block/stone.png`.

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Clone)]
pub struct Assets {
    mods: FxHashMap<String, PathBuf>,
    /// Highest priority first.
    packs: Vec<PathBuf>,
    /// Pairs of indices into packs, in priority order. An overlay only
    /// applies when its named pack supplies the visible block texture.
    material_overlays: Vec<(usize, usize)>,
    no_relief: Vec<usize>,
    /// Every file under the roots, listed once: a content-heavy mod asks for thousands of files
    /// (and for optional ones like `.anim` that mostly do not exist), and each existence check
    /// costs a system call.
    files: FxHashSet<PathBuf>,
    /// chiacraft (sound-index, 12-08): every sound file by name, built at each `rescan`.
    sounds: std::sync::Arc<SoundIndex>,
}

/// chiacraft (sound-index, 12-08): the sound files resolved once, when the files are listed, so
/// starting a sound is a lookup. `name*` patterns were listed from all the files on the frame's
/// thread the first time each was played, and a file's size was asked of the disk there: 197-300 ms
/// frames in `sounds/beds` at 20x (tfall8, tfallnw8), 263 ms in `sounds/queued` (tfallnw10).
#[derive(Default)]
pub struct SoundIndex {
    /// By `ns:path` (no extension): the file `Assets::path` gives (an `.ogg` anywhere over a
    /// `.wav`) and its size in bytes.
    files: FxHashMap<String, (PathBuf, u64)>,
    /// The names, sorted, for patterns.
    names: Vec<String>,
}

impl SoundIndex {
    /// Sound file `name` (`ns:path`, `core:` when it has none): its path and size.
    pub fn file(&self, name: &str) -> Option<&(PathBuf, u64)> {
        if name.contains(':') { self.files.get(name) } else { self.files.get(&format!("core:{name}")) }
    }

    /// The index's own key for `name` (`core:` added when it has none), if the file is there.
    pub fn name(&self, name: &str) -> Option<&str> {
        let full = if name.contains(':') { std::borrow::Cow::Borrowed(name) } else { std::borrow::Cow::Owned(format!("core:{name}")) };
        self.files
            .get_key_value(full.as_ref())
            .map(|(k, _)| k.as_str())
    }

    /// The names that start with `prefix` (a `name*` pattern), sorted.
    pub fn starting(&self, prefix: &str) -> &[String] {
        let from = self.names.partition_point(|n| n.as_str() < prefix);
        let to = from + self.names[from..].partition_point(|n| n.starts_with(prefix));
        &self.names[from..to]
    }

    /// Every sound file: name, path, size.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &PathBuf, u64)> {
        self.names
            .iter()
            .filter_map(|n| self.files.get(n).map(|(p, b)| (n, p, *b)))
    }

    fn build(assets: &Assets) -> SoundIndex {
        let mut files: FxHashMap<String, PathBuf> = assets.list_known("sounds", "ogg").into_iter().collect();
        for (name, path) in assets.list_known("sounds", "wav") {
            files.entry(name).or_insert(path);
        }
        let mut names: Vec<String> = files.keys().cloned().collect();
        names.sort();
        // Sizes asked on a few threads: a cold disk answers each in a millisecond or so.
        let sized: Vec<Vec<(String, (PathBuf, u64))>> = std::thread::scope(|s| {
            let chunk = names.len().div_ceil(8).max(1);
            let jobs: Vec<_> = names
                .chunks(chunk)
                .map(|part| {
                    let files = &files;
                    s.spawn(move || {
                        part.iter()
                            .filter_map(|n| {
                                let path = files.get(n)?.clone();
                                let size = std::fs::metadata(&path).ok()?.len();
                                Some((n.clone(), (path, size)))
                            })
                            .collect()
                    })
                })
                .collect();
            jobs.into_iter()
                .map(|j| j.join().unwrap_or_default())
                .collect()
        });
        let files: FxHashMap<String, (PathBuf, u64)> = sized.into_iter().flatten().collect();
        names.retain(|n| files.contains_key(n));
        SoundIndex { files, names }
    }
}

impl Assets {
    pub fn new(mods: impl IntoIterator<Item = (String, PathBuf)>, packs: Vec<PathBuf>) -> Assets {
        let mut a = Assets {
            mods: mods.into_iter().collect(),
            packs,
            material_overlays: Vec::new(),
            no_relief: Vec::new(),
            files: FxHashSet::default(),
            sounds: Default::default(),
        };
        a.rescan();
        a
    }

    /// Resource pack folders, highest priority first; call `rescan` after.
    pub fn set_packs(&mut self, packs: Vec<PathBuf>) {
        self.material_overlays.clear();
        self.no_relief.clear();
        self.packs = packs;
    }

    /// The assets folder of each mod and data package, by id (the set changes with the content).
    pub fn set_mods(&mut self, mods: impl IntoIterator<Item = (String, PathBuf)>) {
        self.mods = mods.into_iter().collect();
    }

    /// Re-lists files after they changed on disk (hot reload).
    /// chiacraft (joinclient, 12-05): each root walked on a thread of its own. One after another
    /// they were 0.2-0.4 s of every reload on the 3060 laptop (jc_c, jc_e, jc_f "rescan"), and a
    /// join's first start has two or more.
    pub fn rescan(&mut self) {
        let roots: Vec<&PathBuf> = self.mods.values().chain(&self.packs).collect();
        let found: Vec<Vec<PathBuf>> = std::thread::scope(|s| {
            let walks: Vec<_> = roots
                .iter()
                .map(|&root| {
                    s.spawn(move || {
                        let mut out = Vec::new();
                        walk(root, &mut |p| out.push(p.to_path_buf()));
                        out
                    })
                })
                .collect();
            walks
                .into_iter()
                .map(|w| w.join().unwrap_or_default())
                .collect()
        });
        self.files = found.into_iter().flatten().collect();
        self.material_overlays.clear();
        self.no_relief.clear();
        for (i, root) in self.packs.iter().enumerate() {
            let Ok(cfg) = std::fs::read_to_string(root.join("pack.cfg")) else { continue };
            if crate::kv::get(&cfg, "auto_relief") == Some("false") {
                self.no_relief.push(i);
            }
            if let Some(id) = crate::kv::get(&cfg, "material_overlay") {
                if let Some(j) = self
                    .packs
                    .iter()
                    .position(|p| p.file_name().and_then(|s| s.to_str()) == Some(id))
                {
                    if i < j {
                        self.material_overlays.push((i, j));
                    }
                }
            }
        }
        self.sounds = std::sync::Arc::new(SoundIndex::build(self));
    }

    /// The sound files found at the last `rescan` (chiacraft, sound-index).
    pub fn sounds(&self) -> &SoundIndex {
        &self.sounds
    }

    /// `kind` is the top folder ("textures", "lang", "ui", "shaders").
    pub fn path(&self, name: &str, kind: &str, ext: &str) -> Option<PathBuf> {
        let (ns, rel) = name.split_once(':').unwrap_or(("core", name));
        let file = format!("{kind}/{rel}.{ext}");
        for p in &self.packs {
            let candidate = p.join(ns).join(&file);
            if self.files.contains(&candidate) {
                return Some(candidate);
            }
        }
        let candidate = self.mods.get(ns)?.join(&file);
        self.files.contains(&candidate).then_some(candidate)
    }

    /// `path`, if a resource pack has the file (not only a mod).
    pub fn pack_path(&self, name: &str, kind: &str, ext: &str) -> Option<PathBuf> {
        let (ns, rel) = name.split_once(':').unwrap_or(("core", name));
        let file = format!("{kind}/{rel}.{ext}");
        self.packs
            .iter()
            .map(|p| p.join(ns).join(&file))
            .find(|c| self.files.contains(c))
    }

    pub fn read(&self, name: &str, kind: &str, ext: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(name, kind, ext)?).ok()
    }

    /// The connected texture rules of texture `name` (`client::ctm`): `<name>/<last part>.ctm`
    /// beside its tiles, from the highest pack or mod with either them or a picture `<name>.png`
    /// (a pack's plain picture has no rules). One with both stops the game.
    pub fn ctm_rules(&self, name: &str) -> Option<PathBuf> {
        let (ns, rel) = name.split_once(':').unwrap_or(("core", name));
        let last = rel.rsplit('/').next().unwrap_or(rel);
        let (rules, picture) = (format!("textures/{rel}/{last}.ctm"), format!("textures/{rel}.png"));
        for root in self
            .packs
            .iter()
            .map(|p| p.join(ns))
            .chain(self.mods.get(ns).cloned())
        {
            let (r, p) = (root.join(&rules), root.join(&picture));
            match (self.files.contains(&r), self.files.contains(&p)) {
                (true, true) => {
                    let why = format!("{}: both a picture and connected texture rules {}: keep the folder", p.display(), r.display());
                    log::error!("{why}");
                    panic!("{why}");
                }
                (true, false) => return Some(r),
                (false, true) => return None,
                _ => {}
            }
        }
        None
    }

    /// The file texture `name` is drawn from where nothing connects it: its own picture, or the
    /// tile its rules give a block with no neighbors (`ctm_alone`).
    pub fn picture(&self, name: &str) -> String {
        let Some(src) = self
            .ctm_rules(name)
            .and_then(|p| std::fs::read(p).ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
        else {
            return name.to_string();
        };
        let first = crate::kv::sections(&src)
            .into_iter()
            .next()
            .unwrap_or_default();
        let get = |k: &str| first.iter().find(|p| p.1 == k).map(|p| p.2);
        let tiles = ctm_tiles(get("tiles").unwrap_or(""), name);
        let alone = ctm_alone(get("method").unwrap_or("ctm"));
        tiles
            .into_iter()
            .nth(alone)
            .unwrap_or_else(|| name.to_string())
    }

    /// `<name><suffix>.<ext>` from the same pack or mod as `<name>.<ext>` itself: a mask drawn
    /// for one texture must not land on a pack's different picture of it.
    pub fn beside(&self, name: &str, kind: &str, ext: &str, suffix: &str) -> Option<PathBuf> {
        let own = self.path(name, kind, ext)?;
        let stem = own.file_stem()?.to_str()?;
        let p = own.with_file_name(format!("{stem}{suffix}.{ext}"));
        self.files.contains(&p).then_some(p)
    }

    /// Only opted-in block maps can cross the colour pack boundary.
    /// Resolve each channel separately so a normals-only overlay keeps
    /// the source's specular map. Never borrow maps from below the colour.
    fn material_path(&self, name: &str, suffix: &str) -> Option<PathBuf> {
        let color = self.path(name, "textures", "png")?;
        let stem = color.file_stem()?.to_str()?;
        let map = color.with_file_name(format!("{stem}{suffix}.png"));
        if name
            .split_once(':')
            .is_some_and(|(_, rel)| rel.starts_with("block/"))
        {
            for &(overlay, target) in &self.material_overlays {
                if let Ok(rel) = map.strip_prefix(&self.packs[target]) {
                    let candidate = self.packs[overlay].join(rel);
                    if self.files.contains(&candidate) {
                        return Some(candidate);
                    }
                }
            }
        }
        self.files.contains(&map).then_some(map)
    }

    fn auto_relief(&self, name: &str) -> bool {
        self.no_relief.is_empty()
            || !self.path(name, "textures", "png").is_some_and(|p| {
                self.no_relief
                    .iter()
                    .any(|&i| p.starts_with(&self.packs[i]))
            })
    }

    /// Every file of a kind across mods (pack overrides win), keyed by `ns:relative/path`.
    pub fn list(&self, kind: &str, ext: &str) -> Vec<(String, PathBuf)> {
        let mut out: FxHashMap<String, PathBuf> = FxHashMap::default();
        let mut add = |ns: &str, root: &Path| {
            let dir = root.join(kind);
            walk(&dir, &mut |p| {
                if p.extension().and_then(|e| e.to_str()) == Some(ext) {
                    let rel = p.strip_prefix(&dir).unwrap().with_extension("");
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    out.insert(format!("{ns}:{rel}"), p.to_path_buf());
                }
            });
        };
        for (ns, root) in &self.mods {
            add(ns, root);
        }
        for pack in self.packs.iter().rev() {
            for (ns, _) in &self.mods {
                add(ns, &pack.join(ns));
            }
        }
        let mut v: Vec<_> = out.into_iter().collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// `list` from the files found at the last scan (`rescan`), without walking the disk: for the
    /// frame's thread (chiacraft, sounds-freeze: the `name*` sound patterns, `audio::off_thread`).
    /// The same winner as `list`: a pack over a mod, the higher pack over the lower.
    pub fn list_known(&self, kind: &str, ext: &str) -> Vec<(String, PathBuf)> {
        // Each folder `list` walks, with its namespace and rank (mods 0, packs from the lowest up).
        let mut dirs: Vec<(PathBuf, &str, usize)> = self
            .mods
            .iter()
            .map(|(ns, root)| (root.join(kind), ns.as_str(), 0))
            .collect();
        for (i, pack) in self.packs.iter().enumerate() {
            for ns in self.mods.keys() {
                dirs.push((pack.join(ns).join(kind), ns.as_str(), self.packs.len() - i));
            }
        }
        let mut out: FxHashMap<String, (usize, PathBuf)> = FxHashMap::default();
        for p in &self.files {
            // Only files with a `kind` folder in their path can be under one of `dirs`.
            if p.extension().and_then(|e| e.to_str()) != Some(ext) || !p.components().any(|c| c.as_os_str() == kind) {
                continue;
            }
            for (dir, ns, rank) in &dirs {
                let Ok(rel) = p.strip_prefix(dir) else { continue };
                let rel = rel.with_extension("").to_string_lossy().replace('\\', "/");
                let key = format!("{ns}:{rel}");
                if out.get(&key).is_none_or(|(r, _)| rank >= r) {
                    out.insert(key, (*rank, p.clone()));
                }
            }
        }
        let mut v: Vec<_> = out.into_iter().map(|(k, (_, p))| (k, p)).collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// Like `list`, but every file instead of the one that wins: the engine's, then the mods' own
    /// files (by name), then each pack's from the lowest to the top one. For files read on top of each
    /// other, like translations, where a pack changes single keys.
    pub fn layers(&self, kind: &str, ext: &str) -> Vec<(String, PathBuf)> {
        let collect = |roots: &mut dyn Iterator<Item = (&String, PathBuf)>| {
            let mut v = Vec::new();
            for (ns, root) in roots {
                let dir = root.join(kind);
                walk(&dir, &mut |p| {
                    if p.extension().and_then(|e| e.to_str()) == Some(ext) {
                        let rel = p.strip_prefix(&dir).unwrap().with_extension("");
                        v.push((format!("{ns}:{}", rel.to_string_lossy().replace('\\', "/")), p.to_path_buf()));
                    }
                });
            }
            v.sort_by(|a: &(String, PathBuf), b| a.0.cmp(&b.0));
            v
        };
        let mut out = collect(&mut self.mods.iter().map(|(ns, root)| (ns, root.clone())));
        // The engine's defaults under everything a mod says.
        out.sort_by_key(|f| !f.0.starts_with("core:"));
        for pack in self.packs.iter().rev() {
            out.extend(collect(&mut self.mods.keys().map(|ns| (ns, pack.join(ns)))));
        }
        out
    }
}

fn walk(dir: &Path, f: &mut impl FnMut(&Path)) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        // chiacraft (joinclient, 12-05): the entry's own type (no call per file on Windows, where
        // `is_dir` asked the file system for each); a link is followed as before.
        let dir = match e.file_type() {
            Ok(t) if t.is_symlink() => p.is_dir(),
            Ok(t) => t.is_dir(),
            Err(_) => p.is_dir(),
        };
        if dir {
            walk(&p, f);
        } else {
            f(&p);
        }
    }
}

pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Textures larger than this on a side are refused before they are decoded: data packages come
/// from other players (chiacraft).
const MAX_PNG_SIDE: u32 = 4096;

pub fn decode_png(bytes: &[u8]) -> Option<Image> {
    // Decoding someone else's file must never take the game down.
    std::panic::catch_unwind(|| decode_png_inner(bytes))
        .ok()
        .flatten()
}

fn decode_png_inner(bytes: &[u8]) -> Option<Image> {
    let limits = png::Limits { bytes: (MAX_PNG_SIDE * MAX_PNG_SIDE * 4) as usize };
    let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(bytes), limits);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    if reader.info().width > MAX_PNG_SIDE || reader.info().height > MAX_PNG_SIDE {
        return None;
    }
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..(w * h * 4) as usize].to_vec(),
        png::ColorType::GrayscaleAlpha => buf[..(w * h * 2) as usize]
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Rgb => buf[..(w * h * 3) as usize]
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => buf[..(w * h) as usize]
            .iter()
            .flat_map(|&g| [g, g, g, 255])
            .collect(),
        png::ColorType::Indexed => return None,
    };
    Some(Image { width: w, height: h, rgba })
}

pub fn decode_png_file(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let img = decode_png(&std::fs::read(path).ok()?)?;
    Some((img.width, img.height, img.rgba))
}

pub fn encode_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(std::io::Error::other)?;
    w.write_image_data(rgba).map_err(std::io::Error::other)?;
    Ok(())
}

fn missing(size: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let on = ((x * 2 / size) + (y * 2 / size)) % 2 == 0;
            v.extend_from_slice(if on { &[255, 0, 220, 255] } else { &[0, 0, 0, 255] });
        }
    }
    v
}

/// One texture ready for the GPU: its frames (square, at the file's own size rounded up to a
/// power of two, each with its mip chain), a glow mask per frame (full size only) if it has one
/// (see `emission_mask`), and its animation over frame indices.
pub struct LoadedTexture {
    pub size: u32,
    pub frames: Vec<Vec<Vec<u8>>>,
    pub glow: Vec<Option<Vec<u8>>>,
    /// Per frame its material maps (`MatMaps`), when the texture has any.
    pub mat: Vec<Option<MatMaps>>,
    pub anim: Option<Anim>,
}

/// Fibre direction in texture coordinates. Authored LabPBR maps have no grain channel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Grain {
    U,
    V,
}

/// A frame's material (chiacraft), as LabPBR 1.3 has it: `<name>_s.png` (r smoothness, g F0 or a
/// metal, b porosity or subsurface, a emission) and `<name>_n.png` (rg the normal, DirectX's y,
/// b ambient occlusion, a height). Both RGBA at the texture's size, linear; the one a texture
/// lacks is the format's neutral (`SPEC_NONE`, `NORMAL_NONE`). And RTX Remix's `<name>_sss.png`
/// when there is one (rgb a subsurface colour, linear; alpha unused): `MatMips::sss`.
#[derive(Clone)]
pub struct MatMaps {
    pub grain: Option<Grain>,
    pub spec: Vec<u8>,
    pub normal: Vec<u8>,
    /// Whether `_s` or `_n` was there: false for a texture with only `_sss`, whose specular and
    /// normal words then stay none (the world draws it as one with no maps, as before).
    pub lab: bool,
    pub sss: Option<Vec<u8>>,
}

mod relief;

/// A frame's material maps with their mip chains (chiacraft, `mat_mips`), full size first.
pub struct MatMips {
    pub spec: Vec<Vec<u8>>,
    pub normal: Vec<Vec<u8>>,
    /// Whether any texel lies under the surface (height under 250): parallax occlusion has
    /// something to show (`mat_map`'s relief bit).
    pub relief: bool,
    /// Whether the height is drawn in steps (a quarter or more of the neighbouring texels that differ
    /// differ by 24 or more: pixel-art pits and cracks) rather than smooth slopes (bevels): a
    /// pack's parallax may walk the first texel by texel and march the second smoothly.
    pub stepped: bool,
    /// The `_sss` colour's chain, each level the mean of the four under it (a colour, not an id).
    pub sss: Option<Vec<Vec<u8>>>,
}

/// `m`'s mip chains, down to 1x1 (notes/crew/plans/material-maps.md):
/// - normals: the mean of the full-size unit normals under each texel, stored renormalised (the
///   shaders rebuild z from xy); AO and height averaged;
/// - smoothness: the mean of GGX's alpha² under the texel, widened by how much the normals there
///   disagree (Karis's vMF fit of Toksvig: r the mean normal's length, kappa = r(3 - r²)/(1 - r²),
///   alpha'² = alpha² + 2/kappa), so a bumpy texture turns rough with distance instead of sparkling;
/// - F0 or metal id, porosity or subsurface, emission: ids and switches, not amounts, so each takes
///   the value most of its four texels have (an average of iron 230 and stone 10 is no material).
pub fn mat_mips(m: &MatMaps, size: u32) -> MatMips {
    let n = (size * size) as usize;
    // Per texel: the mean normal (not unit), alpha², AO, height.
    let mut nv: Vec<[f32; 3]> = Vec::with_capacity(n);
    let mut a2: Vec<f32> = Vec::with_capacity(n);
    let mut relief = false;
    for i in 0..n {
        let p = &m.normal[i * 4..i * 4 + 4];
        let (x, y) = (p[0] as f32 / 127.5 - 1.0, p[1] as f32 / 127.5 - 1.0);
        let z = (1.0 - x * x - y * y).max(0.0).sqrt();
        let l = (x * x + y * y + z * z).sqrt().max(1e-6);
        nv.push([x / l, y / l, z / l]);
        let alpha = (1.0 - m.spec[i * 4] as f32 / 255.0).powi(2);
        a2.push(alpha * alpha);
        relief |= p[3] < 250;
    }
    let (mut big, mut small) = (0u32, 0u32);
    let w = size as usize;
    for y in 0..w {
        for x in 0..w {
            let h = m.normal[(y * w + x) * 4 + 3] as i32;
            for (dx, dy) in [(1, 0), (0, 1)] {
                let o = m.normal[(((y + dy) % w) * w + (x + dx) % w) * 4 + 3] as i32;
                match (h - o).abs() {
                    0 => {}
                    d if d >= 24 => big += 1,
                    _ => small += 1,
                }
            }
        }
    }
    // A quarter: slate's tiles (0.27 of their changes big) walk, the iron's bevels (0.23) march.
    let stepped = big > 0 && big * 4 >= big + small;
    let mut spec = vec![m.spec.clone()];
    let mut normal = vec![m.normal.clone()];
    let mut s = size;
    while s > 1 {
        let h = s / 2;
        let (ps, pn) = (spec.last().unwrap(), normal.last().unwrap());
        let mut os = vec![0u8; (h * h * 4) as usize];
        let mut on = vec![0u8; (h * h * 4) as usize];
        let mut onv = Vec::with_capacity((h * h) as usize);
        let mut oa2 = Vec::with_capacity((h * h) as usize);
        for y in 0..h {
            for x in 0..h {
                let at = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| ((y * 2 + dy) * s + x * 2 + dx) as usize);
                let mut v = [0f32; 3];
                let (mut a, mut ao, mut ht) = (0f32, 0u32, 0u32);
                for &i in &at {
                    (0..3).for_each(|c| v[c] += nv[i][c] / 4.0);
                    a += a2[i] / 4.0;
                    ao += pn[i * 4 + 2] as u32;
                    ht += pn[i * 4 + 3] as u32;
                }
                let r = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
                    .sqrt()
                    .clamp(1e-4, 1.0);
                let o = (y * h + x) as usize;
                let unit = [v[0] / r, v[1] / r];
                on[o * 4] = ((unit[0] + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                on[o * 4 + 1] = ((unit[1] + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                on[o * 4 + 2] = (ao / 4) as u8;
                on[o * 4 + 3] = (ht / 4) as u8;
                // 2/kappa from the mean normal's length; none where all four agree.
                let spread = if r > 0.9999 { 0.0 } else { 2.0 * (1.0 - r * r) / (r * (3.0 - r * r)) };
                let alpha = (a + spread).min(1.0).sqrt();
                os[o * 4] = ((1.0 - alpha.sqrt()) * 255.0).round().clamp(0.0, 255.0) as u8;
                for c in 1..4 {
                    os[o * 4 + c] = most_of(at.map(|i| ps[i * 4 + c]));
                }
                onv.push(v);
                oa2.push(a);
            }
        }
        spec.push(os);
        normal.push(on);
        (nv, a2, s) = (onv, oa2, h);
    }
    let sss = m.sss.as_ref().map(|full| {
        let mut chain = vec![full.clone()];
        let mut s = size as usize;
        while s > 1 {
            let h = s / 2;
            let from = chain.last().unwrap();
            let mut out = vec![0u8; h * h * 4];
            for y in 0..h {
                for x in 0..h {
                    for c in 0..4 {
                        let sum: u32 = [(0, 0), (1, 0), (0, 1), (1, 1)]
                            .iter()
                            .map(|&(dx, dy)| from[((y * 2 + dy) * s + x * 2 + dx) * 4 + c] as u32)
                            .sum();
                        out[(y * h + x) * 4 + c] = ((sum + 2) / 4) as u8;
                    }
                }
            }
            chain.push(out);
            s = h;
        }
        chain
    });
    MatMips { spec, normal, relief, stepped, sss }
}

/// The value most of `v` hold (the first of them on a tie).
fn most_of(v: [u8; 4]) -> u8 {
    let count = |x: u8| v.iter().filter(|&&y| y == x).count();
    v.into_iter()
        .max_by_key(|&x| (count(x), std::cmp::Reverse(v.iter().position(|&y| y == x))))
        .unwrap_or(v[0])
}

/// LabPBR's "no material": rough, F0 0.04, no porosity, no emission.
pub const SPEC_NONE: [u8; 4] = [0, 10, 0, 255];
/// A flat normal, no occlusion, the surface's own height.
pub const NORMAL_NONE: [u8; 4] = [128, 128, 255, 255];

/// The material maps of texture `name`, per frame at `size` (nearest, as the texture's frames),
/// or `None` with none of `_s.png`, `_n.png` and `_sss.png` beside it.
fn material_maps(assets: &Assets, name: &str, count: u32, size: u32) -> Vec<Option<MatMaps>> {
    let read = |suffix: &str| {
        assets
            .material_path(name, suffix)
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| decode_png(&b))
            .filter(|m| m.width > 0 && m.height >= m.width)
    };
    let (spec, normal, sss) = (read("_s"), read("_n"), read("_sss"));
    if spec.is_none() && normal.is_none() && sss.is_none() {
        return vec![None; count as usize];
    }
    let lab = spec.is_some() || normal.is_some();
    // A material-only overlay keeps the base tile's fibre orientation.
    // LabPBR has no channel for this, and sampling colour again would
    // make highlights depend on the brightness-based relief fallback.
    let grain = if !assets.material_overlays.is_empty()
        && normal.is_some()
        && assets.material_path(name, "_n") != assets.beside(name, "textures", "png", "_n")
    {
        relief::wood_grain(name)
    } else {
        None
    };
    let frame = |img: &Option<Image>, f: u32, none: [u8; 4]| match img {
        Some(m) => {
            let frames = (m.height / m.width).max(1);
            let bytes = (m.width * m.width * 4) as usize;
            let at = (f % frames) as usize * bytes;
            scale_nearest(&m.rgba[at..at + bytes], m.width, size)
        }
        None => none.repeat((size * size) as usize),
    };
    (0..count)
        .map(|f| {
            Some(MatMaps {
                grain,
                spec: frame(&spec, f, SPEC_NONE),
                normal: frame(&normal, f, NORMAL_NONE),
                lab,
                sss: sss.is_some().then(|| frame(&sss, f, [0; 4])),
            })
        })
        .collect()
}

/// An entity skin's material maps (chiacraft): its `_s.png` and `_n.png` beside it at the skin's
/// own size (any shape, one frame), the missing one neutral, and its `_sss.png`; `None` with none
/// of them or a size other than the skin's.
pub fn skin_maps(assets: &Assets, name: &str, width: u32, height: u32) -> Option<MatMaps> {
    let read = |suffix: &str| {
        assets
            .beside(name, "textures", "png", suffix)
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| decode_png(&b))
            .filter(|m| m.width == width && m.height == height)
    };
    let (spec, normal, sss) = (read("_s"), read("_n"), read("_sss"));
    if spec.is_none() && normal.is_none() && sss.is_none() {
        return None;
    }
    let n = (width * height) as usize;
    Some(MatMaps {
        grain: None,
        lab: spec.is_some() || normal.is_some(),
        spec: spec.map_or_else(|| SPEC_NONE.repeat(n), |m| m.rgba),
        normal: normal.map_or_else(|| NORMAL_NONE.repeat(n), |m| m.rgba),
        sss: sss.map(|m| m.rgba),
    })
}

/// A picture of the `_e.png` kind as a mask: it glows by its red channel times alpha.
pub fn glow_mask(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4)
        .map(|p| (p[0] as u32 * p[3] as u32 / 255) as u8)
        .collect()
}

/// An entity's emission mask with a second channel (chiacraft): r its glow as `emission_mask`'s
/// (red × alpha of `<name>_e.png`, or a `_s` map's), g the `_e` picture's green × alpha, which a
/// pack may light on its own terms (the blood moon's eyes). Four bytes a texel (b 0, a 255).
pub fn emission_mask_rg(assets: &Assets, name: &str) -> Option<Image> {
    let e = assets
        .beside(name, "textures", "png", "_e")
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| decode_png(&b));
    if let Some(mut img) = e {
        img.rgba = img
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let a = p[3] as u32;
                [(p[0] as u32 * a / 255) as u8, (p[1] as u32 * a / 255) as u8, 0, 255]
            })
            .collect();
        return Some(img);
    }
    let mut img = emission_mask(assets, name)?;
    img.rgba = img.rgba.iter().flat_map(|&r| [r, 0, 0, 255]).collect();
    Some(img)
}

/// Emission like LabPBR, only that part of it: `<name>_s.png` (a LabPBR specular map) glows by
/// its alpha, 0..254 from none to full and 255 for none. A dedicated
/// `<name>_e.png` beside the colour takes precedence. One byte per texel.
pub fn emission_mask(assets: &Assets, name: &str) -> Option<Image> {
    if let Some(mut img) = assets
        .beside(name, "textures", "png", "_e")
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| decode_png(&b))
    {
        img.rgba = glow_mask(&img.rgba);
        return Some(img);
    }
    let mut img = assets
        .material_path(name, "_s")
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| decode_png(&b))?;
    // No emission in the specular map. An empty glow layer would also
    // trigger the shader's shallow lantern parallax cap on solid blocks.
    if img.rgba.chunks_exact(4).all(|p| matches!(p[3], 0 | 255)) {
        return None;
    }
    img.rgba = img
        .rgba
        .chunks_exact(4)
        .map(|p| if p[3] == 255 { 0 } else { (p[3] as u32 * 255 / 254) as u8 })
        .collect();
    Some(img)
}

/// Which texels of `<name>_e.png` are a flame (chiacraft): pure red ones (red, no green), where
/// every other mask is grey. One byte per texel, 255 a flame; `None` when it has none, and then
/// the glow mask stays one byte a texel. With flames the block's glow mask is RGBA, r its glow
/// as before and g this, so a pack may light flames apart (base's `look_glow_flame`).
fn flame_mask(assets: &Assets, name: &str) -> Option<Image> {
    let mut img = assets
        .beside(name, "textures", "png", "_e")
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| decode_png(&b))?;
    img.rgba = img
        .rgba
        .chunks_exact(4)
        .map(|p| if p[0] > 0 && p[1] == 0 && p[3] > 0 { 255 } else { 0 })
        .collect();
    img.rgba.contains(&255).then_some(img)
}

/// One frame of a mask (one byte per texel) scaled to `to` like the texture's frames.
fn mask_frame(mask: &Image, frame: u32, to: u32) -> Vec<u8> {
    let from = mask.width;
    let frames = (mask.height / from.max(1)).max(1);
    let f = (frame % frames) as usize * (from * from) as usize;
    let mut out = vec![0u8; (to * to) as usize];
    for y in 0..to {
        for x in 0..to {
            out[(y * to + x) as usize] = mask.rgba[f + ((y * from / to) * from + x * from / to) as usize];
        }
    }
    out
}

/// Frame sequence of an animated texture: (frame index, ticks shown).
#[derive(Clone, Debug, PartialEq)]
pub struct Anim {
    pub frames: Vec<(u32, u32)>,
    pub interpolate: bool,
    /// Frames in the strip and how many pixels high each is.
    pub frame_count: u32,
    pub frame_height: u32,
}

impl Anim {
    /// What shows at `ticks`: the frame, the next one and how far it has blended into that, as the
    /// world's shader picks them (`texture_frame`).
    pub fn frame_at(&self, ticks: f32) -> (u32, u32, f32) {
        let total: u32 = self.frames.iter().map(|f| f.1).sum();
        let t = ticks.rem_euclid(total.max(1) as f32);
        let mut acc = 0.0;
        for (i, &(frame, length)) in self.frames.iter().enumerate() {
            let end = acc + length as f32;
            if t < end || i + 1 == self.frames.len() {
                let blend = if self.interpolate { (t - acc) / length as f32 } else { 0.0 };
                return (frame, self.frames[(i + 1) % self.frames.len()].0, blend);
            }
            acc = end;
        }
        (0, 0, 0.0)
    }
}

/// `<texture>.anim` next to the png, same `key = value` style as other data files:
///
/// ```text
/// frametime = 2          # ticks per frame (default 1)
/// interpolate = true     # blend towards the next frame
/// frames = 0 1 2 3*5 2 1 # order; `3*5` shows frame 3 for 5 ticks
/// frame_height = 8       # pixels a frame is high (GUI pictures; square by default)
/// ```
///
/// `size`: of the whole strip in pixels.
pub fn parse_anim(src: &str, size: [u32; 2], first: u32) -> Anim {
    let frame_height = crate::kv::get(src, "frame_height")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(size[0])
        .max(1);
    let frame_count = (size[1] / frame_height).max(1);
    let mut frametime = 1u32;
    let mut interpolate = false;
    let mut order: Option<Vec<(u32, Option<u32>)>> = None;
    for (_, k, v) in crate::kv::pairs(src) {
        match k {
            "frametime" => frametime = v.trim().parse().unwrap_or(1).max(1),
            "interpolate" => interpolate = v.trim() == "true",
            "frames" => {
                order = Some(
                    v.split_whitespace()
                        .filter_map(|t| match t.split_once('*') {
                            Some((i, d)) => Some((i.parse().ok()?, d.parse().ok())),
                            None => Some((t.parse().ok()?, None)),
                        })
                        .filter(|(i, _)| *i < frame_count)
                        .collect(),
                )
            }
            _ => {}
        }
    }
    let order = order
        .filter(|o| !o.is_empty())
        .unwrap_or_else(|| (0..frame_count).map(|i| (i, None)).collect());
    Anim {
        frames: order
            .into_iter()
            .map(|(i, d)| (first + i, d.unwrap_or(frametime).max(1)))
            .collect(),
        interpolate,
        frame_count,
        frame_height,
    }
}

/// A texture by name: animated ones are vertical strips of square frames (`.anim` next to it
/// says how they play). A missing or malformed file gives the magenta checker and a warning.
/// Tile names of a texture's connected rules (`tiles`), in its folder `<name>/` unless they name
/// a mod; `a-b` at the end of an entry expands to numbers.
pub fn ctm_tiles(v: &str, texture: &str) -> Vec<String> {
    let full = |rel: &str| if rel.contains(':') { rel.to_string() } else { format!("{texture}/{rel}") };
    let mut out = Vec::new();
    for t in v.split_whitespace() {
        let (prefix, last) = t.rsplit_once('/').map_or(("", t), |(p, l)| (p, l));
        let prefix = if prefix.is_empty() { String::new() } else { format!("{prefix}/") };
        match last
            .split_once('-')
            .and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?)))
        {
            Some((a, b)) => out.extend((a..=b).map(|i| full(&format!("{prefix}{i}")))),
            None => out.push(full(t)),
        }
    }
    out
}

/// The tile a connected texture method gives a block with no neighbors: all its edges (`ctm`,
/// `compact`), both ends (`horizontal`, `vertical` and the two together), else the first.
pub fn ctm_alone(method: &str) -> usize {
    match method {
        "horizontal" | "bookshelf" | "vertical" | "h+v" | "horizontal+vertical" | "v+h" | "vertical+horizontal" => 3,
        _ => 0,
    }
}

pub fn load_texture(assets: &Assets, name: &str) -> LoadedTexture {
    let name = &assets.picture(name);
    let img = (name != "core:missing")
        .then(|| {
            assets
                .read(name, "textures", "png")
                .and_then(|b| decode_png(&b))
        })
        .flatten();
    let img = match img {
        Some(img) if img.height >= img.width && img.width > 0 && img.height % img.width == 0 => img,
        Some(img) => {
            log::warn!("texture {name} is {}x{}, not square or a vertical strip", img.width, img.height);
            return missing_texture();
        }
        None => {
            if name != "core:missing" {
                log::warn!("missing texture {name}");
            }
            return missing_texture();
        }
    };
    let meta = assets
        .read(name, "textures", "anim")
        .map(|b| String::from_utf8_lossy(&b).into_owned());
    // A strip nothing says is an animation is one tall picture, a big block's (a door's), put in
    // a square from its left: its whole is `[0, 0, 16 * width / height, 16]`.
    if img.height > img.width && meta.is_none() && assets.read(name, "textures", "png.mcmeta").is_none() {
        let (w, side) = (img.width as usize, img.height as usize);
        let mut px = vec![0u8; side * side * 4];
        for (y, row) in img.rgba.chunks_exact(w * 4).enumerate() {
            px[y * side * 4..y * side * 4 + w * 4].copy_from_slice(row);
        }
        let size = img.height.next_power_of_two();
        return LoadedTexture {
            size,
            frames: vec![coverage_mips(name, mip_chain(scale_nearest(&px, img.height, size), size))],
            glow: vec![None],
            mat: vec![None],
            anim: None,
        };
    }
    let size = img.width.next_power_of_two();
    let count = img.height / img.width;
    let (img_width, img_height) = (img.width, img.height);
    let frame_bytes = (img.width * img.width * 4) as usize;
    let frames: Vec<Vec<Vec<u8>>> = (0..count as usize)
        .map(|f| {
            let frame = scale_nearest(&img.rgba[f * frame_bytes..(f + 1) * frame_bytes], img.width, size);
            if dark_leaf_mips(name) { mip_chain_dark(frame, size) } else { coverage_mips(name, mip_chain(frame, size)) }
        })
        .collect();
    let mask = emission_mask(assets, name).filter(|m| m.width > 0);
    let flame = mask.as_ref().and_then(|_| flame_mask(assets, name));
    let glow = (0..count)
        .map(|f| {
            mask.as_ref().map(|m| {
                let r = mask_frame(m, f, size);
                match &flame {
                    Some(fm) => r
                        .iter()
                        .zip(mask_frame(fm, f, size))
                        .flat_map(|(&r, g)| [r, g, 0, 255])
                        .collect(),
                    None => r,
                }
            })
        })
        .collect();
    let anim = (count > 1 || meta.is_some()).then(|| {
        let a = parse_anim(meta.as_deref().unwrap_or(""), [img_width, img_height], 0);
        if a.frame_height == img_width {
            return a;
        }
        log::warn!("texture {name}: frames of block and item textures are square, frame_height is for GUI pictures");
        parse_anim("", [img_width, img_height], 0)
    });
    let mut mat = material_maps(assets, name, count, size);
    // Preserve even partial authored sets, including SSS-only packs.
    if mat[0].is_none() && anim.is_none() && mask.is_none() && assets.auto_relief(name) {
        mat[0] = relief::from_color(name, &frames[0][0], size);
    }
    LoadedTexture { size, frames, glow, mat, anim }
}

/// A texture's width and pixels by name, as the file has them (no frames, no scaling).
pub fn read_image(assets: &Assets, name: &str) -> Option<(u32, Vec<u8>)> {
    let img = decode_png(&assets.read(name, "textures", "png")?)?;
    Some((img.width, img.rgba))
}

/// One square still image made in the game (a stack's composed look), ready like a file's.
pub fn image_texture(size: u32, rgba: Vec<u8>) -> LoadedTexture {
    let to = size.max(1).next_power_of_two();
    LoadedTexture { size: to, frames: vec![mip_chain(scale_nearest(&rgba, size, to), to)], glow: vec![None], mat: vec![None], anim: None }
}

pub fn missing_texture() -> LoadedTexture {
    LoadedTexture { size: 16, frames: vec![mip_chain(missing(16), 16)], glow: vec![None], mat: vec![None], anim: None }
}

/// What `composite_texture` takes of each part: a picture and its size.
type Pick = dyn Fn(&LoadedTexture) -> Option<(Vec<u8>, u32)>;

/// A texture made of the top-left, top-right, bottom-left and bottom-right quarters of the first
/// frames of four others (connected textures' compact form), at the largest of their sizes.
pub fn composite_texture(parts: [&LoadedTexture; 4]) -> LoadedTexture {
    let size = parts.iter().map(|p| p.size).max().unwrap_or(16);
    let half = (size / 2) as usize;
    // The quarters of `pick`'s picture of each part (its neutral where a part has none).
    let quarters = |pick: &Pick, none: [u8; 4]| {
        let mut out = vec![0u8; (size * size * 4) as usize];
        for (q, p) in parts.iter().enumerate() {
            let from = pick(p).map_or_else(|| none.repeat((size * size) as usize), |(rgba, s)| scale_nearest(&rgba, s, size));
            let (qx, qy) = ((q % 2) * half, (q / 2) * half);
            for y in qy..qy + half {
                let row = (y * size as usize + qx) * 4;
                out[row..row + half * 4].copy_from_slice(&from[row..row + half * 4]);
            }
        }
        out
    };
    let out = quarters(&|p| Some((p.frames[0][0].clone(), p.size)), [0; 4]);
    // A single material word describes the whole composite.
    let grains = parts.map(|p| p.mat.first().and_then(Option::as_ref).and_then(|m| m.grain));
    let mat = parts
        .iter()
        .any(|p| p.mat.first().is_some_and(Option::is_some))
        .then(|| MatMaps {
            grain: if grains.iter().all(|&g| g == grains[0]) { grains[0] } else { None },
            spec: quarters(&|p| p.mat.first().cloned().flatten().map(|m| (m.spec, p.size)), SPEC_NONE),
            normal: quarters(&|p| p.mat.first().cloned().flatten().map(|m| (m.normal, p.size)), NORMAL_NONE),
            // A part with only `_sss` gets neutral maps here; the subsurface colour isn't composed.
            lab: true,
            sss: None,
        });
    LoadedTexture { size, frames: vec![mip_chain(out, size)], glow: vec![None], mat: vec![mat], anim: None }
}

/// Pictures one over the other, the first at the bottom, each multiplied by its tint
/// (0xRRGGBB): what a stack with `layers` shows, and a block face of several. All are scaled to
/// the biggest; a layer's glow mask glows where it shows, and covers what glows under it.
pub fn layered_texture(parts: &[(&LoadedTexture, u32)]) -> LoadedTexture {
    let size = parts.iter().map(|p| p.0.size).max().unwrap_or(16);
    let mut out = vec![0u8; (size * size * 4) as usize];
    let glows = parts
        .iter()
        .any(|p| p.0.glow.first().is_some_and(Option::is_some));
    let mut glow = vec![0u8; if glows { (size * size) as usize } else { 0 }];
    for (p, tint) in parts {
        let Some(rgba) = p.frames.first().and_then(|f| f.first()) else { continue };
        let from = scale_nearest(rgba, p.size, size);
        let own_glow = p.glow.first().and_then(Option::as_ref);
        let t = [(tint >> 16) & 255, (tint >> 8) & 255, tint & 255];
        for (i, (o, s)) in out
            .chunks_exact_mut(4)
            .zip(from.chunks_exact(4))
            .enumerate()
        {
            let a = s[3] as u32;
            for k in 0..3 {
                let c = s[k] as u32 * t[k] / 255;
                o[k] = ((c * a + o[k] as u32 * (255 - a)) / 255) as u8;
            }
            o[3] = (a + o[3] as u32 * (255 - a) / 255) as u8;
            if glows {
                let (x, y) = (i as u32 % size, i as u32 / size);
                let g = own_glow.map_or(0, |m| m[((y * p.size / size) * p.size + x * p.size / size) as usize] as u32);
                glow[i] = ((g * a + glow[i] as u32 * (255 - a)) / 255) as u8;
            }
        }
    }
    LoadedTexture { size, frames: vec![mip_chain(out, size)], glow: vec![glows.then_some(glow)], mat: vec![None], anim: None }
}

/// Fingerprint of the files a texture is made of (image, `.anim`, glow masks): changes when any of
/// them is edited, added or removed, so a reload reads only what changed.
pub fn texture_stamp(assets: &Assets, name: &str) -> u64 {
    let name = &assets.picture(name);
    let mut h = weft_noise::fnv_step(weft_noise::FNV, assets.auto_relief(name) as u64);
    for path in [
        assets.path(name, "textures", "png"),
        assets.path(name, "textures", "anim"),
        assets.beside(name, "textures", "png", "_e"),
        assets.material_path(name, "_s"),
        assets.material_path(name, "_n"),
        assets.material_path(name, "_sss"),
    ] {
        // Pack switches can preserve file sizes and modification times.
        let meta = path.and_then(|p| {
            h = weft_noise::fnv_step(h, weft_noise::fnv(p.as_os_str().as_encoded_bytes()));
            std::fs::metadata(p).ok()
        });
        let (len, time) = meta.map_or((u64::MAX, 0), |m| {
            (
                m.len(),
                m.modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos() as u64),
            )
        });
        for v in [len, time] {
            h = weft_noise::fnv_step(h, v);
        }
    }
    h
}

/// Full size first, halved down to 1x1. Transparent texels take the color of the opaque ones
/// next to them first: filtering at cutout edges (tall grass, leaves, overlays) then blends
/// towards the right color instead of black, which drew dark seams.
pub(crate) fn mip_chain(mut rgba: Vec<u8>, size: u32) -> Vec<Vec<u8>> {
    let mut out = Vec::with_capacity(size.trailing_zeros() as usize + 1);
    let mut s = size;
    loop {
        bleed(&mut rgba, s);
        let next = (s > 1).then(|| downsample(&rgba, s));
        out.push(rgba);
        match next {
            Some(n) => (rgba, s) = (n, s / 2),
            None => return out,
        }
    }
}

/// chiacraft (`core:alpha_coverage`): a cutout texture's smaller mips with their alpha scaled so
/// as many texels pass the alpha test as at full size (Castaño, "Computing Alpha Mipmaps", 2010;
/// Minecraft's `scaleAlphaToCoverage`, Unreal's and Unity's "preserve coverage"). Plain averages
/// thin a texture out at a distance: a vine's or a flower's lone texels average under the 0.1 test
/// one level after another, so cave vines in the nave 50-100 blocks off broke into dots. Each
/// level's own coverage is measured on its unscaled average (the scale never compounds), and the
/// scale found by halving (12 steps between 0 and 16, the smallest that reaches it). Only cutouts (every texel transparent or
/// opaque at full size, both present: not glass, ice or water). Leaves only at 2, tested at 0.5 as
/// the pack cuts leaf cubes (`cutout_edge`): scaled, far crowns came out solid against vanilla's
/// (`mip_chain_dark`'s note), so the default leaves their speckle as it is.
fn coverage_mips(name: &str, mut levels: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let level = crate::config::by_name("core:alpha_coverage").map_or(1.0, crate::config::get);
    let leaves = name.contains("leaves");
    if level < 0.5 || (leaves && level < 1.5) || levels.len() < 2 {
        return levels;
    }
    let cut = if leaves { 0.5 } else { 0.1 };
    let top = &levels[0];
    let (mut clear, mut solid) = (0usize, 0usize);
    for p in top.chunks_exact(4) {
        match p[3] {
            0 => clear += 1,
            255 => solid += 1,
            _ => {}
        }
    }
    let n = top.len() / 4;
    // Cutouts only: a few soft texels allowed (a resized picture's edges), no see-through ones.
    if clear == 0 || solid == 0 || (clear + solid) * 50 < n * 49 {
        return levels;
    }
    let covered = |px: &[u8], scale: f32| {
        let c = px
            .chunks_exact(4)
            .filter(|p| p[3] as f32 * scale > cut * 255.0)
            .count();
        c as f32 / (px.len() / 4) as f32
    };
    let want = covered(top, 1.0);
    for px in levels.iter_mut().skip(1) {
        let (mut lo, mut hi) = (0.0f32, 16.0f32);
        for _ in 0..12 {
            let mid = 0.5 * (lo + hi);
            if covered(px, mid) < want {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        // The end that reaches the coverage (a small level's steps are coarse: never under it).
        let scale = hi;
        for p in px.chunks_exact_mut(4) {
            p[3] = (p[3] as f32 * scale).round().min(255.0) as u8;
        }
    }
    levels
}

/// chiacraft (`core:mc_leaves`, the Minecraft comparison, or the Minecraft look): leaves' smaller mips as
/// Minecraft's darken them. Its leaves average a texel's colour with the holes beside it as
/// black, so far and grazing leaves go darker and duller; ours keep their full colour (Trees'
/// measure in Bliss's world, shaders off: the vista's mid and shaded leaves G +8 over vanilla's,
/// lit tops the same, close up the same).
fn dark_leaf_mips(name: &str) -> bool {
    name.contains("leaves") && crate::app::api::mc_leaves()
}

/// `mip_chain` as Minecraft makes leaves' (`dark_leaf_mips`, its dark cutout): each smaller texel's
/// colour the sum of its opaque texels in linear light over all four (holes count as black); its
/// alpha the plain average as ours (scaling it to keep the full-size coverage, as Minecraft's
/// `scaleAlphaToCoverage` does at its 0.5 test, made far crowns solid and the vista's leaves
/// brighter than vanilla's: pixel error 8.1 to 16.2, PC mwi_px3).
fn mip_chain_dark(mut rgba: Vec<u8>, size: u32) -> Vec<Vec<u8>> {
    let lin = |v: u8| {
        let c = v as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let srgb = |l: f32| {
        let c = if l <= 0.003_130_8 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
        (c * 255.0).round().clamp(0.0, 255.0) as u8
    };
    let mut out = Vec::with_capacity(size.trailing_zeros() as usize + 1);
    let mut s = size;
    loop {
        let next = (s > 1).then(|| {
            let half = s / 2;
            let mut o = downsample(&rgba, s);
            for y in 0..half {
                for x in 0..half {
                    let mut sum = [0f32; 3];
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let i = (((y * 2 + dy) * s + x * 2 + dx) * 4) as usize;
                        if rgba[i + 3] != 0 {
                            for c in 0..3 {
                                sum[c] += lin(rgba[i + c]);
                            }
                        }
                    }
                    let d = ((y * half + x) * 4) as usize;
                    for c in 0..3 {
                        o[d + c] = srgb(sum[c] / 4.0);
                    }
                }
            }
            o
        });
        let mut shown = rgba;
        bleed(&mut shown, s);
        out.push(shown);
        match next {
            Some(n) => (rgba, s) = (n, s / 2),
            None => return out,
        }
    }
}

/// Gives fully transparent texels the average color of their non-transparent neighbors, a few
/// rings deep (alpha stays 0).
fn bleed(rgba: &mut [u8], size: u32) {
    let n = size as usize;
    if !rgba.chunks_exact(4).any(|p| p[3] == 0) || !rgba.chunks_exact(4).any(|p| p[3] != 0) {
        return;
    }
    let mut known: Vec<bool> = rgba.chunks_exact(4).map(|p| p[3] != 0).collect();
    for _ in 0..4 {
        let mut filled = Vec::new();
        for y in 0..n {
            for x in 0..n {
                if known[y * n + x] {
                    continue;
                }
                let (mut sum, mut k) = ([0u32; 3], 0);
                for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx < 0 || ny < 0 || nx >= n as i32 || ny >= n as i32 || !known[ny as usize * n + nx as usize] {
                        continue;
                    }
                    let i = (ny as usize * n + nx as usize) * 4;
                    for c in 0..3 {
                        sum[c] += rgba[i + c] as u32;
                    }
                    k += 1;
                }
                if k > 0 {
                    filled.push((y * n + x, sum.map(|v| (v / k) as u8)));
                }
            }
        }
        if filled.is_empty() {
            break;
        }
        for (i, c) in filled {
            rgba[i * 4..i * 4 + 3].copy_from_slice(&c);
            known[i] = true;
        }
    }
}

fn scale_nearest(src: &[u8], from: u32, to: u32) -> Vec<u8> {
    if from == to {
        return src.to_vec();
    }
    let mut out = vec![0u8; (to * to * 4) as usize];
    for y in 0..to {
        for x in 0..to {
            let sx = x * from / to;
            let sy = y * from / to;
            let s = ((sy * from + sx) * 4) as usize;
            let d = ((y * to + x) * 4) as usize;
            out[d..d + 4].copy_from_slice(&src[s..s + 4]);
        }
    }
    out
}

/// Alpha-weighted 2x2 box filter, so transparent texels do not darken cutout edges.
fn downsample(src: &[u8], size: u32) -> Vec<u8> {
    let half = size / 2;
    let mut out = vec![0u8; (half * half * 4) as usize];
    for y in 0..half {
        for x in 0..half {
            let mut rgb = [0u32; 3];
            let mut a_sum = 0u32;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let i = (((y * 2 + dy) * size + x * 2 + dx) * 4) as usize;
                let a = src[i + 3] as u32;
                for c in 0..3 {
                    rgb[c] += src[i + c] as u32 * a;
                }
                a_sum += a;
            }
            let d = ((y * half + x) * 4) as usize;
            for c in 0..3 {
                out[d + c] = if a_sum > 0 { (rgb[c] / a_sum) as u8 } else { 0 };
            }
            // Plain average: with vanilla's alpha test of 0.1 a cutout texel stays while a tenth of
            // what it covers is opaque, so leaves get denser with distance like vanilla's.
            out[d + 3] = (a_sum / 4) as u8;
        }
    }
    out
}

#[cfg(test)]
mod layer_tests {
    use super::*;

    fn one(size: u32, px: [u8; 4]) -> LoadedTexture {
        let rgba = px.repeat((size * size) as usize);
        LoadedTexture { size, frames: vec![vec![rgba]], glow: vec![None], mat: vec![None], anim: None }
    }

    #[test]
    fn layers_stack_tinted_and_scaled() {
        let base = one(16, [200, 200, 200, 255]);
        let top = one(32, [255, 255, 255, 255]);
        let clear = one(16, [9, 9, 9, 0]);
        let t = layered_texture(&[(&base, 0xFF_FFFF), (&clear, 0xFF_FFFF), (&top, 0xFF_0000)]);
        assert_eq!(t.size, 32);
        assert_eq!(&t.frames[0][0][..4], &[255, 0, 0, 255]);
        let t = layered_texture(&[(&base, 0xFF_FFFF), (&clear, 0xFF_FFFF)]);
        assert_eq!(&t.frames[0][0][..4], &[200, 200, 200, 255]);
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn rules_go_with_their_picture() {
        let root = std::env::temp_dir().join(format!("weft_ctm_rules_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |p: &str| {
            let p = root.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        };
        put("mod/textures/folder/folder.ctm");
        put("mod/textures/replaced/replaced.ctm");
        put("mod/textures/own_rules/own_rules.ctm");
        put("mod/textures/rules_only.png");
        put("mod/textures/low.png");
        put("mod/textures/both.png");
        put("mod/textures/both/both.ctm");
        put("top/m/textures/replaced.png");
        put("top/m/textures/own_rules/own_rules.ctm");
        put("top/m/textures/rules_only/rules_only.ctm");
        put("top/m/textures/low.png");
        put("low/m/textures/low/low.ctm");
        let a = Assets::new([("m".to_string(), root.join("mod"))], vec![root.join("top"), root.join("low")]);
        let found = |n: &str| {
            a.ctm_rules(&format!("m:{n}")).map(|p| {
                p.strip_prefix(&root)
                    .unwrap()
                    .components()
                    .next()
                    .unwrap()
                    .as_os_str()
                    .to_string_lossy()
                    .into_owned()
            })
        };
        assert_eq!(found("folder").as_deref(), Some("mod"), "nothing replaced");
        assert_eq!(found("replaced"), None, "a pack's plain picture has no rules");
        assert_eq!(found("own_rules").as_deref(), Some("top"), "its own rules");
        assert_eq!(found("rules_only").as_deref(), Some("top"), "a pack's folder over the mod's picture");
        assert_eq!(found("low"), None, "rules under a pack's picture aren't for it");
        assert_eq!(found("none"), None);
        assert!(std::panic::catch_unwind(|| found("both")).is_err(), "a picture and a folder of one mod");
        let _ = std::fs::remove_dir_all(&root);
    }
    use super::*;

    #[test]
    fn anim_order_and_durations() {
        let a = parse_anim("frametime = 2\ninterpolate = true\nframes = 0 2*5 1 9", [16, 48], 10);
        assert!(a.interpolate);
        // Frame 9 does not exist and is dropped.
        assert_eq!(a.frames, vec![(10, 2), (12, 5), (11, 2)]);
        let d = parse_anim("", [16, 64], 0);
        assert_eq!(d.frames.len(), 4);
        assert!(d.frames.iter().all(|f| f.1 == 1));
    }

    #[test]
    fn anim_plays_its_order() {
        let a = parse_anim("frames = 0 1 2 1", [16, 48], 0);
        let shown: Vec<u32> = (0..6).map(|t| a.frame_at(t as f32 + 0.5).0).collect();
        assert_eq!(shown, [0, 1, 2, 1, 0, 1]);
        let b = parse_anim("frametime = 2\nframes = 0 3*5", [16, 64], 0);
        assert_eq!(b.frame_at(1.5).0, 0);
        assert_eq!(b.frame_at(2.5).0, 3);
        assert_eq!(b.frame_at(6.9).0, 3);
        assert_eq!(b.frame_at(7.1).0, 0);
        let i = parse_anim("interpolate = true\nframetime = 4", [16, 32], 0);
        assert_eq!(i.frame_at(1.0), (0, 1, 0.25));
        assert_eq!(i.frame_at(6.0), (1, 0, 0.5));
        let tall = parse_anim("frame_height = 8", [16, 32], 0);
        assert_eq!((tall.frame_count, tall.frame_height), (4, 8));
    }
}

static CURRENT: std::sync::RwLock<Option<std::sync::Arc<Assets>>> = std::sync::RwLock::new(None);
static SIZES: std::sync::Mutex<Option<FxHashMap<String, Option<(u32, u32)>>>> = std::sync::Mutex::new(None);
static STATES: std::sync::Mutex<Option<FxHashMap<String, Vec<(f32, String)>>>> = std::sync::Mutex::new(None);

/// The assets the game uses now, for code that has no handle to them (inline images in text).
pub fn set_current(a: &Assets) {
    *CURRENT.write().unwrap() = Some(std::sync::Arc::new(a.clone()));
    *SIZES.lock().unwrap() = None;
    *STATES.lock().unwrap() = None;
}

/// The pictures of a picture's states and the share of it each stands for (`ui::meter`).
pub fn picture_states(name: &str) -> Vec<(f32, String)> {
    let mut map = STATES.lock().unwrap();
    let map = map.get_or_insert_with(|| {
        let assets = CURRENT.read().unwrap().clone();
        let names = assets.map_or(Vec::new(), |a| a.list("textures", "png"));
        crate::ui::meter::states_from(names.iter().map(|n| n.0.as_str())).collect()
    });
    map.get(name).cloned().unwrap_or_default()
}

/// Pixel size of a picture (`base:gui/arrow`), one frame of it if animated, read once.
pub fn texture_size(name: &str) -> Option<(u32, u32)> {
    let mut map = SIZES.lock().unwrap();
    let map = map.get_or_insert_with(Default::default);
    if let Some(s) = map.get(name) {
        return *s;
    }
    let assets = CURRENT.read().unwrap().clone();
    let size = assets.and_then(|a| {
        let (w, h) = png_size(&a.read(name, "textures", "png")?)?;
        let frame = a
            .read(name, "textures", "anim")
            .map(|b| parse_anim(&String::from_utf8_lossy(&b), [w, h], 0).frame_height)
            .filter(|&f| h > f && h % f == 0);
        Some((w, frame.unwrap_or(h)))
    });
    map.insert(name.to_string(), size);
    size
}

/// How big a PNG says it is, before anything is unpacked.
pub fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    let w = u32::from_be_bytes(b.get(16..20)?.try_into().ok()?);
    let h = u32::from_be_bytes(b.get(20..24)?.try_into().ok()?);
    (b.starts_with(b"\x89PNG") && w > 0 && h > 0).then_some((w, h))
}
