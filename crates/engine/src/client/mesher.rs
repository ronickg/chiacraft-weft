//! Turns a cube plus a one-block border into GPU records.
//!
//! Full block faces: 4 words (pos/dir/ao, texture/biome/tint, light for 4 corners).
//! Everything else (plants, boxes, liquids, whatever is translucent): 8-word quads with explicit
//! corners.

use crate::gpu_layout::{face, quad};
use glam::{Affine3A, EulerRot, Quat, Vec3};
use weft_abi::{BlockModel, RenderLayer, block_flags as bf};

use crate::content::Content;
use crate::world::placement::{CellLayout, Part};

pub const PAD: usize = 18;
pub const PAD_VOLUME: usize = PAD * PAD * PAD;
pub const ABSENT: u32 = u32::MAX;

#[inline]
pub const fn pidx(x: i32, y: i32, z: i32) -> usize {
    (((y + 1) as usize * PAD) + (z + 1) as usize) * PAD + (x + 1) as usize
}

/// Input of one meshing job, copied out of the client world so it can run on any thread.
pub struct Neighborhood {
    pub states: Box<[u32; PAD_VOLUME]>,
    /// What else is in cells, by padded index.
    pub extras: rustc_hash::FxHashMap<usize, CellLayout>,
    pub light: Box<[u32; PAD_VOLUME]>,
    /// Biome id per column of the center cube.
    pub biomes: [u16; 256],
    /// World position of the cube's first block.
    pub origin: [i32; 3],
}

#[derive(Default)]
pub struct Mesh {
    /// Per layer: opaque, cutout, translucent, then `UPPER`.
    pub faces: [Vec<[u32; 4]>; 4],
    pub quads: [Vec<[u32; 8]>; 4],
    /// The cube's blocks that give light (`emitter`): where in the cube (x, y << 4, z << 8) and
    /// their light per channel (r << 12, g << 16, b << 20, 0-15), and (chiacraft) how strongly it
    /// shines in quarters (`Content::light_strength`, << 25, 1-15), for the path tracer's traced
    /// block light (`world_render::rt`'s `RtLights`); (chiacraft) in the high 32 bits its texture
    /// plus 1 (`light_texture`), so the tracer can tint its light as its picture (Remix gap
    /// row 8: Remix's lights take their emissive texture's colour); (chiacraft) bit 29 when it is
    /// a flame (`BlockState::flame`: it flickers, `client::flames`).
    pub lights: Vec<u64>,
    /// chiacraft: per layer, the box its faces and quads take in the cube, in whole blocks from
    /// the cube's corner (lo x y z, hi x y z; past 0-16 where a model reaches out): what the
    /// occlusion culling tests instead of the whole cube (`world_render::CubeTable`). Zero for an
    /// empty layer.
    pub bounds: [Bounds; 4],
}

/// A box in whole blocks from a cube's corner: lo x y z, then hi x y z.
pub type Bounds = [i8; 6];

/// The whole cube.
pub const WHOLE_CUBE: Bounds = [0, 0, 0, 16, 16, 16];

/// The box around a layer's face records and quads (`Mesh::bounds`).
fn layer_bounds(faces: &[[u32; 4]], quads: &[[u32; 8]]) -> Bounds {
    if faces.is_empty() && quads.is_empty() {
        return [0; 6];
    }
    let (mut lo, mut hi) = ([i32::MAX; 3], [i32::MIN; 3]);
    for f in faces {
        for a in 0..3 {
            let p = ((f[0] >> (4 * a)) & face::POS_MASK) as i32;
            lo[a] = lo[a].min(p);
            hi[a] = hi[a].max(p + 1);
        }
    }
    for q in quads {
        for w in &q[..4] {
            for a in 0..3 {
                // In `quad::POS_SCALE`ths of a block from the cube's corner.
                let p = ((w >> (a as u32 * quad::POS_BITS)) & quad::POS_MASK) as i32 - quad::POS_OFFSET as i32;
                let unit = quad::POS_SCALE as i32;
                lo[a] = lo[a].min(p.div_euclid(unit));
                hi[a] = hi[a].max((p + unit - 1).div_euclid(unit));
            }
        }
    }
    let c = |v: i32| v.clamp(i8::MIN as i32, i8::MAX as i32) as i8;
    [c(lo[0]), c(lo[1]), c(lo[2]), c(hi[0]), c(hi[1]), c(hi[2])]
}

/// A cell's light (`[r, g, b]`) at `x y z` in its cube as `Mesh::lights` holds it, or None.
/// (chiacraft) Bit 24 when it is a small flame (`Content::light_small`: a torch's, a candle's), as
/// `set_body_lights` marks an entity's light, so the path tracer lights it as a flame. Bit 29 when
/// it flickers (living fire: a `FLAME`-tagged block's light).
#[allow(clippy::too_many_arguments)]
fn emitter(
    light: [u8; 3],
    strength: impl FnOnce() -> f32,
    small: impl FnOnce() -> bool,
    tex: impl FnOnce() -> u32,
    flame: bool,
    x: i32,
    y: i32,
    z: i32,
) -> Option<u64> {
    let [r, g, b] = light;
    if r == 0 && g == 0 && b == 0 {
        return None;
    }
    let l = |v: u8| u32::from(v.min(15));
    let q = (strength() * 4.0).round().clamp(1.0, 15.0) as u32;
    let w = x as u32
        | (y as u32) << 4
        | (z as u32) << 8
        | l(r) << 12
        | l(g) << 16
        | l(b) << 20
        | u32::from(small()) << 24
        | q << 25
        | u32::from(flame) << 29;
    Some(u64::from(w) | u64::from(tex().saturating_add(1)) << 32)
}

