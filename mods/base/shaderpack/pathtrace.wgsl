// ---- path traced lighting (`core:path_traced`, a GPU with ray queries; reports/Path tracing plan.md) ----
//
// M0: after the world's pass, each pixel whose surface is terrain (the ray from the eye meets, at
// the depth the world drew, a block face or distant tile, not water, glass or a model) is lit again
// by tracing: the sun through `rt_sun_soft`, and one bounce ray that either reaches the sky (the
// pack's own sky light there, as the lightmap gives it) or meets a surface, which is then lit as the
// world lights it and lends its colour (light off walls and floors). Our grade stays: the light
// comes from `light_on`, the air from `haze_lit`. Temporal anti-aliasing's history averages the one
// ray a pixel into the picture. Composed by the engine with the world shader's prelude; `pt`,
// `pt_out` and `pt_in` come from it.
//
// What it hands on (the denoisers' interface, v1): per pixel the diffuse light divided by the
// albedo, and the specular light divided by the specular albedo (`pt_env_brdf`), each with the
// distance its ray went (65504: the sky), in `pt_out` three texels a pixel: [0] diffuse, [1]
// specular, both already times the air's transmittance (`haze_lit` is affine in the colour:
// haze(c) = A c + B); [2] B, and a: 0 untraced, 1 traced, 2 a debug view. The composite writes
// diffuse and specular to the engine's images and the picture itself (`pt.mode` 0), or only B
// for a denoiser to add the light onto (1).

const PT_REACH: f32 = 384.0;

fn pt_unpack_rgb(c: u32) -> vec3<f32> {
    return vec3<f32>(f32((c >> 16u) & 255u), f32((c >> 8u) & 255u), f32(c & 255u)) / 255.0;
}

// The biome's tint at world column (x, z) (as `world.wgsl`'s `tint_color`), gamma corrected.
fn pt_tint(tint: u32, biome: u32, x: i32, z: i32) -> vec3<f32> {
    if tint == 0u {
        return vec3(1.0);
    }
    let t = i32(g.ids.w);
    var sum = vec3(0.0);
    var n = 0.0;
    for (var k = 0; k < 4; k++) {
        let cx = x - 1 + (k & 1);
        let cz = z - 1 + (k >> 1u);
        let tx = ((cx >> 4u) % t + t) % t;
        let tz = ((cz >> 4u) % t + t) % t;
        let i = g.ids.z + u32(tz * t + tx) * 256u + u32((cz & 15) * 16 + (cx & 15));
        let c = biomes[i * g.extra.z + tint - 1u];
        if c != 0u {
            sum += pt_unpack_rgb(c);
            n += 1.0;
        }
    }
    let rgb = select(pt_unpack_rgb(biomes[biome * g.extra.z + tint - 1u]), sum / max(n, 1.0), n > 0.0);
    return pow(rgb, vec3(2.2));
}

fn pt_albedo(h: RtHit) -> vec3<f32> {
    // The white furnace (debug 32, rt-accuracy): every surface white.
    if pt.debug == 32u {
        return vec3(1.0);
    }
    return h.albedo.rgb * pt_tint(h.tint, h.biome, i32(floor(h.world.x)), i32(floor(h.world.z)));
}

// A cosine-weighted direction about `n` from two numbers 0..1.
fn pt_cosine(n: vec3<f32>, u: vec2<f32>) -> vec3<f32> {
    let r = sqrt(u.x);
    let a = 6.2831853 * u.y;
    let t = normalize(cross(n, select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(n.y) > 0.9)));
    let b = cross(n, t);
    return normalize(t * (r * cos(a)) + b * (r * sin(a)) + n * sqrt(max(1.0 - u.x, 0.0)));
}

// Two numbers 0..1 for pixel `px`, moving every frame (`scene.rt.y`), apart from `rt_cone`'s.
// A hash of the pixel and the frame (Jarzynski and Olano 2020's pcg3d): its two numbers don't go
// together. Interleaved gradient noise's did, and steered the bounce and reflection rays alike
// along a diagonal: the faces showed diagonal hatching where they should show plain grain for
// temporal anti-aliasing and the denoisers to settle (NVIDIA's storeroom, pt1_hatching_crop).
fn pt_noise(px: vec2<f32>) -> vec2<f32> {
    var v = vec3<u32>(vec2<u32>(max(floor(px), vec2(0.0))), u32(scene.rt.y));
    v = v * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v = v ^ (v >> vec3(16u));
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    return vec2<f32>(v.xy >> vec2(8u)) / 16777216.0;
}

// The specular albedo: how much of the light round it a surface of reflectance `f0` and perceptual
// roughness `rough` mirrors toward an eye at `nv` (n.v), averaged over the lobe. Karis' fit (2014,
// "Physically Based Shading on Mobile") of the split-sum's scale and bias. The denoisers divide and
// multiply by the same (their `pt_spec_albedo`).
fn pt_env_brdf(f0: vec3<f32>, rough: f32, nv: f32) -> vec3<f32> {
    let c0 = vec4(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4(1.0, 0.0425, 1.04, -0.04);
    let r = rough * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * nv)) * r.x + r.y;
    let ab = vec2(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + ab.y;
}

fn pt_schlick(f0: vec3<f32>, c: f32) -> vec3<f32> {
    return f0 + (vec3(1.0) - f0) * pow(1.0 - clamp(c, 0.0, 1.0), 5.0);
}

// ---- the radiance cache (M1; NVIDIA's SHaRC idea, our own code) ----
//
// World-space cells, a block wide near the eye and twice as wide each doubling of the distance past
// 24 blocks, one per face direction, in a hash table of `PT_CACHE` cells (`pt_cache`, ten words a
// cell: [0, N) keys, [N, 5N) this frame's sums r g b and count, [5N, 9N) the resolved light r g b
// and its history as f32 bits, [9N, 10N) frames since last touched). Each traced pixel (one in four
// a frame) adds the indirect light it found (what its bounce ray brought, or the sky's share where
// the ray left) to its cell; `cs_cache` folds the sums into the resolved light. A bounce ray that
// meets a surface then takes that surface's indirect light from its cell instead of the lightmap's
// sky: light that has bounced any number of times, a few frames late.

const PT_PROBES: u32 = 8u;
const PT_MIN_HISTORY: f32 = 4.0;
const PT_EVICT: u32 = 240u;

fn pt_hash(x: u32) -> u32 {
    let s = x * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

// The cell for a surface at `world` facing `n`, `dist` from the eye: its slot's hash and its key
// (never 0, the empty slot's). `u` (two numbers 0..1, different each pixel and frame) moves the
// point up to a cell's width along the face first, so neighbouring cells blend under temporal
// anti-aliasing instead of showing as squares of light (the cathedral's pillar, pt1_rtxd_m2c).
fn pt_cell(world: vec3<f32>, n: vec3<f32>, dist: f32, u: vec2<f32>) -> vec2<u32> {
    let level = u32(clamp(floor(log2(max(dist, 24.0) / 24.0)), 0.0, 6.0));
    let size = f32(1u << level);
    let t = normalize(cross(n, select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(n.y) > 0.9)));
    let b = cross(n, t);
    let at = world + (t * (u.x - 0.5) + b * (u.y - 0.5)) * size;
    let c = vec3<i32>(floor((at + n * 0.01) / size));
    let a = abs(n);
    var axis = select(select(4u, 2u, a.y >= a.z), 0u, a.x >= a.y && a.x >= a.z);
    if dot(n, vec3(f32(axis == 0u), f32(axis == 2u), f32(axis == 4u))) < 0.0 {
        axis += 1u;
    }
    let h = pt_hash(bitcast<u32>(c.x) ^ pt_hash(bitcast<u32>(c.y) ^ pt_hash(bitcast<u32>(c.z) ^ pt_hash(axis | (level << 3u)))));
    return vec2(h, pt_hash(h ^ 0x9e3779b9u) | 1u);
}

// The cell's slot, -1 if it has none (and `insert` false, or the probes are full).
fn pt_cache_find(cell: vec2<u32>, insert: bool) -> i32 {
    for (var p = 0u; p < PT_PROBES; p++) {
        let i = (cell.x + p) % PT_CACHE;
        let k = atomicLoad(&pt_cache[i]);
        if k == cell.y {
            return i32(i);
        }
        if k == 0u {
            if !insert {
                return -1;
            }
            let r = atomicCompareExchangeWeak(&pt_cache[i], 0u, cell.y);
            if r.exchanged || r.old_value == cell.y {
                return i32(i);
            }
        }
    }
    return -1;
}

fn pt_cache_add(i: u32, light: vec3<f32>) {
    // Never a NaN or an infinity into the sums (a cast of one to u32 is undefined, and one bad sum
    // would stand in its cell for good).
    if !all(light == light) || !all(abs(light) < vec3(1e30)) {
        return;
    }
    // Rounded at random (up with the chance of the fraction), not truncated: truncated, every sample
    // lost half a step (1/512) on average and any under 1/256 nothing at all, so the dim bounce
    // light of a lamp-lit room went missing from its cells (rt-accuracy, 12-03). The random number
    // from the sample's own bits, the slot and the frame.
    let hs = pt_hash(bitcast<u32>(light.r) ^ pt_hash(i ^ pt_hash(bitcast<u32>(light.g) ^ u32(scene.rt.y))));
    let u = vec3<f32>(vec3(hs & 1023u, (hs >> 10u) & 1023u, (hs >> 20u) & 1023u)) / 1024.0 + 0.5 / 1024.0;
    let q = vec3<u32>(clamp(light, vec3(0.0), vec3(64.0)) * 256.0 + u);
    let a = PT_CACHE + i * 4u;
    atomicAdd(&pt_cache[a], q.r);
    atomicAdd(&pt_cache[a + 1u], q.g);
    atomicAdd(&pt_cache[a + 2u], q.b);
    atomicAdd(&pt_cache[a + 3u], 1u);
}

// The resolved light of slot `i` (rgb) and how many samples it has (a).
fn pt_cache_get(i: u32) -> vec4<f32> {
    let r = PT_CACHE * 5u + i * 4u;
    return vec4(
        bitcast<f32>(atomicLoad(&pt_cache[r])),
        bitcast<f32>(atomicLoad(&pt_cache[r + 1u])),
        bitcast<f32>(atomicLoad(&pt_cache[r + 2u])),
        bitcast<f32>(atomicLoad(&pt_cache[r + 3u])),
    );
}

// The indirect light the cache holds for a surface (rgb; a: 1 found, 0 none yet).
fn pt_cached(world: vec3<f32>, n: vec3<f32>, dist: f32, u: vec2<f32>) -> vec4<f32> {
    let i = pt_cache_find(pt_cell(world, n, dist, u), false);
    if i < 0 {
        return vec4(0.0);
    }
    let c = pt_cache_get(u32(i));
    return select(vec4(0.0), vec4(c.rgb, 1.0), c.a >= PT_MIN_HISTORY);
}

// A surface met by a ray, lit as the world lights it: its block light, the sun through one more
// ray, and its indirect light from the cache (the lightmap's sky light until the cache has it).
// `light_on` with the sun as traced: its direct part not gated by the lightmap's sky light. The
// world lets the sun in only where the sky light is high (`light_on`'s `open`), to keep its shadow
// map's gaps out of caves; the traced shadow has no gaps, and with the gate the sun through a 2x2
// roof hole never reached the cave floor (w41 cave_sky). The ambient-occlusion term is 1 here.
// `sun` is the traced sun's rgb (`rt_sun`: a stained pane colours it; rt-accuracy, 12-03: as a grey
// mean, `dot(.., 1/3)`, the patch a red pane throws came out grey).
fn pt_light_on(n: vec3<f32>, light: vec4<f32>, sun: vec3<f32>, pos: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    // The white furnace (debug 32): no sun, lamps or floor light; the sky's light 1 all round, so the
    // lightmap's fallback for a surface is its sky level.
    if pt.debug == 32u {
        LIGHT_SUN = vec3(0.0);
        return vec3(light.x);
    }
    let c = light_on(n, light, 0.0, 1.0, pos, rel);
    let sun_part = palette().sun * light_strength() * sun_facing(n) * sun;
    LIGHT_SUN = sun_part;
    return c + sun_part;
}

// Whether the last bounce hit `pt_lit` lit found its cell in the cache (1) or fell back to its
// lightmap (0), for debug view 23.
var<private> PT_BOUNCE_CACHED: f32 = 0.0;

// A bounce's or a reflection's hit with its texture's maps (`base:mat_pt_maps`, with the normal
// maps on): its normal-mapped normal (xyz) and the map's AO (w), as the G-buffer gives the primary
// hit. Without it a bumpy wall seen in a mirror or lighting the floor was flat (RTX parity, 11-27).
// The maps' mip from the ray's cone (`pt_cone_lod`). Its material in `PT_HIT_M` for the shine
// (`pt_lit`). `detail`: 0 none (the cache's own second bounce, averaged over a cell: the maps
// changed nothing it kept), 1 a diffuse bounce's hit, 2 a mirror's. `dir` the ray's way (unit),
// `spread` its cone's angle after the bounce that sent it (`pt_spread`).
var<private> PT_HIT_M: Mat;
fn pt_hit_mat(b: RtHit, detail: u32, dir: vec3<f32>, spread: f32) -> vec4<f32> {
    PT_HIT_M = mat_none();
    if detail == 0u || b.layer == 0xFFFFFFFFu || b.lod || fantasy_opt(OPT_MAT_PT_MAPS) < 0.5 {
        return vec4(b.n, 1.0);
    }
    let lod = pt_cone_lod(b, dir, spread);
    var m = mat_at_lod(b.layer, b.uv, lod, b.albedo.rgb);
    if fantasy_opt(OPT_MAT_SPECULAR) < 0.5 {
        m.has = false;
        m.metal = 0.0;
    }
    PT_HIT_M = m;
    if fantasy_opt(OPT_MAT_NORMALS) < 0.5 {
        return vec4(b.n, 1.0);
    }
    if !m.has || m.n.z > 0.9999 {
        return vec4(b.n, m.ao);
    }
    let k = inverseSqrt(max(max(dot(b.tu, b.tu), dot(b.tv, b.tv)), 1e-12));
    var n = normalize(b.tu * k * m.n.x + b.tv * k * m.n.y + b.n * m.n.z);
    // Kept on the face's side (a quad's normal faces the ray, whichever its frame's).
    if dot(n, b.n) < 0.05 {
        n = normalize(n + b.n * (0.05 - dot(n, b.n)));
    }
    return vec4(n, m.ao);
}

// Ray cones for the material maps' mip at a traced hit (Akenine-Möller et al. 2019, "Texture
// level of detail strategies for real-time ray tracing", Ray Tracing Gems ch. 20; as RTX Remix
// does it, `integrator.slangh` and `surface_interaction.slangh`): the cone starts at the G-buffer
// pixel with the eye ray's radius there (`PT_CONE_R0`: its distance times half a pixel's angle,
// `PT_SPREAD`), widens by `spread` along the bounce ray, and its footprint on the face is that
// radius over the cosine to the face. Before (material-maps f6999ab37) the mip came from the hit's
// distance to the eye alone, two mips coarser for a diffuse bounce, with no slant and no lobe.
var<private> PT_SPREAD: f32 = 0.0;
var<private> PT_CONE_R0: f32 = 0.0;

// The cone's angle after a bounce sampled with solid-angle density `pdf` (Remix's
// `calculateSpreadAngleFromSolidAnglePdf`: the lobe as a uniform cone of that density, scaled by
// its `indirectRaySpreadAngleFactor` 0.05, never under the eye's).
fn pt_spread(pdf: f32) -> f32 {
    let lobe = 2.0 * asin(sqrt(clamp(1.0 / (4.0 * 3.14159265 * max(pdf, 1e-6)), 0.0, 1.0)));
    return max(PT_SPREAD, lobe * 0.05);
}

// The mip of `b`'s maps for a ray along `dir` whose cone spreads by `spread`: log2 of the
// footprint's radius in texels (the map's size over the block's one), slanted by the face.
fn pt_cone_lod(b: RtHit, dir: vec3<f32>, spread: f32) -> f32 {
    var size = 16.0;
    if b.layer * 3u + 2u < arrayLength(&mat_map) && mat_map[b.layer * 3u] != 0xffffffffu {
        size = f32(textureDimensions(textures[mat_map[b.layer * 3u]]).x);
    }
    let r = PT_CONE_R0 + spread * b.t;
    let slant = max(abs(dot(b.n, dir)), 0.05);
    return clamp(log2(max(size * r / slant, 1.0)), 0.0, log2(size));
}

// The way the ray came (unit). `a_min`: the least roughness its shine takes (a diffuse
// bounce's hit gets a floor, path regularisation, so a sharp highlight met by a random ray doesn't
// sparkle frame to frame; a mirror's hit its own).
fn pt_lit(b: RtHit, l: vec3<f32>, u: vec2<f32>, dir: vec3<f32>, a_min: f32, detail: u32, spread: f32) -> vec3<f32> {
    var c = pt_cached(b.world, b.n, length(b.rel), u);
    c = vec4(c.rgb * pt_cache_gain(pt_albedo(b)), c.a);
    return pt_lit_with(b, l, c, dir, a_min, detail, spread);
}

