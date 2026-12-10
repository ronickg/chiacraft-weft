// Terrain on the GPU: the same integer math as `weft_noise::fixed` and `server::terrain`, line
// by line, so every block comes out as the CPU makes it. One workgroup per cube: columns, then
// the cave grid, then the blocks.

// The prelude (`gpu_layout::terrain`) declares the bindings, the description's layout (`D_*`),
// record sizes (`WORDS_*`), outputs (`OUT_*`), expression step kinds (`EXPR_*`) and the cave
// seeds (`S_*`).

fn seed(i: u32) -> u32 {
    return bitcast<u32>(desc[D_SEEDS + i]);
}

// One workgroup per distant tile. Share the samples at the corners, make each
// step once, and leave both the faces and their draw counts in device memory.
struct FarSample {
    y: i32,
    land: u32,
    water: u32,
    // chiacraft (terrain-wins): the column's biome, for the face word's bits 13-17 (`far_face`).
    biome: u32,
}

var<workgroup> far_solid_count: atomic<u32>;
var<workgroup> far_water_count: atomic<u32>;
// chiacraft (far-tree-cover #9, 12-07): the coarse tiles' tree layer (`far_trees`): which samples
// the biome's trees may stand on (set by `far_corner`), and how many groves the tile has.
var<workgroup> far_tree_ok: array<u32, FAR_LOD_SAMPLES>;
var<workgroup> far_tree_count: atomic<u32>;
// chiacraft (far-slab, 12-07): the tile's drawn height range and how far its groves reach past
// its sides, for the CPU's frustum test (`far_range`, `far_lod::FarLod::draw`).
var<workgroup> far_lo: atomic<i32>;
var<workgroup> far_hi: atomic<i32>;
var<workgroup> far_spread: atomic<i32>;

fn far_rgba(c: u32) -> vec4<u32> {
    return (vec4(c) >> vec4(0u, 8u, 16u, 24u)) & vec4(255u);
}

fn far_pack(c: vec4<u32>) -> u32 {
    return c.x | (c.y << 8u) | (c.z << 16u) | (c.w << 24u);
}

// chiacraft (far-tree-cover): the coarse tiles' canopy colour, its leaves' mean times this.
const FAR_CANOPY_SHADE: f32 = 0.5;

fn far_color(block: u32, biome: u32, palette: u32) -> u32 {
    // chiacraft (far-tree-cover): the palette's third word is the cover table's start, so the
    // states begin at `palette + 3`, four words each: the top face's colour, its tint kind in the
    // low 16 bits of the second word, the side face's colour and its tint kind (`far_side`).
    return far_tinted(palette + 3u + block * FAR_STATE_WORDS, biome, palette);
}

// chiacraft (far-colour, 12-07): `block`'s side face as `far_color` its top: what a finer tile's
// risers show.
fn far_side(block: u32, biome: u32, palette: u32) -> u32 {
    return far_tinted(palette + 5u + block * FAR_STATE_WORDS, biome, palette);
}

const FAR_STATE_WORDS: u32 = 4u;
// chiacraft (far-colour): the biome table's words (`far_description`): cover, leaves, ceiling;
// (far-tree-cover #9) the tree layer's main scatter (kept, spacing) and its four grove models.
const FAR_BIOME_WORDS: u32 = 10u;
// chiacraft (far-tree-cover #9): a grove model's scatter cells per side (`forest::GROVE`).
const FAR_TREE_GROVE: f32 = 4.0;
// Grove slots per tile side: one every two cells, on the samples at even corners, so a level's
// slots are every other one of the level below's (nested: a grove keeps its place, hash and
// variant when its tile changes level, only its magnification doubles, up to its cap).
const FAR_TREE_SLOTS: u32 = 16u;
// The most a grove is magnified (ftc9: at 8x, on coarse tiles near the camera, groves were flat
// plates wider than the slopes under them). Past it a coarser level's groves are fewer, not wider:
// far enough out that a grove is a few pixels, and the canopy colour stays as the ground's shade.
// chiacraft (far-tree-cover, 12-07): 4, seated (ftc11: at 2 the level 5 groves drew a quarter of
// the forest, a hill of dense forest read nearly bare; `forest::MAX_MAGNIFICATION`).
const FAR_TREE_MAG_MAX: f32 = 4.0;
// The ground under a far tile's groves, as dark as the finer tiles' under their trees.
const FAR_FLOOR_SHADE: f32 = 0.55;

// chiacraft (far-tree-cover, 12-07): the share of a forest a far tile's groves draw: all of it up to
// `FAR_TREE_MAG_MAX`, past it a quarter for each doubling (`forest::Forest::instances`' patches:
// `GROVE` x spacing times the power of two at or over two cells).
fn far_tree_drawn(job: u32, spacing: u32) -> f32 {
    // A tile shown before its CPU groves came (level word bit 9, `far_lod::add`): none drawn yet,
    // so all canopy colour, made again with the floor when they come.
    if spacing == 0u || ((u32(jobs[job + 2u]) >> 9u) & 1u) != 0u {
        return 0.0;
    }
    let step = 1u << (u32(jobs[job + 2u]) & 255u);
    let cells = (2u * step + u32(FAR_TREE_GROVE) * spacing - 1u) / (u32(FAR_TREE_GROVE) * spacing);
    let need = f32(1u << firstLeadingBit(max(cells, 1u) * 2u - 1u));
    let drawn = min(FAR_TREE_MAG_MAX / need, 1.0);
    return drawn * drawn;
}
// chiacraft (far-colour): how much of a riser is its top block's side (a finer tile's risers,
// 16-block cells at level 4, are a few blocks tall: one of the top's side, the rest filler).
const FAR_RISER_TOP: f32 = 0.3;
// A cell's risers' share of what is seen of it, `rise / (rise + FAR_RISER_SEEN)` with `rise`
// its height gained per block across: seen from far off, at a low angle, the tops foreshorten
// and the risers facing the camera fill most of a slope.
const FAR_RISER_SEEN: f32 = 0.2;
// How much less light a finer tile's risers take than its tops (half face away from the sun, the
// rest lit side-on; ftc4: the coarse hill read a quarter brighter than the finer tiles' steps).
const FAR_RISER_SHADE: f32 = 0.7;

// chiacraft (far-colour): a sample's risers' colour, from its water word on land (alpha 0).
fn far_riser(s: FarSample) -> vec4<f32> {
    if s.water != 0u && (s.water >> 24u) == 0u {
        return vec4<f32>(far_rgba(s.water));
    }
    return vec4<f32>(far_rgba(s.land));
}

// chiacraft (far-colour): how much of a cell spanning heights `lo..=hi` corner `s`'s top holds:
// all of it (1), or for a biome with a ceiling (a band: the beach) the share under it.
fn far_held(s: FarSample, palette: u32, lo: i32, hi: i32) -> f32 {
    let table = u32(desc[palette + 2u]);
    if table == 0u || s.biome >= 65535u || hi <= lo {
        return 1.0;
    }
    let ceiling = desc[table + s.biome * FAR_BIOME_WORDS + 2u];
    if ceiling == 2147483647 {
        return 1.0;
    }
    return clamp(f32(ceiling + 1 - lo) / f32(hi - lo), 0.05, 1.0);
}

fn far_wet(s: FarSample) -> bool {
    return (s.water >> 24u) != 0u;
}

fn far_water(s: FarSample) -> vec4<u32> {
    return select(vec4(0u), far_rgba(s.water), far_wet(s));
}

fn far_tinted(entry: u32, biome: u32, palette: u32) -> u32 {
    let color = u32(desc[entry]);
    let tint = u32(desc[entry + 1u]) & 65535u;
    if tint == 0u {
        return color;
    }
    let kinds = u32(desc[palette]);
    let colors = u32(desc[palette + 1u]);
    let shade = far_rgba(u32(desc[colors + biome * kinds + tint - 1u]));
    let rgba = far_rgba(color);
    return far_pack(vec4((rgba.rgb * shade.rgb + vec3(127u)) / 255u, rgba.a));
}

fn far_corner(x: i32, z: i32, palette: u32, job: u32, k: u32) -> FarSample {
    let c = column_at(x, z, job + 4u, FAR_LOD_SAMPLES, k);
    let y = clamp(c.height, -32766, 32766);
    var top = desc[D_STONE];
    var under = desc[D_STONE];
    var water = desc[D_WATER];
    if u32(c.rule) < u32(desc[D_RULES]) {
        let rule = u32(desc[D_RULE_OFF]) + u32(c.rule) * WORDS_RULE;
        let bare = desc[rule + 13u] != 0 && c.height > desc[rule + 14u];
        if !bare {
            if desc[rule + 5u] >= 0 {
                top = desc[rule + 5u];
            }
            if desc[rule + 10u] >= 0 && c.height < desc[rule + 11u] {
                top = desc[rule + 10u];
            }
            // As `lod_heights`: the filler under the top as deep as the soil goes.
            if desc[rule + 6u] >= 0 && desc[rule + 7u] > 0 {
                under = desc[rule + 6u];
            }
        }
        if desc[rule + 12u] >= 0 {
            water = desc[rule + 12u];
        }
    }
    var surface = 0u;
    if desc[D_HAS_SEA] != 0 && y < desc[D_SEA] {
        surface = far_color(u32(water), u32(c.biome), palette);
        if surface >> 24u == 255u {
            return FarSample(clamp(desc[D_SEA], -32766, 32766), surface, 0u, u32(c.biome));
        }
    }
    // chiacraft (far-tree-cover, 12-06): where the biome's trees grow on this ground, the sample
    // stands at their crowns' height in their leaves' colour, as much as the trees cover it
    // (`lod::Forest::cover`): the coarsest tiles drew no trees, so a forest came in only with the
    // finer ones. As Distant Horizons' coarse columns, a full forest is a canopy at its crowns' top.
    var land = far_color(u32(top), u32(c.biome), palette);
    var tall = y;
    let cover = u32(desc[palette + 2u]);
    // chiacraft (far-colour, 12-07): what this sample's risers show in a finer tile: the top's
    // side for a block, then the filler's (`mesh`), for `lod_far` to mix in by the cell's slope.
    let fill = vec4<f32>(far_rgba(far_side(u32(under), u32(c.biome), palette)));
    let rim = vec4<f32>(far_rgba(far_side(u32(top), u32(c.biome), palette)));
    var side = mix(fill, rim, FAR_RISER_TOP) * vec4(vec3(FAR_RISER_SHADE), 1.0);
    if cover != 0u && surface == 0u && c.biome >= 0 && ((u32(desc[palette + 3u + u32(top) * FAR_STATE_WORDS + 1u]) >> 16u) & 1u) == 1u {
        let at = cover + u32(c.biome) * FAR_BIOME_WORDS;
        // chiacraft (forest-floor, 12-07): the biome's floor patches (leaf litter, moss, dirt) on its
        // ground, mixed in by the share they cover (`Cover::biome_floors`), as the finer tiles' tops.
        let floor = u32(desc[at + 8u]);
        let floor_share = f32(desc[at + 9u]) / 255.0;
        if floor != 0u && floor_share > 0.0 {
            land = far_pack(vec4<u32>(round(mix(vec4<f32>(far_rgba(land)), vec4<f32>(far_rgba(floor)), floor_share))));
        }
        let w = u32(desc[at]);
        let leaves = desc[at + 1u];
        let crowns = f32((w >> 8u) & 255u);
        if leaves >= 0 && crowns > 0.0 {
            var k = smoothstep(0.05, 0.35, f32(w & 255u) / 255.0);
            tall = clamp(y + i32(round(crowns * k)), -32766, 32766);
            let a = vec4<f32>(far_rgba(land));
            // A canopy seen from afar is darker than its leaves' mean: the crowns shade each
            // other and the gaps (the finer tiles' forests read dark, fd1/ftcdiag1 17.0 s).
            let b = vec4<f32>(far_rgba(far_color(u32(leaves), u32(c.biome), palette)));
            let crown = vec4(b.rgb * FAR_CANOPY_SHADE, a.a);
            // chiacraft (far-tree-cover, 12-07): with the tree layer, the share its groves draw
            // (`far_tree_drawn`) is ground in their shade, as under the finer tiles' trees; only the
            // rest, past the groves' widest, is canopy colour (ftc11: canopy colour under every
            // grove read as bare green between too few groves).
            var under = a;
            let main = u32(desc[at + 3u]);
            if main != 0u {
                let drawn = far_tree_drawn(job, (main >> 8u) & 255u);
                under = mix(a, vec4(a.rgb * FAR_FLOOR_SHADE, a.a), k * drawn);
                k *= 1.0 - drawn;
            }
            land = far_pack(vec4<u32>(round(mix(under, crown, k))));
            // Trees on a slope hide its risers as much as its tops.
            side = mix(side, crown, k);
        }
        // chiacraft (far-tree-cover #9): with the tree layer its groves stand on the ground here
        // (`far_trees`), so the sample keeps the ground's height; the canopy colour stays as the
        // shade under them (the finer tiles' `forest.shadow`).
        if desc[at + 3u] != 0 && ((u32(jobs[job + 2u]) >> 9u) & 1u) == 0u {
            tall = y;
            far_tree_ok[k] = 1u;
        }
    }
    // Over the sea the word is the water's (its alpha 32-254); on land the risers' colour with
    // alpha 0, so `lod_far` tells them apart by the alpha.
    if surface == 0u {
        surface = far_pack(vec4<u32>(vec3<u32>(round(side.rgb)), 0u));
    }
    return FarSample(tall, land, surface, u32(c.biome));
}