/// (chiacraft) The texture a light-giving block shines in for the path tracer (`Mesh::lights`' high
/// word): a box model's first flat box (drawn without side shading: its glowing part, a campfire's
/// flames), else its largest box's (as distant faces once were). By the largest box a lit
/// campfire shone in its logs' brown and gave no light at all from its surface under
/// `base:look_pt_glow_remix` (d70, the nave's braziers: wall r/g 0.94 against 0.91 unlit). Only faces
/// it draws (not `UV_NO_FACE`, as `box_face` skips): a flame plane's unused faces hold the block's
/// empty texture name, and the campfire shone in that, the missing texture's magenta (d75).
fn light_texture(c: &Content, looks: &super::looks::Looks, state: u32) -> u32 {
    let info = &c.states[state as usize];
    let drawn = looks.drawn(state, info);
    if matches!(drawn.model, BlockModel::Boxes)
        && let Some(t) = drawn
            .boxes
            .iter()
            .filter(|b| b.flat)
            .flat_map(|b| {
                (0..6)
                    .filter(|&d| b.uv[d][0] > weft_abi::UV_NO_FACE[0])
                    .map(|d| b.textures[d])
            })
            .find(|&t| t & face::TEX_MASK != 0)
    {
        let t = t & face::TEX_MASK;
        return c.layers(t).first().map_or(t, |l| l.tex);
    }
    // Else its largest box's (a box model's block textures may be unset), its picture for a plant,
    // its first face's otherwise: the face's bottom layer (a tinted or layered texture is only a name).
    let volume = |b: &crate::content::ModelBox| (0..3).map(|a| (b.max[a] - b.min[a]).abs()).product::<f32>();
    let tex = match drawn.model {
        BlockModel::Boxes => drawn
            .boxes
            .iter()
            .max_by(|a, b| volume(a).total_cmp(&volume(b)))
            .map_or(drawn.textures[0], |b| b.textures[0]),
        _ => drawn.textures[0],
    } & face::TEX_MASK;
    c.layers(tex).first().map_or(tex, |l| l.tex)
}

/// The layer a face's pictures over its first go in (`Content::layers`): drawn after the opaque
/// and cutout ones on the same corners, blended over them. A translucent block's stay in order
/// in its own.
pub const UPPER: usize = 3;

impl Neighborhood {
    /// The state a cell counts as to a liquid: the liquid in it, if any.
    fn liquid_view(&self, c: &Content, i: usize) -> u32 {
        if !self.extras.is_empty()
            && let Some(parts) = self.extras.get(&i)
            && let Some(&l) = parts
                .extras
                .iter()
                .find(|&&s| c.states[s as usize].liquid.is_some())
        {
            return l;
        }
        self.states[i]
    }
}

impl Mesh {
    pub fn is_empty(&self) -> bool {
        self.faces.iter().all(Vec::is_empty) && self.quads.iter().all(Vec::is_empty)
    }
}

use crate::gpu_layout::CORNERS;

pub const NORMALS: [[i32; 3]; 6] = [[-1, 0, 0], [1, 0, 0], [0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1]];

#[inline]
fn light16(l: u32) -> u32 {
    crate::gpu_layout::corner_light([l & 0xFF, (l >> 8) & 0xFF, (l >> 16) & 0xFF, l >> 24])
}

/// chiacraft: leaves as Minecraft's fancy leaves (`core:mc_leaves` or the Minecraft look,
/// `app::api::mc_leaves`).
fn mc_leaves() -> bool {
    crate::app::api::mc_leaves()
}

/// Whether a state is drawn with holes and hides its own kind's faces (leaves).
fn culls_same(info: &crate::content::StateInfo) -> bool {
    info.layer == RenderLayer::Cutout && info.flags & bf::CULL_SAME != 0
}

/// chiacraft: fast leaves (`core:fast_leaves`, base's Phone preset): a leaf cube's faces go to the
/// opaque layer (no `discard`; the pack fills the holes), and the faces between leaves stay culled.
fn fast_leaves() -> bool {
    crate::app::api::fast_leaves()
}