// `base:look_pt_cache_bounces` (178, 4 as made): the radiance cache's light at a bounce's hit as N bounces of
// RTX Remix's path (`pathMaxBounces` N) bring it, not without end. The cache holds the light
// coming in at a surface, itself lit by the cache, so read back here its loop gives the light at a
// pixel 1 / (1 - a) times its first bounce's for albedo a: 11 for blue ice's 0.91 blue against 2 for
// its 0.5 red, and the ice cave's light came out pure blue (ptr_dg, 12-05). With the cache read
// weighted g, the loop gives 1 / (1 - g a); N bounces give S = 1 + a + ... + a^(N-1), so
// g = (1 - 1 / S) / a per channel: at N 4 blue ice's blue 0.91 -> loop gain 0.71 (S 3.49), a 0.5
// albedo's 0.47 (S 1.88), a dark one's barely moved; N 1 none past the pixel's own bounce. A
// steady-state match (between fills a cell keeps the cap's sum). Remix's Russian roulette is
// unbiased and leaves the sum as it is, so the cap alone is matched.
const OPT_PT_CACHE_BOUNCES: u32 = 178u;
// `base:look_pt_cache_lamps` (179, 1 as made since ptr_9): the radiance cache's fill lights the surface its ray
// meets by the traced lamps, not its lightmap's block light (Remix's paths take every bounce's light
// from its emitters). As made the cache held the lightmap's: an amethyst's level 5 in the torch's warm
// colour, a lantern's 15, so the night storeroom stayed the lanterns' orange whatever its traced
// lights did (ptr_5: lanterns at half strength and `look_pt_amethyst_remix` 0-2 moved it under 0.2 %).
const OPT_PT_CACHE_LAMPS: u32 = 179u;
fn pt_cache_lamps() -> bool {
    return fantasy_opt(OPT_PT_CACHE_LAMPS) > 0.5;
}
fn pt_cache_gain(albedo: vec3<f32>) -> vec3<f32> {
    let n = round(fantasy_opt(OPT_PT_CACHE_BOUNCES));
    // (The white furnace, debug 32, keeps its endless loop: all white at 1.)
    if n < 1.0 || pt.debug == 32u {
        return vec3(1.0);
    }
    let a = clamp(albedo, vec3(1e-3), vec3(0.999));
    // S = (1 - a^N) / (1 - a): the N terms a^0 .. a^(N-1).
    let s = (vec3(1.0) - pow(a, vec3(n))) / (vec3(1.0) - a);
    return (vec3(1.0) - vec3(1.0) / s) / a;
}
// `pt_lit` with the surface's indirect light given (`c`, a: 1 to use it, 0 the lightmap's sky):
// the cache's, or a ray of its own (`base:look_pt_bounces` 2).
fn pt_lit_with(b: RtHit, l: vec3<f32>, c: vec4<f32>, dir: vec3<f32>, a_min: f32, detail: u32, spread: f32) -> vec3<f32> {
    var s = vec3(0.0);
    if dot(b.n, l) > 0.0 && light_strength() > 0.0 {
        s = rt_sun(b.rel, b.n, l, false) * models_shadow(b.rel, b.n) * cloud_shadow(b.rel);
    }
    PT_BOUNCE_CACHED = c.a;
    let nm = pt_hit_mat(b, detail, dir, spread);
    let m = PT_HIT_M;
    // The hit's own shine (its `_s` map: smoothness, F0, metals): the sun's highlight, GGX with
    // Smith's visibility, as the primary hit's; a metal's diffuse halved as the world's `opaque`.
    // Its mirrored surroundings would take one more ray: not traced.
    var shine = vec3(0.0);
    var keep = 1.0;
    if m.has && max(s.r, max(s.g, s.b)) > 0.0 {
        let v = -dir;
        let n = nm.xyz;
        let ndl = max(dot(n, l), 0.0);
        let ndv = max(dot(n, v), 1e-4);
        if ndl > 0.0 {
            let hv = normalize(v + l);
            let ndh = max(dot(n, hv), 0.0);
            let a = max(m.rough, a_min);
            let a2 = max(a * a, 0.0009);
            let dd = ndh * ndh * (a2 - 1.0) + 1.0;
            let vis = 0.5 / max(ndl * sqrt(ndv * ndv * (1.0 - a2) + a2) + ndv * sqrt(ndl * ndl * (1.0 - a2) + a2), 1e-4);
            let f0 = select(m.f0, pt_albedo(b), m.metal > 0.5);
            shine = min(a2 / (3.14159265 * dd * dd) * vis, 60.0) * pt_schlick(f0, max(dot(v, hv), 0.0)) * ndl * palette().sun * light_strength() * s;
        }
        keep = 1.0 - 0.5 * m.metal;
    }
    // Debug view 24: the picture with the cache unread (each bounce hit lit from its lightmap, one
    // bounce): against view 0, the cache's share, the light past the first bounce.
    if c.a > 0.5 && pt.debug != 24u {
        return pt_albedo(b) * nm.w * keep * (pt_light_on(nm.xyz, vec4(0.0, b.light.yzw), s, b.world, b.rel) + c.rgb) + shine;
    }
    return pt_albedo(b) * nm.w * keep * pt_light_on(nm.xyz, b.light, s, b.world, b.rel) + shine;
}

// Folds each cell's sums into its light (more samples this frame, a bigger step; never under
// 1/`pt_cache_frames`, 24 as made, so it follows changes within a second), and frees the cells no path has touched for `PT_EVICT`
// frames.
// `base:look_pt_cache_frames` (remix-gap row 3): how many frames a cell's light is averaged over
// at the longest, 24 as made (0 unset). The demo keeps SHaRC's for 1000 (`rtx.conf`); under Remix's
// sun the nave's shade is lit almost only by the bounce, and its speckle is the bounce's (d89).
// Longer is steadier and slower to follow a change of light. Option 98.
const OPT_PT_CACHE_FRAMES: u32 = 112u;
// `base:look_pt_bounces` (remix-gap row 2): 1 as made (0 unset), the bounce's surface lit with the
// radiance cache's light for what lies past it; 2 a second ray of its own from there (the demo's
// `pathMaxBounces` is 4 on Ultra, 2 below). Under Remix's sun the nave's shade is lit almost only
// by the bounce, at 40:1 against Remix's 31:1 (d89). Option 99.
const OPT_PT_BOUNCES: u32 = 113u;
fn pt_bounces() -> u32 {
    return u32(clamp(fantasy_opt(OPT_PT_BOUNCES), 1.0, 2.0));
}
fn pt_cache_frames() -> f32 {
    let k = fantasy_opt(OPT_PT_CACHE_FRAMES);
    return select(24.0, clamp(k, 4.0, 4096.0), k > 0.0);
}
@compute @workgroup_size(64)
fn cs_cache(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= PT_CACHE || atomicLoad(&pt_cache[i]) == 0u {
        return;
    }
    let a = PT_CACHE + i * 4u;
    let r = PT_CACHE * 5u + i * 4u;
    let age = PT_CACHE * 9u + i;
    let count = atomicLoad(&pt_cache[a + 3u]);
    if count == 0u {
        let old = atomicAdd(&pt_cache[age], 1u);
        if old + 1u > PT_EVICT {
            atomicStore(&pt_cache[i], 0u);
            atomicStore(&pt_cache[r + 3u], 0u);
            atomicStore(&pt_cache[age], 0u);
        }
        return;
    }
    let n = f32(count);
    let sum = vec3(f32(atomicLoad(&pt_cache[a])), f32(atomicLoad(&pt_cache[a + 1u])), f32(atomicLoad(&pt_cache[a + 2u]))) / 256.0;
    let c = pt_cache_get(i);
    let frames = pt_cache_frames();
    let w = max(n / (c.a + n), 1.0 / frames);
    let light = mix(c.rgb, sum / n, w);
    atomicStore(&pt_cache[r], bitcast<u32>(light.r));
    atomicStore(&pt_cache[r + 1u], bitcast<u32>(light.g));
    atomicStore(&pt_cache[r + 2u], bitcast<u32>(light.b));
    atomicStore(&pt_cache[r + 3u], bitcast<u32>(min(c.a + n, max(256.0, frames))));
    for (var k = 0u; k < 4u; k++) {
        atomicStore(&pt_cache[a + k], 0u);
    }
    atomicStore(&pt_cache[age], 0u);
}

const PT_SKY_T: f32 = 65504.0;

// Two numbers 0..1 for pixel `px`, this frame, and a draw `salt` of its own (`pt_noise`'s hash with
// the salt in the frame's word): each of the block lights' draws apart from the others.
fn pt_rand(px: vec2<f32>, salt: u32) -> vec2<f32> {
    var v = vec3<u32>(vec2<u32>(max(floor(px), vec2(0.0))), u32(scene.rt.y) ^ (salt * 0x9E3779B9u));
    v = v * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v = v ^ (v >> vec3(16u));
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    return vec2<f32>(v.xy >> vec2(8u)) / 16777216.0;
}

// ---- block lights (M2; reports/Path tracing plan.md) ----
//
// The lightmap's block light stays the light's colour and reach (our grade); what tracing adds is
// whether the light can be seen. Each pixel draws a few candidates from the light-giving blocks
// that reach its cube (`pt_lights`, from the meshes, listed per cube on the CPU), each weighted by the light it gives there
// by the lightmap's own falloff (its level less the blocks between), keeps one in proportion
// (resampled importance sampling), and sends one shadow ray to it. Averaged over frames, that is the
// share of the block light that reaches the surface: shadows behind pillars and furniture.

const PT_LIGHT_CANDIDATES: u32 = 8u;
// Half the size of a torch's flame and glow, blocks: what its shadows soften by.
const PT_FLAME: f32 = 0.2;
// The share of the lightmap's block light a shadow takes away. The rest stays: the light's further
// bounces, which the lightmap's spread stands for and one traced bounce leaves out (all of it taken,
// a block's side away from the torch came out near black in a stone cave, w59; 70 % read faint,
// Ronald chose 90 %, 11-25).
const PT_BLOCK_SHADOW: f32 = 0.9;
// The projection's near plane (`world_render`'s perspective, 0.05): the primary test starts there.
const PT_NEAR: f32 = 0.05;

// Where the lights reaching cube `c` are in `pt_lights` (start, count); count 0 when none do.
fn pt_light_find(c: vec3<i32>) -> vec2<u32> {
    let slots = pt_lights[0];
    var i = ((u32(c.x) * 73856093u) ^ (u32(c.y) * 19349663u) ^ (u32(c.z) * 83492791u)) & (slots - 1u);
    for (var p = 0u; p < 32u; p++) {
        let at = 2u + i * 4u;
        let x = pt_lights[at];
        if x == 0x80000000u {
            return vec2(0u);
        }
        if x == u32(c.x) && pt_lights[at + 1u] == u32(c.y) && pt_lights[at + 2u] == u32(c.z) {
            let v = pt_lights[at + 3u];
            return vec2(v & 0xFFFFFu, v >> 20u);
        }
        i = (i + 1u) & (slots - 1u);
    }
    return vec2(0u);
}

// Whether the lamp at block `lp` is in cube `c`'s list (what a reservoir there could have drawn).
fn pt_light_listed(c: vec3<i32>, lp: vec3<i32>) -> bool {
    let r = pt_light_find(c);
    let base = 2u + pt_lights[0] * 4u;
    for (var t = 0u; t < r.y; t++) {
        let l = pt_lights[base + r.x + t];
        let p = vec3<i32>(i32(l & 63u), i32((l >> 6u) & 63u), i32((l >> 12u) & 63u)) - 16 + c * 16;
        if all(p == lp) {
            return true;
        }
    }
    return false;
}

// Remix gap row 7: a light-giving block's own surface glows. Remix makes a light block's texture
// emissive (its colour times an intensity, the demo's amethyst bright purple) and lets paths that
// hit it bring the light back; the lamps' draws above leave it to the lightmap's hue. Here a surface
// whose own block is in its cube's light list gives `base:look_pt_glow` times the light's strength
// (`light_strength`) in the world's light units, times the surface's albedo where it is used, masked
// by the texel's brightness (`PT_GLOW_MASK`, sRGB luma), so a torch's flame glows and its stick
// hardly does without an emission map. 0 off. On the pixel and on what the bounce meets, so the
// amethyst lights the blocks round it in its own colour.
const OPT_PT_GLOW: u32 = 83u;
// `base:look_pt_glow_remix` above 0: the glow as Remix's emissive textures, the texture's colour (the
// albedo it is used with) times this intensity in Remix's units (`OPT_REMIX_UNITS`), in place of
// `look_pt_glow` times the light's strength (d27: ours too dim to clip or bloom).
const OPT_PT_GLOW_REMIX: u32 = 85u;
const PT_GLOW_MASK: vec2<f32> = vec2(0.3, 0.75);

// `base:look_pt_glow_cell` (option 115, 0 as made): whether a surface at `world` facing `ng` is
// lamp `lp`'s own. As made, the cell half a block behind it: right for a cube's faces, but a plane
// through its block (a campfire's diagonal flame planes) reached its lamp only on the middle third
// of its width, and a flame's top above the block not at all, so most of the flame was lit and
// capped, never glowing (remix-gap row 44: Remix makes every texel of an emissive cutout emit,
// `opaque_surface_material_interaction.slangh`, MIT). At 1 also the cell just behind the surface,
// and for a plane not along an axis the lamp's block up to 0.4 above it.
// Since ptr_12 (12-05) always the cell just behind the surface, never half a block behind: for a
// small model off its cell's middle (a candle on its spot, 5-11 px) half a block behind a face is the
// next cell, so the storeroom's unlit candles took the redstone torch's and the lantern beside them
// as their own lamp, glowing and lit at `PT_NEE_HOT` (glow debug 1: level 7, strength 1). For a
// cube's face both are its own cell. The option now adds only the slanted plane's block below.
// `base:look_pt_sky_seen` (option 116): the light a ray that gets out brings. 0 as made: the lightmap's
// sky about the ray (`light_on`'s tops 1, sides 0.75, bottoms 0.5). Above 0: the sky as drawn in the
// ray's way (`sky_color`) times it, as Remix's missed rays read the game's sky (remix-gap row 27).
const OPT_PT_SKY_SEEN: u32 = 116u;
// `base:look_pt_firefly` (option 117): one bounce's light at most this many times the pixel's own
// (`lit`, the lightmap's), keeping its colour; 0 as made, no cap. SVGF keeps a rare bright bounce
// (shade onto a sunlit or lamp-lit face) as a white speck for frames; Remix filters them out.
const OPT_PT_FIREFLY: u32 = 117u;
// `base:look_pt_lamp_remix` (option 119, 0 as made): a campfire's light (its lamp's levels 15, 11, 6,
// ours and Minecraft's: no other lamp has them) as the Remix mod's, times the option (1 as the mod;
// remix_source_diff row 4). Adapted from RTX Remix for Minecraft (Apache-2.0, see NOTICE):
// `BlockLightDefaults.java:41, 86-88` makes a lit campfire a sphere light of radius 0.25 at the
// block's middle, colour (1, 0.1, 0.05), radiance 15 x `RADIANCE_PER_LIGHT_LEVEL` 5 x
// `CAMPFIRE_AUTHORED_INTENSITY_MULTIPLIER` 7.5 (`LightManager.java:940-945`), in Remix's units
// (`look_remix_units`, as the glow's). A surface facing it d off takes L r^2 cos / d^2 (its
// irradiance pi L r^2 cos / d^2 over pi, counted as the glow's light is), d from the sphere's middle:
// the pure inverse square, with no `PT_NEE_HOT` plateau, no reach window (`pt_nee_fade`) and no cap
// (`PT_NEE_MAX`, the near cap). Its draws are weighed by the same light (`pt_nee_target`).
const OPT_PT_LAMP_REMIX: u32 = 119u;
const PT_LAMP_REMIX_RGB: vec3<f32> = vec3(1.0, 0.1, 0.05);
const PT_LAMP_REMIX_L: f32 = 562.5;
const PT_LAMP_REMIX_R: f32 = 0.25;
// `base:look_pt_amethyst_remix` (option 147, 0 as made): an amethyst crystal's light as the Remix
// mod's, times the option (1 as the mod; remix_source_diff follow-up 4, "Amethyst"). Adapted from RTX
// Remix for Minecraft (Apache-2.0, see NOTICE): `BlockLightDefaults.java:39, 45, 78-85, 172-185` and
// `BlockLightRuleManager.java:46` make each crystal a sphere light of colour (0.65, 0.35, 1.0) and
// radiance level x 5 x 2 (`AMETHYST_INTENSITY_SCALE`): the cluster (level 5) 50 at radius 0.18, the
// large bud (4) 40 at 0.13, the medium (2) 20 at 0.10, the small (1) 10 at 0.08, in Remix's units
// as the campfire's. The mod puts the sphere at the crystal's half height along its facing; the
// lamp list has no facing, so here it sits at the block's middle (at most 0.3 block off).
// A crystal is told by its grey level with `light_strength` 0.75 a level (mc_set's 3.75, 3, 1.5,
// 0.75: no other lamp has that pair).
const OPT_PT_AMETHYST_REMIX: u32 = 147u;
// `base:look_pt_sss_remix` (149): the light through subsurface textures as RTX Remix's, from their
// `_sss` maps (at the primary hit, below).
const OPT_PT_SSS_REMIX: u32 = 149u;
const PT_AMETHYST_REMIX_RGB: vec3<f32> = vec3(0.65, 0.35, 1.0);
// The Remix sphere light of the lamp of listed word `word` (light strength `strength`): rgb its
// colour times its radiance times the option, w its radius; all 0 when it is neither a campfire
// (`look_pt_lamp_remix`) nor a crystal (`look_pt_amethyst_remix`) or its option is off.
fn pt_lamp_remix(word: u32, strength: f32) -> vec4<f32> {
    let lv = vec3((word >> 18u) & 15u, (word >> 22u) & 15u, (word >> 26u) & 15u);
    let k = fantasy_opt(OPT_PT_LAMP_REMIX);
    if k > 0.0 && all(lv == vec3(15u, 11u, 6u)) {
        return vec4(PT_LAMP_REMIX_RGB * PT_LAMP_REMIX_L * k, PT_LAMP_REMIX_R);
    }
    let ka = fantasy_opt(OPT_PT_AMETHYST_REMIX);
    let q = u32(round(strength * 4.0));
    if ka > 0.0 && lv.r == lv.g && lv.r == lv.b && q == 3u * lv.r {
        var r = 0.0;
        switch lv.r {
            case 5u: { r = 0.18; }
            case 4u: { r = 0.13; }
            case 2u: { r = 0.10; }
            case 1u: { r = 0.08; }
            default: {}
        }
        return select(vec4(0.0), vec4(PT_AMETHYST_REMIX_RGB * f32(lv.r) * 10.0 * ka, r), r > 0.0);
    }
    return vec4(0.0);
}
// That lamp's light on a surface facing it at cosine `cs`, `c` from the sphere's middle.
fn pt_lamp_remix_light(lr: vec4<f32>, c: vec3<f32>, cs: f32) -> vec3<f32> {
    let r2 = lr.w * lr.w;
    let units = exp2(clamp(fantasy_opt(OPT_REMIX_UNITS), -16.0, 16.0));
    return lr.rgb * (r2 / units) * cs / max(dot(c, c), r2);
}
fn pt_firefly(c: vec3<f32>, own: vec3<f32>) -> vec3<f32> {
    let k = fantasy_opt(OPT_PT_FIREFLY);
    let y = dot(c, vec3(0.2126, 0.7152, 0.0722));
    let most = k * max(dot(own, vec3(0.2126, 0.7152, 0.0722)), 0.01);
    return select(c, c * (most / max(y, 1e-6)), k > 0.0 && y > most);
}
// The cosine-weighted mean of `pt_sky_miss` over the half-sphere about `n` (debug view 33): cells of
// equal cos-weight, u in sin^2 of the angle from `n` and an even turn, the middle of each.
fn pt_sky_quadrature(n: vec3<f32>, world: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    var sum = vec3(0.0);
    for (var i = 0u; i < 24u; i++) {
        for (var j = 0u; j < 24u; j++) {
            sum += pt_sky_miss(pt_cosine(n, (vec2(f32(i), f32(j)) + 0.5) / 24.0), world, rel);
        }
    }
    return sum / 576.0;
}
fn pt_sky_miss(dir: vec3<f32>, world: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    if pt.debug == 32u {
        return vec3(1.0);
    }
    let k = fantasy_opt(OPT_PT_SKY_SEEN);
    if k > 0.0 {
        return sky_color(dir) * k;
    }
    let o = pt_light_on_each(dir, array(vec4(1.0, 0.0, 0.0, 0.0), vec4(0.0), vec4(0.0)), 2u, world, rel);
    return max(o[0] - o[1], vec3(0.0));
}