// chiacraft (terrain-wins): a scratch sample's first word is its y (clamped to +-32766) in the low
// 16 bits and its biome in the high 16; read it only through `far_sample` and `far_y`.
fn far_sample(i: u32) -> FarSample {
    let at = FAR_LOD_SCRATCH + i * 3u;
    return FarSample(far_y(i), outp[at + 1u], outp[at + 2u], outp[at] >> 16u);
}

fn far_y(i: u32) -> i32 {
    return bitcast<i32>(outp[FAR_LOD_SCRATCH + i * 3u] << 16u) >> 16u;
}

fn far_top(sum: i32) -> i32 {
    return ((sum + 2) >> 2u) + 1;
}

// chiacraft (terrain-wins): bits 13-20 hold the biome + 1 for the pack's snow, 0 when it is 255 or
// more (the pack then takes the camera's); readers mask the direction with `& 7u`. (lod-snow, 12-05:
// 5 bits until 32 biomes left the 32nd unknown, so its far land took the camera's snow.)
fn far_face(at: u32, x: u32, z: u32, dir: u32, lo: i32, hi: i32, color: u32, biome: u32) {
    outp[at] = x | (z << 5u) | (dir << 10u) | (select(0u, biome + 1u, biome < 255u) << 13u);
    outp[at + 1u] = (u32(lo) & 65535u) | (u32(hi) << 16u);
    outp[at + 2u] = color;
}

fn far_wall(x: u32, z: u32, dir: u32, lo: i32, hi: i32, color: u32, biome: u32) {
    if lo < hi {
        let at = atomicAdd(&far_solid_count, 1u);
        far_face(FAR_LOD_HEADER + at * FAR_LOD_WORDS, x, z, dir, lo, hi, color, biome);
    }
}

@compute @workgroup_size(256)
fn lod_far(@builtin(local_invocation_index) t: u32) {
    // chiacraft: a far tile's job holds its samples' CPU-made heights after its four words.
    // chiacraft (gpu-land tiles): then a land word per sample (`params.land` 2, 3).
    var land = 0u;
    if (params.land >= 2u) {
        land = FAR_LOD_SAMPLES;
    }
    let job = params.cubes * (4u + params.custom * FAR_LOD_SAMPLES + land);
    // chiacraft (far-tree-cover, 12-07): the level word's bit 8, the CPU wrote the tile's groves
    // (bit 9: not in yet, `far_tree_drawn`).
    let level = u32(jobs[job + 2u]);
    let step = 1 << (level & 255u);
    let cpu_trees = ((level >> 8u) & 1u) != 0u;
    // chiacraft (farwater-depth): the palette word's top bit asks for flat water (`core:far_water_depth` off).
    let palette = u32(jobs[job + 3u]) & 0x7FFFFFFFu;
    let flat_water = (u32(jobs[job + 3u]) >> 31u) != 0u;
    for (var k = t; k < FAR_LOD_SAMPLES; k += 256u) {
        let x = jobs[job] + (i32(k % FAR_LOD_SIDE) - 1) * step;
        let z = jobs[job + 1u] + (i32(k / FAR_LOD_SIDE) - 1) * step;
        far_tree_ok[k] = 0u;
        let sample = far_corner(x, z, palette, job, k);
        let at = FAR_LOD_SCRATCH + k * 3u;
        outp[at] = (bitcast<u32>(sample.y) & 65535u) | (sample.biome << 16u);
        outp[at + 1u] = sample.land;
        outp[at + 2u] = sample.water;
    }
    // chiacraft (gpu-land tiles, `core:terrain_check`): the word after the tile's (`far_lod`).
    if (land_differs) {
        let c = FAR_LOD_TILE;
        outp[c] = 1u;
        outp[c + 1u] = bitcast<u32>(land_diff.x);
        outp[c + 2u] = bitcast<u32>(land_diff.y);
        outp[c + 3u] = bitcast<u32>(land_diff.z);
    }
    if t == 0u {
        atomicStore(&far_solid_count, FAR_LOD_CELLS * FAR_LOD_CELLS);
        atomicStore(&far_water_count, 0u);
        atomicStore(&far_tree_count, 0u);
        atomicStore(&far_lo, 32767);
        atomicStore(&far_hi, -32768);
        atomicStore(&far_spread, 0);
    }
    storageBarrier();
    workgroupBarrier();
    for (var k = t; k < FAR_LOD_CELLS * FAR_LOD_CELLS; k += 256u) {
        let x = k % FAR_LOD_CELLS;
        let z = k / FAR_LOD_CELLS;
        let stride = FAR_LOD_SIDE;
        let i = (z + 1u) * stride + x + 1u;
        let a = far_sample(i);
        let b = far_sample(i + 1u);
        let c = far_sample(i + stride);
        let d = far_sample(i + stride + 1u);
        let h = far_top(a.y + b.y + c.y + d.y);
        // chiacraft (far-colour, 12-07): each corner's top weighed by the share of the cell it
        // holds: a corner in a height band (the beach, up to a block over the sea) only as much
        // of the cell as lies under the band's ceiling. A corner at the shore painted a quarter
        // of a 32-64 block cell up a hill sand, where the finer tiles had a beach a few wide.
        let lo = min(min(a.y, b.y), min(c.y, d.y));
        let hi = max(max(a.y, b.y), max(c.y, d.y));
        atomicMin(&far_lo, lo);
        atomicMax(&far_hi, hi + 1);
        let wa = far_held(a, palette, lo, hi);
        let wb = far_held(b, palette, lo, hi);
        let wc = far_held(c, palette, lo, hi);
        let wd = far_held(d, palette, lo, hi);
        let sum = vec4<f32>(far_rgba(a.land)) * wa + vec4<f32>(far_rgba(b.land)) * wb
            + vec4<f32>(far_rgba(c.land)) * wc + vec4<f32>(far_rgba(d.land)) * wd;
        var color = far_pack(vec4<u32>(round(sum / max(wa + wb + wc + wd, 1e-3))));
        // chiacraft (far-colour, 12-07): a slope's risers. A finer tile draws a hill in steps whose
        // sides (dirt, stone) fill much of it from far off, where this top was the top block's
        // colour alone: a hill was sand or pale green here and red-brown in the finer tiles.
        let gx = f32(abs(b.y - a.y + d.y - c.y)) * 0.5;
        let gz = f32(abs(c.y - a.y + d.y - b.y)) * 0.5;
        let rise = (gx + gz) / f32(step);
        if rise > 0.0 {
            let seen = rise / (rise + FAR_RISER_SEEN);
            let risers = (far_riser(a) + far_riser(b) + far_riser(c) + far_riser(d)) * 0.25;
            let top = vec4<f32>(far_rgba(color));
            color = far_pack(vec4<u32>(round(vec4(mix(top.rgb, risers.rgb, seen), top.a))));
        }
        far_face(FAR_LOD_HEADER + k * FAR_LOD_WORDS, x, z, 3u, h, h, color, a.biome);
        // chiacraft (fartops, 12-04): the top is drawn sloped through its four corners' tops
        // (`vs_lod_far` reads them from the samples), so neighbouring tops meet along their shared
        // corners and a tile's inner walls are gone. Flat at the corners' mean, cells 32-64 blocks
        // wide stood in steps that at 2-5 km made a checkerboard of strips on gentle slopes (gland
        // ft2 still_shore; lod-ab fsp-fsw: not the light, the water or the haze, the steps).
        // Only the border skirts stay, under the lower of the edge's two corners: they cover the
        // difference in sampling between neighbouring LOD levels.
        let ya = a.y + 1;
        let yb = b.y + 1;
        let yc = c.y + 1;
        let yd = d.y + 1;
        let drop = min(step, 256);
        if x == 0u {
            far_wall(x, z, 0u, max(-32768, min(ya, yc) - drop), min(ya, yc), color, a.biome);
        }
        if x + 1u == FAR_LOD_CELLS {
            far_wall(x, z, 1u, max(-32768, min(yb, yd) - drop), min(yb, yd), color, a.biome);
        }
        if z == 0u {
            far_wall(x, z, 4u, max(-32768, min(ya, yb) - drop), min(ya, yb), color, a.biome);
        }
        if z + 1u == FAR_LOD_CELLS {
            far_wall(x, z, 5u, max(-32768, min(yc, yd) - drop), min(yc, yd), color, a.biome);
        }
        let sea = clamp(desc[D_SEA], -32766, 32766) + 1;
        // Water where any corner's top lies under the sea's (the sloped top dips below it there).
        if desc[D_HAS_SEA] != 0 && min(min(ya, yb), min(yc, yd)) < sea {
            let count = countOneBits(select(0u, 1u, far_wet(a)) | select(0u, 2u, far_wet(b))
                | select(0u, 4u, far_wet(c)) | select(0u, 8u, far_wet(d)));
            if count > 0u {
                let at = atomicAdd(&far_water_count, 1u) + FAR_LOD_SOLID_MAX;
                let wet = far_pack((far_water(a) + far_water(b) + far_water(c) + far_water(d)) / count);
                // chiacraft (farwater-depth, 12-06): the water's depth over the cell's mean ground,
                // 1..15, in the face's low y (a flat water top reads only its high one): the bed
                // under it lit as near water's (`fs_lod_far_water`).
                let deep = select(clamp(sea - (ya + yb + yc + yd) / 4, 1, 15), 0, flat_water);
                far_face(FAR_LOD_HEADER + at * FAR_LOD_WORDS, x, z, 3u, sea - deep, sea, wet, a.biome);
                atomicMax(&far_hi, sea);
            }
        }
    }
    if !cpu_trees {
        far_trees(t, job, step, palette);
    }
    workgroupBarrier();
    if t == 0u && !cpu_trees {
        // chiacraft (far-tree-cover #9): the tree layer's draw (`vs_forest_far`, six vertices a grove).
        outp[FAR_LOD_TREES_AT] = min(atomicLoad(&far_tree_count), FAR_LOD_TREES) * 6u;
        outp[FAR_LOD_TREES_AT + 1u] = 1u;
        outp[FAR_LOD_TREES_AT + 2u] = 0u;
        outp[FAR_LOD_TREES_AT + 3u] = 0u;
    }
    if t == 0u {
        outp[0] = atomicLoad(&far_solid_count) * 6u;
        outp[1] = 1u;
        outp[2] = 0u;
        outp[3] = 0u;
        outp[4] = atomicLoad(&far_water_count) * 6u;
        outp[5] = 1u;
        outp[6] = FAR_LOD_SOLID_MAX * 6u;
        outp[7] = 0u;
        // chiacraft (far-slab, 12-07): the level word's bits 16-31, where this tile's range goes + 1.
        let range = level >> 16u;
        if range != 0u {
            let at = (range - 1u) * 4u;
            far_range[at] = atomicLoad(&far_lo);
            far_range[at + 1u] = atomicLoad(&far_hi);
            far_range[at + 2u] = atomicLoad(&far_spread);
            far_range[at + 3u] = 1;
        }
    }
}