pub fn build(c: &Content, n: &Neighborhood, ctm: &super::ctm::Ctm) -> Mesh {
    let mut mesh = Mesh::default();
    let fast_leaves = fast_leaves();
    let mc_leaves = mc_leaves() && !fast_leaves;
    let states = &n.states;
    let looks = super::looks::current();
    // Rows along x of the padded volume (bit x + 1): blocks, and opaque ones. A block with an
    // opaque block on every side shows nothing, and underground that is nearly all of them.
    let mut filled = [0u32; PAD * PAD];
    let mut solid = [0u32; PAD * PAD];
    // What shades corners (AO): the solid blocks, and with `core:mc_leaves` (chiacraft) leaves too.
    let mut shades = [0u32; PAD * PAD];
    for (row, ((f, o), sh)) in filled
        .iter_mut()
        .zip(solid.iter_mut())
        .zip(shades.iter_mut())
        .enumerate()
    {
        for (x, &s) in states[row * PAD..(row + 1) * PAD].iter().enumerate() {
            if s != 0 {
                *f |= 1 << x;
                if (n.extras.is_empty() || !n.extras.contains_key(&(row * PAD + x)))
                    && n.light[row * PAD + x] != ABSENT
                    && ctm.hides(c.tight[s as usize].flags, s)
                {
                    *o |= 1 << x;
                    *sh |= 1 << x;
                } else if mc_leaves && culls_same(&c.states[s as usize]) {
                    *sh |= 1 << x;
                }
            }
        }
    }
    for &i in n.extras.keys() {
        filled[i / PAD] |= 1 << (i % PAD);
    }
    let mut outside = rustc_hash::FxHashSet::default();
    let row = |y: i32, z: i32| ((y + 1) as usize) * PAD + (z + 1) as usize;
    // Padded index to whether it shades corners (`shades`).
    let opaque = |i: usize| shades[i / PAD] >> (i % PAD) & 1 != 0;
    // Leaves that shade corners (`core:mc_leaves`): Minecraft never counts them view-blocking, so
    // a corner between two of them is still read (vanilla's `BlockModelLighter`).
    let leafy = |i: usize| opaque(i) && solid[i / PAD] >> (i % PAD) & 1 == 0;

    for y in 0..16i32 {
        for z in 0..16i32 {
            let o = solid[row(y, z)];
            let enclosed = (o << 1) & (o >> 1) & solid[row(y - 1, z)] & solid[row(y + 1, z)] & solid[row(y, z - 1)] & solid[row(y, z + 1)];
            let mut todo = filled[row(y, z)] & !enclosed & 0x1FFFE;
            while todo != 0 {
                let x = todo.trailing_zeros() as i32 - 1;
                todo &= todo - 1;
                let i = pidx(x, y, z);
                if let Some(layout) = n.extras.get(&i) {
                    for part in layout.residents(states[i]) {
                        draw_block(c, n, ctm, &looks, &opaque, &leafy, &mut mesh, x, y, z, part);
                    }
                    // The cell's light as the lightmap takes it (`CellLayout::light`, all its
                    // parts): a resident's own state gave none for a torch (w55).
                    mesh.lights.extend(emitter(
                        layout.light(c, states[i]).light,
                        || c.light_strength(states[i]),
                        || c.light_small(states[i]),
                        || light_texture(c, &looks, states[i]),
                        layout
                            .residents(states[i])
                            .any(|p| c.states[p.state as usize].flame),
                        x,
                        y,
                        z,
                    ));
                    for &part in &layout.covers {
                        let (owner, resident) = part.owner(glam::IVec3::new(x, y, z));
                        if (owner.cmplt(glam::IVec3::ZERO).any() || owner.cmpge(glam::IVec3::splat(16)).any())
                            && outside.insert((owner, resident))
                        {
                            draw_block(c, n, ctm, &looks, &opaque, &leafy, &mut mesh, x, y, z, part);
                        }
                    }
                } else {
                    draw_block(c, n, ctm, &looks, &opaque, &leafy, &mut mesh, x, y, z, Part::aligned(states[i]));
                    mesh.lights.extend(emitter(
                        c.tight[states[i] as usize].light,
                        || c.light_strength(states[i]),
                        || c.light_small(states[i]),
                        || light_texture(c, &looks, states[i]),
                        c.states[states[i] as usize].flame,
                        x,
                        y,
                        z,
                    ));
                }
            }
        }
    }
    // Grouped by direction so the renderer can skip faces turned away from the camera.
    for faces in &mut mesh.faces {
        faces.sort_by_key(|f| DIR_RANK[crate::gpu_layout::face_dir(f)]);
    }
    mesh.bounds = std::array::from_fn(|l| layer_bounds(&mesh.faces[l], &mesh.quads[l]));
    mesh
}