// `light_on` with no sun (shadow 0, ambient occlusion 1) for the first `count` of `lights` in turn,
// from one call site: the same values and calls in the same order (so the globals it sets end as
// the last call left them) as calling it `count` times. chiacraft (shader-compile, 11-29): NVIDIA
// inlines every call, each `light_on` is ~20k expressions, and `cs_trace` held 31 of them; its compile
// took 1227 s cold on the 5090. In one loop each site is one copy.
fn pt_light_on_each(n: vec3<f32>, lights: array<vec4<f32>, 3>, count: u32, world: vec3<f32>, rel: vec3<f32>) -> array<vec3<f32>, 3> {
    var ls = lights;
    var out = array(vec3(0.0), vec3(0.0), vec3(0.0));
    for (var i = 0u; i < count; i++) {
        out[i] = light_on(n, ls[i], 0.0, 1.0, world, rel);
    }
    return out;
}

const OPT_PT_GLOW_CELL: u32 = 115u;
fn pt_own_cell(lp: vec3<i32>, world: vec3<f32>, ng: vec3<f32>) -> bool {
    let c = vec3<i32>(floor(world - ng * 0.01));
    if all(lp == c) {
        return true;
    }
    if fantasy_opt(OPT_PT_GLOW_CELL) <= 0.0 {
        return false;
    }
    let slanted = max(abs(ng.x), max(abs(ng.y), abs(ng.z))) < 0.9;
    return slanted && all(lp == c - vec3(0, 1, 0)) && world.y - f32(c.y) < 0.4;
}

// `base:look_pt_emit_remix` (option 150, 0 as made): which texels glow under `look_pt_glow_remix`, as
// the RTX Remix mod's (NVIDIAGameWorks/rtx-remix-minecraft at 7d2ba9f, Apache-2.0, read, no code
// copied): a texel emits its colour times min(1, a / 254) where its `_s` alpha a is under 255
// (LabPBR's emission), and nothing where it is 255 or the texture has no `_s`: "vanilla block
// luminance does not become surface emission" (`LabPBRConverter.blitEmissive`, fallback 0 for the
// block atlas; `BlockTextureManager.java:463-471`). As made (0) a light-giving block's whole face
// glows by its texels' brightness (the lamps' list, `PT_GLOW_MASK`): the nave's glow lichen (light 7,
// `_s` alpha 255 throughout, so dark in Remix) clipped to white squares (d123, debug 16 grey: traced).
// The mod's own gains (lanterns x 2.5, `BuiltinEmission`) and the sea pickle's mask are the pack's to
// carry in its `_s` alpha; the intensity stays `look_pt_glow_remix`'s (the mod's is 100,
// `BASE_TERRAIN_EMISSION_INTENSITY`).
// At 2 (12-05, pt-lamp-colour): a lamp's own texel glows by its `_s` emission where it has one
// (a in 1-254), else by its brightness as at 0. The brewing stand's rod (light 1, `_s` alpha 81-110,
// 0.39) glowed at 1, as bright as a torch's flame, a clipped yellow column with a wide bloom where
// Remix draws it cream (the storeroom's left table, ptr_16: 1726 clipped pixels against 421); the
// amethyst, whose `_s` carries no emission, still glows by its brightness (Remix's own gain for it);
// that fallback fades out below light 5, so the stand's pale feet (no `_s`, light 1) stay dark (ptr_17).
const OPT_PT_EMIT_REMIX: u32 = 150u;
// The emission factor of texture `layer` at `uv` under `look_pt_emit_remix` (0 none).
fn pt_emit_remix_at(layer: u32, uv: vec2<f32>) -> f32 {
    if layer == 0xffffffffu || layer * 3u + 2u >= arrayLength(&mat_map) {
        return 0.0;
    }
    let si = mat_map[layer * 3u];
    if si == 0xffffffffu {
        return 0.0;
    }
    let a = round(textureSampleLevel(textures[si], nearest_mipped, uv, 0.0).a * 255.0);
    return select(0.0, min(1.0, a / 254.0), a < 255.0);
}

// `base:look_pt_glow_dbg` (option 165, 0 as made; a probe of the night forest's glowing patches,
// 12-04): the eye's surface coloured by why it is bright. 1: red where its own glow (`pt_glow`)
// matched a light of its cell, green that light's level / 15, blue its strength / 4; cyan where only
// the lamps' cast light (`direct`) lights it; black neither. 2: the glow itself, raw. 3: which rule
// of `pt_own_cell` matched (green the face's own cell, blue the slanted face's cell below; red,
// half a block behind, was dropped at ptr_12), times the albedo mask. 4: raw numbers for `core:pt_probe` (below).
const OPT_PT_GLOW_DBG: u32 = 167u;
// x the matched light's level, y its strength (0-15 quarters), z unused, w the rule (1-3, 0 none).
var<private> PT_GLOW_DBG: vec4<f32> = vec4(0.0);
var<private> PT_GLOW_MASK_DBG: f32 = 0.0;

fn pt_own_rule(lp: vec3<i32>, world: vec3<f32>, ng: vec3<f32>) -> f32 {
    if all(lp == vec3<i32>(floor(world - ng * 0.01))) {
        return 2.0;
    }
    return 3.0;
}

fn pt_glow(world: vec3<f32>, ng: vec3<f32>, albedo: vec3<f32>, layer: u32, uv: vec2<f32>) -> vec3<f32> {
    let g = fantasy_opt(OPT_PT_GLOW);
    let remix = fantasy_opt(OPT_PT_GLOW_REMIX);
    let emit = fantasy_opt(OPT_PT_EMIT_REMIX);
    if remix > 0.0 && emit > 0.5 && emit < 1.5 {
        return vec3(remix / exp2(clamp(fantasy_opt(OPT_REMIX_UNITS), -16.0, 16.0)) * pt_emit_remix_at(layer, uv) * pt.emissive);
    }
    if (g <= 0.0 && remix <= 0.0) || pt_lights[1] == 0u {
        return vec3(0.0);
    }
    // The lamps' list of the cube round the point just behind the surface (`pt_own_cell`'s cell).
    let cube = vec3<i32>(floor(world - ng * 0.01)) >> vec3(4u);
    let r = pt_light_find(cube);
    let base = 2u + pt_lights[0] * 4u;
    let strengths = base + pt_lights[1];
    for (var t = 0u; t < r.y; t++) {
        let l = pt_lights[base + r.x + t];
        let lp = vec3<i32>(i32(l & 63u), i32((l >> 6u) & 63u), i32((l >> 12u) & 63u)) - 16 + cube * 16;
        if pt_own_cell(lp, world, ng) {
            let s = f32(pt_lights[strengths + r.x + t] & 15u) * 0.25;
            let m = smoothstep(PT_GLOW_MASK.x, PT_GLOW_MASK.y, sqrt(dot(albedo, vec3(0.2126, 0.7152, 0.0722))));
            let lv = f32(max((l >> 18u) & 15u, max((l >> 22u) & 15u, (l >> 26u) & 15u)));
            PT_GLOW_DBG = vec4(lv, f32(pt_lights[strengths + r.x + t] & 15u), 0.0, pt_own_rule(lp, world, ng));
            PT_GLOW_MASK_DBG = m;
            if remix > 0.0 {
                var e = m;
                if emit > 1.5 {
                    let a = pt_emit_remix_at(layer, uv);
                    // A dim lamp (light under 5: the brewing stand's 1) glows only by its `_s`: Remix
                    // leaves the stand's pale feet dark; a candle (3) half, the amethyst (5) whole.
                    e = select(m * smoothstep(1.0, 5.0, lv), a, a > 0.0);
                }
                return vec3(remix / exp2(clamp(fantasy_opt(OPT_REMIX_UNITS), -16.0, 16.0)) * e * pt.emissive);
            }
            return vec3(g * s * m * pt.emissive);
        }
    }
    return vec3(0.0);
}

// How much of the block light reaches a surface at `world` (`rel` camera relative) facing `ng`:
// x 1 seen, 0 hidden, by one light drawn as above (1 when none is near); y 1 when a light was drawn
// (else why not, for debug view 15: 0 no list for the cube, -1 none of the draws in reach, -2 no lights at all).
fn pt_block_visibility(world: vec3<f32>, rel: vec3<f32>, ng: vec3<f32>, lift: vec3<f32>, px: vec2<f32>) -> vec2<f32> {
    if pt_lights[1] == 0u {
        return vec2(1.0, -2.0);
    }
    let cell = vec3<i32>(floor(world + ng * 0.5));
    let cube = cell >> vec3(4u);
    let base = 2u + pt_lights[0] * 4u;
    // The lights that reach into this cube (the table lists them per cube, strongest first).
    let r = pt_light_find(cube);
    let total = r.y;
    if total == 0u {
        return vec2(1.0, 0.0);
    }
    var chosen = vec3(0.0);
    var own = false;
    var w_sum = 0.0;
    var found = false;
    for (var k = 0u; k < PT_LIGHT_CANDIDATES; k++) {
        // One of the `total` lights, each as likely.
        let t = min(u32(pt_rand(px, 16u + k * 2u).x * f32(total)), total - 1u);
        let l = pt_lights[base + r.x + t];
        let lp = vec3<i32>(i32(l & 63u), i32((l >> 6u) & 63u), i32((l >> 12u) & 63u)) - 16 + cube * 16;
        let e = f32(max((l >> 18u) & 15u, max((l >> 22u) & 15u, (l >> 26u) & 15u)));
        let d = abs(lp - cell);
        let level = e - f32(d.x + d.y + d.z);
        if level <= 0.0 {
            continue;
        }
        // Its weight over the chance of drawing it (1 in `total`).
        let w = level * f32(total);
        w_sum += w;
        if pt_rand(px, 17u + k * 2u).x * w_sum < w {
            // A point on the light, a new one each frame (the denoiser averages them): a torch's
            // flame (bit 30) a small box above its middle, a glowing block its whole. The shadow's
            // edge softens with its distance from what casts it.
            let small = ((l >> 30u) & 1u) == 1u;
            let j = vec3(pt_rand(px, 40u + k).xy, pt_rand(px, 48u + k).x) * 2.0 - 1.0;
            chosen = vec3<f32>(lp) + select(vec3(0.5) + j * 0.45, vec3(0.5, 0.6, 0.5) + j * PT_FLAME, small);
            own = pt_own_cell(lp, world, ng);
            found = true;
        }
    }
    if !found {
        return vec2(1.0, -1.0);
    }
    if own {
        return vec2(1.0, 1.0);
    }
    var to = chosen - world;
    // A light behind the face lights it only round a corner, as the lightmap spreads it: hidden.
    // But one in the layer of the surface's own block (a fire in a hole in the floor, a lamp set in
    // a wall) shines out of its open face over the surface, as the lightmap spreads it from there:
    // its point is brought out to just over the face. Drawn inside its block, every point lay under
    // the floor's plane, and the floor round the nave's fire pits kept a tenth of its light (w76).
    let behind = -dot(to, ng);
    if behind >= 0.0 {
        if behind > 1.0 {
            return vec2(0.0, 1.0);
        }
        to += ng * (behind + 0.05);
    }
    let dist = length(to);
    let dir = to / max(dist, 1e-4);
    let hit = rt_hit(rel + lift, dir, max(dist - 0.9, 0.0), 0.0);
    return vec2(select(1.0, 0.0, hit.hit && !hit.clear), 1.0);
}

// ---- the lamps' own light (stage 2 of the Remix match, `core:pt_emissive` above 0) ----
//
// In place of the lightmap's block light (its level falling a step a block, then shadowed), the
// light from the lamp itself: I colour cos / (d^2 + r^2), I the light's level times its strength
// (`light_strength`: a torch 1, fire 2.5, lava 2, glowstone 1.5) times `core:pt_emissive`, r its
// size (a flame's small, a glowing block's half a block). Calibrated so that `PT_NEE_AT` blocks off
// (fewer for a dim light) a light of strength 1 gives what the lightmap gives there (the look's own
// curve and colour: `light_on` of the light's level less that), and from there it falls off as light
// does, nearer up to `PT_NEE_HOT` times that. (Matched 1 block off, a torch lit a pool a block or
// two wide and the room went dark past it, s2b cave_torch.) The candidates are drawn as
// above (8, then one in proportion to its estimate here: resampled importance sampling, so a near
// fire beats a far torch) and one shadow ray goes to it. Where no light of the cube's list reaches,
// the lightmap's block light stays (lights past the lists, the far land).

// The light's size squared (blocks): a glowing block's, a flame's.
const PT_NEE_R2_BLOCK: f32 = 0.25;
const PT_NEE_R2_FLAME: f32 = 0.04;
// Where the lamps' light matches the lightmap's (blocks off the light), and how much brighter it
// may get nearer.
const PT_NEE_AT: f32 = 5.0;
const PT_NEE_HOT: f32 = 3.0;
// The most the lamps' light gives a surface, its brightest channel, its hue kept (the world's light
// units: 1 a full lightmap). Past it the display's curve took red to 1 and green after it, and the
// fire's orange went yellow-white on the pillar and wall (s2c fire18000).
const PT_NEE_MAX: f32 = 1.5;
// How far the normal map may change the lamps' light (a share either way): the cosine is the face's,
// times 1 plus the map's difference to it, within this. (Its cosine itself, even 0.3 of its tilt,
// mottled a wall the fire's light grazed: s2a and s2b fire18000.)
const PT_NEE_DETAIL: f32 = 0.2;

// `base:look_pt_lamp_hot` (option 154, 0 as made = `PT_NEE_HOT` 3): how much brighter than at its
// 5-block match a lamp's light may get nearer. At 3 the light is flat with distance within 2.9
// blocks: a torch's pool is about 13 x dimmer at its foot than the inverse square gives (rt-accuracy
// s2). 1000 lifts the plateau, the inverse square all the way in (then the near cap, 1.25 x the
// lightmap, still holds it unless `core:pt_nee_near_cap` is 0). For Ronald's before/after (s5).
const OPT_PT_LAMP_HOT: u32 = 154u;
fn pt_lamp_hot() -> f32 {
    let k = fantasy_opt(OPT_PT_LAMP_HOT);
    return select(PT_NEE_HOT, k, k > 0.0);
}

// `base:look_pt_lamp_sphere` (option 156, 0.09 as made, Ronald 12-03 "make D default"; 0 the old
// flame): a flame (a torch's, a candle's: a listed lamp with the flame bit) as a sphere light of this
// radius in blocks (0.09 a torch's 2 x 2 x 3-pixel flame) at its block's (0.5, 0.6, 0.5), sampled by
// solid angle (`pt_sphere_draw`): its light L cos over the cone it fills, exact inverse square
// outside it and bounded by its own radiance inside, as Blender's and RTX Remix's sphere lights. No
// plateau (`look_pt_lamp_hot`), no softening term, no per-draw cap (`pt_nee_cap`) and no near cap
// (`pt_near`, pixel and bounce) on its light: those stay for glowing blocks and Remix lamps. Its
// radiance is matched to the lightmap where the falloff was (`PT_NEE_AT` blocks off). Measured in
// rt-accuracy s6 (arm D): the inverse square from half a block out, no more noise than the clamps.
const OPT_PT_LAMP_SPHERE: u32 = 156u;
fn pt_lamp_sphere() -> f32 {
    return clamp(fantasy_opt(OPT_PT_LAMP_SPHERE), 0.0, 0.5);
}

// The falloff at `d2` (squared distance) from a light of size `r2` whose match lies `at` blocks off.
fn pt_nee_falloff(d2: f32, r2: f32, at: f32) -> f32 {
    let rs = pt_lamp_sphere();
    if rs > 0.0 && r2 == PT_NEE_R2_FLAME {
        // A sphere light's irradiance facing it: at^2 / d^2 outside, its whole radiance inside.
        return at * at / max(d2, rs * rs);
    }
    return min((at * at + r2) / (d2 + r2), pt_lamp_hot());
}

// A point on a sphere light of radius `rs` whose middle is `c` off the surface, drawn uniformly over
// the cone it fills seen from there (`u` two uniforms): xyz the way to it times its distance, w the
// cone's solid angle (the estimate's weight: L cos over the cone is L cos(drawn) x w). Inside the
// sphere, the half-sphere about the way to its middle.
fn pt_sphere_draw(c: vec3<f32>, rs: f32, u: vec2<f32>) -> vec4<f32> {
    let d2 = dot(c, c);
    let d = sqrt(d2);
    let w = c / max(d, 1e-5);
    let cmax = sqrt(max(1.0 - rs * rs / max(d2, 1e-8), 0.0));
    let ct = 1.0 - u.x * (1.0 - cmax);
    let st = sqrt(max(1.0 - ct * ct, 0.0));
    let ph = 6.2831853 * u.y;
    let a = select(vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0), abs(w.x) > 0.9);
    let t1 = normalize(cross(a, w));
    let t2 = cross(w, t1);
    let dir = t1 * (st * cos(ph)) + t2 * (st * sin(ph)) + w * ct;
    // Where the drawn way meets the sphere (its near side; inside it, its far side).
    let b = d * ct;
    let disc = sqrt(max(rs * rs - (d2 - b * b), 0.0));
    let t = select(b + disc, b - disc, d > rs);
    return vec4(dir * max(t, 1e-3), 6.2831853 * (1.0 - cmax));
}

// How much of a light of level `e` reaches a surface `to` off its middle: (1 - x^2)^2 by x, the
// surface's straight distance from the block over `e`, one smooth window over the whole reach to 0
// at `e` blocks (0.79 at the 5-block match of a level-15 light). Round, as a real light's: by the
// lightmap's axis-wise distance its reach was a diamond that the inverse square ended in hard
// diagonal lines (s2q to s2u lava_glow); whole out to the match and windowed only past it, the
// plateau met the inverse square in a hard rim round each glowstone (s2v). The lists hold every
// light within `e` blocks of a cube the same way (`rt.rs` `light_words`).
fn pt_nee_fade(e: f32, to: vec3<f32>) -> f32 {
    let x = min(length(max(abs(to) - 0.5, vec3(0.0))) / max(e, 1.0), 1.0);
    let w = 1.0 - x * x;
    return w * w;
}

// How far above the lightmap's own block light at a surface a field of lamps' light may sum (a
// lamp with two or more glowing neighbours, bit 31 of its listed word: a lava pit, a glowstone
// wall). Each lamp is matched to the lightmap as if alone, and the lightmap takes the strongest
// light where tracing adds them up: a 10 x 7 lava pit lit the floor round it white, a third over
// the room's lightmap (s2o lava_glow); at twice, the floor round it still bleached pale in the
// tone curve, its edge the lightmap's diamond steps (s2q). A lamp alone keeps its own light
// (capped for all, it took a third of the alcove fire's off its pillar and wall, s2p fire18000).
// Shadows still take the light down freely. The cap scales the field's share of the draws
// (`pt_block_direct`), not the light of a field lamp once drawn: capped only when a field lamp
// was drawn, a lone lamp drawn among them carried the whole field's weight uncapped, a spike
// about 70 times its own light, and the ceiling glowstone's reach over the lava pit's floor
// averaged pale with a hard edge (s2q to s2t lava_glow).
const PT_NEE_SUM: f32 = 1.0;
// How far above the lightmap's own block light at a surface the lamps' light may come, all of
// them, a lone lamp's included (its hue kept): within 1.5 absolute, a glowstone's near field still
// blew out in white ellipses on the wall and floor beside it (s2v lava_glow), and one reservoir's
// draw a red blob on the nave's floor (s2v nave12800, ReSTIR on). Shadows still take it down freely.
const PT_NEE_NEAR: f32 = 1.25;