// chiacraft (far-tree-cover #9, 12-07): the coarse tiles' trees as groves, as the finer tiles draw
// theirs (`lod::Forest::instances`: a grove model per patch, magnified to the patch), so a forest
// reads as a dark, bumpy mass and not a smooth canopy colour (ftc6: the left hill's forest was
// missing as a layer). One slot every two cells, on an even corner's sample; a slot whose sample the
// biome's trees stand on keeps a grove as often as its main scatter keeps its starts (its
// thinning, treeline: `Forest::cover`'s `kept`). Written as forest records after the samples.
fn far_trees(t: u32, job: u32, step: i32, palette: u32) {
    let table = u32(desc[palette + 2u]);
    if table == 0u {
        return;
    }
    for (var s = t; s < FAR_TREE_SLOTS * FAR_TREE_SLOTS; s += 256u) {
        let x = 2u * (s % FAR_TREE_SLOTS);
        let z = 2u * (s / FAR_TREE_SLOTS);
        let i = (z + 1u) * FAR_LOD_SIDE + x + 1u;
        if far_tree_ok[i] == 0u {
            continue;
        }
        let a = far_sample(i);
        let row = table + a.biome * FAR_BIOME_WORDS;
        let main = u32(desc[row + 3u]);
        let spacing = (main >> 8u) & 255u;
        let wx = jobs[job] + i32(x) * step;
        let wz = jobs[job + 1u] + i32(z) * step;
        let h = fmix(bitcast<u32>(wx) * 0x9E3779B1u ^ fmix(bitcast<u32>(wz) ^ 0x2545F491u));
        if spacing == 0u || (h & 255u) >= (main & 255u) {
            continue;
        }
        var word = 0u;
        for (var v = 0u; v < 4u && word == 0u; v++) {
            word = u32(desc[row + 4u + ((h >> 8u) + v) % 4u]);
        }
        if word == 0u {
            continue;
        }
        let at = atomicAdd(&far_tree_count, 1u);
        if at >= FAR_LOD_TREES {
            continue;
        }
        // A grove model spans `FAR_TREE_GROVE` scatter cells; magnified to the slot's two cells,
        // wider but as tall (as `instances`' coarse groves), at most `FAR_TREE_MAG_MAX`.
        let magnification = min(f32(2 * step) / (FAR_TREE_GROVE * f32(spacing)), FAR_TREE_MAG_MAX);
        let radius = f32(word >> 24u) * magnification;
        // The grove stands on the tile's own surface under it: the lowest of the surface's heights
        // a radius out along x and z (the mesh's lines to the next samples), so on a slope its
        // downhill side doesn't float (ftc9's plates) and its uphill side sinks into the ground.
        let reach = min(radius / f32(step), 1.0);
        var base = f32(a.y);
        for (var d = 0u; d < 4u; d++) {
            let n = array<i32, 4>(-1, 1, -i32(FAR_LOD_SIDE), i32(FAR_LOD_SIDE))[d];
            base = min(base, mix(f32(a.y), f32(far_y(u32(i32(i) + n))), reach));
        }
        let r = FAR_LOD_TREES_AT + 4u + at * 4u;
        // x/z in sixteenths of a step (`vs_forest_far`).
        outp[r] = (x * 16u) | ((z * 16u) << 16u);
        outp[r + 1u] = (bitcast<u32>(i32(floor(base)) + 1) & 65535u) | (((word >> 16u) & 255u) << 16u);
        outp[r + 2u] = bitcast<u32>(radius);
        outp[r + 3u] = (word & 65535u) | (min(a.biome + 1u, 65535u) << 16u);
        // chiacraft (far-slab): the grove's quad turns to the camera (`forest_vertex`), so it may
        // reach sqrt(3) times its larger half-size from its centre every way.
        let half = f32((word >> 16u) & 255u) * 0.5;
        let reach_out = i32(ceil(1.75 * max(half, radius)));
        let middle = i32(floor(base)) + 1 + i32(half);
        atomicMax(&far_hi, middle + reach_out + 1);
        atomicMin(&far_lo, middle - reach_out - 1);
        atomicMax(&far_spread, reach_out);
    }
}

fn fmix(h0: u32) -> u32 {
    var h = h0;
    h ^= h >> 16u;
    h *= 0x85EBCA6Bu;
    h ^= h >> 13u;
    h *= 0xC2B2AE35u;
    return h ^ (h >> 16u);
}

fn hash(s: u32, x: i32, y: i32, z: i32) -> u32 {
    return fmix(s ^ fmix(bitcast<u32>(x) ^ fmix(bitcast<u32>(y) ^ fmix(bitcast<u32>(z) ^ 0x27D4EB2Fu))));
}

fn div_floor(p: i32, d: i32) -> vec2<i32> {
    var q = p / d;
    if (p % d != 0 && p < 0) {
        q -= 1;
    }
    return vec2<i32>(q, p - q * d);
}

fn lattice(p: i32, scale: i32) -> vec2<i32> {
    let s = clamp(scale, 1, (1 << 20) - 1);
    let d = div_floor(p, s);
    return vec2<i32>(d.x, i32((u32(d.y) * 4096u) / u32(s)));
}

// fixed.rs `fade`: Horner's form with spare bits, so the small t's bits are kept (largest product 2^30).
fn fade(t: i32) -> i32 {
    let b = ((t * (t * 6 - 15 * ONE)) >> 8u) + ((10 * ONE) << 4u);
    let c = (t * b) >> 11u;
    let d = (t * c) >> 11u;
    return (t * d) >> 18u;
}

fn lerp(a: i32, b: i32, t: i32) -> i32 {
    return a + (((b - a) * t) >> 12u);
}

fn grad2(h: u32, x: i32, y: i32) -> i32 {
    switch (h & 7u) {
        case 0u: { return x + y; }
        case 1u: { return x - y; }
        case 2u: { return -x + y; }
        case 3u: { return -x - y; }
        case 4u: { return x; }
        case 5u: { return -x; }
        case 6u: { return y; }
        default: { return -y; }
    }
}

fn grad3(h: u32, x: i32, y: i32, z: i32) -> i32 {
    switch (h % 12u) {
        case 0u: { return x + y; }
        case 1u: { return -x + y; }
        case 2u: { return x - y; }
        case 3u: { return -x - y; }
        case 4u: { return x + z; }
        case 5u: { return -x + z; }
        case 6u: { return x - z; }
        case 7u: { return -x - z; }
        case 8u: { return y + z; }
        case 9u: { return -y + z; }
        case 10u: { return y - z; }
        default: { return -y - z; }
    }
}

fn perlin2(s: u32, x: i32, y: i32, scale: i32) -> i32 {
    let lx = lattice(x, scale);
    let ly = lattice(y, scale);
    let u = fade(lx.y);
    let v = fade(ly.y);
    // The four corners' gradients from one `hash` call site (NVIDIA inlines every call site):
    // corner i at (i & 1, i >> 1).
    var g: array<i32, 4>;
    for (var i = 0u; i < 4u; i++) {
        let dx = i32(i & 1u);
        let dy = i32(i >> 1u);
        g[i] = grad2(hash(s, lx.x + dx, ly.x + dy, 0), lx.y - dx * ONE, ly.y - dy * ONE);
    }
    let a = lerp(g[0], g[1], u);
    let b = lerp(g[2], g[3], u);
    return (lerp(a, b, v) * 2867) >> 12u;
}

fn perlin3(s: u32, x: i32, y: i32, z: i32, sx: i32, sy: i32, sz: i32) -> i32 {
    let lx = lattice(x, sx);
    let ly = lattice(y, sy);
    let lz = lattice(z, sz);
    let u = fade(lx.y);
    let v = fade(ly.y);
    let w = fade(lz.y);
    // The eight corners' gradients from one `hash` call site: corner i at (i & 1, (i >> 1) & 1, i >> 2).
    var g: array<i32, 8>;
    for (var i = 0u; i < 8u; i++) {
        let dx = i32(i & 1u);
        let dy = i32((i >> 1u) & 1u);
        let dz = i32(i >> 2u);
        g[i] = grad3(hash(s, lx.x + dx, ly.x + dy, lz.x + dz), lx.y - dx * ONE, ly.y - dy * ONE, lz.y - dz * ONE);
    }
    let x00 = lerp(g[0], g[1], u);
    let x10 = lerp(g[2], g[3], u);
    let x01 = lerp(g[4], g[5], u);
    let x11 = lerp(g[6], g[7], u);
    return lerp(lerp(x00, x10, v), lerp(x01, x11, v), w);
}

fn fbm(s: u32, x: i32, z: i32, scale: i32, octaves: u32) -> i32 {
    var sum = 0;
    var norm = 0;
    for (var o = 0u; o < min(octaves, 12u); o++) {
        let amp = ONE >> o;
        sum += (perlin2(s + o * 7919u, x, z, max(scale >> o, 1)) * amp) >> 12u;
        norm += amp;
    }
    if (norm == 0) {
        return 0;
    }
    return sum * ONE / norm;
}

fn ramp(v: i32, lo: i32, hi: i32) -> i32 {
    if (hi == lo) {
        return select(0, ONE, v >= hi);
    }
    return clamp(clamp(v - lo, -(1 << 18), 1 << 18) * ONE / (hi - lo), 0, ONE);
}

// `weft_noise::fixed::site`.
fn site(s: u32, x: i32, z: i32, spacing: i32, chance: i32, radius: i32) -> i32 {
    let sp = clamp(spacing, 16, 512 * 16);
    let cx = div_floor(x, sp).x;
    let cz = div_floor(z, sp).x;
    let bx = x >> 4u;
    let bz = z >> 4u;
    var nearest = 2 * ONE;
    for (var dz = -1; dz <= 1; dz++) {
        for (var dx = -1; dx <= 1; dx++) {
            let h = hash(s, cx + dx, 0, cz + dz);
            let h2 = fmix(h);
            if (i32(h & 4095u) > chance) {
                continue;
            }
            let r = ((clamp(radius, 16, 512 * 16) * (2048 + i32((h >> 12u) & 4095u))) >> 12u) >> 4u;
            let r2 = max(r * r, 1);
            let px = ((cx + dx) * sp + ((i32(h2 & 4095u) * sp) >> 12u)) >> 4u;
            let pz = ((cz + dz) * sp + ((i32((h2 >> 12u) & 4095u) * sp) >> 12u)) >> 4u;
            let d2 = (bx - px) * (bx - px) + (bz - pz) * (bz - pz);
            if (d2 >= r2 * 2) {
                continue;
            }
            nearest = min(nearest, i32((u32(d2) * 4096u) / u32(r2)));
        }
    }
    return nearest;
}


const TAU_Q: i32 = 25736;
const QUARTER: i32 = 6434;
const GAUSS_END: i32 = 9216;
const SIN_Q: array<i32, 257> = array<i32, 257>(
    0, 25, 50, 75, 101, 126, 151, 176, 201, 226, 251, 276,
    301, 326, 351, 376, 401, 426, 451, 476, 501, 526, 551, 576,
    601, 626, 651, 675, 700, 725, 750, 774, 799, 824, 848, 873,
    897, 922, 946, 971, 995, 1020, 1044, 1068, 1092, 1117, 1141, 1165,
    1189, 1213, 1237, 1261, 1285, 1309, 1332, 1356, 1380, 1404, 1427, 1451,
    1474, 1498, 1521, 1544, 1567, 1591, 1614, 1637, 1660, 1683, 1706, 1729,
    1751, 1774, 1797, 1819, 1842, 1864, 1886, 1909, 1931, 1953, 1975, 1997,
    2019, 2041, 2062, 2084, 2106, 2127, 2149, 2170, 2191, 2213, 2234, 2255,
    2276, 2296, 2317, 2338, 2359, 2379, 2399, 2420, 2440, 2460, 2480, 2500,
    2520, 2540, 2559, 2579, 2598, 2618, 2637, 2656, 2675, 2694, 2713, 2732,
    2751, 2769, 2788, 2806, 2824, 2843, 2861, 2878, 2896, 2914, 2932, 2949,
    2967, 2984, 3001, 3018, 3035, 3052, 3068, 3085, 3102, 3118, 3134, 3150,
    3166, 3182, 3198, 3214, 3229, 3244, 3260, 3275, 3290, 3305, 3320, 3334,
    3349, 3363, 3378, 3392, 3406, 3420, 3433, 3447, 3461, 3474, 3487, 3500,
    3513, 3526, 3539, 3551, 3564, 3576, 3588, 3600, 3612, 3624, 3636, 3647,
    3659, 3670, 3681, 3692, 3703, 3713, 3724, 3734, 3745, 3755, 3765, 3775,
    3784, 3794, 3803, 3812, 3822, 3831, 3839, 3848, 3857, 3865, 3873, 3881,
    3889, 3897, 3905, 3912, 3920, 3927, 3934, 3941, 3948, 3954, 3961, 3967,
    3973, 3979, 3985, 3991, 3996, 4002, 4007, 4012, 4017, 4022, 4027, 4031,
    4036, 4040, 4044, 4048, 4052, 4055, 4059, 4062, 4065, 4068, 4071, 4074,
    4076, 4079, 4081, 4083, 4085, 4087, 4088, 4090, 4091, 4092, 4093, 4094,
    4095, 4095, 4096, 4096, 4096,
);
const GAUSS_Q: array<i32, 65> = array<i32, 65>(
    4050, 3772, 3513, 3272, 3046, 2836, 2641, 2458, 2288, 2130, 1982, 1844,
    1716, 1597, 1485, 1381, 1284, 1194, 1110, 1031, 958, 890, 827, 767,
    712, 661, 613, 568, 526, 488, 451, 418, 386, 357, 330, 304,
    280, 258, 238, 218, 200, 184, 168, 154, 140, 128, 116, 105,
    95, 85, 76, 68, 60, 53, 46, 40, 34, 29, 24, 19,
    15, 11, 7, 3, 0,
);