/// One block of a cell: all there is in a mesh for it.
#[allow(clippy::too_many_arguments)]
fn draw_block(
    c: &Content,
    n: &Neighborhood,
    ctm: &super::ctm::Ctm,
    looks: &super::looks::Looks,
    opaque: &impl Fn(usize) -> bool,
    leafy: &impl Fn(usize) -> bool,
    mesh: &mut Mesh,
    x: i32,
    y: i32,
    z: i32,
    part: Part,
) {
    let s = part.state;
    let shift = part.shift().as_vec3();
    let i = pidx(x, y, z);
    let info = &c.states[s as usize];
    // Only split at boundaries with another chunk holding this block. The outermost
    // chunk also draws decorative geometry beyond the hitbox.
    let mut clip = 0u8;
    if part.offset != glam::IVec3::ZERO || !info.cells.is_empty() {
        let cell = glam::IVec3::new(x, y, z);
        let base = cell.as_dvec3();
        let mut lo = part.owner(cell).0.as_dvec3();
        let mut hi = lo + glam::DVec3::ONE;
        for b in part.bounds(c) {
            lo = lo.min(base + b.min);
            hi = hi.max(base + b.max);
        }
        for a in 0..3 {
            if lo[a] < 0.0 {
                clip |= 1 << (2 * a);
            }
            if hi[a] > 16.0 {
                clip |= 2 << (2 * a);
            }
        }
    }
    let biome = n.biomes[(z * 16 + x) as usize] as u32;
    if info.liquid.is_some() {
        liquid(c, n, ctm, mesh, x, y, z, s, biome);
        return;
    }
    // A resource pack may draw it differently (its shape and light stay the mod's).
    let drawn = looks.drawn(s, info);
    let tile = ctm.model(c, n, x, y, z, s);
    let boxes = tile.unwrap_or(drawn.boxes);
    // Wire is drawn separately so its power changes without remeshing.
    if tile.is_none() && matches!(drawn.model, BlockModel::None | BlockModel::Wire) {
        return;
    }
    if part.offset == glam::IVec3::ZERO
        && let Some(cube) = crate::content::ModelBox::full_cube(boxes)
    {
        let textures = cube.textures;
        for dir in 0..6 {
            let [dx, dy, dz] = NORMALS[dir];
            let ni = pidx(x + dx, y + dy, z + dz);
            if !n.extras.contains_key(&ni) && face_hidden(c, ctm, s, n.states[ni]) {
                continue;
            }
            let (ao, light) = corner_data(c, n, ctm, opaque, leafy, x, y, z, dir);
            for (k, l) in face_layers(c, info, textures[dir] & face::TEX_MASK, dir)
                .iter()
                .enumerate()
            {
                // Each layer connects by its own picture's rules.
                let tex = ctm.resolve(c, n, x, y, z, dir, cube.turn[dir], l.tex, [0; 3]);
                // All that is translucent is kept far to near as one list of quads.
                if info.layer == RenderLayer::Translucent {
                    let corners = CORNERS[dir].map(|k| [(x + k[0]) as f32, (y + k[1]) as f32, (z + k[2]) as f32]);
                    let light: [u32; 4] = std::array::from_fn(|k| darker_by_ao(light[k], (ao >> (k * 2)) & 3));
                    let rotated = |i: usize| (i + cube.turn[dir] as usize) % 4;
                    let corners = std::array::from_fn(|i| corners[rotated(i)]);
                    let light = std::array::from_fn(|i| light[rotated(i)]);
                    mesh.quads[RenderLayer::Translucent as usize].push(quad(corners, WHOLE, tex, biome, l.tint, light));
                } else {
                    let mut rec =
                        crate::gpu_layout::face_record([x, y, z], dir as u32, ao, l.tint as u32, cube.turn[dir] as u32, tex, biome, light);
                    // chiacraft: its back face hidden by the same block behind it (leaves in a
                    // crown): its holes would show past the crown, the sky from under a canopy.
                    // With `core:mc_leaves` the faces between leaves are drawn as Minecraft's fancy
                    // leaves only near the eye (`MC_LEAVES_NEAR` in the shaders, Ronald 12-04: "near
                    // only", the cheaper one); past it this face fills its holes as before. Near, the
                    // fill is left off: the holes show those faces, lit, and the fill's dark average
                    // covered them (the plain look's shaded leaves luma 16 against vanilla's 23).
                    if k == 0 && culls_same(info) {
                        let [bx, by, bz] = NORMALS[dir ^ 1];
                        if c.states[n.states[pidx(x + bx, y + by, z + bz)] as usize].block == info.block {
                            rec[0] |= crate::gpu_layout::face::BACKED;
                        }
                    }
                    // A face into leaves (`core:mc_leaves` only: `leafy` holds leaves only then).
                    if leafy(ni) {
                        rec[0] |= crate::gpu_layout::face::INNER;
                        // chiacraft: into the same leaf block, a face only `core:mc_leaves` draws:
                        // the shaders leave it out past `MC_LEAVES_NEAR`.
                        if culls_same(info) && c.states[n.states[ni] as usize].block == info.block {
                            rec[0] |= crate::gpu_layout::face::SAME_LEAF;
                        }
                    }
                    // chiacraft: fast leaves, the cube drawn opaque (`fast_leaves`).
                    let layer = if culls_same(info) && fast_leaves() { RenderLayer::Opaque } else { info.layer };
                    mesh.faces[if k == 0 { layer as usize } else { UPPER }].push(rec);
                }
            }
        }
    } else {
        let l = light16(n.light[i]);
        // A file's model on a block with no holes may have them, which a texture
        // of a block with none wouldn't get to show otherwise.
        let layer = if info.layer == RenderLayer::Opaque { RenderLayer::Cutout } else { info.layer };
        // No light is kept inside an opaque block, whatever a pack drew there,
        // nor in others like it next to it: the brightest around goes for all.
        let dark_inside = info.flags & bf::OPAQUE != 0;
        let l = if dark_inside { light16(brightest_around(n, x, y, z)) } else { l };
        let random_transform = if part.offset == glam::IVec3::ZERO {
            random_transform_at(&info.random_transform, n.origin[0] + x, n.origin[2] + z)
        } else {
            None
        };
        // chiacraft: a plant standing on its own kind (a double plant's upper half, a cane's
        // second block) sways whole with the top of the one below (`quad::STACKED`).
        let on_own_kind = part.offset == glam::IVec3::ZERO && c.states[n.states[pidx(x, y - 1, z)] as usize].block == info.block;
        for bx in boxes {
            let center = std::array::from_fn(|a| (bx.min[a] + bx.max[a]) * 0.5);
            let center = if bx.tilt.degrees == 0.0 { center } else { tilted(center, &bx.tilt) };
            let at = [x as f32 + shift.x, y as f32 + shift.y, z as f32 + shift.z];
            let sample: [i32; 3] = std::array::from_fn(|a| ((at[a] + center[a]).floor() as i32).clamp(-1, 16));
            let l = if dark_inside { l } else { light16(n.light[pidx(sample[0], sample[1], sample[2])]) };
            for dir in 0..6 {
                let [dx, dy, dz] = NORMALS[dir];
                let axis = dir / 2;
                // Against one neighbor only if it stays in the cell along the other axes: a
                // big block's box runs past several.
                let within = (0..3).all(|a| a == axis || (bx.min[a] >= 0.0 && bx.max[a] <= 1.0));
                let at_edge = part.offset == glam::IVec3::ZERO
                    && bx.tilt.degrees == 0.0
                    && within
                    && if dir % 2 == 0 { bx.min[axis] == 0.0 } else { bx.max[axis] == 1.0 };
                let ni = pidx(x + dx, y + dy, z + dz);
                let ns = n.states[ni];
                if ns != 0 && at_edge && random_transform.is_none() && !n.extras.contains_key(&ni) {
                    let neighbor = &c.states[ns as usize];
                    let same = info.flags & bf::CULL_SAME != 0 && neighbor.block == info.block;
                    if ctm.hides(neighbor.flags, ns)
                        || ((same || neighbor.layer != RenderLayer::Translucent)
                            && !ctm.is_open(ns)
                            && neighbor.random_transform == crate::content::RandomTransform::NONE
                            && ctm.model_source(ns).is_none()
                            && face_covered(bx, dir, looks.drawn(ns, neighbor).boxes, |tex| {
                                let tex = tex & face::TEX_MASK;
                                same || (!ctm.uses_texture(tex) && looks.opaque_box_texture(tex))
                            }))
                    {
                        continue;
                    }
                }
                let fl = if at_edge && !dark_inside { light16(n.light[ni]) } else { l };
                let Some((corners, uv)) = box_face(bx, dir) else { continue };
                let corners = corners.map(|p| random_transform.map_or(p, |m| m.transform_point3(p.into()).to_array()));
                let corners = corners.map(|p| [p[0] + at[0], p[1] + at[1], p[2] + at[2]]);
                for (k, l) in face_layers(c, info, bx.textures[dir] & face::TEX_MASK, dir)
                    .iter()
                    .enumerate()
                {
                    let tex = ctm.resolve(c, n, x, y, z, dir, bx.turn[dir], l.tex, [sample[0] - x, sample[1] - y, sample[2] - z]);
                    let tint = l.tint | if bx.flat { FLAT | stacked(on_own_kind, bx) } else { 0 };
                    let to = if k == 0 || layer == RenderLayer::Translucent { layer as usize } else { UPPER };
                    if clip != 0 {
                        clipped_face(corners, uv, clip, &mut |corners, uv, tilted| {
                            let tint = tint | if tilted { quad::CLIP as u8 } else { 0 };
                            let mut record = quad(corners, uv, tex, biome, tint, [fl; 4]);
                            if tilted {
                                record[7] = u32::from(clip);
                            }
                            mesh.quads[to].push(record);
                        });
                    } else {
                        mesh.quads[to].push(quad(corners, uv, tex, biome, tint, [fl; 4]));
                    }
                }
            }
        }
    }
}