// `c` within `k` times the luminance of `block`, its hue kept.
// `core:pt_lamp_reach` above 1 (flags bit 13): the lamps' levels raised past Minecraft's (gap row 8,
// Remix's emissives lighting by their material), so their light reaches past the lightmap's own:
// traced wherever a listed lamp reaches, not only where the lightmap has block light. Each lamp's
// draw is capped near what that lamp alone gives at its raised level by Minecraft's falloff
// (`pt_reach_cap`, kept in `PT_REACH_MC`), and the pixel's light near the brighter of that and the
// lightmap's block light (`pt_nee_near_cap`): Minecraft's light is the brightest lamp's, not their
// sum, so a lamp already at 15 (a lantern) lights as at reach 1 and only a dim one raised past the
// lightmap (the amethyst, 5) lights further. (d25 uncapped and d26 capped per lamp alone: the
// lanterns and candles summed lit the whole storeroom, luma 55-95 against Remix's 34.)
var<private> PT_REACH_MC: vec3<f32>;
fn pt_reach_on() -> bool {
    return (pt.flags & 8192u) != 0u;
}
fn pt_reach_most(block: vec3<f32>) -> f32 {
    let b = dot(block, vec3(0.2126, 0.7152, 0.0722));
    return PT_NEE_SUM * select(b, max(b, 1.0), pt_reach_on());
}

fn pt_reach_cap(c: vec3<f32>, level: vec3<f32>, lp: vec3<i32>, world: vec3<f32>, ng: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    if !pt_reach_on() {
        return c;
    }
    // The block in front of the face, as the lightmap is read there, and its taxicab distance.
    let d = abs(vec3<i32>(floor(world + ng * 0.5)) - lp);
    let m = f32(d.x + d.y + d.z);
    let up = vec3(0.0, 1.0, 0.0);
    let o = pt_light_on_each(up, array(vec4(0.0), vec4(0.0, max(level - m, vec3(0.0)) / 15.0), vec4(0.0)), 2u, world, rel);
    let dark = o[0];
    let mc = max(o[1] - dark, vec3(0.0));
    PT_REACH_MC = mc;
    let w = vec3(0.2126, 0.7152, 0.0722);
    return c * min(1.0, PT_NEE_NEAR * dot(mc, w) / max(dot(c, w), 1e-6));
}

// The near cap is applied to each lamp's own light, before the draw is weighed by its chance
// (rt-accuracy s2/s3): held to a cap after that weighing, a rarely drawn lamp's large draws were
// cut and its light lost from the mean (a red lamp beside a blue one kept 0.56 of its red). The
// caller sets the block light to hold it to (`PT_NEAR_BLOCK`) and whether the cap is on.
var<private> PT_NEAR_BLOCK: vec3<f32>;
var<private> PT_NEAR_ON: bool;
fn pt_near(c: vec3<f32>) -> vec3<f32> {
    return select(c, pt_nee_near_cap(c, PT_NEAR_BLOCK, PT_NEE_NEAR), PT_NEAR_ON);
}

fn pt_nee_near_cap(c: vec3<f32>, block: vec3<f32>, k: f32) -> vec3<f32> {
    let w = vec3(0.2126, 0.7152, 0.0722);
    var b = dot(block, w);
    if pt_reach_on() {
        b = max(b, dot(PT_REACH_MC, w));
    }
    return c * min(1.0, k * b / max(dot(c, w), 1e-6));
}

// A lamp's colour where it matches the lightmap (`at_d` blocks off), in the world's light (the
// look's curve and tint): its hue as the lightmap has it a block off, its brightness as there
// (matched off the colour itself, a fire's green and blue run out first).
fn pt_nee_one_off(l: u32, world: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    let level = vec3(f32((l >> 18u) & 15u), f32((l >> 22u) & 15u), f32((l >> 26u) & 15u));
    let at_d = clamp(max(level.r, max(level.g, level.b)) - 1.0, 1.0, PT_NEE_AT);
    let up = vec3(0.0, 1.0, 0.0);
    let o = pt_light_on_each(up, array(vec4(0.0), vec4(0.0, max(level - 1.0, vec3(0.0)) / 15.0), vec4(0.0, max(level - at_d, vec3(0.0)) / 15.0)), 3u, world, rel);
    let dark = o[0];
    let near = max(o[1] - dark, vec3(0.0));
    let far = max(o[2] - dark, vec3(0.0));
    return near * (dot(far, vec3(0.2126, 0.7152, 0.0722)) / max(dot(near, vec3(0.2126, 0.7152, 0.0722)), 1e-4));
}

// The image of texture `tex` (its first frame): an animated texture's first word is where its frames
// start in `frames`, not an image (`world.wgsl`'s `texture_frame`). Read as an image, a campfire's,
// lantern's or lava's light took some other texture's colours (d78: the campfire's light carried
// `core:block/fire`, yet under `look_pt_glow_remix` it lit its wall lavender, d75-d77).
fn pt_tex_image(tex: u32) -> u32 {
    let base = tex_info[tex * 4u];
    if tex_info[tex * 4u + 1u] == 0u {
        return base;
    }
    return frames[base] & 65535u;
}

// Remix gap row 8 (`base:look_pt_lamp_hue`): a white block light's colour as its own texture's, its
// brightness kept. Remix's lights are their emissive textures (the demo's amethyst lights its room
// purple, a redstone torch red); ours took the lightmap's warm white whatever the block. The hue is
// the texture's texels over a 4 x 4 grid, each weighed by its brightness squared and its alpha, so
// a torch's flame or a crystal counts and a stick or a lantern's iron hardly does. Lights with a
// colour of their own (`light_rgb`: levels unequal) and those with no texture (bodies') keep theirs.
const OPT_PT_LAMP_HUE: u32 = 84u;
fn pt_lamp_hue(c: vec3<f32>, l: u32, tex: u32) -> vec3<f32> {
    let k = fantasy_opt(OPT_PT_LAMP_HUE);
    let r = (l >> 18u) & 15u;
    if k <= 0.0 || tex == 0u || r != ((l >> 22u) & 15u) || r != ((l >> 26u) & 15u) {
        return c;
    }
    let t = textures[pt_tex_image(tex - 1u)];
    let size = f32(max(textureDimensions(t).x, 4u));
    let mip = max(log2(size / 4.0), 0.0);
    var sum = vec3(0.0);
    var wsum = 0.0;
    for (var i = 0u; i < 16u; i++) {
        let uv = (vec2(f32(i & 3u), f32(i >> 2u)) + 0.5) / 4.0;
        let s = textureSampleLevel(t, nearest_mipped, uv, mip);
        let b = dot(s.rgb, vec3(0.2126, 0.7152, 0.0722));
        let w = s.a * b * b;
        sum += s.rgb * w;
        wsum += w;
    }
    if wsum <= 1e-6 {
        return c;
    }
    let hue = sum / wsum;
    let lum = dot(c, vec3(0.2126, 0.7152, 0.0722));
    let tinted = hue * (lum / max(dot(hue, vec3(0.2126, 0.7152, 0.0722)), 1e-4));
    return mix(c, tinted, clamp(k, 0.0, 1.0));
}

// `base:look_pt_glow_remix` above 0: a textured lamp's direct light from its glowing surface, as
// Remix's emissive triangles light a room (gap row 7, d29: the glow alone left the storeroom's walls
// warm, 1.7 % purple against Remix's 39.9 %, as only a bounce that hits the small crystal carries
// its light, and the lamps' draws are Minecraft's levels, 15 at most, a lantern's). Its radiance is
// the glow's (the intensity in our units times the texture), over the texture's 4 x 4 grid: each
// texel's colour by the glow's brightness mask and its alpha, so a lantern's small flame in dark
// iron gives little and an amethyst's bright crystal much. Its light falls off by the inverse
// square from there, not to the lightmap's level, and is not capped near the lightmap (with
// `core:pt_lamp_reach` above 1 the lists reach far enough to carry it).
fn pt_glow_remix() -> f32 {
    return fantasy_opt(OPT_PT_GLOW_REMIX) / exp2(clamp(fantasy_opt(OPT_REMIX_UNITS), -16.0, 16.0));
}
fn pt_lamp_emission(tex: u32) -> vec3<f32> {
    let t = textures[pt_tex_image(tex - 1u)];
    let size = f32(max(textureDimensions(t).x, 4u));
    let mip = max(log2(size / 4.0), 0.0);
    var sum = vec3(0.0);
    for (var i = 0u; i < 16u; i++) {
        let uv = (vec2(f32(i & 3u), f32(i >> 2u)) + 0.5) / 4.0;
        let s = textureSampleLevel(t, nearest_mipped, uv, mip);
        let m = smoothstep(PT_GLOW_MASK.x, PT_GLOW_MASK.y, sqrt(dot(s.rgb, vec3(0.2126, 0.7152, 0.0722))));
        sum += s.rgb * m * s.a;
    }
    return sum / 16.0;
}

// `base:look_pt_glow_sat`: that light's colour pushed from its grey (1 + the option times its
// distance from it), its brightness kept. Remix's amethyst lights the storeroom's pale planks at
// saturation 0.65, ours at 0.29 (d35, the same brightness): its brightest texels are pale lilac.
const OPT_PT_GLOW_SAT: u32 = 86u;
// `base:look_pt_glow_level`: a lamp's light under `look_pt_glow_remix` also times its light level
// over 15 to this power (0 as made): at lamp reach 1 with the near cap off the storeroom's level-5
// amethysts flood it where the braziers' fire (15) fits (d87, d88); at 2 both fit (d90). Option 97
// (material maps hold 90-96).
const OPT_PT_GLOW_LEVEL: u32 = 111u;
fn pt_glow_level(word: u32) -> f32 {
    let k = fantasy_opt(OPT_PT_GLOW_LEVEL);
    if k <= 0.0 {
        return 1.0;
    }
    let e = f32(max((word >> 18u) & 15u, max((word >> 22u) & 15u, (word >> 26u) & 15u)));
    return pow(e / 15.0, k);
}
fn pt_glow_sat(c: vec3<f32>) -> vec3<f32> {
    let k = max(fantasy_opt(OPT_PT_GLOW_SAT), 0.0);
    let w = vec3(0.2126, 0.7152, 0.0722);
    let l = dot(c, w);
    let v = max(mix(vec3(l), c, 1.0 + k), vec3(0.0));
    return v * (l / max(dot(v, w), 1e-6));
}

// The lamps' light within `PT_NEE_MAX`, its hue kept.
// With `core:pt_nee_sample_cap` 0 (flags bit 7 clear) a draw is capped only past
// `PT_NEE_FIREFLY` times that: a draw stands for the light of every lamp listed, seen or not, so
// where most are hidden (the storeroom with the floor above in its lists, d10) a seen one carries
// several times the mean and the cap took the room's light down with the noise.
const PT_NEE_FIREFLY: f32 = 8.0;

fn pt_nee_cap(c: vec3<f32>) -> vec3<f32> {
    let most = select(PT_NEE_MAX * PT_NEE_FIREFLY, PT_NEE_MAX, (pt.flags & 128u) != 0u);
    return c * min(1.0, most / max(max(c.r, max(c.g, c.b)), 1e-4));
}

// The cosine for the lamps' light: the face's own, with the normal map's detail within
// `PT_NEE_DETAIL`.
fn pt_nee_cos(n: vec3<f32>, ng: vec3<f32>, dir: vec3<f32>) -> f32 {
    let c = dot(ng, dir);
    return max(c, 0.0) * clamp(1.0 + dot(n, dir) - c, 1.0 - PT_NEE_DETAIL, 1.0 + PT_NEE_DETAIL);
}

// A lamp as drawn: its block, its word in the lists (levels, the flame bit) and its strength.
struct PtLamp {
    lp: vec3<i32>,
    word: u32,
    strength: f32,
    // Its texture plus 1 (`pt_lamp_hue`), 0 none.
    tex: u32,
    // (living fire) 1 a flame's light (the list's strength word, bit 4): it flickers (`pt_flame`).
    flame: u32,
}