fn isqrt(n: u32) -> u32 {
    var bit = 1u << 30u;
    var rest = n;
    var root = 0u;
    while (bit > rest) {
        bit >>= 2u;
    }
    while (bit != 0u) {
        let trial = root + bit;
        if (rest >= trial) {
            rest -= trial;
            root = (root >> 1u) + bit;
        } else {
            root >>= 1u;
        }
        bit >>= 2u;
    }
    return root;
}

fn sin_quarter(r: i32) -> i32 {
    let pos = r * 256;
    let idx = pos / QUARTER;
    if (idx >= 256) {
        return SIN_Q[256];
    }
    let frac = pos - idx * QUARTER;
    return SIN_Q[idx] + (SIN_Q[idx + 1] - SIN_Q[idx]) * frac / QUARTER;
}

fn sin_cos(angle: i32) -> vec2<i32> {
    var a = angle % TAU_Q;
    if (a < 0) {
        a += TAU_Q;
    }
    let quad = a / QUARTER;
    let r = a - quad * QUARTER;
    let s = sin_quarter(r);
    let c = sin_quarter(QUARTER - r);
    if (quad == 0) { return vec2<i32>(s, c); }
    if (quad == 1) { return vec2<i32>(c, -s); }
    if (quad == 2) { return vec2<i32>(-s, -c); }
    return vec2<i32>(-c, s);
}

fn gauss_weight(d2: i32) -> i32 {
    if (d2 <= 0) {
        return GAUSS_Q[0];
    }
    if (d2 >= GAUSS_END) {
        return 0;
    }
    let pos = d2 * 64;
    let idx = pos / GAUSS_END;
    let frac = pos - idx * GAUSS_END;
    return GAUSS_Q[idx] + (GAUSS_Q[idx + 1] - GAUSS_Q[idx]) * frac / GAUSS_END;
}

fn unit(x0: i32, z0: i32) -> vec2<i32> {
    var x = x0;
    var z = z0;
    let big = max(abs(x), abs(z));
    if (big == 0) {
        return vec2<i32>(0, 0);
    }
    if (big > 16384) {
        let s = big / 16384 + 1;
        x /= s;
        z /= s;
    }
    let len = i32(isqrt(u32(x * x + z * z)));
    if (len < 8) {
        return vec2<i32>(0, 0);
    }
    return vec2<i32>((x * ONE) / len, (z * ONE) / len);
}

const COL_RELIEF: i32 = 2401;
const PEAK_FACE: i32 = 3773;
const SUMMIT_ISOLATION: i32 = 139;
const FACE_RUN: i32 = 80;

fn range_shape(s: u32, x: i32, z: i32, width: i32) -> i32 {
    let d = min(abs(fbm(s, x, z, width, 2u)) * 3, ONE);
    let d2 = d * d >> 12u;
    let d3 = d2 * d >> 12u;
    let crest = clamp(ONE - 3 * d2 + 2 * d3, 0, ONE);
    let along = fbm(s + 1u, x, z, max(width * SUMMIT_ISOLATION / FACE_RUN, 1), 2u);
    let span = clamp(along + ONE, 0, ONE * 2) / 2;
    let col = ONE * COL_RELIEF / PEAK_FACE;
    let factor = col + (ONE - col) * span / ONE;
    return (crest * factor) >> 12u;
}

fn ease_out(t: i32) -> i32 {
    let v = ONE - clamp(t, 0, ONE);
    return ONE - (v * v >> 12u);
}

fn smooth_start(t0: i32, s: i32) -> i32 {
    let t = max(t0, 0);
    if (s <= 0) {
        return min(t, ONE);
    }
    if (t >= s) {
        return min(t - s / 2, ONE);
    }
    return (t * t / s) >> 1u;
}

fn pow_inv_3_2(t: i32) -> i32 {
    let u = ONE - clamp(t, 0, ONE);
    let root = i32(isqrt(u32(u) * u32(ONE)));
    return ONE - (u * root >> 12u);
}

fn stripes(jitter: u32, x: i32, z: i32, cell: i32, dx: i32, dz: i32) -> vec2<i32> {
    if ((dx == 0 && dz == 0) || cell < 16) {
        return vec2<i32>(0, 0);
    }
    let cxv = div_floor(x, cell);
    let czv = div_floor(z, cell);
    let px = cxv.y * ONE / cell;
    let pz = czv.y * ONE / cell;
    var pc = 0;
    var ps = 0;
    var ws = 0;
    for (var j = -1; j <= 2; j++) {
        for (var i = -1; i <= 2; i++) {
            let h = hash(jitter, cxv.x + i, 0, czv.x + j);
            let rx = i32(h & 4095u) - 2048;
            let rz = i32((h >> 12u) & 4095u) - 2048;
            let vx = px - i * ONE - rx;
            let vz = pz - j * ONE - rz;
            let d2 = (vx * vx >> 12u) + (vz * vz >> 12u);
            let w = gauss_weight(d2);
            if (w == 0) {
                continue;
            }
            let across = (vx * -dz + vz * dx) >> 12u;
            let sc = sin_cos((across * 7 / 10) * TAU_Q / ONE + QUARTER);
            pc += sc.y * w >> 12u;
            ps += sc.x * w >> 12u;
            ws += w;
        }
    }
    if (ws == 0) {
        return vec2<i32>(0, 0);
    }
    var ic = clamp(pc * ONE / ws, -8192, 8192);
    var isn = clamp(ps * ONE / ws, -8192, 8192);
    let mag = i32(isqrt(u32(ic * ic + isn * isn)));
    if (mag >= 8) {
        let scaled = min(mag * 2, ONE);
        ic = ic * scaled / mag;
        isn = isn * scaled / mag;
    }
    return vec2<i32>(ic, isn);
}

fn column_height(s: u32, x: i32, z: i32, height: i32, width: i32) -> i32 {
    return range_shape(s, x, z, width) * height >> 12u;
}

fn hillside(s: u32, x: i32, z: i32, height: i32, width: i32, base: i32, step: i32) -> vec3<i32> {
    let px = column_height(s, x + step, z, height, width);
    let nx = column_height(s, x - step, z, height, width);
    let pz = column_height(s, x, z + step, height, width);
    let nz = column_height(s, x, z - step, height, width);
    let sx = (px - nx) * ONE / (step * 2);
    let sz = (pz - nz) * ONE / (step * 2);
    var drop = 0;
    var dx = 0;
    var dz = 0;
    if (base - px > drop) { drop = base - px; dx = -step; dz = 0; }
    if (base - nx > drop) { drop = base - nx; dx = step; dz = 0; }
    if (base - pz > drop) { drop = base - pz; dx = 0; dz = -step; }
    if (base - nz > drop) { drop = base - nz; dx = 0; dz = step; }
    let sided = min(max(drop, 0) * ONE / step, 8 * ONE);
    let central = i32(isqrt(u32(min(abs(sx), 8 * ONE)) * u32(min(abs(sx), 8 * ONE)) + u32(min(abs(sz), 8 * ONE)) * u32(min(abs(sz), 8 * ONE))));
    var up = unit(sx, sz);
    if (central < sided / 2) {
        up = unit(dx, dz);
    }
    return vec3<i32>(up.x, up.y, max(central, sided));
}

fn eroded(s: u32, x: i32, z: i32, height0: i32, scale0: i32, gain0: i32, gully0: i32) -> i32 {
    let height = clamp(height0, 0, 4096 * 16);
    let scale = clamp(scale0, 1, 65536);
    let width = clamp(scale * 200 / 45, 64, (1 << 20) - 1);
    if (height == 0) {
        return 0;
    }
    let base = column_height(s, x, z, height, width);
    let slope = hillside(s, x, z, height, width, base, 4 * 16);
    var gx = slope.x * 7 / 10;
    var gz = slope.y * 7 / 10;
    let slope_len = slope.z;
    var fade = clamp((base - height / 2) * ONE / max(height * 3 / 10, 1), -ONE, ONE);
    var mask = ease_out(smooth_start(slope_len, 2048));
    let gain = clamp(gain0, 0, ONE * 4);
    let gully = clamp(gully0, 0, ONE * 4);
    var cell = max(scale * 7 / 10, 4 * 16);
    var strength = (scale * gain) >> 12u;
    var round_mul = 1;
    var delta = 0;
    var magnitude = 0;
    for (var octave = 0; octave < 5; octave++) {
        let dir = unit(gx, gz);
        let g = stripes(s, x, z, cell, dir.x, dir.y);
        let faded = (fade * (ONE - mask) + ((g.x * gully) >> 12u) * mask) >> 12u;
        delta += faded * strength >> 12u;
        magnitude += strength;
        fade = faded;
        let sgn = select(select(0, -1, g.y < 0), 1, g.y > 0);
        gx += (dir.y * sgn * 2830) >> 12u;
        gz += (-dir.x * sgn * 2830) >> 12u;
        let rounding = clamp(g.x + ONE / 2, 0, ONE) * round_mul / 10;
        let new_mask = ease_out(smooth_start(abs(g.y) * 5 / 4, rounding * 5 / 4));
        mask = pow_inv_3_2(mask) * new_mask >> 12u;
        cell /= 2;
        strength /= 2;
        round_mul *= 2;
        if (cell < 2 * 16) {
            break;
        }
    }
    delta -= magnitude * 65 / 100;
    let shore = min(8 * 16, base);
    return max(max(base + delta, shore), 0);
}

fn erode(s: u32, x: i32, z: i32, height0: i32, scale0: i32, gain0: i32, gully0: i32) -> i32 {
    let step = 4 * 16;
    let dx = div_floor(x, step);
    let dz = div_floor(z, step);
    let x0 = dx.x * step;
    let z0 = dz.x * step;
    var h: array<i32, 4>;
    for (var i = 0; i < 4; i++) {
        h[i] = eroded(s, x0 + step * (i & 1), z0 + step * (i >> 1), height0, scale0, gain0, gully0);
    }
    let a = h[0] * (step - dx.y) + h[1] * dx.y;
    let b = h[2] * (step - dx.y) + h[3] * dx.y;
    return (a * (step - dz.y) + b * dz.y) / (step * step);
}