fn random_transform_at(f: &crate::content::RandomTransform, x: i32, z: i32) -> Option<glam::Affine3A> {
    if *f == crate::content::RandomTransform::NONE {
        return None;
    }
    let h = [weft_noise::hash(1, x as i64, 0, z as i64), weft_noise::hash(1, x as i64, 1, z as i64)];
    let r = |i: usize| f32::from((h[i / 4] >> (16 * (i % 4))) as u16) / f32::from(u16::MAX);
    let range = |[min, max]: [f32; 2], i| min + (max - min) * r(i);
    let (yaw, pitch, roll) = (range(f.yaw, 0), range(f.pitch, 6), range(f.roll, 7));
    let (mid, turn) = (Vec3::new(0.5, 0.0, 0.5), Quat::from_euler(EulerRot::YXZ, yaw.to_radians(), pitch.to_radians(), roll.to_radians()));
    let lean = Vec3::new(r(2) * 2.0 - 1.0, 0.0, r(3) * 2.0 - 1.0) * f.offset;
    let width = range(f.width_scale, 4);
    let size = Vec3::new(width, range(f.height_scale, 1), width) * range(f.scale, 5);
    let to = Affine3A::from_scale_rotation_translation(size, turn, mid + lean - turn * (size * mid));
    Some(to)
}

/// Each cube owns only the portion of a spanning model inside it. Crop along the
/// face's texture axes; tilted faces use the same bounds again at the fragment.
fn clipped_face(corners: [[f32; 3]; 4], uv: [f32; 4], clip: u8, draw: &mut impl FnMut([[f32; 3]; 4], [f32; 4], bool)) {
    let [p, b, _, d] = corners.map(Vec3::from_array);
    let (u, v) = (b - p, d - p);
    let normal = u.cross(v).normalize_or_zero();
    let bounds = corners.map(Vec3::from_array);
    let lo = bounds.into_iter().fold(Vec3::MAX, Vec3::min);
    let hi = bounds.into_iter().fold(Vec3::MIN, Vec3::max);
    let packed_min = -(quad::POS_OFFSET as f32) / quad::POS_SCALE as f32;
    let packed_max = (quad::POS_MASK - quad::POS_OFFSET) as f32 / quad::POS_SCALE as f32;
    let mut min = lo.max(Vec3::splat(packed_min));
    let mut max = hi.min(Vec3::splat(packed_max));
    for axis in 0..3 {
        if clip & (1 << (2 * axis)) != 0 {
            if hi[axis] < 0.0 || (hi[axis] == 0.0 && normal[axis] > 0.0) {
                return;
            }
            min[axis] = min[axis].max(0.0);
        }
        if clip & (2 << (2 * axis)) != 0 {
            if lo[axis] > 16.0 || (lo[axis] == 16.0 && normal[axis] < 0.0) {
                return;
            }
            max[axis] = max[axis].min(16.0);
        }
    }
    if min.cmpgt(max).any() {
        return;
    }
    let middle = (min + max) * 0.5;
    let extent = (max - min) * 0.5;
    let crop = |edge: Vec3| {
        let axis = edge / edge.length_squared();
        let start = (middle - p).dot(axis);
        let half = extent.dot(axis.abs());
        ((start - half).max(0.0), (start + half).min(1.0))
    };
    let ((u0, u1), (v0, v1)) = (crop(u), crop(v));
    if !(u0 < u1 && v0 < v1) {
        return;
    }
    let pos = |x: f32, y: f32| (p + u * x + v * y).to_array();
    let us = |x| uv[0] + (uv[2] - uv[0]) * x;
    let vs = |y| uv[3] + (uv[1] - uv[3]) * y;
    let tilted = [u, v]
        .iter()
        .any(|edge| edge.normalize_or_zero().abs().max_element() < 0.999999);
    let tile = |u0, u1, v0, v1| ([pos(u0, v0), pos(u1, v0), pos(u1, v1), pos(u0, v1)], [us(u0), vs(v1), us(u1), vs(v0)]);
    let (face, rect) = tile(u0, u1, v0, v1);
    let wide = u.length_squared() * (u1 - u0).powi(2);
    let tall = v.length_squared() * (v1 - v0).powi(2);
    if tilted
        && wide.max(tall) > (1.0f32 / 16.0).powi(2)
        && face
            .iter()
            .flatten()
            .any(|&v| v < packed_min - 0.03125 || v > packed_max + 0.03125)
    {
        // A tilted face can have a corner past the packed vertex range even after
        // projection. Split the longer edge until each visible piece fits.
        if wide > tall {
            for (a, b) in [(u0, (u0 + u1) * 0.5), ((u0 + u1) * 0.5, u1)] {
                let (face, rect) = tile(a, b, v0, v1);
                clipped_face(face, rect, clip, draw);
            }
        } else {
            for (a, b) in [(v0, (v0 + v1) * 0.5), ((v0 + v1) * 0.5, v1)] {
                let (face, rect) = tile(u0, u1, a, b);
                clipped_face(face, rect, clip, draw);
            }
        }
    } else {
        draw(face, rect, tilted);
    }
}