// (living fire, 12-03) A flame lamp's flicker this frame: xyz how far its light has moved (blocks),
// w its power's scale, uncapped; the raster pack's own (`flame_flicker` by `flame_seed` of its block,
// as `scene.flames` and the drawn flame), so every path flickers each flame alike. Not a flame, or
// `base:fx_fire` 0: still. Under a denoiser (mode 1) its power stays steady: the denoiser's ~20
// frames of history averaged a flicker away (f1pt: a torch's pool moved 0.4 % where raster's moved
// 3 %), so there `fs_pt_finish` scales the denoised light by it instead (`pt_fire_factor`).
fn pt_flame(lamp: PtLamp) -> vec4<f32> {
    if lamp.flame == 0u || fire_strength() <= 0.0 {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    let fl = flame_flicker(flame_seed(lamp.lp), fire_time());
    return vec4(fl.yzw, select(fl.x, 1.0, pt.mode == 1u));
}

// (living fire) Under a denoiser: how much this pixel's light flickers this frame, for
// `fs_pt_finish` to scale the denoised light by. The flames whose lightmap level matches the hit's
// (`fire_lit`, as the raster pass weighs them), on the lamps' share of the light (`share` the sky's,
// `night_sky_share`): sunlight by a torch stays still.
fn pt_fire_factor(block: vec3<f32>, rel: vec3<f32>, share: f32) -> f32 {
    if pt.mode != 1u {
        return 1.0;
    }
    _ = fire_lit(block, rel);
    return 1.0 + (FIRE_GAIN - 1.0) * (1.0 - share);
}

// The kind's alpha (1 to 1.25: traced) carries the sky's share and the fire's factor to
// `fs_pt_finish`, 6 bits each: the share 0..1, the factor 0.5..1.5 (in 62 steps, so 1 stays 1).
fn pt_kind_alpha(share: f32, fire: f32) -> f32 {
    let s = round(clamp(share, 0.0, 1.0) * 63.0);
    let f = round(clamp(fire - 0.5, 0.0, 1.0) * 62.0);
    return 1.0 + (s + 64.0 * f) / 16384.0;
}

fn pt_kind_share(a: f32) -> f32 {
    let v = u32(round(max(a - 1.0, 0.0) * 16384.0));
    return f32(v & 63u) / 63.0;
}

fn pt_kind_fire(a: f32) -> f32 {
    let v = u32(round(max(a - 1.0, 0.0) * 16384.0));
    return 0.5 + f32((v >> 6u) & 63u) / 62.0;
}

// A lamp's middle as its light leaves it: a flame (bit 30) a little above its block's middle, moved
// with its flicker; a glowing block its middle.
fn pt_lamp_mid(lamp: PtLamp) -> vec3<f32> {
    let small = ((lamp.word >> 30u) & 1u) == 1u;
    return vec3<f32>(lamp.lp) + select(vec3(0.5), vec3(0.5, 0.6, 0.5) + pt_flame(lamp).xyz, small);
}

// What a lamp is likely to give a surface at `world` (normals `n`, `ng`): the draws' weight, as the
// light itself (`pt_block_direct`) without its colour or its shadow; 0 none.
fn pt_nee_target(world: vec3<f32>, n: vec3<f32>, ng: vec3<f32>, lamp: PtLamp) -> f32 {
    let l = lamp.word;
    let e = f32(max((l >> 18u) & 15u, max((l >> 22u) & 15u, (l >> 26u) & 15u)));
    let small = ((l >> 30u) & 1u) == 1u;
    let fade = pt_nee_fade(e, vec3<f32>(lamp.lp) + 0.5 - world);
    let lr = pt_lamp_remix(l, lamp.strength * pt_flame(lamp).w);
    if fade <= 0.0 && lr.w <= 0.0 {
        return 0.0;
    }
    if pt_own_cell(lamp.lp, world, ng) {
        // The surface is the light's own block.
        return lamp.strength * pt_flame(lamp).w * e / 15.0 * PT_NEE_HOT * fade;
    }
    var to = pt_lamp_mid(lamp) - world;
    if lr.w > 0.0 {
        let c = vec3<f32>(lamp.lp) + 0.5 - world;
        if -dot(c, ng) > 1.0 {
            return 0.0;
        }
        let cs = pt_nee_cos(n, ng, normalize(c));
        return select(0.0, luma(pt_lamp_remix_light(lr, c, cs)), cs > 0.0);
    }
    let behind = -dot(to, ng);
    if behind > 1.0 {
        return 0.0;
    }
    if behind >= 0.0 {
        to += ng * (behind + 0.05);
    }
    let d2 = dot(to, to);
    let r2 = select(PT_NEE_R2_BLOCK, PT_NEE_R2_FLAME, small);
    let cs = pt_nee_cos(n, ng, to * inverseSqrt(max(d2, 1e-6)));
    if cs <= 0.0 {
        return 0.0;
    }
    return lamp.strength * pt_flame(lamp).w * e / 15.0 * cs * pt_nee_falloff(d2, r2, clamp(e - 1.0, 1.0, PT_NEE_AT)) * fade;
}

// ---- the lamps' draws reused (ReSTIR, `core:pt_restir`: `PtArgs::flags` bit 1) ----
//
// Each pixel keeps the lamp it drew and that draw's weight (a reservoir, 16 bytes: the lamp's block
// from the surface's and its word, its strength and how many draws it stands for, its weight, and
// which block face it was for). Before its shadow ray it merges last frame's where the surface
// was then (its own pixel when the view holds still) and at two near ones, each kept only for the same face (its own) or a face of the same way within 2
// blocks (a neighbour's), weighed again for this surface: many more lamps tried for the same one
// ray, so less noise where several light a room. A lamp its shadow ray finds hidden is kept at
// weight 0 (`core:pt_restir_vis`, flags bit 4), so the reuse spreads only lamps that are seen.
// (Still biased as the cheap ReSTIR is: the fresh draws' weights have no visibility; the denoiser
// keeps the rest smooth.)
// The near ones (`core:pt_restir_spatial`) are off by default since d19: uncapped they came out at
// 2.7 times no reuse and drifted, and under the caps below they settled the storeroom at a quarter of
// none (eye held); last frame's alone stays within 9 % of none uncapped. To be rebuilt (the counts
// across near pixels are where it goes wrong; neither one visibility test nor the cube lists fixed it).

// How many draws a reservoir may stand for (about 8 frames of fresh draws).
const PT_RES_CAP: f32 = 64.0;
// How far off the near pixels a reservoir reuses lie (pixels, each way).
const PT_RES_NEAR: f32 = 6.0;
// The draws the pixel's reservoir stood for this frame (debug view 20).
var<private> PT_RES_M: f32 = 0.0;
// Debug view 21: for the pixel's first fresh draw, which of `pt_nee_target`'s tests pass (red in
// reach, green not behind the face, blue facing it).
var<private> PT_NEE_DBG: vec3<f32> = vec3(0.0);
// Debug view 25: where the lamp drawn came from (blue a fresh draw, green this pixel's last frame,
// red a near pixel's on the same block, magenta one on another block), a quarter bright when its
// shadow ray found it hidden.
var<private> PT_RES_SRC: vec3<f32> = vec3(0.0);
// What of the drawn lamp's light its shadow ray let through (`rt_through`): stained glass on the
// way colours it (remix-gap: lamp light through glass); `pt_block_direct` takes it on its light.
var<private> PT_LAMP_THROUGH: vec3<f32> = vec3(1.0);

fn pt_nee_tests(world: vec3<f32>, n: vec3<f32>, ng: vec3<f32>, lamp: PtLamp) -> vec3<f32> {
    let l = lamp.word;
    let e = f32(max((l >> 18u) & 15u, max((l >> 22u) & 15u, (l >> 26u) & 15u)));
    let small = ((l >> 30u) & 1u) == 1u;
    let fade = pt_nee_fade(e, vec3<f32>(lamp.lp) + 0.5 - world);
    var to = pt_lamp_mid(lamp) - world;
    let behind = -dot(to, ng);
    if behind >= 0.0 {
        to += ng * (behind + 0.05);
    }
    let cs = pt_nee_cos(n, ng, normalize(to));
    return vec3(select(0.0, 1.0, fade > 0.0), select(0.0, 1.0, behind <= 1.0), select(0.0, 1.0, cs > 0.0));
}

// Whether lamp `y` is seen from a near reservoir's surface, taken as this pixel's point moved by the
// block difference `dc` (`world`, `rel` already moved; the same face's way, so on its plane): one
// shadow ray from just off it to the lamp's middle (a flame's above it), stopping short of the
// lamp's own block.
fn pt_res_sees(world: vec3<f32>, rel: vec3<f32>, ng: vec3<f32>, lift: vec3<f32>, y: PtLamp) -> bool {
    let small = ((y.word >> 30u) & 1u) == 1u;
    var to = pt_lamp_mid(y) - world;
    let behind = -dot(to, ng);
    if behind >= 0.0 {
        to += ng * (behind + 0.05);
    }
    let dist = length(to);
    let through = rt_through(rel + lift, to / max(dist, 1e-4), max(dist - select(0.6, 0.9, small), 0.0));
    return max(through.r, max(through.g, through.b)) > 0.0;
}

// The face a reservoir is for: its block's low 9 bits an axis, the face's way (1-6).
fn pt_res_check(cell: vec3<i32>, ng: vec3<f32>) -> u32 {
    let a = abs(ng);
    var face = select(1u, 2u, ng.x > 0.0);
    if a.y > a.x && a.y >= a.z {
        face = select(3u, 4u, ng.y > 0.0);
    } else if a.z > a.x && a.z > a.y {
        face = select(5u, 6u, ng.z > 0.0);
    }
    let c = vec3<u32>(cell) & vec3(511u);
    return c.x | (c.y << 9u) | (c.z << 18u) | (face << 27u);
}

// A reservoir's block less this one's (each axis wrapped in 9 bits).
fn pt_res_diff(theirs: u32, mine: u32) -> vec3<i32> {
    let d = (vec3<i32>(vec3(theirs, theirs >> 9u, theirs >> 18u) & vec3(511u)) - vec3<i32>(vec3(mine, mine >> 9u, mine >> 18u) & vec3(511u)) + 256) & vec3(511);
    return d - 256;
}

// The lamps' light at a surface at `world` (`rel` camera relative), its shading normal `n` and
// face's `ng`: rgb in the world's light units, a as `pt_block_visibility`'s y (1 lamps in the
// list, drawn or none lighting this face; 0 no list for the cube, -2 no lights at all). `at`: the pixel whose reservoir
// it keeps and reuses (`0xffffffff` none: the bounce's surface), `pix` that pixel; `most` the
// luminance a field of lamps' light may sum to there (`PT_NEE_SUM`).
fn pt_block_direct(world: vec3<f32>, rel: vec3<f32>, n: vec3<f32>, ng: vec3<f32>, lift: vec3<f32>, px: vec2<f32>, at: u32, pix: vec2<i32>, most: f32) -> vec4<f32> {
    PT_LAMP_THROUGH = vec3(1.0);
    let e = pt_block_direct_drawn(world, rel, n, ng, lift, px, at, pix, most);
    return vec4(e.rgb * PT_LAMP_THROUGH, e.a);
}

fn pt_block_direct_drawn(world: vec3<f32>, rel: vec3<f32>, n: vec3<f32>, ng: vec3<f32>, lift: vec3<f32>, px: vec2<f32>, at: u32, pix: vec2<i32>, most: f32) -> vec4<f32> {
    let reuse = at != 0xffffffffu && (pt.flags & 2u) != 0u;
    PT_RES_M = 0.0;
    PT_REACH_MC = vec3(0.0);
    if pt_lights[1] == 0u {
        return vec4(0.0, 0.0, 0.0, -2.0);
    }
    let cell = vec3<i32>(floor(world + ng * 0.5));
    let cube = cell >> vec3(4u);
    let base = 2u + pt_lights[0] * 4u;
    let strengths = base + pt_lights[1];
    let r = pt_light_find(cube);
    let total = r.y;
    // A draw kept for the lamps alone and one for a field's, each among its own by weight: the
    // field's share is scaled to its cap below, before one of the two is taken.
    var y = PtLamp(vec3(0), 0u, 0.0, 0u, 0u);
    var y_p = 0.0;
    var w_sum = 0.0;
    var yf = PtLamp(vec3(0), 0u, 0.0, 0u, 0u);
    var yf_p = 0.0;
    var w_field = 0.0;
    var m = 0.0;
    // Where the chosen lamp came from (0-2 a reused reservoir, 3 the fresh draws) and the field's.
    var y_from = 3u;
    var yf_from = 3u;
    // Fresh draws among the cube's list, each as likely.
    if total > 0u {
        for (var k = 0u; k < PT_LIGHT_CANDIDATES; k++) {
            let t = min(u32(pt_rand(px, 16u + k * 2u).x * f32(total)), total - 1u);
            let l = pt_lights[base + r.x + t];
            let sw = pt_lights[strengths + r.x + t];
            let lamp = PtLamp(vec3<i32>(i32(l & 63u), i32((l >> 6u) & 63u), i32((l >> 12u) & 63u)) - 16 + cube * 16, l, f32(sw & 15u) * 0.25, sw >> 8u, (sw >> 4u) & 1u);
            m += 1.0;
            if k == 0u && pt.debug == 21u {
                PT_NEE_DBG = pt_nee_tests(world, n, ng, lamp) * select(1.0, 0.5, lamp.strength <= 0.0);
            }
            let p = pt_nee_target(world, n, ng, lamp);
            if p <= 0.0 {
                continue;
            }
            // Its weight over the chance of drawing it (1 in `total`).
            let w = p * f32(total);
            if (lamp.word >> 31u) == 1u {
                w_field += w;
                if pt_rand(px, 17u + k * 2u).x * w_field < w {
                    yf = lamp;
                    yf_p = p;
                    yf_from = 3u;
                }
            } else {
                w_sum += w;
                if pt_rand(px, 17u + k * 2u).x * w_sum < w {
                    y = lamp;
                    y_p = p;
                    y_from = 3u;
                    PT_RES_SRC = vec3(0.0, 0.0, 1.0);
                }
            }
        }
    }
    // Last frame's at this pixel and two near ones.
    let check = pt_res_check(cell, ng);
    // Each reused reservoir's draws and block (for the count below).
    var res_m = array<f32, 3>(0.0, 0.0, 0.0);
    var res_dc = array<vec3<i32>, 3>(vec3(0), vec3(0), vec3(0));
    if reuse {
        for (var j = 0u; j < 3u; j++) {
            // The near pixels' (`core:pt_restir_spatial`, flags bit 8) and this pixel's own
            // (`core:pt_restir_temporal`, bit 9), each switchable for A/B.
            if (j == 0u && (pt.flags & 512u) == 0u) || (j > 0u && (pt.flags & 256u) == 0u) {
                continue;
            }
            // Where this surface was on last frame's screen (`core:pt_restir_motion`, flags bit
            // 5): the camera's motion, as the denoiser reprojects (`denoise.wgsl`), so a turning
            // or walking view keeps its lamps (the face test below still drops what moved off).
            // At the same pixel, every reservoir was lost to the face test while the view moved.
            var was = pix;
            if (pt.flags & 32u) != 0u && scene.taa.z > 0.5 {
                let fs = vec2<f32>(pt.size);
                let uv = (vec2<f32>(pix) + 0.5) / fs;
                let now = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0) - scene.taa.xy;
                let then = scene.taa_prev * vec4(rel, 1.0);
                if then.w > 1e-6 {
                    was = vec2<i32>(floor((uv + (then.xy / then.w - now) * vec2(0.5, -0.5)) * fs));
                }
            }
            if any(was < vec2(0)) || any(was >= vec2<i32>(pt.size)) {
                continue;
            }
            var q = was;
            if j > 0u {
                let o = (pt_rand(px, 60u + j).xy * 2.0 - 1.0) * PT_RES_NEAR;
                q = clamp(was + vec2<i32>(round(o)), vec2(0), vec2<i32>(pt.size) - 1);
            }
            let v = pt_res_prev[u32(q.y) * pt.size.x + u32(q.x)];
            if v.w == 0u || (v.w >> 27u) != (check >> 27u) {
                continue;
            }
            let dc = pt_res_diff(v.w, check);
            if (j == 0u && any(dc != vec3(0))) || any(abs(dc) > vec3(2)) {
                continue;
            }
            let lamp = PtLamp(cell + dc + vec3<i32>(i32(v.x & 63u), i32((v.x >> 6u) & 63u), i32((v.x >> 12u) & 63u)) - 32, v.x, f32(v.y & 15u) * 0.25, (v.y >> 12u) & 0x7FFFFu, v.y >> 31u);
            let mq = min(f32((v.y >> 4u) & 255u), PT_RES_CAP);
            res_m[j] = mq;
            res_dc[j] = dc;
            let p = pt_nee_target(world, n, ng, lamp);
            let w = p * bitcast<f32>(v.z) * mq;
            if w <= 0.0 {
                continue;
            }
            if (lamp.word >> 31u) == 1u {
                w_field += w;
                if pt_rand(px, 70u + j).x * w_field < w {
                    yf = lamp;
                    yf_p = p;
                    yf_from = j;
                }
            } else {
                w_sum += w;
                if pt_rand(px, 70u + j).x * w_sum < w {
                    y = lamp;
                    y_p = p;
                    y_from = j;
                    PT_RES_SRC = select(select(vec3(1.0, 0.0, 1.0), vec3(1.0, 0.0, 0.0), all(dc == vec3(0))), vec3(0.0, 1.0, 0.0), j == 0u);
                }
            }
        }
    }
    // The field's share at most `most`: its weights stand for its summed light over the draws
    // (a lamp's light is its weight times its colour at the match per level), counted over every
    // draw seen (the count below is at most that, so the share is if anything kept a little lower).
    if w_field > 0.0 {
        let seen = m + res_m[0] + res_m[1] + res_m[2];
        let e = f32(max((yf.word >> 18u) & 15u, max((yf.word >> 22u) & 15u, (yf.word >> 26u) & 15u)));
        let per = dot(pt_nee_one_off(yf.word, world, rel), vec3(0.2126, 0.7152, 0.0722)) * 15.0 / max(e, 1.0) * pt.emissive;
        let s = min(1.0, most / max(w_field / seen * per, 1e-6));
        w_field *= s;
        if pt_rand(px, 75u).x * (w_sum + w_field) < w_field {
            y = yf;
            y_p = yf_p;
            y_from = yf_from;
        }
        w_sum += w_field;
    }
    if y_p <= 0.0 {
        PT_RES_M = m;
        // Lamps in the list but none lighting this face (all behind it or out of reach): none of
        // their light, not the lightmap's. The lightmap's floods round a wall, so falling back to
        // it lit a wall's near face from a torch behind it (s2l wall); it stays only where the
        // cube has no list (`0`).
        return vec4(0.0, 0.0, 0.0, select(1.0, 0.0, total == 0u));
    }
    // The draws the chosen lamp stands for: this pixel's fresh ones, and each reused reservoir's
    // only where that lamp could light the reservoir's own surface (its block, this face). Counting
    // every reservoir's draws darkened the fires' light by 5-20 % (s2h, s2j nave12800 and
    // fire18000): a near surface that can't see the chosen lamp (it lies behind it) could never
    // have drawn it.
    // And with `core:pt_restir_bias` (flags bit 6) a near reservoir's draws count only where the
    // chosen lamp is seen from its surface (one shadow ray each: the ray-traced bias correction of
    // the ReSTIR papers, Bitterli et al. 2020 and Wyman et al. 2023). Counted wherever the lamp
    // could light them, a cluttered room's neighbours that can't see it diluted it: the lamps'
    // light came out 40 % under no reuse at all (d7 storeroom: 49 against 83).
    // With `core:pt_restir_vis_det` (flags bit 10) a reservoir is kept at weight 0 by the same
    // test (`pt_res_sees`, a ray to the lamp's middle) that counts it here, near ones on this
    // pixel's own block included; the light itself keeps its shadow ray to a point on the lamp
    // (soft edges). Zeroed by that random-point ray and counted by the middle one, the two
    // disagreed in every penumbra and the spatial reuse drifted: the storeroom's lamps' light
    // settled at a quarter of no reuse within 30 s, eye held (d13, d14; a model of the chain gave
    // 0.4-0.6 of the truth that way, 0.95-1.05 with one test for both). It changed nothing (d15):
    // the drift was the lists, below. Kept for A/B.
    // With `core:pt_restir_lists` (flags bit 11) a reservoir's draws, this pixel's fresh ones
    // too, count only where the chosen lamp is in the list of the reservoir's cube: each cube lists
    // its own (the 48 strongest that reach it), so a near pixel across a cube's edge could not have
    // drawn a lamp of this one's, and counted it diluted every lamp its reservoir passed on. The
    // storeroom's lamps' light settled at a sixth of no reuse within 30 s with no visibility in the
    // reuse at all (d16, eye held); a model of the chain gave 0.5 that way and 0.99 counted by list.
    // It changed nothing in the game (d18: 15.1 against 14.8): kept for A/B.
    let det = (pt.flags & 1024u) != 0u;
    let lists = (pt.flags & 2048u) != 0u;
    var listed_here = true;
    if lists {
        listed_here = pt_light_listed(cube, y.lp);
        if !listed_here {
            m = 0.0;
        }
    }
    for (var j = 0u; j < 3u; j++) {
        let dc = vec3<f32>(res_dc[j]);
        var listed = true;
        if lists && res_m[j] > 0.0 {
            let cq = (cell + res_dc[j]) >> vec3(4u);
            listed = select(pt_light_listed(cq, y.lp), listed_here, all(cq == cube));
        }
        if res_m[j] > 0.0 && listed && (all(res_dc[j] == vec3(0)) || pt_nee_target(world + dc, n, ng, y) > 0.0) {
            var seen = true;
            if j > 0u && (any(res_dc[j] != vec3(0)) || det) && (pt.flags & 64u) != 0u && y_p > 0.0 {
                seen = pt_res_sees(world + dc, rel + dc, ng, lift, y);
            }
            if seen {
                m += res_m[j];
            }
        }
    }
    // At least the draws of the reservoir the lamp came from (a lamp passed on from a cube further
    // off than its neighbours' lists).
    if m <= 0.0 {
        m = select(res_m[min(y_from, 2u)], f32(PT_LIGHT_CANDIDATES), y_from == 3u);
    }
    PT_RES_M = m;
    // (RIS: what was chosen, over its estimate, times the draws' mean weight.)
    let ris = w_sum / (m * y_p);
    let l = y.word;
    let lp = y.lp;
    // The reservoir kept for the next frame and the neighbours, written once its shadow ray is
    // known (visibility reuse, Bitterli et al. 2020, section 4.3): a lamp this surface can't see
    // is kept with weight 0 and its draws still counted, so the reuse carries on only lamps that
    // light something. Kept unseen ones at full weight, every reservoir round the storeroom's
    // candles held lamps behind its walls and most of the room went dark (d2, debug 15 red).
    var keep = false;
    var kept = vec4(0u);
    if reuse {
        let o = lp - cell + 32;
        if all(o >= vec3(0)) && all(o < vec3(64)) {
            let word = u32(o.x) | (u32(o.y) << 6u) | (u32(o.z) << 12u) | (l & 0xFFFC0000u);
            let q = u32(round(y.strength * 4.0)) & 15u;
            // y: the strength (bits 0-3), the draws (4-11), the texture plus 1 (12-30), a flame (31).
            kept = vec4(word, q | (u32(min(m, PT_RES_CAP)) << 4u) | (min(y.tex, 0x7FFFFu) << 12u) | (y.flame << 31u), bitcast<u32>(ris), check);
            keep = true;
            pt_res[at] = kept;
            if det && (pt.flags & 16u) != 0u && !pt_res_sees(world, rel, ng, lift, y) {
                pt_res[at] = vec4(kept.xy, bitcast<u32>(0.0), kept.w);
            }
        }
    }
    let small = ((l >> 30u) & 1u) == 1u;
    let fade = pt_nee_fade(f32(max((l >> 18u) & 15u, max((l >> 22u) & 15u, (l >> 26u) & 15u))), vec3<f32>(lp) + 0.5 - world);
    // (living fire) A flame's flicker: its power and where its light now comes from.
    let flick = pt_flame(y);
    let chosen_s = y.strength * flick.w * fade;
    // Its colour where it matches the lightmap, facing it.
    let level = vec3(f32((l >> 18u) & 15u), f32((l >> 22u) & 15u), f32((l >> 26u) & 15u));
    let at_d = clamp(max(level.r, max(level.g, level.b)) - 1.0, 1.0, PT_NEE_AT);
    let one_off = pt_lamp_hue(pt_nee_one_off(l, world, rel), l, y.tex);
    if pt_own_cell(lp, world, ng) {
        return vec4(pt_nee_cap(pt_near(one_off * chosen_s * PT_NEE_HOT * pt.emissive) * ris), 1.0);
    }
    // A point on the light, a new one each frame (as `pt_block_visibility`), and one shadow ray.
    let jit = vec3(pt_rand(px, 40u).xy, pt_rand(px, 48u).x) * 2.0 - 1.0;
    // (A Remix campfire or crystal, `pt_lamp_remix`: a point in its sphere's box at the block's middle.)
    let lr = pt_lamp_remix(l, y.strength * flick.w);
    var to = vec3<f32>(lp) + select(vec3(0.5, 0.6, 0.5) + flick.xyz + jit * PT_FLAME, vec3(0.5) + jit * lr.w, lr.w > 0.0) - world;
    var short = 0.9;
    // How far the light is for its falloff: from the block's middle, as `pt_nee_target` and the
    // 5-block match measure it (only which point the ray aims at moves to a face).
    var mid = to;
    if !small && lr.w <= 0.0 {
        // A glowing block shines from its faces: one of the three facing this surface, drawn by
        // how much of it faces it (so on average the whole block's light), a point on it, and
        // the ray stopping at it. A face buried in the floor or ceiling then shades as it should
        // and an open one lights even at a grazing look; aimed at a point inside the block, the
        // ray's last stretch ran through the floor or ceiling beside lava in a pit or glowstone
        // in a ceiling, which took the pit's light and cut hard wedges into the walls (s2i
        // lava_glow).
        let c = vec3<f32>(lp) + 0.5 - world;
        mid = c;
        let mb = -dot(c, ng);
        if mb >= 0.0 {
            mid += ng * (mb + 0.05);
        }
        let a = abs(c);
        let u = pt_rand(px, 56u).x * (a.x + a.y + a.z);
        var axis = vec3(0.0, 0.0, 1.0);
        if u < a.x {
            axis = vec3(1.0, 0.0, 0.0);
        } else if u < a.x + a.y {
            axis = vec3(0.0, 1.0, 0.0);
        }
        to = c - axis * sign(c) * 0.5 + (vec3(1.0) - axis) * jit * 0.48;
        short = 0.03;
    }
    // A flame as a sphere light (`look_pt_lamp_sphere`): a point drawn over the cone it fills, the
    // ray stopping at its surface; its part below the surface's horizon gives no light (cs 0).
    let rs = select(0.0, pt_lamp_sphere(), small && lr.w <= 0.0);
    var omega = 0.0;
    if rs > 0.0 {
        let sd = pt_sphere_draw(vec3<f32>(lp) + vec3(0.5, 0.6, 0.5) + flick.xyz - world, rs, jit.xy * 0.5 + 0.5);
        to = sd.xyz;
        omega = sd.w;
        short = 0.01;
    }
    let behind = -dot(to, ng);
    if behind >= 0.0 && rs <= 0.0 {
        to += ng * (behind + 0.05);
    }
    let d2 = dot(to, to);
    let dist = sqrt(d2);
    let dir = to / max(dist, 1e-4);
    let cs = pt_nee_cos(n, ng, dir);
    if cs <= 0.0 {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    var reach = max(dist - short, 0.0);
    if rs > 0.0 {
        // A sphere flame's shadow ray stops where it enters the lamp's own block: its own model (a
        // lantern's frame and glass round the flame, a torch's stick) casts no shadow of its light,
        // as the old flame's ray stopping 0.9 short (rt-accuracy s8: ended at the sphere, a lantern's
        // own body left the floor round it dark, 0.04 of the inverse square half a block out).
        let lo = vec3<f32>(lp) - world;
        let inv = 1.0 / select(dir, vec3(1e-6), abs(dir) < vec3(1e-6));
        let ta = lo * inv;
        let tb = (lo + 1.0) * inv;
        let t0 = min(ta, tb);
        let enter = max(t0.x, max(t0.y, t0.z));
        reach = clamp(enter - 0.01, 0.0, reach);
    }
    let through = rt_through(rel + lift, dir, reach);
    if max(through.r, max(through.g, through.b)) <= 0.0 {
        if keep && (pt.flags & 16u) != 0u && !det {
            pt_res[at] = vec4(kept.xy, bitcast<u32>(0.0), kept.w);
        }
        PT_RES_SRC *= 0.25;
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    PT_LAMP_THROUGH = through;
    if lr.w > 0.0 {
        // The Remix campfire's or crystal's light (`pt_lamp_remix`): uncapped, near the lightmap too.
        PT_REACH_MC = vec3(1e4);
        return vec4(pt_near(pt_lamp_remix_light(lr, vec3<f32>(lp) + 0.5 - world, cs) * pt.emissive) * ris, 1.0);
    }
    let r2 = select(PT_NEE_R2_BLOCK, PT_NEE_R2_FLAME, small);
    let glow = pt_glow_remix();
    if glow > 0.0 && y.tex != 0u {
        // From its surface (`pt_lamp_emission`), uncapped near the lightmap (`PT_REACH_MC` past any),
        // times its block's `light_strength` (fire 2.5, lava 2, glowstone 1.5, the rest 1 unless a
        // block's data says otherwise) as the lightmap-matched draw below.
        PT_REACH_MC = vec3(1e4);
        // (Debug view 21 under it: the drawn lamp's emission, its texture's glow, bright x 4.)
        if pt.debug == 21u {
            PT_NEE_DBG = pt_lamp_emission(y.tex) * 4.0;
        }
        if rs > 0.0 {
            // The sphere's light: L cos over its cone, L its radiance (its light 1 block off over pi rs^2).
            let fs = pt_glow_sat(pt_lamp_emission(y.tex)) * glow * pt_glow_level(y.word) * chosen_s * cs * omega / (3.14159265 * rs * rs);
            return vec4(fs * pt.emissive * ris, 1.0);
        }
        let fe = pt_glow_sat(pt_lamp_emission(y.tex)) * glow * pt_glow_level(y.word) * chosen_s * cs / (select(d2, dot(mid, mid), !small) + r2);
        return vec4(pt_nee_cap(pt_near(fe * pt.emissive) * ris), 1.0);
    }
    if rs > 0.0 {
        // The sphere's light, its radiance matched to the lightmap `at_d` blocks off (at_d^2 / pi rs^2).
        let fs = pt_reach_cap(one_off * chosen_s * cs * omega * at_d * at_d / (3.14159265 * rs * rs), level, lp, world, ng, rel);
        return vec4(fs * pt.emissive * ris, 1.0);
    }
    let f = pt_reach_cap(one_off * chosen_s * cs * pt_nee_falloff(select(d2, dot(mid, mid), !small), r2, at_d), level, lp, world, ng, rel);
    return vec4(pt_nee_cap(pt_near(f * pt.emissive) * ris), 1.0);
}

// ---- the lamps light the air (Remix gap row 20, `base:look_pt_lamp_air`) ----
//
// Remix lights a thin even medium out to 256 m by every light (its froxels' volumetric ReSTIR): a
// lamp shows a glow in the air round it and beams past what shades it, and the demo's storeroom
// is veiled in the amethyst's purple (d41). Our mist is lit by the sun alone. Here each traced
// pixel takes `PT_AIR_STEPS` points spread along its view ray (stratified, a new jitter each frame).
// At each it tries `PT_AIR_CANDIDATES` lamps from its cube's list, keeps one in proportion to the
// light each would give there unshadowed (resampled importance sampling, as the surfaces' draws),
// works out that lamp's light as the surfaces' draws do (the lightmap-matched falloff, or the Remix
// glow's inverse square), sends one shadow ray to it, and adds the light scattered toward the eye:
// the option's density (per block) times a quarter of that light (an even phase, 1 / 4 pi, in the
// world's light units, where a white surface's colour is its light: a lamp's light L is E / pi),
// times the stretch of ray the point stands for. Each point's share is capped at `PT_NEE_MAX`
// after its weight. Temporal anti-aliasing averages the draws. The medium's own dimming is left out
// (Remix's lets 0.999 through over 200 m). Only where the pixel is traced (terrain within
// `PT_REACH`): glass, water, models and the sky keep theirs. 0.002 as made (d61: the storeroom's darks
// lifted to Remix's), 0 off.
// (d58, v1: one lamp drawn as likely as any and its light times the list's length, capped before
// that, two points: the storeroom veiled thick and grainy at 0.005, specks over the nave.)
const OPT_PT_LAMP_AIR: u32 = 88u;
const PT_AIR_STEPS: u32 = 3u;
const PT_AIR_CANDIDATES: u32 = 4u;
// How far along the view ray the air is lit, blocks: the nave's braziers stand 19-46 blocks off.
const PT_AIR_REACH: f32 = 96.0;

// A listed lamp's light at `world` in the air, unshadowed and without its colour: the draws' weight.
fn pt_air_target(world: vec3<f32>, lamp: PtLamp) -> f32 {
    let l = lamp.word;
    let e = f32(max((l >> 18u) & 15u, max((l >> 22u) & 15u, (l >> 26u) & 15u)));
    let small = ((l >> 30u) & 1u) == 1u;
    let to = pt_lamp_mid(lamp) - world;
    if all(lamp.lp == vec3<i32>(floor(world))) {
        return 0.0;
    }
    let fade = pt_nee_fade(e, to);
    let r2 = select(PT_NEE_R2_BLOCK, PT_NEE_R2_FLAME, small);
    return lamp.strength * pt_flame(lamp).w * e / 15.0 * fade * pt_nee_falloff(dot(to, to), r2, clamp(e - 1.0, 1.0, PT_NEE_AT));
}

fn pt_lamp_air(rel: vec3<f32>, px: vec2<f32>) -> vec3<f32> {
    let k = fantasy_opt(OPT_PT_LAMP_AIR);
    if k <= 0.0 || pt_lights[1] == 0u {
        return vec3(0.0);
    }
    let dist = length(rel);
    let span = min(dist, PT_AIR_REACH);
    if span <= 0.05 {
        return vec3(0.0);
    }
    let dir = rel / dist;
    let origin = vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz;
    let base = 2u + pt_lights[0] * 4u;
    let strengths = base + pt_lights[1];
    let glow = pt_glow_remix();
    var sum = vec3(0.0);
    for (var i = 0u; i < PT_AIR_STEPS; i++) {
        let u = pt_rand(px, 90u + i * 2u);
        let t = (f32(i) + u.x) / f32(PT_AIR_STEPS) * span;
        let at_rel = dir * t;
        let world = origin + at_rel;
        let cube = vec3<i32>(floor(world)) >> vec3(4u);
        let r = pt_light_find(cube);
        if r.y == 0u {
            continue;
        }
        // The candidates, one kept by weight (each drawn 1 in the list's length).
        var y = PtLamp(vec3(0), 0u, 0.0, 0u, 0u);
        var y_p = 0.0;
        var w_sum = 0.0;
        for (var c = 0u; c < PT_AIR_CANDIDATES; c++) {
            let v = pt_rand(px, 100u + i * 16u + c * 2u);
            let j = min(u32(v.x * f32(r.y)), r.y - 1u);
            let l = pt_lights[base + r.x + j];
            let sw = pt_lights[strengths + r.x + j];
            let lamp = PtLamp(vec3<i32>(i32(l & 63u), i32((l >> 6u) & 63u), i32((l >> 12u) & 63u)) - 16 + cube * 16, l, f32(sw & 15u) * 0.25, sw >> 8u, (sw >> 4u) & 1u);
            let p = pt_air_target(world, lamp);
            if p <= 0.0 {
                continue;
            }
            let w = p * f32(r.y);
            w_sum += w;
            if v.y * w_sum < w {
                y = lamp;
                y_p = p;
            }
        }
        if y_p <= 0.0 {
            continue;
        }
        let l = y.word;
        let small = ((l >> 30u) & 1u) == 1u;
        let to = pt_lamp_mid(y) - world;
        let d2 = dot(to, to);
        let d = sqrt(d2);
        let through = rt_through(at_rel, to / max(d, 1e-4), max(d - select(0.55, 0.9, small), 0.0));
        if max(through.r, max(through.g, through.b)) <= 0.0 {
            continue;
        }
        let level = vec3(f32((l >> 18u) & 15u), f32((l >> 22u) & 15u), f32((l >> 26u) & 15u));
        let e = max(level.r, max(level.g, level.b));
        let s = y.strength * pt_flame(y).w * pt_nee_fade(e, to);
        let r2 = select(PT_NEE_R2_BLOCK, PT_NEE_R2_FLAME, small);
        var light: vec3<f32>;
        if glow > 0.0 && y.tex != 0u {
            light = pt_glow_sat(pt_lamp_emission(y.tex)) * glow * pt_glow_level(y.word) * s / (d2 + r2);
        } else {
            light = pt_lamp_hue(pt_nee_one_off(l, world, at_rel), l, y.tex) * s * pt_nee_falloff(d2, r2, clamp(e - 1.0, 1.0, PT_NEE_AT));
        }
        // Its weight: the candidates' mean weight over the kept one's target.
        let ris = w_sum / (f32(PT_AIR_CANDIDATES) * y_p);
        let one = light * through * ris;
        sum += one * min(1.0, PT_NEE_MAX / max(max(one.r, max(one.g, one.b)), 1e-4));
    }
    return sum * (k * 0.25 * span / f32(PT_AIR_STEPS) * pt.emissive);
}

// ---- plain (`core:pt_plain`): vanilla's math, and only what tracing adds to it ----
//
// The world's pass without a pack (the engine's `world.wgsl`): the texel times its tint, its face's
// shade and the lightmap's curve, multiplied in sRGB values as vanilla does; no grade, no haze, no
// specular. Tracing adds two things: the sky level the lightmap's flood fill guesses becomes the
// sky's share the surface sees (a ray that gets out counts whole, one that meets a surface counts
// that surface's own sky light, so a wall over open ground stays as vanilla's and a cave's goes
// dark by its shape), and the sun's shadow (a face the traced sun misses loses `PT_PLAIN_SUN` of
// the daylight). The block light is shadowed as in the look's path. For Ronald's stage-1 compare
// (ours plain against vanilla): PT that differs from vanilla only where tracing does.
const PT_PLAIN_SUN: f32 = 0.3;

fn pt_srgb_encode(l: vec3<f32>) -> vec3<f32> {
    let c = max(l, vec3(0.0));
    return select(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3(0.0031308));
}

fn pt_srgb_decode(s: vec3<f32>) -> vec3<f32> {
    let c = max(s, vec3(0.0));
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

// Vanilla's lightmap (`common.wgsl`) at `light` (sky, then the block light's channels, 0..1).
fn pt_lightmap(light: vec4<f32>) -> vec3<f32> {
    return lightmap(light, scene.params.z, scene.light.x, scene.light.y, scene.light.w, scene.environment.x);
}

// The plain pixel at `at` (see above): `h` the surface met, `n` its normal, `ng` its face's, `sun`
// the traced sun on it (0..1, 0 facing away), `albedo` the G-buffer's (linear, tinted).
fn pt_plain(at: u32, px: vec2<f32>, h: RtHit, ng: vec3<f32>, lift: vec3<f32>, sun: f32, albedo: vec3<f32>, glow: f32) {
    // The sky's share: one cosine ray a frame about the face (the denoisers average them).
    let b = rt_hit(h.rel + lift, pt_cosine(ng, pt_noise(px)), 96.0, 2.0);
    let access = select(1.0, clamp(b.light.x, 0.0, 1.0), b.hit);
    let blk = h.light.yzw;
    let none = pt_lightmap(vec4(0.0));
    var light = mix(pt_lightmap(vec4(0.0, blk)), pt_lightmap(vec4(1.0, blk)), access);
    // The sun's shadow on the daylight the surface sees.
    let day = max(pt_lightmap(vec4(1.0, 0.0, 0.0, 0.0)) - none, vec3(0.0));
    light -= day * access * PT_PLAIN_SUN * clamp(light_strength(), 0.0, 1.0) * (1.0 - clamp(sun, 0.0, 1.0));
    // The block light, as much of it as reaches the surface.
    let block = max(pt_lightmap(vec4(0.0, blk)) - none, vec3(0.0));
    if max(block.r, max(block.g, block.b)) > 1e-4 {
        let vis = pt_block_visibility(h.world, h.rel, ng, lift, px).x;
        light -= block * ((1.0 - vis) * PT_BLOCK_SHADOW);
    }
    // Debug 17 and 18 (plain only): the sky's share as traced (grey), the traced sun on the face
    // (yellow; blue where the face looks away from it).
    if pt.debug == 17u || pt.debug == 18u {
        var out = vec3(access);
        if pt.debug == 18u {
            out = select(vec3(0.0, 0.0, 0.3), vec3(1.0, 0.9, 0.0) * clamp(sun, 0.0, 1.0), dot(ng, light_dir()) > 0.0);
        }
        pt_out[at] = vec4(out, 0.0);
        pt_out[at + 2u] = vec4(0.0, 0.0, 0.0, 2.0);
        return;
    }
    light = clamp(light, vec3(0.0), vec3(1.0)) * normal_shade(ng);
    // A glowing texel at least its glow, as the engine's `max(light, tint * e)` (the G-buffer's
    // alpha under plain, `gbuffer` in world.wgsl; the tint is in the albedo): lit as plain
    // colour a campfire's flame came out dimmer than raster's (fire2, 11-26).
    light = max(light, vec3(glow));
    let surface = pt_srgb_decode(pt_srgb_encode(albedo) * light);
    // The light alone for the denoisers (the surface over its albedo), no specular, no air.
    pt_out[at] = vec4(surface / max(albedo, vec3(1e-4)), select(PT_SKY_T, max(b.t, 1e-3), b.hit));
    pt_out[at + 1u] = vec4(0.0);
    pt_out[at + 2u] = vec4(select(surface, vec3(0.0), pt.mode == 1u), 1.0);
}

@compute @workgroup_size(8, 8)
fn cs_trace(@builtin(global_invocation_id) id: vec3<u32>) {
    look_init();
    if id.x >= pt.size.x || id.y >= pt.size.y {
        return;
    }
    let at = (id.y * pt.size.x + id.x) * 3u;
    RT_GLASS_CLEAR = glass_remix();
    RT_ALPHA_EXACT = rt_alpha_exact();
    // No lamp kept here unless the lamps' light below keeps one (`pt_block_direct`).
    pt_res[id.y * pt.size.x + id.x] = vec4(0u);
    pt_out[at] = vec4(0.0);
    pt_out[at + 1u] = vec4(0.0);
    pt_out[at + 2u] = vec4(0.0);
    let ip = vec2<i32>(id.xy);
    let d = textureLoad(textures[pt.depth], ip, 0).r;
    if d <= 0.0 {
        return;
    }
    let px = vec2<f32>(id.xy) + 0.5;
    let ndc = vec2(px.x / f32(pt.size.x) * 2.0 - 1.0, 1.0 - px.y / f32(pt.size.y) * 2.0);
    let c = scene.inv_view_proj * vec4(ndc, d, 1.0);
    let rel = c.xyz / c.w;
    let dist = length(rel);
    // The far land keeps the world's own light (traced shadows hand it to the far map from 256
    // blocks too): its rays are the dearest and its detail the least.
    // Debug 7: the picture, with a line where the traced land ends.
    if pt.debug == 7u && abs(dist - PT_REACH) < 1.5 {
        pt_out[at] = vec4(1.0, 0.0, 1.0, 0.0);
        pt_out[at + 2u] = vec4(0.0, 0.0, 0.0, 2.0);
        return;
    }
    if dist > PT_REACH || pt.debug == 12u {
        return;
    }
    let v = -rel / dist;
    // The ray cone's start (`pt_cone_lod`): half the angle between this pixel's ray and the next
    // row's, and the eye ray's radius at the G-buffer's surface.
    let c_next = scene.inv_view_proj * vec4(ndc + vec2(0.0, 2.0 / f32(pt.size.y)), d, 1.0);
    PT_SPREAD = 0.5 * length(normalize(c_next.xyz / c_next.w) - rel / dist);
    PT_CONE_R0 = dist * PT_SPREAD;
    // Out to the farthest hit the test below accepts: one past it fails either way (the same
    // pixels traced), and the ray walks no further. The cubes' faces and quads alone: a distant
    // tile it met would be no pixel traced either (the G-buffer has none), and the hidden ones
    // under the cubes cost each ray their shader's asking. The world's `pt_takes` asks the same.
    // From the near plane (the projection's 0.05), as the world draws: a face through the eye
    // itself is clipped there, and traced from the eye it stopped every ray crossing it. A slab made
    // a full block by the showcase import's full shapes stood against the nave's camera, and half
    // the screen kept the world's pixel (debug 16 blue, the parity5 nave's seam, 11-25).
    // And past a face met from behind (the world culls back faces, the rays don't): the eye on a
    // block's corner starts the ray inside that block, and it met the block's inner faces first.
    // A cutout (leaves, plants) as the world drew it (`base:look_pt_cutout_drawn`, 157, on as made:
    // the prelude's `RT_CUTOUT_AT`): passed where nearer than the depth, hit at it. The ray's own
    // texel and the raster's alpha test disagreed at the leaves' texel edges, flickering with the
    // jitter: 6 % of the nave's leaf pixels kept the world's undenoised leaf light (d158).
    RT_CUTOUT_AT = select(0.0, dist, cutout_drawn());
    var h = rt_hit_mask(-v * PT_NEAR, -v, dist * 1.02 + 0.2 - PT_NEAR, 0.0, 3u);
    for (var k = 0; k < 2; k++) {
        let met = length(h.rel);
        if !h.hit || h.clear || dot(h.n, v) >= 0.0 || met >= dist - 0.02 * dist - 0.15 {
            break;
        }
        h = rt_hit_mask(h.rel - v * 0.01, -v, dist * 1.02 + 0.2 - met - 0.01, 0.0, 3u);
    }
    RT_CUTOUT_AT = 0.0;
    // Terrain at the depth drawn there: anything else (water, glass, a model, a particle) keeps the
    // world's own pixel.
    if !h.hit || h.clear || abs(length(h.rel) - dist) > 0.02 * dist + 0.15 {
        // Debug 16: why the trace kept the world's pixel: red no hit, green a clear pane, blue
        // a hit nearer than the depth, yellow one farther (the nave's half-screen seam, 11-25).
        if pt.debug == 16u {
            var why = vec3(1.0, 0.0, 0.0);
            if h.hit && h.clear {
                why = vec3(0.0, 1.0, 0.0);
            } else if h.hit {
                why = select(vec3(1.0, 1.0, 0.0), vec3(0.0, 0.0, 1.0), length(h.rel) < dist);
            }
            pt_out[at] = vec4(why, 0.0);
            pt_out[at + 2u] = vec4(0.0, 0.0, 0.0, 2.0);
        }
        return;
    }
    // The surface as the G-buffer has it (its shading normal, roughness, F0); the face's own normal
    // for the rays' starts.
    let gb_n = textureLoad(textures[pt.normal], ip, 0);
    let gb_s = textureLoad(textures[pt.spec], ip, 0);
    let albedo = textureLoad(textures[pt.albedo], ip, 0).rgb;
    // Only where the G-buffer drew (the cubes' opaque and cutout faces): a distant tile inside the
    // reach met there has no G-buffer, and traced with no albedo a far peak came out black
    // (pt1_dark_peak_crop); it keeps the world's pixel, as the denoisers skip it.
    if dot(gb_n.xyz, gb_n.xyz) < 0.25 {
        if pt.debug == 16u {
            pt_out[at] = vec4(1.0, 0.0, 1.0, 0.0);
            pt_out[at + 2u] = vec4(0.0, 0.0, 0.0, 2.0);
        }
        return;
    }
    // Debug 8-12, timing only (a bench's probes): the trace stopped after its primary test (8), the
    // sun's ray (9), the bounce and the cache (10), or with no specular ray (11); 12 before any ray, above; 13 the whole trace without the air's
    // two `haze_lit`s. The picture they
    // leave is no use.
    if pt.debug == 8u {
        return;
    }
    // Debug 16: grey where the trace runs (the reasons it doesn't are above).
    if pt.debug == 16u {
        pt_out[at] = vec4(0.2, 0.2, 0.2, 0.0);
        pt_out[at + 2u] = vec4(0.0, 0.0, 0.0, 2.0);
        return;
    }
    let ng = h.n;
    let n = normalize(gb_n.xyz);
    // Rays leave a little off the face, more with the distance: the hit point comes from the
    // primary ray's length, less exact than the world's own points.
    let lift = ng * (0.01 + dist * 3e-4);
    // Perceptual roughness, the G-buffer's 1 - smoothness; under `base:look_pt_rough_remix` squared
    // once more as RTX Remix reads LabPBR (its roughness texture (1 - s)^2 taken as perceptual):
    // the demo's gold mirrors at 0.08 where ours blurred at 0.28.
    let rough_p = select(gb_n.w, gb_n.w * gb_n.w, pt_rough_remix());
    let f0 = gb_s.rgb;
    let l = light_dir();
    var sun = vec3(0.0);
    if dot(ng, l) > 0.0 && light_strength() > 0.0 {
        sun = rt_sun_soft(h.rel + lift, ng, l, false, sun_cone(), px, false);
        // As the world's traced sun (`world.wgsl` `sun_shadow_near`): the models' shadows (mobs
        // and players are not in the traced scene) and the clouds'. Without them a rainy day's
        // ground stayed sunlit where the world's lay under its clouds (w33).
        sun *= models_shadow(h.rel, n) * cloud_shadow(h.rel);
    }
    if pt.plain != 0u {
        pt_plain(at, px, h, ng, lift, dot(sun, vec3(1.0 / 3.0)), albedo, textureLoad(textures[pt.albedo], ip, 0).a);
        return;
    }
    // Diffuse. The world's light (its sky light from the lightmap); the sky's share of it, as the
    // lightmap gives it (already lowered under cover) and as the open sky would give it.
    let lit = pt_light_on(n, h.light, sun, h.world, h.rel);
    let lit_sun = LIGHT_SUN;
    if pt.debug == 9u {
        pt_out[at] = vec4(lit, 1.0);
        return;
    }
    // The lamps' and the sky's shares of it for the night's blue (`display`), kept before the calls
    // below, which light the sky alone and set it to 1: traced, a fire-lit wall at night went
    // white-blue where the world draws it orange (w12, the nave at 18000).
    let share = NIGHT_SKY_SHARE;
    let skies = pt_light_on_each(n, array(vec4(0.0), vec4(h.light.x, 0.0, 0.0, 0.0), vec4(1.0, 0.0, 0.0, 0.0)), 3u, h.world, h.rel);
    let dark = skies[0];
    let sky_part = max(skies[1] - dark, vec3(0.0));
    let sky_open = max(skies[2] - dark, vec3(0.0));
    // One bounce in place of the lightmap's sky: a surface met gives its own light, and a ray that
    // gets out gives the open sky's: the rays themselves say how much of the sky is hidden. (With
    // the lightmap's lowered share there, cover counted twice and a roofless ruin's walls came out
    // a quarter darker than the world draws them, NVIDIA's cathedral, pt1_rtxd_d3.)
    // About the normal-mapped normal, mirrored back over the face where that sends it in: a bumpy
    // texture's rays went into its own block and darkened it in patches (the storeroom's gold).
    var bdir = pt_cosine(n, pt_noise(px));
    if dot(bdir, ng) < 0.0 {
        bdir -= 2.0 * dot(bdir, ng) * ng;
    }
    let b = rt_hit(h.rel + lift, bdir, 96.0, 2.0);
    var bounce = vec3(0.0);
    var diffuse_t = PT_SKY_T;
    if b.hit {
        let sp = pt_spread(max(dot(bdir, n), 1e-3) / 3.14159265);
        var cached: vec4<f32>;
        if pt_bounces() >= 2u {
            // A second ray from the surface met (`base:look_pt_bounces` 2): its light from what that
            // ray meets (lit with the cache there) or the sky's, in place of the cache's own cell.
            let u2 = pt_noise(px + vec2(59.0, 7.0));
            let d2 = pt_cosine(b.n, u2);
            let b2 = rt_hit(b.rel + b.n * 0.02, d2, 96.0, 2.0);
            var in2 = vec3(0.0);
            if b2.hit {
                let b2_alb = pt_albedo(b2);
                in2 = pt_lit(b2, l, pt_noise(px + vec2(61.0, 17.0)), d2, 0.3, 1u, pt_spread(max(dot(d2, b.n), 1e-3) / 3.14159265)) + b2_alb * pt_glow(b2.world, b2.n, b2_alb, b2.layer, b2.uv);
            } else {
                in2 = pt_sky_miss(d2, b.world, b.rel);
            }
            cached = vec4(in2, 1.0);
        } else {
            cached = pt_cached(b.world, b.n, length(b.rel), pt_noise(px + vec2(3.0, 11.0)));
            cached = vec4(cached.rgb * pt_cache_gain(pt_albedo(b)), cached.a);
        }
        // One `pt_lit_with` for both (`pt_lit` is `pt_cached`, its `pt_cache_gain`, then it): one inlined copy, not two.
        bounce = pt_lit_with(b, l, cached, bdir, 0.3, 1u, sp);
        // A glowing light block met gives its glow (row 7, `pt_glow`).
        let b_alb = pt_albedo(b);
        bounce += b_alb * pt_glow(b.world, b.n, b_alb, b.layer, b.uv);
        // Stage 2 step 2 (`core:pt_bounce_lights`, flags bit 0): the surface met is lit by the
        // lamps as the pixel is (`pt_block_direct`: its own shadow ray), in place of its lightmap's
        // block light; a lamp's own block met gives its glow. The wall a fire lights lights the floor.
        if pt.emissive > 0.0 && (pt.flags & 1u) != 0u {
            let bo = pt_light_on_each(b.n, array(vec4(0.0, b.light.yzw), vec4(0.0), vec4(0.0)), 2u, b.world, b.rel);
            let b_block = max(bo[0] - bo[1], vec3(0.0));
            if max(b_block.r, max(b_block.g, b_block.b)) > 1e-4 || pt_reach_on() {
                PT_NEAR_BLOCK = b_block;
                PT_NEAR_ON = true;
                let e = pt_block_direct(b.world, b.rel, b.n, b.n, b.n * 0.02, px + vec2(37.0, 53.0), 0xffffffffu, vec2(0), pt_reach_most(b_block));
                if e.a > 0.5 {
                    // (Near-capped lamp by lamp inside, `pt_near`.)
                    bounce += pt_albedo(b) * (e.rgb - b_block);
                }
            }
        }
        // Above 0 on every traced pixel: the denoisers read diffuse's a > 0 as "traced".
        diffuse_t = max(b.t, 1e-3);
    }
    // A ray that gets out brings the sky's light from its own way (`light_on`'s tops 1, sides 0.75,
    // bottoms 0.5 about the ray), not the face's: the face's tilt is already in which rays get out,
    // and with the face's own share a wall counted it twice. NVIDIA's cathedral, out of the sun at
    // 07:00, came out near black against the world's 0.75 (parity5, 11-25: facade 18 % against 37 %).
    var sky_way = sky_open;
    if !b.hit {
        sky_way = pt_sky_miss(bdir, h.world, h.rel);
    }
    let indirect = pt_firefly(select(sky_way, bounce, b.hit), lit);
    var diffuse = lit - sky_part + indirect;
    // The white furnace (debug 32, rt-accuracy): a uniform sky of 1 and white surfaces, nothing else.
    // Every traced pixel's light must come out 1, whatever the shapes round it (energy kept, not made).
    if pt.debug == 32u {
        diffuse = indirect;
    }
    // The block light, shadowed: its share of the world's light, as much of it as reaches the
    // surface (one light drawn among those near, one shadow ray; frames average it). The
    // lightmap's block light keeps its colour and reach; the held light is not a block's.
    let bl = pt_light_on_each(n, array(h.light, vec4(h.light.x, 0.0, 0.0, 0.0), vec4(0.0)), 2u, h.world, h.rel);
    let block = max(bl[0] - bl[1], vec3(0.0));
    var block_vis = vec2(1.0, 0.0);
    var direct = vec3(0.0);
    if max(block.r, max(block.g, block.b)) > 1e-4 || (pt_reach_on() && pt.emissive > 0.0) {
        if pt.emissive > 0.0 {
            // The lamps' own light in place of the lightmap's, where a light of the list reaches.
            PT_NEAR_BLOCK = block;
            PT_NEAR_ON = (pt.flags & 4096u) != 0u;
            let e = pt_block_direct(h.world, h.rel, n, ng, lift, px, id.y * pt.size.x + id.x, vec2<i32>(id.xy), pt_reach_most(block));
            block_vis = vec2(select(0.0, 1.0, max(e.r, max(e.g, e.b)) > 0.0), e.a);
            if e.a > 0.5 {
                // (Near-capped lamp by lamp inside, `pt_near`; `core:pt_nee_near_cap` 0, flags bit 12
                // clear: uncapped, for A/B.)
                direct = e.rgb;
                diffuse += direct - block;
            } else {
                direct = block;
            }
        } else {
            block_vis = pt_block_visibility(h.world, h.rel, ng, lift, px);
            diffuse -= block * ((1.0 - block_vis.x) * PT_BLOCK_SHADOW);
        }
    }
    // A light block's own surface glows (row 7, `pt_glow`): light that the albedo multiplies.
    // Under a denoiser (mode 1) it goes with the emission, not the light it filters: the denoiser's
    // light has the albedo divided out and is blurred over the face, and a glow on a crystal's bright
    // texels came out spread over the whole block and gone (the storeroom's amethysts dark without
    // Ray Reconstruction, material-maps' mm13b, 11-28). It joins `under`, after the air, below.
    PT_GLOW_DBG = vec4(0.0);
    let glow = pt_glow(h.world, ng, albedo, h.layer, h.uv);
    let glow_dbg = fantasy_opt(OPT_PT_GLOW_DBG);
    if glow_dbg > 0.5 {
        var o = vec3(0.0);
        if glow_dbg < 1.5 {
            if PT_GLOW_DBG.w > 0.0 {
                o = vec3(1.0, PT_GLOW_DBG.x / 15.0, PT_GLOW_DBG.y / 4.0);
            } else if max(direct.r, max(direct.g, direct.b)) > 0.0 {
                o = vec3(0.0, 1.0, 1.0);
            }
        } else if glow_dbg < 2.5 {
            o = glow;
        } else if glow_dbg > 3.5 {
            // 4, raw for `core:pt_probe`: matched, its level, strength (quarters) and 0; else -1,
            // the cast light's luma and 0.
            o = select(vec3(-1.0, luma(direct), 0.0), PT_GLOW_DBG.xyz, PT_GLOW_DBG.w > 0.0);
        } else {
            let w = PT_GLOW_DBG.w;
            o = vec3(select(0.0, 1.0, w == 1.0), select(0.0, 1.0, w == 2.0), select(0.0, 1.0, w == 3.0)) * max(PT_GLOW_MASK_DBG, 0.2);
        }
        // (As the other views: w 0 and the third word's w 2, or the frame took it as light, d123.)
        pt_out[at] = vec4(o, 0.0);
        pt_out[at + 2u] = vec4(0.0, 0.0, 0.0, 2.0);
        return;
    }
    if pt.mode != 1u {
        diffuse += glow;
    }
    // Into the cache: the indirect light found here (one pixel in four a frame).
    let bounce_cached = PT_BOUNCE_CACHED;
    if ((id.x + id.y * 3u + u32(scene.rt.y)) & 3u) == 0u {
        let i = pt_cache_find(pt_cell(h.world, ng, dist, pt_noise(px + vec2(7.0, 5.0))), true);
        if i >= 0 {
            pt_cache_add(u32(i), indirect);
        }
    }
    // Stage 3 (2), `core:pt_cache_fill` (flags bit 2): the surface the bounce met fills its own
    // cell too, from one more ray of its own (SHaRC's idea: every vertex of a path updates the
    // cache). Only surfaces the eye saw had cells: 58 % of the nave's bounce hits (the columns'
    // backs, the walls above and behind) found none and fell back to their lightmap, so the light
    // past one bounce, the lamps' with it, hardly reached the room (s3j: the picture with the
    // cache unread came out as bright as with it). With it the torch cave went from 15 % near
    // black to 3 %, alike from one pixel in 4 or 16 (s3l, s3m).
    // By whole 8 x 8 groups (this pass's workgroups), one in 16 a frame (one in 4 at
    // `core:pt_cache_fill` 2, flags bit 3): scattered pixels, one or two in every warp, held each
    // warp for their ray, so one in 16 cost the hall almost what one in 4 did (pt_trace +2.6 ms
    // against +2.8, s3m).
    let fill_mask = select(15u, 3u, (pt.flags & 8u) != 0u);
    let tile = pt_hash((id.x >> 3u) ^ pt_hash((id.y >> 3u) ^ pt_hash(u32(scene.rt.y))));
    if b.hit && (pt.flags & 4u) != 0u && (tile & fill_mask) == 0u {
        let bn = b.n;
        let blift = bn * 0.02;
        let u2 = pt_noise(px + vec2(19.0, 29.0));
        let d2 = pt_cosine(bn, u2);
        let b2 = rt_hit(b.rel + blift, d2, 96.0, 2.0);
        var in2 = vec3(0.0);
        if b2.hit {
            in2 = pt_lit(b2, l, pt_noise(px + vec2(41.0, 13.0)), d2, 0.3, 0u, 0.0);
            // `base:look_pt_cache_lamps` (179): the surface this ray meets lit by the traced lamps
            // (`pt_block_direct`, its own shadow ray) in place of its lightmap's block light, and a lamp's
            // own block met giving its glow, as the first bounce does (`core:pt_bounce_lights`).
            if pt_cache_lamps() && pt.emissive > 0.0 {
                let b2_alb = pt_albedo(b2);
                in2 += b2_alb * pt_glow(b2.world, b2.n, b2_alb, b2.layer, b2.uv);
                let b2o = pt_light_on_each(b2.n, array(vec4(0.0, b2.light.yzw), vec4(0.0), vec4(0.0)), 2u, b2.world, b2.rel);
                let b2_block = max(b2o[0] - b2o[1], vec3(0.0));
                if max(b2_block.r, max(b2_block.g, b2_block.b)) > 1e-4 || pt_reach_on() {
                    PT_NEAR_BLOCK = b2_block;
                    PT_NEAR_ON = true;
                    let e2 = pt_block_direct(b2.world, b2.rel, b2.n, b2.n, b2.n * 0.02, px + vec2(71.0, 89.0), 0xffffffffu, vec2(0), pt_reach_most(b2_block));
                    if e2.a > 0.5 {
                        in2 += b2_alb * (e2.rgb - b2_block);
                    }
                }
            }
        } else if sky_dome_k() > 0.0 {
            // `base:look_pt_sky_dome`: the sky this ray meets, as a missed primary bounce reads it.
            in2 = pt_sky_miss(d2, b.world, b.rel);
        } else {
            // As every other ray that gets out (`pt_sky_miss`: the same at `look_pt_sky_seen` 0; under
            // it, this fill had still read the lightmap's sky).
            in2 = pt_sky_miss(d2, b.world, b.rel);
        }
        let j = pt_cache_find(pt_cell(b.world, bn, length(b.rel), pt_noise(px + vec2(23.0, 31.0))), true);
        if j >= 0 {
            pt_cache_add(u32(j), in2);
        }
    }
    // Light through a subsurface material (LabPBR `_s` blue over 64, the G-buffer's spec alpha;
    // `base:mat_sss`): the sun from behind the face along one ray through the block (the leaves' holes let it by, a solid block
    // stops it), in a forward lobe after the world's `leaf_sss` (Bliss's method): a leaf or ice lit
    // from behind glows, its own colour deepened. Remix's leaves, grass and ice have these maps.
    // Only the sun that comes through: the raster's guess at the day's light scattered through
    // (`mat_through`, strongest where the face sees least sky) added on top of the light the tracer
    // already found, and turned the ice cave's thick blue ice milky white (luma 145 against Remix's
    // 58 and 55 without it, d62); thick ice stops the back ray, as it should.
    // Under `base:look_pt_sss_remix` (149) as RTX Remix's thin opaque subsurface (remix_source_diff
    // "`_sss` maps"): a texture is subsurface with `_s` blue over 64 or a `<name>_sss.png` of its
    // own; the light through it is isotropic (anisotropy 0, BTM:71), its colour the albedo (the
    // transmittance, multiplied in below) times the `_sss` colour (the single-scattering albedo;
    // the albedo where the texture has none, BTM:419), a Lambert transmission weighted 0.5
    // (opaque_surface_material_interaction.slangh, a slab of 0.05 or thinner; the 0.75 slab's own
    // volume walk is not in: flagged). Remix's solid blocks' diffusion profile (a 1-block blur of
    // the light, scattering colour `_sss`) is not in either: a solid block stops the back ray.
    let sss_remix = fantasy_opt(OPT_PT_SSS_REMIX) > 0.5;
    var sss_map = vec4(0.0);
    if sss_remix && h.layer != 0xFFFFFFFFu {
        sss_map = mat_sss_at(h.layer, h.uv, 0.0);
    }
    // Debug 28: the face's subsurface: its `_sss` colour, magenta where only `_s` blue makes it
    // subsurface, black none.
    if pt.debug == 28u {
        var m28 = vec4(0.0);
        if h.layer != 0xFFFFFFFFu {
            m28 = mat_sss_at(h.layer, h.uv, 0.0);
        }
        // (As the other views: w 0 and the third word's w 2, or the frame took it as light, d123.)
        pt_out[at] = vec4(select(select(vec3(0.0), vec3(1.0, 0.0, 1.0), gb_s.a > 0.0), m28.rgb, m28.a > 0.0), 0.0);
        pt_out[at + 2u] = vec4(0.0, 0.0, 0.0, 2.0);
        return;
    }
    var sss = select(0.0, gb_s.a, fantasy_opt(OPT_MAT_SSS) > 0.5);
    if sss_remix {
        sss = select(0.0, 1.0, fantasy_opt(OPT_MAT_SSS) > 0.5 && (gb_s.a > 0.0 || sss_map.a > 0.0));
    }
    if sss > 0.0 && pt.debug != 32u {
        if dot(ng, l) < 0.0 && light_strength() > 0.0 {
            // The sun's rgb through what lies behind (a stained pane colours it, as the front sun's),
            // over the sun's disc as the front sun's (`rt_sun_soft`, its own jitter): one ray to the
            // disc's middle, with the exact alpha cut, lit the same few texels every frame and none
            // round them, a standing speckle on the leaves that TAA keeps (RTX parity d152).
            // From just behind the face (a walk inside the block, `look_pt_sss_walk`, was tried at
            // d153-d154 and taken out 12-05: 0 as made stayed).
            let back_o = h.rel - lift;
            let back = rt_sun_soft(back_o, -ng, l, false, sun_cone(), px + vec2(17.0, 29.0), false) * cloud_shadow(h.rel);
            if max(back.r, max(back.g, back.b)) > 0.0 {
                if sss_remix {
                    let ss_albedo = select(albedo, sss_map.rgb, sss_map.a > 0.0);
                    diffuse += palette().sun * light_strength() * 0.5 * max(dot(-ng, l), 0.0) * ss_albedo * back;
                } else {
                    let mu = dot(-v, l);
                    let phase = 1.0 + 3.0 * (exp2(-25.0 * sqrt(max(1.0 - mu, 0.0))) + 0.5 * exp(-10.0 * (1.0 - mu)));
                    let absorb = exp(-max(vec3(luma(albedo)) - albedo * vec3(1.0, 1.1, 1.2), vec3(0.0)) * 15.0);
                    diffuse += palette().sun * light_strength() * 0.25 * absorb * phase * back * sss;
                }
            }
        }
    }
    if pt.debug == 10u {
        pt_out[at] = vec4(diffuse, 1.0);
        return;
    }
    // Specular, where the texture has maps (F0 above 0), as the world's `mat_shine`: the sun's
    // highlight (GGX, Smith's visibility) and what lies the mirrored way, traced where smooth, the
    // sky or the room's light where rough.
    var specular = vec3(0.0);
    var specular_t = 0.0;
    let nv = max(dot(n, v), 1e-4);
    // How open the face's sky is: the lightmap's sky light near full. Under `base:look_pt_open_traced`
    // only where this pixel's bounce ray also got out (one ray, the denoiser averages it to the share
    // of the sky seen): the lightmap calls the nave's upper bays open (its sky light passes glass and
    // leaves), and their faces mirrored the whole sky as lone white squares (d115).
    let open_map = smoothstep(0.8, 1.0, h.light.x);
    let open_ray = select(1.0, 0.0, b.hit);
    let open = select(open_map, min(open_map, open_ray), pt_open_traced());
    let s_alb = pt_env_brdf(f0, rough_p, nv);
    if max(f0.r, max(f0.g, f0.b)) > 0.0 {
        let a = rough_p * rough_p;
        var shine = vec3(0.0);
        let ndl = max(dot(n, l), 0.0);
        if ndl > 0.0 && scene.sun.w > 0.0 {
            let hv = normalize(v + l);
            let ndh = max(dot(n, hv), 0.0);
            let a2 = max(a, 0.03) * max(a, 0.03);
            let dd = ndh * ndh * (a2 - 1.0) + 1.0;
            let dist_d = a2 / (3.14159265 * dd * dd);
            let vis = 0.5 / max(ndl * sqrt(nv * nv * (1.0 - a2) + a2) + nv * sqrt(ndl * ndl * (1.0 - a2) + a2), 1e-4);
            shine = min(dist_d * vis, 60.0) * pt_schlick(f0, max(dot(v, hv), 0.0)) * ndl * palette().sun * light_strength() * sun;
        }
        let r = reflect(-v, n);
        let sky_seen = mix(sky_color(r), sky_color(vec3(0.0, 1.0, 0.0)), clamp(a * 2.0, 0.0, 1.0));
        var env = mix(diffuse * 0.5, sky_seen, open * open);
        // The face's own horizon: a normal map tilts some texels (mortar joints, bevels) until they
        // mirror along the face or into it, where the groove and the block itself hide the sky. The
        // stone bricks' joints lit up as blue lines from the sky (pt1_rtxd_pt, the cathedral).
        let horizon = smoothstep(-0.05, 0.3, dot(r, ng));
        if a < 0.5 && horizon > 0.0 && pt.debug != 11u {
            var dir = rt_cone(r, 0.01 + a * 0.5, px + vec2(17.0, 29.0));
            if dot(dir, ng) <= 0.0 {
                dir = r;
            }
            let m = rt_hit(h.rel + lift, dir, 384.0, a * 6.0);
            var seen = sky_color(dir);
            specular_t = PT_SKY_T;
            if m.hit {
                // The mirror's cone: `rt_cone`'s, uniform within 0.01 + a/2 of the mirrored ray.
                let lobe_half = 0.01 + a * 0.5;
                seen = haze_lit(pt_lit(m, l, pt_noise(px + vec2(13.0, 2.0)), dir, a, 2u, pt_spread(1.0 / (6.28318531 * (1.0 - cos(lobe_half))))), dir * m.t, m.light.x);
                specular_t = m.t;
            }
            env = mix(seen, env, smoothstep(0.1, 0.5, a));
        }
        let gloss = 1.0 - clamp(a * 1.6, 0.0, 0.85);
        specular = (pt_schlick(f0, nv) * env * gloss * horizon + shine) / max(s_alb, vec3(1e-3));
    }
    // Toward the edge, the world's own light (the lightmap's sky, no bounce) takes over, so the land
    // past `PT_REACH` follows on without a step: traced, the near land is darker and greener than
    // the world draws it (pt-denoisers' spot C check, 11-06).
    let edge = smoothstep(PT_REACH * 0.75, PT_REACH, dist);
    diffuse = mix(diffuse, lit, edge);
    specular *= 1.0 - edge;
    // Rain on the ground as the world's pass has it (`rain_on_ground`: wet, darker, the sky's sheen,
    // puddles): traced, the ground stayed dry and bright in the rain (w27). It is affine in the
    // colour: its factor on both lights, what it adds into the specular.
    if ground_wet() > 0.0 || scene.canopy.z > 0.0 {
        let leafy = h.quad || h.tint == 2u; // (2: foliage, `world.wgsl` TINT_FOLIAGE)
        let added = rain_on_ground(vec3(0.0), n, h.rel, h.world, h.light.x, leafy);
        let k = rain_on_ground(vec3(1.0), n, h.rel, h.world, h.light.x, leafy) - added;
        diffuse *= k;
        specular *= k;
        // What it adds (the sky mirrored by the wet face) rides the specular light, which the
        // denoisers multiply back by the specular albedo. A face without material maps (F0 0: snow,
        // most leaves) has a specular albedo near 0 or under it (Karis's fit at high roughness), so
        // there it was lost while the factor still darkened the diffuse: traced rainy snow came out
        // 0.44 of the world's and orange-brown, cherry leaves dark red (ptr_5, 12-05). There it
        // rides the diffuse light over the albedo instead.
        if max(s_alb.r, max(s_alb.g, s_alb.b)) > 0.02 {
            specular += added / s_alb;
        } else {
            diffuse += added / max(albedo, vec3(0.02));
        }
    }
    if (pt.debug != 0u && pt.debug < 7u) || (pt.debug >= 14u && pt.debug != 24u) {
        var out = vec3(0.0);
        switch pt.debug {
            case 1u: { out = albedo; }
            case 2u: { out = n * 0.5 + 0.5; }
            case 3u: { out = albedo * (lit - sky_part); }
            case 4u: { out = bounce; }
            case 5u: { out = specular * s_alb; }
            case 6u: { out = albedo * pt_cached(h.world, ng, dist, pt_noise(px + vec2(3.0, 11.0))).rgb; }
            // 14: the lightmap's block light at the surface (as light, without the texture).
            case 14u: { out = block; }
            // 17 and 18 outside plain (remix-gap row 39: what lights the nave's shade), as light
            // without the texture, at a quarter so the sun stays under white: 17 the indirect light
            // as used (the bounce met, or the sky's for a ray that gets out), 18 the rest of the
            // world's light (`lit - sky_part`: the sun, the lightmap's block light, the floor).
            case 17u: { out = indirect * 0.25; }
            case 18u: { out = (lit - sky_part) * 0.25; }
            // 34-36 (the rainy snow, 12-05), as light at a quarter: 34 the sun's part of `lit`, 35 the
            // lightmap's sky part taken out (`sky_part`), 36 the open sky's (`sky_open`).
            case 34u: { out = lit_sun * 0.25; }
            case 35u: { out = sky_part * 0.25; }
            case 36u: { out = sky_open * 0.25; }
            // 19: the lamps' light as traced (`core:pt_emissive`; the lightmap's where none reaches).
            case 19u: { out = direct; }
            // 20: the draws the lamps' reservoir stood for (ReSTIR): black 0, white `PT_RES_CAP`.
            case 20u: { out = vec3(PT_RES_M / PT_RES_CAP); }
            // 21: the first fresh draw's tests (`PT_NEE_DBG`; half bright when its strength is 0); under
            // `base:look_pt_glow_remix` the last drawn lamp's emission (its texture's glow x 4, black: none).
            case 21u: { out = PT_NEE_DBG; }
            // 25: where the lamp drawn came from, and whether it was seen (`PT_RES_SRC`).
            case 25u: { out = PT_RES_SRC; }
            // 26: the sky's share of the light that `display` turns the night's blue (`NIGHT_SKY_SHARE`,
            // from the lightmap's sky against its block light): white all sky, black all lamp.
            case 26u: { out = vec3(share); }
            // 27: how open the face's sky is (white squares, d115): red the lightmap's sky light, green
            // 1 where this pixel's bounce ray got out, blue the `open` the reflection used.
            case 27u: { out = vec3(h.light.x, open_ray, open); }
            // 30 and 31 (rt-accuracy, for `core:pt_probe`'s numbers): the surface's world position and
            // its face's normal, raw, so a probe's pixel maps to a point of the scene.
            case 30u: { out = h.world; }
            case 31u: { out = ng; }
            // 32: the white furnace (above): the diffuse light alone, 1 where energy is kept.
            case 32u: { out = diffuse; }
            // 33: what view 17's sky must average to on an open face (rt-accuracy, 12-03): the
            // cosine-weighted mean of `pt_sky_miss` over the face's half-sphere, by a fixed 24 x 24
            // quadrature (equal-area rings in cos^2, so each cell holds the same cosine weight), no
            // rays. Against 4 x view 17 where every bounce ray gets out: equal if the traced sky is
            // unbiased.
            case 33u: { out = pt_sky_quadrature(ng, h.world, h.rel); }
            // 22: the G-buffer's material: red F0 (times 10), green 1 - roughness, blue 1 where the
            // reflection ray is traced (roughness squared under 0.5).
            // 23: the cache's reach: red where the bounce ray met a surface whose cell the cache
            // holds, green where it met one it doesn't (lit from the lightmap), blue where it left to
            // the sky; brighter with the pixel's own cell held.
            case 23u: {
                let own = 0.6 + 0.4 * pt_cached(h.world, ng, dist, pt_noise(px + vec2(3.0, 11.0))).a;
                out = select(vec3(0.0, 0.0, 1.0), select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), bounce_cached > 0.5), b.hit) * own;
            }
            case 22u: { out = vec3(min(luma(f0) * 10.0, 1.0), 1.0 - rough_p, select(0.0, 1.0, rough_p * rough_p < 0.5)); }
            // 15: the traced block lights: green seen, red hidden; no light drawn: blue no list for
            // the cube, cyan none in reach, magenta no lights at all; black no block light.
            case 15u: {
                if max(block.r, max(block.g, block.b)) > 1e-4 {
                    if block_vis.y > 0.5 {
                        out = select(vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0), block_vis.x > 0.5);
                    } else if block_vis.y > -0.5 {
                        out = vec3(0.0, 0.0, 1.0);
                    } else if block_vis.y > -1.5 {
                        out = vec3(0.0, 1.0, 1.0);
                    } else {
                        out = vec3(1.0, 0.0, 1.0);
                    }
                }
            }
            default: {}
        }
        pt_out[at] = vec4(out, 0.0);
        pt_out[at + 2u] = vec4(0.0, 0.0, 0.0, 2.0);
        return;
    }
    // The picture's own (mode 0): the surface's light through the air as the world's pass puts it
    // (`haze_lit` on the colour itself) and finished as it finishes it (`display`: the night's
    // blue, or the LDR tone curve). As an affine map from white (`through`) the air's greying in
    // the rain, which mixes each colour toward its own grey, was lost: the traced ground stayed
    // warm where the world's went grey (w29). One call, where the map took two.
    // Under a denoiser (mode 1) the air as that map: its light alone (`under`, which
    // `fs_pt_finish` adds the denoised light to and finishes) and what it lets through.
    NIGHT_SKY_SHARE = share;
    var dif = diffuse;
    var spe = specular;
    var under: vec3<f32>;
    // One `haze_lit` and one `pt_lamp_air` call site for both modes, in the order each mode called
    // them (mode 1: the air on black, on white, then the lamps' air; mode 0: the air on the surface,
    // then the lamps' air; debug 13 neither): inlined at each site, the two modes held three and
    // two copies of them (chiacraft shader-compile, 11-29: `cs_trace` 1227 s cold on the 5090).
    let surface = diffuse * albedo + specular * s_alb;
    var hz_in = array(vec3(0.0), vec3(1.0));
    var hz_n = 2u;
    if pt.mode != 1u {
        hz_in[0] = surface;
        // (Debug 13, timing only: without the air.)
        hz_n = select(1u, 0u, pt.debug == 13u);
    }
    var hz = array(vec3(0.0), vec3(0.0));
    for (var i = 0u; i < hz_n; i++) {
        hz[i] = haze_lit(hz_in[i], h.rel, h.light.x);
    }
    var lamp_air = vec3(0.0);
    if hz_n > 0u {
        lamp_air = pt_lamp_air(h.rel, px);
    }
    if pt.mode == 1u {
        let air = hz[0];
        let through = hz[1] - air;
        dif *= through;
        spe *= through;
        under = air + lamp_air + glow * albedo * through;
    } else if pt.debug == 13u {
        under = display(surface);
    } else {
        under = display(hz[0] + lamp_air);
    }
    // The light alone for the denoisers (with the air's share through it under one, mode 1).
    pt_out[at] = vec4(dif, diffuse_t);
    pt_out[at + 1u] = vec4(spe, specular_t);
    // The share and the fire's flicker ride in the kind (1 to 1.25: traced) for `fs_pt_finish`.
    pt_out[at + 2u] = vec4(under, pt_kind_alpha(share, pt_fire_factor(h.light.yzw, h.rel, share)));
}