// The expression of `len` steps from word `at` at (x, z), as `server::terrain::Expr::eval`;
// `fv` holds the fields computed so far.
fn eval(at: u32, len: u32, x: i32, z: i32, fv: ptr<function, array<i32, LIMIT_FIELDS>>) -> i32 {
    var st: array<i32, LIMIT_DEPTH>;
    var sp = 0u;
    for (var i = 0u; i < len; i++) {
        let m = at + i * WORDS_STEP;
        let kind = u32(desc[m]);
        var v = 0;
        switch (kind) {
            case EXPR_CONST: { v = desc[m + 2u]; }
            case EXPR_X: { v = x; }
            case EXPR_Z: { v = z; }
            case EXPR_FIELD: { v = (*fv)[u32(desc[m + 2u])]; }
            case EXPR_ABS: {
                sp -= 1u;
                v = abs(st[sp]);
            }
            case EXPR_RAMP: {
                sp -= 1u;
                v = ramp(st[sp], desc[m + 2u], desc[m + 3u]);
            }
            case EXPR_NOISE: {
                sp -= 2u;
                v = fbm(bitcast<u32>(desc[m + 1u]), st[sp], st[sp + 1u], desc[m + 2u], u32(desc[m + 3u]));
            }
            case EXPR_SITE: {
                sp -= 2u;
                v = site(bitcast<u32>(desc[m + 1u]), st[sp], st[sp + 1u], desc[m + 2u], desc[m + 3u], desc[m + 4u]);
            }
            case EXPR_ERODE: {
                sp -= 3u;
                // chiacraft (Weft perf): only compiled in where the content has an ERODE step.
                if TERRAIN_ERODE {
                    v = erode(bitcast<u32>(desc[m + 1u]), st[sp], st[sp + 1u], st[sp + 2u], desc[m + 2u], desc[m + 3u], desc[m + 4u]);
                }
            }
            default: {
                sp -= 2u;
                let l = st[sp];
                let r = st[sp + 1u];
                switch (kind) {
                    case EXPR_ADD: { v = l + r; }
                    case EXPR_SUB: { v = l - r; }
                    case EXPR_MUL: { v = (clamp(l, -46340, 46340) * clamp(r, -46340, 46340)) >> 12u; }
                    case EXPR_DIV: {
                        if (r != 0) {
                            v = l / r;
                        }
                    }
                    case EXPR_REM: { v = div_floor(l, max(r, 1)).y; }
                    case EXPR_MIN: { v = min(l, r); }
                    default: { v = max(l, r); }
                }
            }
        }
        st[sp] = v;
        sp += 1u;
    }
    if (sp == 0u) {
        return 0;
    }
    return st[0];
}

struct Column {
    height: i32,
    biome: i32,
    rule: i32,
}

// Column at block (`bx`, `bz`).
fn column(bx: i32, bz: i32) -> Column {
    return column_at(bx, bz, NO_CUSTOM, 0u, 0u);
}

// chiacraft (gpu-land tiles, `core:terrain_check`): set by `column_at` when a GPU landform's
// height differed from the CPU-made one the job carried (`params.land` 3).
var<private> land_differs: bool = false;
// chiacraft (gpu-land tiles, `core:terrain_check`): the last such column's point word (`ci`), the
// GPU's height and the CPU's (written after the flag, so a log can name the sample).
var<private> land_diff: vec3<i32> = vec3<i32>(0, 0, 0);

// chiacraft: none of the job's words hold CPU-made heights (`column_at`).
const NO_CUSTOM: u32 = 0xffffffffu;

// Column at block (`bx`, `bz`). chiacraft: a feature made on the CPU (`Feature::custom`, mods'
// code) takes its height from the job's words from `base`, `per` of them per such feature, the
// column's at `ci`.
fn column_at(bx: i32, bz: i32, base: u32, per: u32, ci: u32) -> Column {
    let x = bx * 16;
    let z = bz * 16;
    var fv: array<i32, LIMIT_FIELDS>;
    let nfi = u32(desc[D_FIELDS]);
    let fio = u32(desc[D_FIELD_OFF]);
    for (var i = 0u; i < nfi; i++) {
        let f = fio + i * WORDS_FIELD;
        fv[i] = eval(u32(desc[f]), u32(desc[f + 1u]), x, z, &fv);
    }
    var h = desc[D_BASE];
    let nf = u32(desc[D_FEATURES]);
    let fo = u32(desc[D_FEAT_OFF]);
    for (var i = 0u; i < nf; i++) {
        let f = fo + i * WORDS_FEATURE;
        var w = ONE;
        if (desc[f + 3u] > 0) {
            w = min(eval(u32(desc[f + 2u]), u32(desc[f + 3u]), x, z, &fv), ONE);
        }
        if (w > 0) {
            var fh = 0;
            if (desc[f + 5u] == 0 && base != NO_CUSTOM && params.land != 0u) {
                // chiacraft (gpu-land): the landform made here, from its column's tables (their
                // start in the job's word after the CPU-made heights; -1: none, 0 added).
                // chiacraft (gpu-land tiles): `params.land` 2 or 3, a word per point (`ci`).
                var ti = base + params.custom * per;
                if (params.land >= 2u) {
                    ti += ci;
                }
                let t = jobs[ti];
                if (t >= 0 && u32(t) < arrayLength(&jobs)) {
                    fh = gpu_landform(x, z, h, u32(t));
                }
                // chiacraft (gpu-land tiles, `core:terrain_check`): 3, its CPU-made height is
                // carried too: kept, and a difference noted (`land_differs`).
                if (params.land == 3u && desc[f + 4u] >= 0) {
                    let cpu = jobs[base + u32(desc[f + 4u]) * per + ci];
                    if (cpu != fh) {
                        land_differs = true;
                        land_diff = vec3<i32>(i32(ci), fh, cpu);
                    }
                    fh = cpu;
                }
            } else if (desc[f + 4u] >= 0 && base != NO_CUSTOM) {
                fh = jobs[base + u32(desc[f + 4u]) * per + ci];
            } else {
                fh = eval(u32(desc[f]), u32(desc[f + 1u]), x, z, &fv);
            }
            h += (w * clamp(fh, -262144, 262144)) >> 12u;
        }
    }
    let height = h >> 4u;
    let nr = u32(desc[D_RULES]);
    let ro = u32(desc[D_RULE_OFF]);
    var rule = i32(nr) - 1;
    if (nr == 0u) {
        rule = 0;
    }
    for (var i = 0u; i < nr; i++) {
        let r = ro + i * WORDS_RULE;
        var ok = height >= desc[r + 1u] && height <= desc[r + 2u];
        for (var k = 0u; ok && k < u32(desc[r + 4u]); k++) {
            let c = u32(desc[r + 3u]) + k * WORDS_COND;
            // chiacraft (terrain-wins): the field cooled by the height above `c + 4` (`Cond::value`).
            let up = clamp(height - desc[c + 4u], -32767, 32767);
            let v = fv[u32(desc[c])] - ((desc[c + 3u] * up) >> 8u);
            ok = v >= desc[c + 1u] && v < desc[c + 2u];
        }
        if (ok) {
            rule = i32(i);
            break;
        }
    }
    var biome = 0;
    if (u32(rule) < nr) {
        biome = desc[ro + u32(rule) * WORDS_RULE];
    }
    return Column(height, biome, rule);
}

fn cave_node(x0: i32, y0: i32, z0: i32) -> vec2<i32> {
    let x = x0 * 16;
    let y = y0 * 16;
    let z = z0 * 16;
    // The two spaghetti noises, then the cheese one, from one `perlin3` call site (NVIDIA
    // inlines every call site).
    var n: vec3<i32>;
    for (var i = 0u; i < 3u; i++) {
        let cheese = i == 2u;
        let across = select(48 * 16, 90 * 16, cheese);
        n[i] = perlin3(seed(select(select(S_C1, S_C2, i == 1u), S_C3, cheese)), x, y, z, across, select(32 * 16, 50 * 16, cheese), across);
    }
    let spaghetti = 328 - (abs(n.x) + abs(n.y));
    return vec2<i32>(spaghetti, n.z - 1720);
}

fn carves(tunnel: bool, cavern: i32, closed: i32, depth: i32) -> bool {
    let d = clamp(depth, -(1 << 16), 1 << 16);
    let near = max(ONE - d * ONE / (12 * 16), 0);
    let pit = max(ONE - d * ONE / (24 * 16), 0);
    let need = ((((closed * 1024) >> 12u) * near) >> 12u) - (((((ONE - closed) * 492) >> 12u) * pit) >> 12u);
    return tunnel || cavern > need;
}

// 0 nothing, 1 lava, 2 stone.
fn lake(wy: i32) -> i32 {
    let band = div_floor(wy, 64).x;
    let h = hash(seed(S_LAKE), 0, band, 0);
    if ((h & 1u) == 0u) {
        return 0;
    }
    let level = band * 64 + 16 + i32((h >> 8u) % 32u);
    let d = level - wy;
    if (d >= 1 && d <= 4) {
        return 1;
    }
    if (d >= 5 && d <= 6) {
        return 2;
    }
    return 0;
}

fn cavern_roof(x: i32, z: i32) -> i32 {
    return ramp(perlin2(seed(S_C4), x * 16, z * 16, 120 * 16), 1638, 1024);
}

var<workgroup> col_h: array<i32, 256>;
var<workgroup> col_biome: array<i32, 256>;
var<workgroup> col_rule: array<i32, 256>;
// chiacraft: each column's `cavern_roof`, once per column rather than per block.
var<workgroup> col_closed: array<i32, 256>;
var<workgroup> biomes: array<i32, 256>;
var<workgroup> corners: array<i32, 25>;
var<workgroup> nodes: array<vec2<i32>, 125>;
var<workgroup> max_h: atomic<i32>;

fn node(gy: u32, gz: u32, gx: u32, k: u32) -> i32 {
    let n = nodes[(gy * 5u + gz) * 5u + gx];
    return select(n.y, n.x, k == 0u);
}

// Trilinear blend at (x, y, z) inside the cube, as `server::terrain::interpolate`.
fn field(x: u32, y: u32, z: u32, k: u32) -> i32 {
    let fx = i32(x % 4u) * 1024;
    let fy = i32(y % 4u) * 1024;
    let fz = i32(z % 4u) * 1024;
    let gx = x / 4u;
    let gy = y / 4u;
    let gz = z / 4u;
    let a = lerp(lerp(node(gy, gz, gx, k), node(gy, gz, gx + 1u, k), fx), lerp(node(gy, gz + 1u, gx, k), node(gy, gz + 1u, gx + 1u, k), fx), fz);
    let b = lerp(lerp(node(gy + 1u, gz, gx, k), node(gy + 1u, gz, gx + 1u, k), fx), lerp(node(gy + 1u, gz + 1u, gx, k), node(gy + 1u, gz + 1u, gx + 1u, k), fx), fz);
    return lerp(a, b, fy);
}

fn surface(x: u32, z: u32) -> i32 {
    let cx = x / 4u;
    let cz = z / 4u;
    let fx = i32(x % 4u);
    let fz = i32(z % 4u);
    let c00 = corners[cz * 5u + cx];
    let c10 = corners[cz * 5u + cx + 1u];
    let c01 = corners[(cz + 1u) * 5u + cx];
    let c11 = corners[(cz + 1u) * 5u + cx + 1u];
    return (c00 * (4 - fx) + c10 * fx) * (4 - fz) + (c01 * (4 - fx) + c11 * fx) * fz;
}

fn lerp2(a: vec2<i32>, b: vec2<i32>, t: i32) -> vec2<i32> {
    return vec2<i32>(lerp(a.x, b.x, t), lerp(a.y, b.y, t));
}

fn cave_plane(grid: vec2<i32>, y: i32, weight: vec2<i32>) -> vec2<i32> {
    let x = grid.x;
    let z = grid.y;
    // The four corners from one `cave_node` call site: (x, z), (x + 4, z), (x, z + 4), (x + 4, z + 4).
    var c: array<vec2<i32>, 4>;
    for (var i = 0u; i < 4u; i++) {
        c[i] = cave_node(x + select(0, 4, (i & 1u) == 1u), y, z + select(0, 4, i >= 2u));
    }
    let a = lerp2(c[0], c[1], weight.x);
    let b = lerp2(c[2], c[3], weight.x);
    return lerp2(a, b, weight.y);
}

// Keep the lattice planes while walking down a column. Return the solid floor and roof.
// For an open cut the search stops at the first solid block.
fn lod_cave(x: i32, z: i32, ground: i32, hi: i32, exposed: i32, lo: i32, cut: bool) -> vec3<i32> {
    let grid = vec2(div_floor(x, 4).x, div_floor(z, 4).x) * 4;
    let weight = (vec2(x, z) - grid) * 1024;
    let closed = cavern_roof(x, z);
    let first = div_floor(hi, 4).x * 4 + 4;
    let last = div_floor(lo, 4).x * 4;
    var upper = vec2(0);
    var roof = hi + 1;
    for (var plane = first; plane >= last; plane -= 4) {
        let lower = cave_plane(grid, plane, weight);
        if plane != first {
            for (var y = min(hi, plane + 3); y >= plane && y >= lo; y -= 1) {
                // Once past the lip, only continue tracing a gap that opens above it.
                if y < exposed && roof <= exposed {
                    return vec3(0);
                }
                let n = lerp2(lower, upper, (y - plane) * 1024);
                let carved = carves(n.x > 0, n.y, closed, ground - y * 16);
                if !carved || (y >= desc[D_LAVA_FROM] && y < desc[D_LAVA_TO] && lake(y) != 0) {
                    if cut || roof - y >= 4 {
                        return vec3(y, roof, 1);
                    }
                    roof = y;
                }
            }
        }
        upper = lower;
    }
    return select(vec3(0), vec3(lo, roof, 0), cut || roof - lo >= 4);
}