/// Order of face directions in a mesh: all positive, then all negative, so the directions seen
/// from one octant are mostly one contiguous range.
pub const DIR_RANK: [u8; 6] = [3, 0, 4, 1, 5, 2];

/// A face of a model's box as it is drawn, in the world and as an item alike: its corners in the
/// block, turned and tilted, and the part of its picture (16 across). `None`: it has no such face.
/// Whether a cube's face toward `neighbor` doesn't show: it is opaque (a pack's rule doesn't open
/// it), or the same block, which culls its own (glass).
pub fn face_hidden(c: &Content, ctm: &super::ctm::Ctm, state: u32, neighbor: u32) -> bool {
    let (info, n) = (&c.states[state as usize], &c.states[neighbor as usize]);
    ctm.hides(n.flags, neighbor)
        || n.block == info.block
            && info.layer != RenderLayer::Opaque
            && info.flags & bf::CULL_SAME != 0
            // chiacraft, `core:mc_leaves`: the faces between leaves drawn, as Minecraft's fancy leaves.
            && !(mc_leaves() && !fast_leaves() && culls_same(info))
}

fn face_covered(bx: &crate::content::ModelBox, dir: usize, other: &[crate::content::ModelBox], opaque: impl Fn(u32) -> bool) -> bool {
    let axis = dir / 2;
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let face = dir ^ 1;
    let touching = || {
        other.iter().filter(|b| {
            b.tilt.degrees == 0.0
                && b.uv[face][0] > weft_abi::UV_NO_FACE[0]
                && opaque(b.textures[face])
                && if face % 2 == 0 { b.min[axis] == 0.0 } else { b.max[axis] == 1.0 }
        })
    };
    let mut x = bx.min[u];
    while x < bx.max[u] {
        let next = touching()
            .flat_map(|b| [b.min[u], b.max[u]])
            .filter(|&edge| edge > x)
            .fold(bx.max[u], f32::min);
        let mut y = bx.min[v];
        while y < bx.max[v] {
            let top = touching()
                .filter(|b| b.min[u] <= x && b.max[u] >= next && b.min[v] <= y)
                .map(|b| b.max[v])
                .fold(y, f32::max);
            if top <= y {
                return false;
            }
            y = top;
        }
        x = next;
    }
    true
}

pub fn box_face(bx: &crate::content::ModelBox, dir: usize) -> Option<([[f32; 3]; 4], [f32; 4])> {
    if bx.uv[dir][0] <= weft_abi::UV_NO_FACE[0] {
        return None;
    }
    let corners = CORNERS[dir].map(|k| std::array::from_fn(|a| if k[a] == 1 { bx.max[a] } else { bx.min[a] }));
    let uv = match bx.uv[dir] {
        r if r[0] >= 0.0 => r,
        _ => weft_abi::box_face_uv(dir, bx.min.map(|v| v * 16.0), bx.max.map(|v| v * 16.0)),
    };
    let corners: [[f32; 3]; 4] = std::array::from_fn(|i| corners[(i + bx.turn[dir] as usize) % 4]);
    Some((if bx.tilt.degrees != 0.0 { corners.map(|p| tilted(p, &bx.tilt)) } else { corners }, uv))
}

/// Which way a face `box_face` gave looks, and how bright that makes it: as the world shader has
/// it for such faces.
pub fn face_look(corners: &[[f32; 3]; 4]) -> (glam::Vec3, f32) {
    let [p0, p1, p2, _] = corners.map(glam::Vec3::from_array);
    let n = (p1 - p0).cross(p2 - p1).normalize_or_zero();
    (n, n.x * n.x * 0.6 + n.z * n.z * 0.8 + n.y * n.y * if n.y > 0.0 { 1.0 } else { 0.5 })
}

/// A corner of a box tilted about its axis.
fn tilted(p: [f32; 3], t: &weft_abi::BoxTilt) -> [f32; 3] {
    let o = glam::Vec3::from_array(t.origin);
    let turn = glam::Quat::from_axis_angle(glam::Vec3::from_array(t.axis).normalize(), t.degrees.to_radians());
    (o + turn * (glam::Vec3::from_array(p) - o)).to_array()
}

#[allow(clippy::too_many_arguments)]
fn corner_data(
    c: &Content,
    n: &Neighborhood,
    ctm: &super::ctm::Ctm,
    opaque: &impl Fn(usize) -> bool,
    leafy: &impl Fn(usize) -> bool,
    x: i32,
    y: i32,
    z: i32,
    dir: usize,
) -> (u32, [u32; 4]) {
    let nrm = NORMALS[dir];
    let axis = dir / 2;
    let (ta, tb) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let base = [x + nrm[0], y + nrm[1], z + nrm[2]];
    let mut ao_bits = 0u32;
    let mut lights = [0u32; 4];
    for (k, corner) in CORNERS[dir].iter().enumerate() {
        let sa = corner[ta] * 2 - 1;
        let sb = corner[tb] * 2 - 1;
        let mut p1 = base;
        p1[ta] += sa;
        let mut p2 = base;
        p2[tb] += sb;
        let mut p3 = base;
        p3[ta] += sa;
        p3[tb] += sb;
        let i0 = pidx(base[0], base[1], base[2]);
        let i1 = pidx(p1[0], p1[1], p1[2]);
        let i2 = pidx(p2[0], p2[1], p2[2]);
        let i3 = pidx(p3[0], p3[1], p3[2]);
        let (s1, s2, s3) = (opaque(i1), opaque(i2), opaque(i3));
        // Two solid sides hide the corner; with a leaf among them it still counts (`leafy`).
        let ao = if s1 && s2 && !leafy(i1) && !leafy(i2) { 0 } else { 3 - (s1 as u32 + s2 as u32 + s3 as u32) };
        ao_bits |= ao << (k * 2);

        // Only what light could come from into the cell before the face: a slab's closed side
        // keeps its neighbor's light off the face as it keeps the light itself.
        let t = |i: usize| &c.tight[n.states[i] as usize];
        let along = |axis: usize, s: i32| axis * 2 + (s > 0) as usize;
        let (to_a, to_b) = (along(ta, -sa), along(tb, -sb));
        let r1 = t(i1).lets_into(t(i0), to_a);
        let r2 = t(i2).lets_into(t(i0), to_b);
        let r3 = (t(i3).lets_into(t(i1), to_b) && r1) || (t(i3).lets_into(t(i2), to_a) && r2);
        let mut sum = [0u32; 4];
        let mut count = 0;
        // Light comes from every cell but solid ones; leaves under `core:mc_leaves` shade the
        // corner (AO above) and still give their own light, as vanilla's do.
        let (h1, h2, h3) = (s1 && !leafy(i1), s2 && !leafy(i2), s3 && !leafy(i3));
        for (idx, solid) in [(i0, false), (i1, h1 || !r1), (i2, h2 || !r2), (i3, h3 || (h1 && h2) || !r3)] {
            // A block with holes is still opaque to light, there is none in it to go by.
            if solid || n.light[idx] == ABSENT || ctm.is_open(n.states[idx]) {
                continue;
            }
            let l = n.light[idx];
            for (ch, s) in sum.iter_mut().enumerate() {
                *s += (l >> (ch * 8)) & 0xFF;
            }
            count += 1;
        }
        lights[k] = crate::gpu_layout::corner_light(sum.map(|v| (v + count / 2) / count.max(1)));
    }
    (ao_bits, lights)
}