struct PtOut {
    @builtin(position) clip: vec4<f32>,
}

@vertex
fn vs_pt(@builtin(vertex_index) vi: u32) -> PtOut {
    let p = vec2(f32((vi << 1u) & 2u), f32(vi & 2u));
    var out: PtOut;
    out.clip = vec4(p * 2.0 - 1.0, 0.0, 1.0);
    return out;
}

struct PtFrag {
    @location(0) color: vec4<f32>,
    @location(1) diffuse: vec4<f32>,
    @location(2) specular: vec4<f32>,
}

// The traced pixels over the world's (others left as they are), and their light for the
// denoisers (0 where untraced).
@fragment
fn fs_pt(in: PtOut) -> PtFrag {
    let px = vec2<u32>(in.clip.xy);
    let at = (px.y * pt.size.x + px.x) * 3u;
    let kind = pt_in[at + 2u];
    if kind.a < 0.5 {
        discard;
    }
    if kind.a > 1.5 {
        return PtFrag(vec4(pt_in[at].rgb, 0.0), vec4(0.0), vec4(0.0));
    }
    return PtFrag(vec4(kind.rgb, 0.0), pt_in[at], pt_in[at + 1u]);
}

// After a denoiser: each traced pixel the air's light (`pt_in` [2]) and the denoised light it
// wrote (`textures[pt.light]`), finished as the world's pass finishes (`display`).
@fragment
fn fs_pt_finish(in: PtOut) -> @location(0) vec4<f32> {
    look_init();
    let px = vec2<u32>(in.clip.xy);
    let kind = pt_in[(px.y * pt.size.x + px.x) * 3u + 2u];
    if kind.a < 0.5 || kind.a > 1.5 {
        discard;
    }
    let light = textureLoad(textures[pt.light], vec2<i32>(px), 0).rgb;
    // The pixel's sky share as `cs_trace` found it: left at 1, the whole denoised light went
    // the night's blue, a fire's with it.
    NIGHT_SKY_SHARE = pt_kind_share(kind.a);
    // The flames' flicker this frame (`pt_fire_factor`): the denoised light is their steady power's.
    let lit = light * pt_kind_fire(kind.a);
    if pt.plain != 0u {
        return vec4(kind.rgb + lit, 0.0);
    }
    return vec4(display(kind.rgb + lit), 0.0);
}