// The block at local (x, y, z) of column `i`, as `Terrain::generate`.
fn block(x: u32, y: u32, z: u32, ox: i32, oy: i32, oz: i32, cave: bool) -> u32 {
    let i = z * 16u + x;
    let h = col_h[i];
    let nr = u32(desc[D_RULES]);
    let stone = desc[D_STONE];
    var sea = -2147483647 - 1;
    if (desc[D_HAS_SEA] != 0) {
        sea = desc[D_SEA];
    }
    let water = desc[D_WATER];
    var top = stone;
    var filler = stone;
    var depth = 0;
    var under_b = -1;
    var under_n = 0;
    var ice = -1;
    var bare = false;
    let ri = u32(col_rule[i]);
    if (ri < nr) {
        let r = u32(desc[D_RULE_OFF]) + ri * WORDS_RULE;
        if (desc[r + 13u] != 0 && h > desc[r + 14u]) {
            bare = true;
        }
        if (desc[r + 5u] >= 0) {
            top = desc[r + 5u];
        }
        if (desc[r + 10u] >= 0 && h < desc[r + 11u]) {
            top = desc[r + 10u];
        }
        if (desc[r + 6u] >= 0) {
            filler = desc[r + 6u];
        }
        depth = desc[r + 7u];
        under_b = desc[r + 8u];
        under_n = desc[r + 9u];
        ice = desc[r + 12u];
    }
    let wy = oy + i32(y);
    var s = 0;
    if (wy > h) {
        if (wy <= sea) {
            if (wy == sea && ice >= 0) {
                s = ice;
            } else {
                s = water;
            }
        }
    } else if (bare) {
        s = stone;
    } else if (wy == h) {
        s = top;
    } else if (wy >= h - depth) {
        if (under_b >= 0 && wy < h - depth + under_n) {
            s = under_b;
        } else {
            s = filler;
        }
    } else {
        s = stone;
    }
    if (cave && wy <= h && !(h <= sea && wy > h - 4)) {
        let tunnel = field(x, y, z, 0u) > 0;
        let cavern = field(x, y, z, 1u);
        let closed = col_closed[i];
        if (carves(tunnel, cavern, closed, surface(x, z) - wy * 16)) {
            let l = lake(wy);
            let in_band = wy >= desc[D_LAVA_FROM] && wy < desc[D_LAVA_TO];
            if (l == 1 && in_band) {
                s = desc[D_LAVA];
            } else if (l == 2 && in_band) {
                s = stone;
            } else {
                s = 0;
            }
        }
    }
    return u32(s);
}

// chiacraft: where cube column `k` of the batch keeps its columns (`WORDS_COLUMN`), after the
// cubes' outputs.
fn column_words(k: u32) -> u32 {
    return params.cubes * WORDS_OUT + k * WORDS_COLUMN;
}

// chiacraft: one workgroup per cube column of the batch (the column list follows the cubes' jobs):
// its 256 columns, 25 corners and cavern roofs, worked out once for every cube of the column
// stack instead of once per cube (they cost most of a cube: the description's continents, rivers
// and feature heights). The same `column_at` and `cavern_roof`, so the same bits.
@compute @workgroup_size(256)
fn columns(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) t: u32) {
    let k = wg.x;
    let stride = 4u + params.custom * WORDS_CUSTOM + params.land;
    let job = u32(jobs[params.cubes * stride + k]) * stride;
    let ox = jobs[job] * 16;
    let oz = jobs[job + 2u] * 16;
    if (t == 0u) {
        atomicStore(&max_h, -2147483647 - 1);
    }
    workgroupBarrier();
    let x = ox + i32(t % 16u);
    let z = oz + i32(t / 16u);
    // chiacraft (terrain-one-column, Weft perf): its column and, for the first 25 threads, a corner
    // from one call of `column_at` in a loop: NVIDIA inlines each call, the landform with it.
    var c: Column;
    var corner = 0;
    for (var i = 0u; i < select(1u, 2u, t < 25u); i++) {
        let at = select(vec3(x, z, i32(t)), vec3(ox + i32(t % 5u) * 4, oz + i32(t / 5u) * 4, i32(256u + t)), i == 1u);
        let r = column_at(at.x, at.y, job + 4u, WORDS_CUSTOM, u32(at.z));
        if (i == 0u) {
            c = r;
        } else {
            corner = r.height;
        }
    }
    let o = column_words(k);
    outp[o + t] = bitcast<u32>(c.height);
    outp[o + 256u + t] = (u32(c.biome) & 65535u) | (u32(c.rule) << 16u);
    var closed = 0;
    if (desc[D_HAS_CAVES] != 0) {
        closed = cavern_roof(x, z);
    }
    outp[o + 512u + t] = bitcast<u32>(closed);
    atomicMax(&max_h, c.height);
    if (t < 25u) {
        outp[o + 768u + t] = bitcast<u32>(corner);
    }
    workgroupBarrier();
    if (t == 0u) {
        outp[o + 793u] = bitcast<u32>(atomicLoad(&max_h));
    }
}

// chiacraft (G2, GPU ores): `weft_noise::hash` and `unit`, u64 as vec2(low, high).
fn mul32(a: u32, b: u32) -> vec2<u32> {
    let a0 = a & 0xffffu;
    let a1 = a >> 16u;
    let b0 = b & 0xffffu;
    let b1 = b >> 16u;
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let mid = (p00 >> 16u) + (p01 & 0xffffu) + (p10 & 0xffffu);
    return vec2<u32>((p00 & 0xffffu) | (mid << 16u), a1 * b1 + (p01 >> 16u) + (p10 >> 16u) + (mid >> 16u));
}

fn mul64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let l = mul32(a.x, b.x);
    return vec2<u32>(l.x, l.y + a.x * b.y + a.y * b.x);
}

// `a >> n` for 0 < n < 32.
fn shr64(a: vec2<u32>, n: u32) -> vec2<u32> {
    return vec2<u32>((a.x >> n) | (a.y << (32u - n)), a.y >> n);
}

// An i32 as the i64 (sign-extended) the CPU passes.
fn wide(v: i32) -> vec2<u32> {
    return vec2<u32>(bitcast<u32>(v), select(0u, 0xffffffffu, v < 0));
}

fn hash64(s: vec2<u32>, x: i32, y: i32, z: i32) -> vec2<u32> {
    var h = s ^ mul64(wide(x), vec2<u32>(0x7F4A7C15u, 0x9E3779B9u));
    h ^= mul64(wide(y), vec2<u32>(0x27D4EB4Fu, 0xC2B2AE3Du));
    h ^= mul64(wide(z), vec2<u32>(0x9E3779F9u, 0x165667B1u));
    h = mul64(h ^ shr64(h, 30u), vec2<u32>(0x1CE4E5B9u, 0xBF58476Du));
    h = mul64(h ^ shr64(h, 27u), vec2<u32>(0x133111EBu, 0x94D049BBu));
    return h ^ shr64(h, 31u);
}

// `weft_noise::unit(h) < t`, with `t` the threshold `features::unit_threshold` made.
fn unit_under(h: vec2<u32>, t: vec2<u32>) -> bool {
    let q = shr64(h, 11u);
    return q.y < t.y || (q.y == t.y && q.x < t.x);
}

// `h % 3` of a u64 (2^32 is 1 modulo 3).
fn mod3(h: vec2<u32>) -> i32 {
    return i32((h.x % 3u + h.y % 3u) % 3u);
}

fn desc2(at: u32) -> vec2<u32> {
    return vec2<u32>(bitcast<u32>(desc[at]), bitcast<u32>(desc[at + 1u]));
}

// A cube's block at local cell `i` (`world::cube::index`).
fn cube_block(out: u32, i: u32) -> u32 {
    return (outp[out + i / 2u] >> ((i & 1u) * 16u)) & 0xffffu;
}

fn cube_cell(l: vec3<i32>) -> u32 {
    return u32((l.y * 16 + l.z) * 16 + l.x);
}

fn in_cube(l: vec3<i32>) -> bool {
    return all(l >= vec3<i32>(0)) && all(l < vec3<i32>(16));
}

// The cells each ore (up to 8) puts its block in, a bit each, ore after ore.
var<workgroup> ore_marks: array<atomic<u32>, 1024>;
// The ores that may take a cell of the cube, a bit each.
var<workgroup> ore_any: atomic<u32>;
// Whether the cube may take ores (not all air), the same for the whole workgroup.
var<workgroup> ore_go: u32;

// chiacraft (G2): the dimension's first ore veins (`features::gpu_ores`) put into the cube made at
// `out`, as `features::CubeGen::per_cube` and `write_cell` put them one after another. None takes a
// block one before it puts (`gpu_ores`), so each one's cells are marked against the blocks as
// generated, every start of every ore at once, and a cell takes the block of the first ore that
// marked it: what placing them in order leaves. Within one ore a cell takes its block if any start
// puts it there (they all put the same block). Ores never make or take air, so the air beside a
// cell is the cube's own, as on the CPU.
fn ores(out: u32, o: vec3<i32>, t: u32) {
    let n = u32(desc[D_ORES]);
    let base = u32(desc[D_ORE_OFF]);
    if (t == 0u) {
        atomicStore(&ore_any, 0u);
    }
    for (var w = t; w < n * 128u; w += 256u) {
        atomicStore(&ore_marks[w], 0u);
    }
    workgroupBarrier();
    // Which ores could take any cell here (a cube with none of their stone is left alone).
    var any = 0u;
    for (var i = t * 16u; i < t * 16u + 16u; i++) {
        let here = cube_block(out, i);
        for (var fi = 0u; fi < n; fi++) {
            let takes = u32(desc[base + fi * WORDS_ORE + 12u]);
            any |= ((bitcast<u32>(desc[takes + here / 32u]) >> (here % 32u)) & 1u) << fi;
        }
    }
    if (any != 0u) {
        atomicOr(&ore_any, any);
    }
    let live = workgroupUniformLoad(&ore_any);
    if (live == 0u) {
        return;
    }
    // Every ore's starts round the cube, one list.
    let pos = o / 16;
    var total = 0u;
    for (var fi = 0u; fi < n; fi++) {
        total += 27u * u32(desc[base + fi * WORDS_ORE]);
    }
    for (var k = t; k < total; k += 256u) {
        var fi = 0u;
        var kk = k;
        loop {
            let c = 27u * u32(desc[base + fi * WORDS_ORE]);
            if (kk < c) {
                break;
            }
            kk -= c;
            fi += 1u;
        }
        let r = base + fi * WORDS_ORE;
        // Out of its heights' reach, or nothing of its here.
        if (((live >> fi) & 1u) == 0u || o.y > desc[r + 4u] || o.y + 15 < desc[r + 3u]) {
            continue;
        }
        let tries = u32(desc[r]);
        let y0 = desc[r + 1u];
        let y1 = desc[r + 2u];
        let reach = desc[r + 5u];
        let size = desc[r + 6u];
        let seed = desc2(r + 7u);
        let exposed = desc2(r + 9u);
        let takes = u32(desc[r + 12u]);
        let weights = desc[r + 13u];
        let v = i32(kk % tries);
        let nb = kk / tries;
        let nx = pos.x + i32(nb % 3u) - 1;
        let ny = pos.y + i32((nb / 3u) % 3u) - 1;
        let nz = pos.z + i32(nb / 9u) - 1;
        let h = hash64(seed, nx, ny * 31 + v, nz);
        let start = vec3<i32>(nx * 16 + i32(h.x % 16u), ny * 16 + i32((h.x >> 4u) % 16u), nz * 16 + i32((h.x >> 8u) % 16u));
        let d = max(o - start, start - o - vec3<i32>(15));
        let far = max(d.x, max(d.y, d.z));
        if (start.y > y1 || start.y < y0 || far > reach) {
            continue;
        }
        if (weights >= 0) {
            let w = u32(weights) + u32(start.y - y0) * 2u;
            if (!unit_under(hash64(h, 7, 7, 7), desc2(w))) {
                continue;
            }
        }
        var p = start;
        for (var s = 0; s < size; s++) {
            let hk = hash64(h, s, 0, 0);
            p += vec3<i32>(mod3(hk) - 1, mod3(shr64(hk, 2u)) - 1, mod3(shr64(hk, 4u)) - 1);
            let dp = abs(p - start);
            if (max(dp.x, max(dp.y, dp.z)) > reach) {
                continue;
            }
            let l = p - o;
            if (!in_cube(l)) {
                continue;
            }
            let i = cube_cell(l);
            let here = cube_block(out, i);
            if (((bitcast<u32>(desc[takes + here / 32u]) >> (here % 32u)) & 1u) == 0u) {
                continue;
            }
            if (exposed.x != 0u || exposed.y != 0u) {
                var air = false;
                for (var a = 0u; a < 6u; a++) {
                    var e = vec3<i32>(0);
                    e[a / 2u] = select(1, -1, (a & 1u) == 0u);
                    let la = l + e;
                    if (in_cube(la) && cube_block(out, cube_cell(la)) == 0u) {
                        air = true;
                    }
                }
                if (air && unit_under(hash64(h, p.x, p.y, p.z), exposed)) {
                    continue;
                }
            }
            atomicOr(&ore_marks[fi * 128u + i / 32u], 1u << (i % 32u));
        }
    }
    workgroupBarrier();
    // Each thread its 8 words (16 cells) of the cube: the first ore that marked a cell.
    for (var j = 0u; j < 8u; j++) {
        let wi = t * 8u + j;
        var word = outp[out + wi];
        var changed = false;
        for (var h = 0u; h < 2u; h++) {
            let i = wi * 2u + h;
            for (var fi = 0u; fi < n; fi++) {
                if (((atomicLoad(&ore_marks[fi * 128u + i / 32u]) >> (i % 32u)) & 1u) != 0u) {
                    let block = u32(desc[base + fi * WORDS_ORE + 11u]) & 0xffffu;
                    word = (word & ~(0xffffu << (h * 16u))) | (block << (h * 16u));
                    changed = true;
                    break;
                }
            }
        }
        if (changed) {
            outp[out + wi] = word;
        }
    }
}