const FLAT: u8 = quad::FLAT as u8;

/// chiacraft: `quad::STACKED` on a plant's box that stands on more of the same plant: one in a
/// cell above its own kind (`on_own_kind`), or a tall plant's box in its upper cell. The shader
/// pack moves those whole by the sway of the top below, so the halves meet at the seam.
fn stacked(on_own_kind: bool, bx: &crate::content::ModelBox) -> u8 {
    if on_own_kind || bx.min[1] >= 1.0 { quad::STACKED as u8 } else { 0 }
}

/// Per channel, the most light in the cells around a block, corners too: the ones beside it may
/// all be as dark inside as it is.
fn brightest_around(n: &Neighborhood, x: i32, y: i32, z: i32) -> u32 {
    let mut most = [0u32; 4];
    for dy in -1..=1 {
        for dz in -1..=1 {
            for dx in -1..=1 {
                let l = n.light[pidx(x + dx, y + dy, z + dz)];
                if l == ABSENT {
                    continue;
                }
                for (ch, m) in most.iter_mut().enumerate() {
                    *m = (*m).max((l >> (ch * 8)) & 0xFF);
                }
            }
        }
    }
    most[0] | most[1] << 8 | most[2] << 16 | most[3] << 24
}

/// A corner's light with its ambient occlusion in it, a quad having no place for it: about what
/// the world shader's factors do to a bright corner, in light levels.
fn darker_by_ao(light: u32, ao: u32) -> u32 {
    let down = [4u32, 2, 1, 0][ao as usize];
    (0..4).fold(0, |w, ch| w | ((light >> (ch * 4)) & face::LIGHT_MASK).saturating_sub(down) << (ch * 4))
}

/// A whole picture on a quad.
const WHOLE: [f32; 4] = [0.0, 0.0, 16.0, 16.0];

/// What a face showing `tex` (toward `dir`) draws, bottom first. A texture not of the content's
/// (a resource pack's, a connected tile's model) is one picture, tinted as the block's faces
/// that way are.
pub fn face_layers<'a>(c: &'a Content, info: &crate::content::StateInfo, tex: u32, dir: usize) -> Layers<'a> {
    match c.layers(tex) {
        [] => Layers::One(crate::content::FaceLayer { tex, tint: if info.tint_faces & 1 << dir != 0 { info.tint } else { 0 } }),
        all => Layers::Many(all),
    }
}

/// `face_layers`: borrowed, or the one made up for a texture outside the content's.
pub enum Layers<'a> {
    One(crate::content::FaceLayer),
    Many(&'a [crate::content::FaceLayer]),
}

impl std::ops::Deref for Layers<'_> {
    type Target = [crate::content::FaceLayer];
    fn deref(&self) -> &[crate::content::FaceLayer] {
        match self {
            Layers::One(l) => std::slice::from_ref(l),
            Layers::Many(all) => all,
        }
    }
}

fn quad(corners: [[f32; 3]; 4], uv: [f32; 4], texture: u32, biome: u32, tint: u8, light: [u32; 4]) -> [u32; 8] {
    use crate::gpu_layout::{quad_pos, quad_uv};
    let (uv, on) = quad_uv(uv, tint as u32);
    [
        quad_pos(corners[0]) | on[0],
        quad_pos(corners[1]) | on[1],
        quad_pos(corners[2]) | on[2],
        quad_pos(corners[3]) | on[3],
        texture & face::TEX_MASK | biome << face::BIOME_SHIFT,
        uv,
        light[0] | light[1] << face::CORNER_SHIFT,
        light[2] | light[3] << face::CORNER_SHIFT,
    ]
}