@compute @workgroup_size(256)
fn generate(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) t: u32) {
    let cube = wg.x;
    if (cube >= params.cubes) {
        return;
    }
    let job = cube * (4u + params.custom * WORDS_CUSTOM + params.land);
    let ox = jobs[job] * 16;
    let oy = jobs[job + 1u] * 16;
    let oz = jobs[job + 2u] * 16;
    // chiacraft: the cube column's columns from the `columns` pass.
    let co = column_words(u32(jobs[job + 3u]));
    let height = bitcast<i32>(outp[co + t]);
    let biome_rule = outp[co + 256u + t];
    let c = Column(height, i32(biome_rule & 65535u), i32(biome_rule >> 16u));
    col_h[t] = c.height;
    col_biome[t] = c.biome;
    col_rule[t] = c.rule;
    col_closed[t] = bitcast<i32>(outp[co + 512u + t]);
    if (t < 25u) {
        corners[t] = bitcast<i32>(outp[co + 768u + t]);
    }
    let mh = bitcast<i32>(outp[co + 793u]);
    var sea = -2147483647 - 1;
    if (desc[D_HAS_SEA] != 0) {
        sea = desc[D_SEA];
    }
    // chiacraft: a cube over every column and the sea is air: no cave grid, no blocks worked out
    // (the CPU's `generate` stops 16 higher, with the same air).
    let empty = oy > max(mh, sea);
    let cave = desc[D_HAS_CAVES] != 0 && oy <= mh && !empty;
    if (cave && t < 125u) {
        nodes[t] = cave_node(ox + i32(t % 5u) * 4, oy + i32(t / 25u) * 4, oz + i32((t / 5u) % 5u) * 4);
    }
    workgroupBarrier();
    let out = cube * WORDS_OUT;
    // Biome per column: a cave biome deep enough under it, else the column's.
    var biome = c.biome;
    let ncb = u32(desc[D_CAVE_BIOMES]);
    let cbo = u32(desc[D_CAVE_OFF]);
    for (var k = 0u; k < ncb; k++) {
        let b = cbo + k * WORDS_CAVE;
        if (oy + 15 < c.height - desc[b + 1u] &&
            (desc[b + 3u] <= -ONE ||
            perlin3(bitcast<u32>(desc[b + 4u]), (ox + i32(t % 16u)) * 16, (oy + 8) * 16, (oz + i32(t / 16u)) * 16, desc[b + 2u], desc[b + 2u], desc[b + 2u]) > desc[b + 3u])) {
            biome = desc[b];
            break;
        }
    }
    biomes[t] = biome;
    outp[out + OUT_HEIGHTS + t] = bitcast<u32>(c.height);
    workgroupBarrier();
    if (t < 128u) {
        outp[out + OUT_BIOMES + t] = u32(biomes[t * 2u]) | (u32(biomes[t * 2u + 1u]) << 16u);
        outp[out + OUT_COLUMN_BIOMES + t] = u32(col_biome[t * 2u]) | (u32(col_biome[t * 2u + 1u]) << 16u);
    }
    // chiacraft: every thread on the blocks, a pair of columns and half their height each (only
    // half the threads worked before).
    let p = t % 128u;
    let z = p / 8u;
    let x = (p % 8u) * 2u;
    let y0 = (t / 128u) * 8u;
    for (var y = y0; y < y0 + 8u; y++) {
        var a = 0u;
        var b = 0u;
        if (!empty) {
            a = block(x, y, z, ox, oy, oz, cave);
            b = block(x + 1u, y, z, ox, oy, oz, cave);
        }
        outp[out + ((y * 16u + z) * 16u + x) / 2u] = a | (b << 16u);
    }
    // chiacraft (G2): the ores the GPU puts, once every block is written.
    if (desc[D_ORES] > 0) {
        if (t == 0u) {
            ore_go = select(0u, 1u, !empty);
        }
        storageBarrier();
        if (workgroupUniformLoad(&ore_go) != 0u) {
            ores(out, vec3<i32>(ox, oy, oz), t);
        }
    }
}

// chiacraft: Weft's way, every cube working out its own columns (`core:terrain_columns` off, to compare).
@compute @workgroup_size(256)
fn generate_each(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) t: u32) {
    let cube = wg.x;
    if (cube >= params.cubes) {
        return;
    }
    let job = cube * (4u + params.custom * WORDS_CUSTOM + params.land);
    let ox = jobs[job] * 16;
    let oy = jobs[job + 1u] * 16;
    let oz = jobs[job + 2u] * 16;
    if (t == 0u) {
        atomicStore(&max_h, -2147483647 - 1);
    }
    workgroupBarrier();
    // chiacraft (terrain-one-column, Weft perf): its column and, for the first 25 threads, a corner
    // from one call of `column_at` in a loop: NVIDIA inlines each call, the landform with it.
    var c: Column;
    var corner = 0;
    for (var i = 0u; i < select(1u, 2u, t < 25u); i++) {
        let at = select(vec3(ox + i32(t % 16u), oz + i32(t / 16u), i32(t)), vec3(ox + i32(t % 5u) * 4, oz + i32(t / 5u) * 4, i32(256u + t)), i == 1u);
        let r = column_at(at.x, at.y, job + 4u, WORDS_CUSTOM, u32(at.z));
        if (i == 0u) {
            c = r;
        } else {
            corner = r.height;
        }
    }
    col_h[t] = c.height;
    col_biome[t] = c.biome;
    col_rule[t] = c.rule;
    // chiacraft: `block` reads the cavern roof per column.
    if (desc[D_HAS_CAVES] != 0) {
        col_closed[t] = cavern_roof(ox + i32(t % 16u), oz + i32(t / 16u));
    }
    atomicMax(&max_h, c.height);
    if (t < 25u) {
        corners[t] = corner;
    }
    workgroupBarrier();
    let mh = atomicLoad(&max_h);
    var sea = -2147483647 - 1;
    if (desc[D_HAS_SEA] != 0) {
        sea = desc[D_SEA];
    }
    let cave = desc[D_HAS_CAVES] != 0 && oy <= mh;
    if (cave && t < 125u) {
        nodes[t] = cave_node(ox + i32(t % 5u) * 4, oy + i32(t / 25u) * 4, oz + i32((t / 5u) % 5u) * 4);
    }
    workgroupBarrier();
    let out = cube * WORDS_OUT;
    // Biome per column: a cave biome deep enough under it, else the column's.
    var biome = c.biome;
    let ncb = u32(desc[D_CAVE_BIOMES]);
    let co = u32(desc[D_CAVE_OFF]);
    for (var k = 0u; k < ncb; k++) {
        let b = co + k * WORDS_CAVE;
        if (oy + 15 < c.height - desc[b + 1u] &&
            (desc[b + 3u] <= -ONE ||
            perlin3(bitcast<u32>(desc[b + 4u]), (ox + i32(t % 16u)) * 16, (oy + 8) * 16, (oz + i32(t / 16u)) * 16, desc[b + 2u], desc[b + 2u], desc[b + 2u]) > desc[b + 3u])) {
            biome = desc[b];
            break;
        }
    }
    biomes[t] = biome;
    outp[out + OUT_HEIGHTS + t] = bitcast<u32>(c.height);
    workgroupBarrier();
    if (t < 128u) {
        outp[out + OUT_BIOMES + t] = u32(biomes[t * 2u]) | (u32(biomes[t * 2u + 1u]) << 16u);
        outp[out + OUT_COLUMN_BIOMES + t] = u32(col_biome[t * 2u]) | (u32(col_biome[t * 2u + 1u]) << 16u);
        let z = t / 8u;
        let x = (t % 8u) * 2u;
        let empty = oy > max(mh, sea) + 16;
        for (var y = 0u; y < 16u; y++) {
            var a = 0u;
            var b = 0u;
            if (!empty) {
                a = block(x, y, z, ox, oy, oz, cave);
                b = block(x + 1u, y, z, ox, oy, oz, cave);
            }
            outp[out + ((y * 16u + z) * 16u + x) / 2u] = a | (b << 16u);
        }
    }
    // chiacraft (G2): the ores the GPU puts, once every block is written.
    if (desc[D_ORES] > 0) {
        if (t == 0u) {
            ore_go = select(0u, 1u, !(oy > max(mh, sea) + 16));
        }
        storageBarrier();
        if (workgroupUniformLoad(&ore_go) != 0u) {
            ores(out, vec3<i32>(ox, oy, oz), t);
        }
    }
}

// Different workgroups build different parts of a detailed tile. A dispatch boundary
// makes the full heightfield available to columns which trace a neighboring cave lip.
var<workgroup> lod_corners: array<i32, (LOD_GROUP_SIDE + 1u) * (LOD_GROUP_SIDE + 1u)>;

// chiacraft: a tile's job: its origin, level and one unused, then per CPU-made feature its
// heights at the tile's samples and its cave corners (`LOD_CUSTOM_WORDS`).
const LOD_CUSTOM_WORDS: u32 = LOD_SAMPLES + LOD_CUSTOM_CORNERS * LOD_CUSTOM_CORNERS;

fn lod_job(tile: u32) -> u32 {
    // chiacraft (gpu-land tiles): then a land word per sample and cave corner (`params.land` 2, 3).
    var land = 0u;
    if (params.land >= 2u) {
        land = LOD_CUSTOM_WORDS;
    }
    return tile * (4u + params.custom * LOD_CUSTOM_WORDS + land);
}

// chiacraft (gpu-land tiles, `core:terrain_check`): the tile's check word, after every tile's
// samples and scratch (`terrain_gpu` reads it back).
// Four words a tile: the flag, then `land_diff` (`lod_differs`).
fn lod_check(tile: u32) -> u32 {
    return params.cubes * LOD_SAMPLES * (LOD_WORDS + LOD_SCRATCH_WORDS) + tile * 4u;
}

fn lod_differs(tile: u32) {
    let c = lod_check(tile);
    outp[c] = 1u;
    outp[c + 1u] = bitcast<u32>(land_diff.x);
    outp[c + 2u] = bitcast<u32>(land_diff.y);
    outp[c + 3u] = bitcast<u32>(land_diff.z);
}