#[allow(clippy::too_many_arguments)]
fn liquid(c: &Content, n: &Neighborhood, ctm: &super::ctm::Ctm, mesh: &mut Mesh, x: i32, y: i32, z: i32, s: u32, biome: u32) {
    let i = pidx(x, y, z);
    let info = &c.states[s as usize];
    let block = info.block;
    let same = |xx: i32, yy: i32, zz: i32| c.states[n.liquid_view(c, pidx(xx, yy, zz)) as usize].block == block;
    let height = |xx: i32, zz: i32| -> Option<f32> {
        if !same(xx, y, zz) {
            return None;
        }
        if same(xx, y + 1, zz) {
            return Some(1.0);
        }
        let lvl = c.states[n.liquid_view(c, pidx(xx, y, zz)) as usize]
            .level
            .min(7) as f32;
        Some((8.0 - lvl) / 9.0)
    };
    let corner_h = |cx: i32, cz: i32| -> f32 {
        // Corner (cx, cz) in {0,1}: average over the up to four columns sharing it.
        let mut sum = 0.0;
        let mut cnt = 0.0;
        for (ox, oz) in [(cx - 1, cz - 1), (cx, cz - 1), (cx - 1, cz), (cx, cz)] {
            if let Some(h) = height(x + ox, z + oz) {
                if h >= 1.0 {
                    return 1.0;
                }
                sum += h;
                cnt += 1.0;
            }
        }
        sum / cnt
    };
    let h = [corner_h(0, 0), corner_h(1, 0), corner_h(1, 1), corner_h(0, 1)];
    let hat = |cx: i32, cz: i32| match (cx, cz) {
        (0, 0) => h[0],
        (1, 0) => h[1],
        (1, 1) => h[2],
        _ => h[3],
    };
    let l = light16(n.light[i]);
    let t = info.textures[3];
    let ts = info.textures[0];
    let (fx, fy, fz) = (x as f32, y as f32, z as f32);
    let layer = info.layer as usize;
    let tint = info.tint | crate::gpu_layout::quad::LIQUID as u8;
    // In a block (waterlogged): its sides it covers whole stand where the liquid's would, which
    // would fight them.
    let parts = std::iter::once(n.states[i]).chain(
        n.extras
            .get(&i)
            .into_iter()
            .flat_map(|l| l.extras.iter().copied()),
    );
    let walls = parts
        .filter(|&p| c.states[p as usize].liquid.is_none())
        .fold(0u8, |m, p| m | c.liquid_walls[p as usize]);
    if !same(x, y + 1, z) && walls & 1 << 3 == 0 {
        let corners = [
            [fx, fy + hat(0, 1), fz + 1.0],
            [fx + 1.0, fy + hat(1, 1), fz + 1.0],
            [fx + 1.0, fy + hat(1, 0), fz],
            [fx, fy + hat(0, 0), fz],
        ];
        let lu = light16(n.light[pidx(x, y + 1, z)]).max(l);
        mesh.quads[layer].push(quad(corners, WHOLE, t, biome, tint, [lu; 4]));
        let back = [corners[1], corners[0], corners[3], corners[2]];
        mesh.quads[layer].push(quad(back, WHOLE, t, biome, tint, [lu; 4]));
    }
    for dir in [0usize, 1, 4, 5] {
        let [dx, _, dz] = NORMALS[dir];
        if same(x + dx, y, z + dz) || walls & 1 << dir != 0 {
            continue;
        }
        let ni = pidx(x + dx, y, z + dz);
        if ctm.hides(c.states[n.states[ni] as usize].flags, n.states[ni]) {
            continue;
        }
        let k = CORNERS[dir];
        let corners = k.map(|p| {
            let top = if p[1] == 1 { hat(p[0], p[2]) } else { 0.0 };
            [fx + p[0] as f32, fy + top, fz + p[2] as f32]
        });
        let nl = light16(n.light[ni]);
        mesh.quads[layer].push(quad(corners, WHOLE, ts, biome, tint, [nl; 4]));
    }
    let below = pidx(x, y - 1, z);
    if !same(x, y - 1, z) && walls & 1 << 2 == 0 && !ctm.hides(c.states[n.states[below] as usize].flags, n.states[below]) {
        let corners = CORNERS[2].map(|p| [fx + p[0] as f32, fy, fz + p[2] as f32]);
        mesh.quads[layer].push(quad(corners, WHOLE, t, biome, tint, [light16(n.light[below]); 4]));
    }
}

#[cfg(test)]
mod stacked_plant_tests {
    use super::*;

    /// chiacraft: both halves of a two-block plant move as one. Its random placement is keyed by
    /// x and z only, so the halves share it; and the upper half (its own block on the lower, or a
    /// tall plant's box in its upper cell) is marked `STACKED`, which the shader pack moves whole
    /// with the top of the half below instead of bending it from its own foot (tall grass's
    /// halves came apart at the seam, 12-02).
    #[test]
    fn two_block_plant_halves_move_together() {
        let jitter = crate::content::RandomTransform {
            offset: 0.25,
            height_scale: [0.85, 1.15],
            yaw: [0.0, 90.0],
            ..crate::content::RandomTransform::NONE
        };
        let (x, z) = (37, -12);
        let one = random_transform_at(&jitter, x, z).expect("a jittered plant moves");
        let again = random_transform_at(&jitter, x, z).expect("a jittered plant moves");
        assert_eq!(one, again, "the same column, the same placement");
        let other = random_transform_at(&jitter, x + 1, z).expect("a jittered plant moves");
        assert_ne!(one, other, "the next column is placed on its own");

        // Separate blocks: the lower half bends from its foot, the upper moves whole.
        let boxes = crate::blocks::cross([1; 6], false);
        for bx in &boxes {
            assert_eq!(stacked(false, bx), 0, "a plant on soil bends from its foot");
            assert_eq!(stacked(true, bx), quad::STACKED as u8, "a half on its own kind moves whole");
        }
        // One tall block: its upper cell's boxes move whole, its lower cell's bend.
        let tall = crate::blocks::cross([1; 6], true);
        assert_eq!(tall.len(), 4);
        for bx in &tall {
            let upper = bx.min[1] >= 1.0;
            assert_eq!(stacked(false, bx) != 0, upper, "box from y {}", bx.min[1]);
        }
        // The flag sits in the tint byte beside FLAT and clear of the tint kind.
        let flags = quad::FLAT | quad::LIQUID | quad::CLIP;
        assert_eq!(quad::STACKED & flags, 0);
        assert_eq!(quad::STACKED & crate::gpu_layout::tint::MASK, 0);
        assert!(quad::STACKED <= u32::from(u8::MAX));
    }
}