fn lod_scratch(tile: u32, k: u32) -> u32 {
    return params.cubes * LOD_SAMPLES * LOD_WORDS + (tile * LOD_SAMPLES + k) * LOD_SCRATCH_WORDS;
}

fn lod_height(scratch: u32, k: u32) -> i32 {
    return bitcast<i32>(outp[scratch + k * LOD_SCRATCH_WORDS]);
}

@compute @workgroup_size(LOD_GROUP_SIDE, LOD_GROUP_SIDE)
fn lod(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lane: u32,
       @builtin(global_invocation_id) id: vec3<u32>) {
    let tile = wg.z;
    let job = lod_job(tile);
    let s = 1 << u32(jobs[job + 2u]);
    let origin = vec2(jobs[job], jobs[job + 1u]);
    // chiacraft: the cave corners' CPU-made heights: a grid every 4 blocks from the tile's first
    // sample (`LOD_CUSTOM_CORNERS` a side, after its samples').
    let corner0 = (origin - i32(LOD_BORDER) * s + s / 2) >> vec2(2u);
    let first = origin + (vec2<i32>(wg.xy * LOD_GROUP_SIDE) - i32(LOD_BORDER)) * s + s / 2;
    let grid = first >> vec2(2u);
    let offset = first & vec2(3);
    let span = ((offset + i32(LOD_GROUP_SIDE - 1u) * min(s, 4)) >> vec2(2u)) + 2;
    let caves = desc[D_HAS_CAVES] != 0;
    // At strides of eight or more each sample already lies on a cave-grid corner.
    let inside = all(id.xy < vec2(LOD_SIDE));
    let k = id.y * LOD_SIDE + id.x;
    let at = origin + (vec2<i32>(id.xy) - i32(LOD_BORDER)) * s + s / 2;
    let bx = at.x;
    let bz = at.y;
    // chiacraft (terrain-one-column, Weft perf): its own sample (lanes inside the tile) and its share
    // of the cave corners from one call of `column_at` in a loop: NVIDIA inlines each call, the
    // landform with it. The sample first, kept for after the barrier.
    var c: Column;
    // chiacraft (lod-morph, `lod::prefilter`, the job's fourth word): each cell's ground the highest
    // of its middle column and its four corners. With caves below 8 blocks a cell the cave corners
    // are those corners; else this group's (`LOD_GROUP_SIDE` + 1 a side, `cell_corners`), their
    // CPU-made heights after the samples', `LOD_SIDE` + 1 a row.
    let cave_corners = caves && s < 8;
    let prefilter = (u32(jobs[job + 3u]) & 1u) != 0u;
    // chiacraft (lod-redesign, 12-10, `core:lod_prefilter_wet`, the fourth word's bit 1): a cell
    // whose middle column lies under the sea keeps its own ground, so a shore corner cannot lift it
    // over the water the finer tiles draw there.
    let prefilter_wet = (u32(jobs[job + 3u]) & 2u) != 0u;
    // chiacraft (lod-redesign, 12-10, `core:lod_wet_shallow`, the fourth word's bits 2-4): with
    // prefilter_wet, a wet middle a shore corner reaches and lying less than this many blocks under the
    // sea is drawn flush at the water line, dry, in its own top (a beach's sand, where a thin strip fell
    // between the cell middles); deeper ones stay water. 0: off.
    let wet_shallow = i32((u32(jobs[job + 3u]) >> 2u) & 7u);
    // chiacraft (lod-redesign, 12-10, `core:lod_surface_own_height`, the fourth word's bit 5): the top,
    // beach-top and bare choice at the middle column's own height, not the raised ground: the prefilter
    // moves the ground, never the surface (a beach by a bank, lifted to its height, lost its sand).
    let surface_own = (u32(jobs[job + 3u]) & 32u) != 0u;
    let cell_corners = prefilter && !cave_corners;
    let cell_side = LOD_GROUP_SIDE + 1u;
    var corners_n = select(0u, u32(span.x * span.y), cave_corners);
    if cell_corners {
        corners_n = cell_side * cell_side;
    }
    var own = inside;
    var n = lane;
    loop {
        var p = vec3(bx, bz, i32(k));
        if (!own) {
            if (n >= corners_n) {
                break;
            }
            if cell_corners {
                let ci = vec2<i32>(wg.xy * LOD_GROUP_SIDE) + vec2(i32(n % cell_side), i32(n / cell_side));
                if any(ci > vec2(i32(LOD_SIDE))) {
                    // Past the tile's last corner: no lane inside reads it.
                    n += LOD_GROUP_SIDE * LOD_GROUP_SIDE;
                    continue;
                }
                p = vec3(origin + (ci - i32(LOD_BORDER)) * s, i32(LOD_SAMPLES + u32(ci.y) * (LOD_SIDE + 1u) + u32(ci.x)));
            } else {
                let cg = grid + vec2(i32(n) % span.x, i32(n) / span.x);
                let g = cg - corner0;
                p = vec3(cg * 4, i32(LOD_SAMPLES + u32(g.y) * LOD_CUSTOM_CORNERS + u32(g.x)));
            }
        }
        let r = column_at(p.x, p.y, job + 4u, LOD_CUSTOM_WORDS, u32(p.z));
        if (own) {
            c = r;
            own = false;
        } else {
            lod_corners[n] = r.height;
            n += LOD_GROUP_SIDE * LOD_GROUP_SIDE;
        }
    }
    if (land_differs) {
        lod_differs(tile);
    }
    workgroupBarrier();
    if (!inside) { return; }
    let nr = u32(desc[D_RULES]);
    let stone = desc[D_STONE];
    var top = stone;
    var under = stone;
    var soil = 0u;
    var over = 0u;
    var open_floor = 0u;
    // chiacraft (lod-morph): the prefiltered ground (see `prefilter` above); the caves below
    // still look from the middle column's own, and an opening they find keeps theirs.
    var high = c.height;
    var wet_raised = false;
    if prefilter {
        var n0 = (id.y % LOD_GROUP_SIDE) * cell_side + id.x % LOD_GROUP_SIDE;
        var row = cell_side;
        if cave_corners {
            let cell = (offset + vec2<i32>(id.xy % vec2(LOD_GROUP_SIDE)) * s) >> vec2(2u);
            n0 = u32(cell.y * span.x + cell.x);
            row = u32(span.x);
        }
        let corners_high = max(max(lod_corners[n0], lod_corners[n0 + 1u]), max(lod_corners[n0 + row], lod_corners[n0 + row + 1u]));
        // chiacraft (lod-redesign, 12-10): a wet middle a shore corner would lift to the sea or over
        // it, marked in the fourth word's top bit (`lod::WET_RAISED`, the far wet probe), whichever rule draws it.
        let wet = desc[D_HAS_SEA] != 0 && c.height < desc[D_SEA];
        wet_raised = wet && corners_high >= desc[D_SEA];
        if !(prefilter_wet && wet) {
            high = max(high, corners_high);
        } else if wet_raised && desc[D_SEA] - c.height < wet_shallow {
            high = desc[D_SEA];
        }
    }
    var y = high;
    let surface_h = select(high, c.height, surface_own);
    let biome = c.biome;
    var ice = -1;
    let ri = u32(c.rule);
    if ri < nr {
        let r = u32(desc[D_RULE_OFF]) + ri * WORDS_RULE;
        let bare = desc[r + 13u] != 0 && surface_h > desc[r + 14u];
        if !bare {
            if desc[r + 5u] >= 0 {
                top = desc[r + 5u];
            }
            if desc[r + 10u] >= 0 && surface_h < desc[r + 11u] {
                top = desc[r + 10u];
            }
            if desc[r + 6u] >= 0 && desc[r + 7u] > 0 {
                under = desc[r + 6u];
                soil = u32(min(desc[r + 7u], 65535));
            }
        }
        ice = desc[r + 12u];
    }
    if desc[D_HAS_SEA] != 0 && y < desc[D_SEA] {
        var surface = desc[D_WATER];
        if ice >= 0 {
            surface = ice;
        }
        over = (u32(desc[D_SEA]) & 65535u) | (u32(surface) << 16u);
    }
    var ground = c.height * 16;
    if caves && (desc[D_HAS_SEA] == 0 || c.height > desc[D_SEA]) {
        if s < 8 {
            let cell = (offset + vec2<i32>(id.xy % vec2(LOD_GROUP_SIDE)) * s) >> vec2(2u);
            let n = u32(cell.y * span.x + cell.x);
            let fx = bx & 3;
            let fz = bz & 3;
            let row = u32(span.x);
            ground = (lod_corners[n] * (4 - fx) + lod_corners[n + 1u] * fx) * (4 - fz)
                + (lod_corners[n + row] * (4 - fx) + lod_corners[n + row + 1u] * fx) * fz;
        }
        let lo = c.height - i32(LOD_CAVE_REACH) * select(1, 2, s == 1);
        let gap = lod_cave(bx, bz, ground, c.height, lo, lo, true);
        if gap.x < c.height {
            open_floor = select(LOD_CAVE_OPEN_FLOOR, 0u, gap.z != 0);
            over = u32(c.height - gap.x);
            y = gap.x;
            top = stone;
            under = stone;
            soil = 0u;
        }
    }
    let o = (tile * LOD_SAMPLES + k) * LOD_WORDS;
    outp[o] = (u32(y) & 65535u) | (u32(top) << 16u);
    outp[o + 1u] = (u32(biome) & 65535u) | (u32(under) << 16u);
    outp[o + 2u] = over;
    outp[o + 3u] = (min(soil, 32767u) << LOD_SOIL_DEPTH_SHIFT) | open_floor | select(0u, 0x80000000u, wet_raised);
    if caves && s <= i32(LOD_CAVE_REACH) {
        let scratch = lod_scratch(tile, k);
        outp[scratch] = bitcast<u32>(y);
        outp[scratch + 1u] = bitcast<u32>(ground);
    }
}

@compute @workgroup_size(LOD_GROUP_SIDE, LOD_GROUP_SIDE)
fn lod_openings(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    let j = id.y;
    if i == 0u || j == 0u || i + 1u >= LOD_SIDE || j + 1u >= LOD_SIDE { return; }
    let tile = id.z;
    let job = lod_job(tile);
    let s = 1 << u32(jobs[job + 2u]);
    if s > i32(LOD_CAVE_REACH) { return; }
    let k = j * LOD_SIDE + i;
    let o = (tile * LOD_SAMPLES + k) * LOD_WORDS;
    let scratch = lod_scratch(tile, 0u);
    let y = lod_height(scratch, k);
    if outp[o + 2u] != 0u || (desc[D_HAS_SEA] != 0 && y <= desc[D_SEA]) { return; }
    let low_x = min(lod_height(scratch, k - 1u), lod_height(scratch, k + 1u));
    let low_z = min(lod_height(scratch, k - LOD_SIDE), lod_height(scratch, k + LOD_SIDE));
    var lip = min(low_x, low_z);
    if s == 1 {
        // Follow the opening into adjacent roofed columns, where the nearest
        // surface is the roof rather than the floor visible through the mouth.
        let at = vec2<i32>(i32(i), i32(j));
        let limit = vec2<i32>(i32(LOD_SIDE) - 1);
        let lip_reach = 6;
        for (var d = -lip_reach; d <= lip_reach; d += 1) {
            let x = clamp(at.x + d, 0, limit.x);
            let z = clamp(at.y + d, 0, limit.y);
            lip = min(lip, min(lod_height(scratch, j * LOD_SIDE + u32(x)), lod_height(scratch, u32(z) * LOD_SIDE + i)));
        }
    }
    let lo = max(y - i32(LOD_CAVE_REACH), lip);
    if y - lo < 4 { return; }
    let bx = jobs[job] + (i32(i) - i32(LOD_BORDER)) * s + s / 2;
    let bz = jobs[job + 1u] + (i32(j) - i32(LOD_BORDER)) * s + s / 2;
    let ground = bitcast<i32>(outp[lod_scratch(tile, k) + 1u]);
    let depth = select(lo, y - 2 * i32(LOD_CAVE_REACH), s == 1);
    let gap = lod_cave(bx, bz, ground, y - 1, lo, depth, false);
    if gap.x < gap.y {
        outp[o + 3u] |= u32(y - gap.x) | (u32(y - gap.y) << LOD_CAVE_ROOF_SHIFT)
            | select(LOD_CAVE_OPEN_FLOOR, 0u, gap.z != 0);
    }
}
