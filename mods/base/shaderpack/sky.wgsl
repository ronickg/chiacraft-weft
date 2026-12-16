// chiacraft's sky: the engine's, with the pack's atmosphere behind everything, clouds lit by the
// sun and hazed into the sky, and every color brought to the screen by `display`.
// The sky, drawn after the opaque world wherever nothing covers it. Every object is one entry of
// `sky`; things that fill the screen are a single triangle, bodies a quad, stars one quad per star
// made here from their number.

var<private> CORNER: array<vec2<f32>, 6> = array<vec2<f32>, 6>(
    vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0),
);

struct VOut {
    @builtin(position) clip: vec4<f32>,
    // Screen position (-1..1) for what fills the screen, else the direction.
    @location(0) at: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) index: u32,
    // A star's number (stars only).
    @location(3) @interpolate(flat) star: u32,
}

fn mat(s: Sky) -> mat3x3<f32> {
    return mat3x3(s.axes[0].xyz, s.axes[1].xyz, s.axes[2].xyz);
}

fn hash(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn unit(v: u32) -> f32 {
    return f32(hash(v)) / 4294967295.0;
}

fn far_point(dir: vec3<f32>) -> vec4<f32> {
    // At depth 0, the far plane: the sky is behind everything.
    let c = scene.view_proj * vec4(dir * 100.0, 1.0);
    return vec4(c.xy, 0.0, c.w);
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let s = sky[ii];
    var out: VOut;
    out.index = ii;
    out.star = 0u;
    if s.ids.y == SKY_BODY {
        let c = CORNER[vi % 6u];
        // The moon's size (`base:moon_size`: 1, 1.5 or 2 times), the bodies along the moon's way.
        var half = s.extra.x;
        if dot(mat(s) * vec3(1.0, 0.0, 0.0), scene.moon.xyz) > 0.999 {
            half *= clamp(select(fantasy_opt(OPT_MOON_SIZE), 1.0, fantasy_opt(OPT_MOON_SIZE) <= 0.0), 1.0, 2.0);
        }
        let local = vec3(1.0, (0.5 - c.y) * 2.0 * half, (c.x - 0.5) * 2.0 * half);
        let dir = mat(s) * local;
        out.clip = far_point(dir);
        out.at = dir;
        out.uv = mix(s.uv.xy, s.uv.zw, c);
    } else if s.ids.y == SKY_STARS {
        // A random point on the sphere, a random size and turn, from the star's number alone.
        let star = vi / 6u + u32(s.uv.y) * 7919u;
        let z = unit(star * 4u) * 2.0 - 1.0;
        let a = unit(star * 4u + 1u) * 6.2831853;
        let r = sqrt(1.0 - z * z);
        let toward = vec3(r * cos(a), z, r * sin(a));
        // The bright ones bigger (`star_look` picks the same brightness).
        let size = s.uv.x * (0.6 + 0.4 * unit(star * 4u + 2u)) * 2.0 * (0.85 + 0.9 * pow(unit(star * 9u + 5u), 3.0));
        let turn = unit(star * 4u + 3u) * 6.2831853;
        var side = cross(toward, vec3(0.0, 1.0, 0.0));
        if dot(side, side) < 0.001 {
            side = vec3(1.0, 0.0, 0.0);
        }
        side = normalize(side);
        let up = cross(side, toward);
        let c = CORNER[vi % 6u] - vec2(0.5);
        let q = vec2(c.x * cos(turn) - c.y * sin(turn), c.x * sin(turn) + c.y * cos(turn));
        let dir = mat(s) * (toward + (side * q.x + up * q.y) * size);
        out.clip = far_point(dir);
        out.at = dir;
        out.uv = CORNER[vi % 6u];
        out.star = star;
    } else {
        let p = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u)) * 2.0 - 1.0;
        // The overlay of a liquid goes over everything, the hand too; depth 1 is the near plane.
        out.clip = vec4(p, select(0.0, 1.0, s.ids.y == SKY_OVERLAY), 1.0);
        out.at = vec3(p, 1.0);
        out.uv = vec2(0.0);
    }
    return out;
}

// Clouds: rounded slabs (Complementary Reimagined's idea, written anew). The picture's cells are
// blended into soft rounded shapes that thin toward the top and bottom of a slab, and each sky
// pixel's ray takes a few dithered samples through it, gathering light and cover: soft blocky puffs,
// lit from the sun above and darker underneath, in the sky's own pass.
// uv: the camera's place in its cell (x, z), the cell in the picture (x, z). extra: cell size,
// thickness, height over the camera, how far they reach. axes[0]: the weather (`sky.rs`): x cover
// as rain comes, y how dark the undersides go, z a storm's deck.
// Ten are enough with the dithered start (the dither hides the steps); 24 cost Ronald's Mac a
// great deal at Retina size (reports/performance.md).
const CLOUD_SAMPLES: u32 = 10u;
// The slab is at least this thick (blocks), whatever the layer's own thickness.
const CLOUD_THICKNESS: f32 = 9.0;
// How far one sample looks along the ray at most (blocks): far clouds take no more samples.
const CLOUD_SPAN: f32 = 400.0;

struct CloudOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) at: vec3<f32>,
    @location(1) @interpolate(flat) index: u32,
}

struct CloudPixel {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

@vertex
fn vs_clouds(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> CloudOut {
    let p = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u)) * 2.0 - 1.0;
    var out: CloudOut;
    out.clip = vec4(p, 0.0, 1.0);
    out.at = vec3(p, 1.0);
    out.index = ii;
    return out;
}

// 1 where cell `cell` (picture cells from the camera's) is cloud: the picture's, and as rain comes
// more of the gaps (a hash per cell, so they grow as whole cells), until a storm's deck closes
// nearly all of them.
// (`look.wgsl`'s `cloud_cell_of`, which the clouds' shadows read too.)
fn cloud_cell(s: Sky, cell: vec2<f32>, dims: vec2<f32>) -> f32 {
    return cloud_cell_of(s.ids.x, cell, s.uv.zw, dims, s.axes[0].x * 0.6 + s.axes[0].z * 0.35);
}

// A storm deck's structure at `cellp`, 0..1: one smooth field about three and a half cells across
// (the picture's cells, as the wind carries them). Where it is high the deck stands up in towers,
// where it is lowest it opens into lighter breaks. Picked cell by cell (a hash), the towers' dark
// bottoms read from below as a checkered ceiling (Ronald: "Merge, then refine storm", 11-05).
fn storm_field(s: Sky, cellp: vec2<f32>) -> f32 {
    return deck_field(cellp + s.uv.zw);
}

// How far the view at this pixel looks toward the sun's side of the sky, 0 away to 1 toward it, by
// day (`fs_clouds` sets it): the rain's deck sweeps from dark masses to a brighter side there, its
// breaks wider, as Bliss's does.
var<private> SUN_SIDE: f32 = 0.0;

// How much a storm deck stands up in a tower at a field value `n`.
fn storm_tower(n: f32) -> f32 {
    return smoothstep(0.55, 0.8, n);
}

// The deck's lumps, 0..1, varying with the height in it too, so its belly darkens by depth and not
// by cell.
fn cloud_lumps(s: Sky, cellp: vec2<f32>, along: f32) -> f32 {
    let at = cellp + s.uv.zw;
    // Forms of about fifty blocks, not lumps of twenty (Ronald's "scales", 11-05).
    return noise3(vec3(at.x / 4.5, along * 1.5, at.y / 4.5)) * 0.75 + noise3(vec3(at.x / 1.8, along * 2.5 + 3.0, at.y / 1.8)) * 0.25;
}

// Henyey-Greenstein's phase for the clouds' light, `g` forward (> 0) or back (< 0).
fn cloud_hg(mu: f32, g: f32) -> f32 {
    return (1.0 - g * g) / pow(1.0 + g * g - 2.0 * g * mu, 1.5) / 12.566;
}

// Where `along` (0 at the slab's bottom, 1 at its top as tall as a storm makes it) is within the
// cloud at `cellp`: its own height 0..1, over 1 above it. A storm's towers (`storm_field`) rise
// smoothly to the whole height; the rest of the deck fills the bottom third.
fn cloud_height(s: Sky, cellp: vec2<f32>, along: f32, storm: f32) -> f32 {
    if storm <= 0.0 {
        return along;
    }
    let span = mix(1.0 / mix(1.0, 3.0, storm), 1.0, storm_tower(storm_field(s, cellp)));
    return along / span;
}

// How dense the cloud is at `cellp` (picture cells, fractional) and `h` (0 at the slab's bottom,
// 1 at its top): the four cells about the point blended smoothly, eaten away toward the top and
// bottom so their edges round.
fn cloud_density(s: Sky, cellp: vec2<f32>, h: f32, dims: vec2<f32>) -> f32 {
    let q = cellp - vec2(0.5);
    let base = floor(q);
    let f = q - base;
    let u = f * f * (3.0 - 2.0 * f);
    let a = cloud_cell(s, base, dims);
    let b = cloud_cell(s, base + vec2(1.0, 0.0), dims);
    let c = cloud_cell(s, base + vec2(0.0, 1.0), dims);
    let d = cloud_cell(s, base + vec2(1.0, 1.0), dims);
    var cover = mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
    // Fuzzy edges (`cloud_fuzz`), only at an edge: the cores and the open sky ask no noise.
    if cover > 0.02 && cover < 0.98 {
        cover = clamp(cover + cloud_fuzz(q + s.uv.zw) * 0.45, 0.0, 1.0);
    }
    // In rain the cells give way to the deck's large forms: with the cell picture alone a rainy sky
    // stayed a blocky patchwork (the storm-light check, 11-05).
    let rainy = s.axes[0].x;
    if rainy > 0.0 {
        cover = mix(cover, smoothstep(0.25, 0.6, storm_field(s, cellp)) * 0.4 + 0.5, rainy * 0.85);
    }
    let middle = 1.0 - pow(abs(h * 2.0 - 1.0), 2.0);
    // A storm's deck is one sheet: rounded puffs would leave lens-shaped gaps where four meet, the
    // bright sky showing through them.
    // Where the storm's field is lowest the deck breaks open a little.
    let deck = s.axes[0].z * smoothstep(0.0, 0.4, middle);
    // (A wider edge, 0.3-0.7: at 0.35-0.6 the slabs' sides were hard.)
    let shaped = max(smoothstep(0.3, 0.7, cover - (1.0 - middle) * 0.5), deck);
    // In rain the deck breaks open where its large forms are lowest, wider on the sun's side (the
    // light shafts in `post/volume.wgsl` come through the same breaks).
    let wet = max(s.axes[0].x, scene.weather.w);
    if wet > 0.0 {
        return shaped * mix(1.0, 1.0 - deck_open(storm_field(s, cellp), SUN_SIDE), wet);
    }
    return shaped;
}

// ---- soft clouds (`core:soft_clouds`; the engine's `client/soft_clouds.rs`) ----
// Ronald, 11-05: "Both, a setting" (blocky by default), then "Soft clouds first", storms first.
// Traced at half the pixels each way (`fs_cloud_trace`, `core:cloud_res`), blended over frames
// only without TAA (`fs_cloud_resolve`), drawn by `fs_clouds`. The method after Horizon Zero Dawn's (Schneider 2015)
// and Photon's: masses from a slow coverage field, billows remapped into it, detail that only wears
// their edges, a light march that doubles each step, scattering in octaves. Our own code: Photon's
// licence allows learning from it, not reuse (the Researcher's notes, side-session-notes
// soft-clouds-photon-bliss.md).

// The soft layer over its underside (blocks): fair-weather cumulus, and a storm's deck with towers.
const SOFT_THICK: f32 = 120.0;
const SOFT_STORM_THICK: f32 = 190.0;
// How far a look is followed: `SOFT_REACH` (look.wgsl, which the screen effects read too).
// The HDR world's sunlight and skylight on the soft clouds, against today's (`soft_march`).
const CLOUD_SUN_HDR: f32 = 1.0;
const CLOUD_SKY_HDR: f32 = 1.0;
// The HDR world's billows across (blocks): Bliss's large cumulus (1024 as made).
const CLOUD_BILLOW_HDR: f32 = 2048.0;

// One slice `z` (0..63) of the noise volume at `xy` (texels, 0..64).
fn soft_slice(z: u32, xy: vec2<f32>) -> vec4<f32> {
    let cell = vec2<f32>(f32(z % 8u), f32(z / 8u)) * 66.0 + vec2(1.0);
    return textureSampleLevel(textures[u32(scene.soft_clouds.z)], linear_clamp, (cell + xy) / 528.0, 0.0);
}

// The noise volume at `p` (tiles: it repeats every 1 each way), between two slices.
fn soft_noise(p: vec3<f32>) -> vec4<f32> {
    let t = fract(p) * 64.0;
    let zf = t.z - 0.5 + 64.0;
    let z0 = u32(floor(zf)) % 64u;
    return mix(soft_slice(z0, t.xy), soft_slice((z0 + 1u) % 64u, t.xy), fract(zf));
}

// Where camera-relative `rel` is in the clouds' own frame (blocks, x and z): the picture's cells,
// which the wind carries, wrap every 4096 cells, so every tile here divides 49152 blocks.
fn soft_at(s: Sky, rel: vec3<f32>) -> vec2<f32> {
    return (s.uv.xy + rel.xz / s.extra.x + s.uv.zw) * s.extra.x;
}

// How much of the sky the clouds cover here, 0..1: fair weather a third, rain most, a storm all
// but its breaks; varying over a few thousand blocks (Photon's slow field, Bliss's large noise).
fn soft_cover(s: Sky, at: vec2<f32>) -> f32 {
    let wet = max(s.axes[0].x, s.axes[0].z);
    let field = soft_slice(9u, fract(at / 6144.0) * 64.0).r * 0.65 + soft_slice(27u, fract(at / 1536.0) * 64.0).r * 0.35;
    // At 0.38 a clear day's were thin wisps with no body (the first soft run, 11-05).
    // Storms at 0.92 closed into one even deck once the billows were equalized: 0.8 keeps breaks.
    // Clear weather from about 0.36 to 0.57 (0.46 +- 0.35 of the field's spread): with 0.5 +- 0.8,
    // where the slow field peaks (over 0.6) the billows all passed and a clear day stood under a
    // flat grey deck that never moved off, a birch forest's sky through its gaps grey at every
    // hour (Tester 2's looks4, 11-05, once soft clouds were the default).
    // Clear days from 0.40 (0.46 before): about 70 % of the mc_forest sky was cloud, large merged
    // masses, where Bliss's vista is 59-70 % with more blue between them (Look's clouds.py split,
    // 11-06).
    // Clear days from 0.32 (0.40 before, cover B): in Bliss's own world at noon its sky is mostly open
    // blue with a few masses, ours still a dense even layer (Planner's d1 sheet, 11-06).
    // With the chain rain at 0.88: at 0.8 a rainy noon looked up through a blue gap overhead where
    // Bliss's rain is one warm grey cover with a few breaks for its shafts (lkmxK1 rain ground).
    return clamp(mix(0.32, select(0.8, 0.88, bliss_chain()), wet) + (field - 0.5) * mix(0.35, 0.5, wet), 0.0, 1.0);
}

// The cloud's density at `at` (its frame, blocks) and `a` (0 at the layer's underside, 1 at its
// top), 0..1; `fine`: the eroding detail too (the light march leaves it out).
fn soft_density(s: Sky, at: vec2<f32>, a: f32, cover: f32, fine: bool) -> f32 {
    if a < 0.0 || a > 1.0 {
        return 0.0;
    }
    let storm = s.axes[0].z;
    let t = scene.params.w;
    // Billows about three hundred blocks across (at half that a clear day's were small wisps
    // beside Photon's cumulus, the soft-clouds sheet, 11-05), leaning a little with height, mixed
    // with the slow field so masses group.
    // (Two thirds of that, 1024, so a clear day's puffs come apart: Bliss's vista has smaller,
    // separate ones where ours merged into masses, Look's split at mc_forest, 11-06.)
    // In the HDR world Bliss's: large soft masses with open sky between, its large cumulus layer's
    // (billows about twice as wide, the slow masses weighing more, the cauliflower less): ours were
    // many small even puffs over the whole sky (the stage 2 sheet, Bliss's vista 08/12/18, 11-06).
    let hdr = scene.frame.x > 0.5;
    let wide = select(1024.0, CLOUD_BILLOW_HDR, hdr);
    let billow = soft_noise(vec3(at.x / wide + a * 0.04, a * 0.3 + t * 0.0003, at.y / wide)).r;
    let mass = soft_slice(41u, fract(at / select(2048.0, 4096.0, hdr)) * 64.0).r;
    // A smaller billow on them, so the puffs are cauliflowers, not smooth marshmallows (11-05).
    let small = soft_noise(vec3(at.x / 384.0 + 0.37, a * 0.8 + t * 0.001, at.y / 384.0)).r;
    let shape = select(billow * 0.55 + mass * 0.25 + small * 0.2, billow * 0.5 + mass * 0.4 + small * 0.1, hdr);
    // Photon's remap: the billows the cover lets through, shaped from the bottom up.
    var d = clamp((shape - (1.0 - cover)) / max(cover, 0.05) * 1.6, 0.0, 1.0);
    // An egg: a flat-ish base, rounded tops; a storm's deck fills more of its height.
    d *= smoothstep(0.0, 0.08, a);
    d -= smoothstep(mix(0.35, 0.55, storm), 1.0, a) * mix(0.45, 0.4, storm);
    if fine && d > 0.0 {
        // Detail wears only the edges (Photon: by 1 - density), so the cores stay solid.
        // In the HDR world wider and gentler: Bliss's edges are soft, ours crisp cauliflower.
        let fine_w = select(128.0, 224.0, scene.frame.x > 0.5);
        let w = soft_noise(vec3(at.x / fine_w, a * 1.4 + t * 0.002, at.y / fine_w));
        let cells = w.g * 0.625 + w.b * 0.25 + w.a * 0.125;
        d -= (1.0 - cells) * select(0.5, 0.35, scene.frame.x > 0.5) * (1.0 - d) * mix(0.6, 1.0, a);
    }
    return clamp(d, 0.0, 1.0);
}

// How low the sun is for the clouds' light, 0 (high, or down) to 1 (just above the horizon).
// With the HDR world only (Shader's 2fb0c270, carried for the cloud light, step d): without it the
// clouds stay as today's approved look.
fn cloud_low_sun() -> f32 {
    let e = scene.sun.y;
    return (1.0 - smoothstep(0.06, 0.4, e)) * smoothstep(-0.04, 0.03, e) * (1.0 - rain_amount()) * select(0.0, 1.0, scene.frame.x > 0.5);
}

// The sunlight on the clouds against the palette's: an orange that deepens as the sun gets low.
fn cloud_sun_tint() -> vec3<f32> {
    // Gold, not orange (0.66 0.38 in green and blue before): in Bliss's own world at 06:00 its
    // clouds are gold against a gold-cream sky, ours went strong orange against lavender-blue,
    // much warmer than the land's own gold (Look's and Tester 2's sheets, 11-06).
    // In the HDR world none: the sun's own light is already the air's colour by its height
    // (`palette_now`, 4300 K through the air), as Bliss lights its clouds.
    if scene.frame.x > 0.5 {
        return vec3(1.0);
    }
    return mix(vec3(1.0), vec3(1.05, 0.8, 0.5), cloud_low_sun() * 0.85);
}

// The soft clouds along `dir` from the camera, up to `far` (blocks): rgb the light they send toward
// the eye (linear), a how much of what is behind still shows.
// (`SOFT_LIFT` is in look.wgsl: the lightning's bolt starts at the soft deck too.)

fn soft_low(s: Sky) -> f32 {
    return s.extra.z + SOFT_LIFT * (1.0 - 0.7 * max(s.axes[0].x, s.axes[0].z));
}

fn soft_march(s: Sky, dir: vec3<f32>, far_in: f32, dither: f32) -> vec4<f32> {
    let storm = s.axes[0].z;
    let thick = mix(SOFT_THICK, SOFT_STORM_THICK, storm);
    let low = soft_low(s);
    let high = low + thick;
    var near = 0.0;
    var far = min(far_in, SOFT_REACH);
    if abs(dir.y) > 1e-5 {
        let a = low / dir.y;
        let b = high / dir.y;
        near = max(near, min(a, b));
        far = min(far, max(a, b));
    } else if low > 0.0 || high < 0.0 {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    if near >= far {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    // Photon's: more steps toward the horizon, where a look crosses more of the layer.
    let steps = i32(mix(36.0, 18.0, abs(dir.y)));
    let step = (far - near) / f32(steps);
    let p = palette();
    let l = light_dir();
    let mu = dot(dir, l);
    // Two lobes, forward (the silver lining toward the sun) and a little back.
    var phase = min(0.75 * cloud_hg(mu, 0.75) + 0.25 * cloud_hg(mu, -0.2), 0.6) * 12.566;
    // In the HDR world the forward peak is kept (about 21 times the light across the sun, where 7.5
    // was the cap for the screen's range): a bright silver lining round clouds before the sun, the
    // curve and the bloom taking it, as Bliss's clouds have.
    if scene.frame.x > 0.5 {
        phase = (0.75 * cloud_hg(mu, 0.75) + 0.25 * cloud_hg(mu, -0.2)) * 12.566;
    }
    // With the sun low the light reaching the clouds is deeper orange and a little dimmer, so their
    // lit sides glow orange against darker bellies (Bliss's sunsets); at its full strength it went
    // white through the curve and the clouds stayed white at sunrise and sunset (the Bliss
    // comparison, 11-05).
    // Clouds hundreds of blocks up still see the sun a little after it has set on the ground (and
    // before it rises): in the HDR world they keep its light down to about 4° under the horizon, so
    // the dawn's clouds are lit gold from below while the land is still in shade (Bliss's 06:00).
    var strength = light_strength();
    if scene.frame.x > 0.5 && scene.sun.y > -0.1 {
        strength = max(strength, smoothstep(-0.08, 0.03, scene.sun.y));
    }
    // In the HDR world the sun lights them less: they stood on the curve's shoulder, brighter than
    // Bliss's at every hour and harder lit (mc_forest cloud luma noon 228 against 201, 17:00 208
    // against 176; their spread 20 against 15, 19 against 7). Bliss's read as soft cream masses.
    var sun = p.sun * strength * (1.0 - s.axes[0].y * 0.55) * cloud_sun_tint() * select(1.0, CLOUD_SUN_HDR, scene.frame.x > 0.5);
    // In the HDR world moonlit clouds a dim grey, not white: Bliss's night clouds are dark grey
    // against its blue sky, ours stood bright white over the dark land (PC shnt0, 11-06).
    if scene.frame.x > 0.5 {
        // (0.2: at 0.4 they still stood brighter than the sky, Bliss's darker than it; PC shnt2.)
        // (With the chain 0.06: under Bliss's one curve they stood bright white-blue over the navy
        // sky, lit as a full moon at day strength, where Bliss's are barely lighter than its sky;
        // Planner on lkmxG1, 11-25.)
        sun *= mix(1.0, select(0.2, 0.06, bliss_chain()), smoothstep(-0.12, -0.3, scene.sun.y));
    }
    // In the HDR world half its colour on the clouds: they stood gold-orange toward the 08:00 sun
    // where Bliss's are cream-white with silver edges (PC shcl1).
    if scene.frame.x > 0.5 {
        // (Not at sunrise and sunset, where Bliss's are gold too: from the sun 6 to 17 degrees up.)
        sun = mix(sun, mix(vec3(luma(sun)), sun, 0.5), smoothstep(0.1, 0.3, scene.sun.y));
    }
    // In the HDR world, clouds seen away from a low sun take its light pale cream, not orange: Bliss's
    // clouds at 17:00-18:00 with the sun behind the camera are cream with grey bellies where ours
    // went strong orange; toward the sun they keep its gold (its 06:00 clouds, facing the sun).
    if scene.frame.x > 0.5 {
        let away = 1.0 - smoothstep(-0.2, 0.6, mu);
        let low_sun = 1.0 - smoothstep(0.2, 0.55, scene.sun.y);
        sun = mix(sun, vec3(luma(sun)) * vec3(1.06, 0.98, 0.86), away * low_sun * 0.75);
    }
    // Rain darkens the clouds' albedo and keeps their shapes (Photon: ×0.66); a storm's more.
    // With the chain 0.4: the rain sky stood at twice the land's brightness where Bliss's dark deck
    // is about 1.4 times it (lkmxK1 rain vista: sky 191 195 201 against Bliss's 124 117 102).
    let albedo = mix(1.0, select(0.66, 0.4, bliss_chain()), s.axes[0].x) * mix(1.0, 0.6, storm);
    var through = 1.0;
    var light = vec3(0.0);
    for (var i = 0; i < steps; i++) {
        let t = near + (f32(i) + dither) * step;
        let rel = dir * t;
        let at = soft_at(s, rel);
        let a = (rel.y - low) / thick;
        let cover = soft_cover(s, at);
        let d = soft_density(s, at, a, cover, true);
        if d <= 0.0 {
            continue;
        }
        // Extinction per block: a dense core is gone in a few blocks.
        let sigma = d * 0.55;
        // Toward the light, five taps each twice as far as the last (3 to 48 blocks).
        var od = 0.0;
        var reach = 3.0;
        var last = 0.0;
        for (var j = 0; j < 5; j++) {
            let q = rel + l * reach;
            let qa = (q.y - low) / thick;
            od += soft_density(s, soft_at(s, q), qa, cover, false) * 0.55 * (reach - last);
            last = reach;
            reach *= 2.0;
        }
        // Scattering in octaves: each lets more light through, less of it, rounder.
        var direct = 0.0;
        var k = 1.0;
        var e = 1.0;
        for (var o = 0; o < 3; o++) {
            direct += k * exp(-od * e) * mix(1.0, phase, pow(0.6, f32(o)));
            k *= 0.5;
            e *= 0.4;
        }
        // Dark edges facing away from the sun (powder), fading out looking toward it.
        let powder = mix(1.0 - exp(-sigma * 14.0), 1.0, 0.5 * (mu * 0.5 + 0.5) * (mu * 0.5 + 0.5) + 0.3);
        // The sky's light from above, brighter on the tops; under a storm the bellies darker.
        // Grey-blue shaded bases, bright tops: evenly lit, a clear day's read as flat white cut-outs.
        let ambient = mix(p.horizon * 0.3 + p.ambient * 0.25, p.ambient * 1.2 + p.horizon * 0.2, smoothstep(0.0, 0.8, a)) * mix(1.0, 0.55, s.axes[0].y * (1.0 - a)) * mix(1.0, 0.72, cloud_low_sun()) * select(1.0, CLOUD_SKY_HDR, scene.frame.x > 0.5);
        // With the chain at night the sky's light on them at 0.4: lit by their sky alone they still
        // stood well above it, white-blue over the navy, where Bliss's are barely lighter than its
        // sky (lkmxI1 night clouds; the moon's light cut to 0.06 moved them little).
        let night_amb = select(1.0, mix(1.0, 0.4, smoothstep(-0.12, -0.3, scene.sun.y)), bliss_chain());
        var c = (sun * direct * powder * 0.9 + ambient * night_amb) * albedo;
        if scene.frame.x > 0.5 {
            // In the HDR world bright undersides, as Bliss's: the light scattered many times inside
            // (its slow lobe, falling off a third as fast) and more of the sky's from below. Seen
            // from under them, ours went steel grey and purple with darker bellies (PC shcl1, the
            // first pass), where Bliss's are cream.
            let deep = exp(-od * 0.12) * (1.0 - exp(-sigma * 8.0) * 0.5);
            // (The night's cut on this sky light too: without it the 0.4 above moved them little,
            // lkmxK1 night clouds still white-blue over Bliss's darker-than-sky ones.)
            c += (sun * deep * 0.35 + (p.horizon * 0.25 + p.ambient * 0.45) * night_amb * (1.0 - smoothstep(0.0, 0.6, a))) * albedo;
        }
        // In the HDR world a silver rim: the thin edges of a cloud before the sun, where the light
        // has crossed little of it, glow white-gold toward the eye (Bliss's and Photon's bright rims, a wide lobe: at g 0.9 and a
        // tenth of this it moved the sky 0.3/255;
        // with the powder term and the fine erosion our edges went dim right where they should shine).
        if scene.frame.x > 0.5 {
            let thin = (1.0 - d) * (1.0 - d);
            c += sun * cloud_hg(mu, 0.75) * 12.566 * 0.5 * thin * exp(-od * 0.2) * albedo;
        }
        let kept = exp(-sigma * step);
        light += through * (1.0 - kept) * c;
        through *= kept;
        if through < 0.03 {
            through = 0.0;
            break;
        }
    }
    return vec4(light, through);
}

// Interleaved gradient noise at pixel `p`, frame `n` (Jimenez, "Next generation post processing in
// Call of Duty: Advanced Warfare", 2014; the per-frame step as in his later TAA notes).
fn cloud_ign(p: vec2<f32>, n: u32) -> f32 {
    let q = floor(p) + 5.588238 * f32(n % 64u);
    return fract(52.9829189 * fract(dot(q, vec2(0.06711056, 0.00583715))));
}

// The trace: one look per trace pixel, at a sub-pixel that moves each frame (16 places),
// dithered along the look; it stops at the world (its depth's copy).
// The trace keeps opacity (1 - what shows through) in alpha, not transmittance: Rgba16Float steps by
// 2^-11 near 1, so a faint sheet's 0.0003 opacity stored as 0.9997 read as 1 (none); near 0 it keeps
// 1e-5 (bliss_source_diff row 2, 11-28; Bliss keeps its in unorm16). Every reader takes it as opacity.
@fragment
fn fs_cloud_trace(in: CloudOut) -> @location(0) vec4<f32> {
    look_init();
    let t = cloud_trace_through(in);
    return vec4(t.rgb, 1.0 - t.a);
}
fn cloud_trace_through(in: CloudOut) -> vec4<f32> {
    let s = sky[in.index];
    let n = u32(scene.cloud_moved.w);
    let px = vec2(dpdx(in.at.x), dpdy(in.at.y));
    // A Bayer order through 4 × 4 places in the pixels this one stands for.
    let bayer = array<u32, 16>(0u, 8u, 2u, 10u, 12u, 4u, 14u, 6u, 3u, 11u, 1u, 9u, 15u, 7u, 13u, 5u);
    let b = bayer[n % 16u];
    let sub = (vec2(f32(b % 4u), f32(b / 4u)) + 0.5) / 4.0 - 0.5;
    let at = vec3(in.at.xy + sub * px, 1.0);
    let dir = normalize(mat(sky[0]) * at);
    var far = SOFT_REACH;
    var on_land = false;
    if scene.behind.z > 0.5 {
        let size = vec2<f32>(textureDimensions(textures[u32(scene.behind.y)]));
        let uv = vec2(at.x * 0.5 + 0.5, 0.5 - at.y * 0.5);
        let d = textureLoad(textures[u32(scene.behind.y)], vec2<i32>(clamp(uv * size, vec2(0.0), size - 1.0)), 0).r;
        if d > 0.0 {
            let w = scene.inv_view_proj * vec4(at.x, at.y, d, 1.0);
            far = length(w.xyz / w.w);
            on_land = true;
        }
    }
    // Interleaved gradient noise (Jimenez 2014), moved 5.588238 pixels a frame: even across the
    // pixels each frame and through 64 frames at each, so the world's TAA averages it within its
    // neighbourhood clamp. A white hash stepped by the golden ratio each frame left the clouds
    // grainy in every shot, path traced worst (luma 3.4-4.3 rms frame to frame in the cherry's
    // cloud, 2.4 raster; d50, 11-27).
    let dither = cloud_ign(in.clip.xy, n);
    // (Path traced plain, `scene.rt.x` 3: `fs_clouds` draws the engine's clouds, so none to march.)
    if !open_sky() || in_liquid() || scene.rt.x > 2.5 {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    // RTX Remix's opaque clouds in place of every layer (`base:look_remix_clouds`), to the world's depth.
    if remix_clouds_on() {
        return remix_clouds(dir, select(RC_REACH * 2.0, far, on_land), dither);
    }
    // Where the land is lit from the physical sky, Bliss's three layers (`bc_clouds`), to the world's
    // depth or, on the sky, distant terrain's far end; lit by the land's sun and the clear sky.
    if land_from_sky() {
        // To the land wherever there is land, however far: cut only below the old deck's reach,
        // distant terrain past 4 km had clouds drawn over it (gap table #15, 11-26).
        let reach = select(BC_SKY_FAR, far, on_land);
        // Low-discrepancy dither in place of the white hash (gap table #5, 11-26; Bliss dithers by
        // blue noise): interleaved gradient noise (Jimenez's published pattern), moved each frame,
        // so neighbours start the march at well-spread depths and TAA averages the grain away.
        let f = f32(n % 64u);
        var ign = fract(52.9829189 * fract(dot(in.clip.xy + 5.588238 * f, vec2(0.06711056, 0.00583715))));
        var ign_x = fract(52.9829189 * fract(dot(in.clip.xy + vec2(23.0, 61.0) + 5.588238 * f, vec2(0.06711056, 0.00583715))));
        // Measuring (lg, 11-28: the checker in our cloud edges, which TAA leaves where Bliss's grain
        // is random): Bliss's scheme, method only (composite2's Dither: the start a fixed spatial
        // noise moved by frame / phi, the light taps 1 - R2(pixel + 2 frame), Roberts' published R2).
        // `base:look_debug` 22: the start's spatial noise IGN, held still; 23: a white hash.
        let dbg = look_debug();
        if dbg == 22u || dbg == 23u {
            let g = f32(n) * 0.6180340;
            let still = fract(52.9829189 * fract(dot(in.clip.xy, vec2(0.06711056, 0.00583715))));
            let white = unit(hash(u32(in.clip.x) * 1973u + u32(in.clip.y) * 9277u + 7u));
            ign = fract(select(still, white, dbg == 23u) + g);
            let r2 = in.clip.xy + 2.0 * f32(n);
            ign_x = 1.0 - fract(0.5 + dot(r2, vec2(0.7548776662, 0.5698402910)));
        }
        return bc_clouds(dir, reach, vec2(ign_x, ign), palette().sun, bc_sky_read());
    }
    return soft_march(s, dir, far, dither);
}

// How far the clouds seen along `dir` stand, for reprojecting them: the layer's lower third, or
// far off where a look misses it.
fn soft_distance(s: Sky, dir: vec3<f32>) -> f32 {
    let mid = soft_low(s) + mix(SOFT_THICK, SOFT_STORM_THICK, s.axes[0].z) * 0.3;
    let t = mid / dir.y;
    return select(SOFT_REACH, clamp(t, 30.0, SOFT_REACH), t > 0.0 && abs(dir.y) > 1e-4);
}

// Pack contract. With native TAA (or a fresh history), fs_cloud_resolve
// copies the trace unchanged, so the engine may bind the trace directly.
const CLOUD_DIRECT_TAA: bool = true;

// The resolve: this frame's trace blended into last frame's clouds where they stood then
// (reprojected: the camera's move and the wind's), held to what this frame's neighbourhood allows.
// Only without temporal anti-aliasing: with it each frame's trace goes through alone, its jitter
// averaged by the world's TAA at full size, as Bliss's clouds are (deferred2, half size, no history
// of their own). Our own history averaged the jittered sub-pixels into one trace texel, a box blur,
// and the clouds came out about half as sharp as Bliss's (lkcb1, 11-25).
@fragment
fn fs_cloud_resolve(in: CloudOut) -> @location(0) vec4<f32> {
    let s = sky[in.index];
    let trace = u32(s.axes[1].x - 1.0);
    let at = vec2<i32>(in.clip.xy);
    let size = vec2<i32>(textureDimensions(textures[trace]));
    let now = textureLoad(textures[trace], at, 0);
    if scene.soft_clouds.w < 0.5 || scene.soft_clouds.y < 0.5 || scene.taa_frame.x > 0.5 {
        return now;
    }
    let dir = normalize(mat(sky[0]) * in.at);
    let then = scene.prev_view_proj * vec4(dir * soft_distance(s, dir) + scene.cloud_moved.xyz, 1.0);
    if then.w <= 0.0 {
        return now;
    }
    let ndc = then.xy / then.w;
    let uv = vec2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if any(uv < vec2(0.0)) || any(uv > vec2(1.0)) {
        return now;
    }
    var history = textureSampleLevel(textures[u32(scene.soft_clouds.y - 1.0)], linear_clamp, uv, 0.0);
    // Held within this frame's 3 × 3, widened: the trace is noisy, the clamp only stops smears.
    var lo = now;
    var hi = now;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let c = textureLoad(textures[trace], clamp(at + vec2(x, y), vec2(0), size - 1), 0);
            lo = min(lo, c);
            hi = max(hi, c);
        }
    }
    let pad = (hi - lo) * 0.5 + vec4(0.02);
    history = clamp(history, lo - pad, hi + pad);
    // Up to nine parts history: each pixel was traced once in 16 frames at its own sub-pixel.
    let w = min(1.0 - 1.0 / (scene.soft_clouds.w + 1.0), 0.9);
    return mix(now, history, w);
}

// Bliss's upsample of its clouds (composite3's bilateral gather, method only; gap table #5, 11-26):
// the trace's texel under the pixel and its four diagonal neighbours, each kept only where the world
// at it stands as far as here (sky with sky, land within a tenth of the distance), averaged. In place
// of one bilinear read, which left the half-size march's grain and smeared cloud over land edges.
fn bliss_cloud_gather(clip: vec2<f32>, size: vec2<f32>, ref_d: f32) -> vec4<f32> {
    let ti = u32(scene.soft_clouds.x - 1.0);
    let tsize = vec2<i32>(textureDimensions(textures[ti]));
    let ratio = size / vec2<f32>(tsize);
    let dsize = vec2<i32>(textureDimensions(textures[u32(scene.behind.y)]));
    let home = vec2<i32>(clip / ratio);
    // Issue all five colour reads together. With zero opacity at every
    // tap no choice of depth weights can survive soft_pixel's alpha cut.
    let edge = tsize - 1;
    let t0 = clamp(home, vec2(0), edge);
    let t1 = clamp(home + vec2(-1, -1), vec2(0), edge);
    let t2 = clamp(home + vec2(1, 1), vec2(0), edge);
    let t3 = clamp(home + vec2(-1, 1), vec2(0), edge);
    let t4 = clamp(home + vec2(1, -1), vec2(0), edge);
    let a = textureLoad(textures[ti], t0, 0);
    let b = textureLoad(textures[ti], t1, 0);
    let c = textureLoad(textures[ti], t2, 0);
    let d = textureLoad(textures[ti], t3, 0);
    let e = textureLoad(textures[ti], t4, 0);
    if a.a == 0.0 && all(vec4(b.a, c.a, d.a, e.a) == vec4(0.0)) {
        return vec4(0.0);
    }
    let w0 = cloud_weight(dsize, t0, ratio, ref_d);
    let w1 = cloud_weight(dsize, t1, ratio, ref_d);
    let w2 = cloud_weight(dsize, t2, ratio, ref_d);
    let w3 = cloud_weight(dsize, t3, ratio, ref_d);
    let w4 = cloud_weight(dsize, t4, ratio, ref_d);
    return (a * w0 + b * w1 + c * w2 + d * w3 + e * w4) / (w0 + w1 + w2 + w3 + w4);
}

fn cloud_weight(size: vec2<i32>, tap: vec2<i32>, ratio: vec2<f32>, ref_d: f32) -> f32 {
    let p = (vec2<f32>(tap) + 0.5) * ratio;
    // Sky only needs the clear-depth bit. Avoid reconstructing five
    // world positions along silhouettes when the centre sees sky.
    if ref_d <= 0.0 {
        let q = clamp(vec2<i32>(p), vec2(0), size - 1);
        let raw = textureLoad(textures[u32(scene.behind.y)], q, 0).r;
        return select(1e-5, 1.0, raw <= 0.0);
    }
    let d = cloud_view_depth(size, p);
    let same = d > 0.0 && abs(d - ref_d) < 0.1 * ref_d;
    return select(1e-5, 1.0, same);
}

// How far the world stands at screen pixel `p` (0 where only sky is there), from the solid world's
// depth copy (`scene.behind.y`). Indexed here, never passed in: a texture taken from the bindless
// array as a function argument crashed NVIDIA's Vulkan compiler (621.40, Windows) building the
// `clouds` pipeline, a null read in nvoglv64.dll (11-26).
fn cloud_view_depth(dsize: vec2<i32>, p: vec2<f32>) -> f32 {
    let q = clamp(vec2<i32>(p), vec2(0), dsize - 1);
    let d = textureLoad(textures[u32(scene.behind.y)], q, 0).r;
    if d <= 0.0 {
        return 0.0;
    }
    let uv = (vec2<f32>(q) + 0.5) / vec2<f32>(dsize);
    let w = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    return length(w.xyz / w.w);
}

// The full picture from the resolved clouds (`fs_clouds` with soft clouds on).
fn soft_pixel(in: CloudOut, s: Sky, dir: vec3<f32>) -> CloudPixel {
    let size = vec2<f32>(textureDimensions(textures[u32(scene.behind.x)]));
    // The bilateral gather also needs the exact land distance used for
    // cloud depth below. Reuse it and skip the unused bilinear sample.
    var land = 0.0;
    var c: vec4<f32>;
    if land_from_sky() && scene.behind.z > 0.5 {
        land = cloud_view_depth(vec2<i32>(textureDimensions(textures[u32(scene.behind.y)])), in.clip.xy);
        c = bliss_cloud_gather(in.clip.xy, size, land);
    } else {
        c = textureSampleLevel(textures[u32(scene.soft_clouds.x - 1.0)], linear_clamp, in.clip.xy / size, 0.0);
    }
    let alpha_cloud = c.a;
    // The faint-cover cut, as made (`base:look_cloud_cut` 2): under 0.4 % opacity no cloud. It
    // turned a thin sheet's forward-lit glow by the sun (about a tenth of the sun at 0.004) off along a
    // cover line, the noon disc's edge (bliss_source_diff row 2, 11-28). Bliss (1, default) draws every
    // trace pixel with any cloud. Debug view 26 (measuring): the cut at 0.0005.
    let cut = select(select(0.0, 0.004, look_opt(OPT_CLOUD_CUT, 1.0) > 1.5), 0.0005, look_debug() == 26u);
    if alpha_cloud <= cut {
        discard;
    }
    var color = c.rgb / max(alpha_cloud, 1e-7);
    sky_seen = 1.0;
    // Bliss's: no hand-over to the sky's colour, no rain mist, no fade (its far ones are lit by the
    // sky alone, `bc_clouds`); the fog's march lays its air over them as over the sky.
    if land_from_sky() {
        color = display(rainbow_on(color, dir));
        // Their depth at the low layer's middle along this look (with the planet's tilt, as
        // `bc_clouds` marches), not the old deck's: the fog marched cloud pixels to the old deck's
        // height and TAA moved them as if there (gap table #15, 11-26). In front of any land here,
        // and inside the old reach so the depth test still passes.
        let mid = BC_L0 + BC_WIDTH * 0.5;
        let yd = dir.y + 0.025 * clamp(1.0 - max(scene.eye.y - BC_L0, 0.0) / 100.0, 0.0, 1.0);
        let t = (mid - scene.eye.y) / yd;
        var seen_b = select(SOFT_REACH, clamp(t, 30.0, SOFT_REACH), t > 0.0 && abs(yd) > 1e-4);
        if land > 0.0 {
            seen_b = min(seen_b, max(land - 1.0, 1.0));
        }
        let clip_b = scene.view_proj * vec4(dir * seen_b, 1.0);
        return CloudPixel(vec4(color * alpha_cloud, alpha_cloud), clip_b.z / clip_b.w);
    }
    // Toward the far end they hand over to the sky.
    let rel = dir * soft_distance(s, dir);
    let dist = length(rel.xz) / SOFT_REACH;
    color = mix(color, sky_color(normalize(vec3(dir.x, max(dir.y, 0.0) + 1e-3, dir.z))), smoothstep(0.45, 1.0, dist));
    // Rain's mist on the soft deck only low over the horizon, by how low it stands, not by its
    // distance: misted by distance, even at two fifths, a storm's near deck went pale slate and its
    // dark sky was lost (PC shf4, shf5; lifted, without mist it stayed dark, shfB). Low down it
    // meets the misted land in the same colour, so no hard line (which came back once soft clouds
    // were the default, PC shf2_rain).
    let misted = rain_amount() * (1.0 - smoothstep(0.02, 0.22, dir.y));
    color = mix(color, sky_color(normalize(vec3(dir.x, max(dir.y, 0.0) * 0.35 + 1e-3, dir.z))), misted);
    color = display(fog_through_sky(rainbow_on(color, dir), dir * 220.0, 1.0));
    // In the HDR world the far ones thin out into the haze from about half the reach: handed over
    // to the sky's horizon colour at full cover, they stood as a flat grey belt above the horizon
    // where Bliss's far sky is open haze with a few far clouds (the stage 2 sheet, noon).
    let alpha = alpha_cloud * (1.0 - smoothstep(select(0.85, 0.5, scene.frame.x > 0.5), 1.0, dist));
    let clip = scene.view_proj * vec4(rel, 1.0);
    return CloudPixel(vec4(color * alpha, alpha), clip.z / clip.w);
}

// How much of the dim world's blue (`display`, the eye's night sight) the sky and its clouds take: all
// of it went past Bliss's at 05:00, a saturated blue sky with blue clouds (saturation 0.38 against
// 0.23, PC shprA); the land takes it all.
const SKY_ROD_SHARE: f32 = 0.7;

@fragment
fn fs_clouds(in: CloudOut) -> CloudPixel {
    look_init();
    NIGHT_SKY_SHARE = SKY_ROD_SHARE;
    let s = sky[in.index];
    let dir = normalize(mat(sky[0]) * in.at);
    // Path traced plain (`scene.rt.x` 3, `core:pt_plain`): the engine's own clouds (its
    // `fs_clouds`), the flat layer vanilla draws, so the traced land stands under vanilla's sky.
    if scene.rt.x > 2.5 {
        let hit = trace_cloud(s, dir, scene.environment.z, scene);
        if hit.color.a <= 0.0 {
            discard;
        }
        let clip = scene.view_proj * vec4(dir * max(hit.distance, 0.001), 1.0);
        return CloudPixel(vec4(hit.color.rgb * hit.color.a, hit.color.a), clamp(clip.z / clip.w, 0.0, 1.0));
    }
    if scene.soft_clouds.x > 0.5 {
        return soft_pixel(in, s, dir);
    }
    let size = s.extra.x;
    let low = s.extra.z;
    let thick = max(s.extra.y, CLOUD_THICKNESS);
    let reach = s.extra.w;
    // In a thunderstorm the slab grows: a few cells stand up as towers three times as tall.
    let storm = scene.weather.w;
    let tall = thick * mix(1.0, 3.0, storm);
    let high = low + tall;
    var near = 0.0;
    var far = reach / max(length(dir.xz), 0.0001);
    if abs(dir.y) > 0.00001 {
        near = max(near, min(low / dir.y, high / dir.y));
        far = min(far, max(low / dir.y, high / dir.y));
    } else if low > 0.0 || high < 0.0 {
        discard;
    }
    if near >= far {
        discard;
    }
    // What the opaque world shows at this pixel (its depth's copy, `scene.behind`, made before the
    // sky pass): clouds behind a hill or a wall are not marched at all, and the rest stop at it.
    // The pass writes its depth, so the GPU cannot skip those pixels by itself.
    if scene.behind.z > 0.5 {
        let d = textureLoad(textures[u32(scene.behind.y)], vec2<i32>(in.clip.xy), 0).r;
        if d > 0.0 {
            let size = vec2<f32>(textureDimensions(textures[u32(scene.behind.y)]));
            let uv = in.clip.xy / size;
            let w = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
            let solid = length(w.xyz / w.w);
            if solid <= near {
                discard;
            }
            far = min(far, solid);
        }
    }
    far = min(far, near + CLOUD_SPAN);
    let dims = vec2<f32>(f32(s.ids.z), f32(s.ids.w));
    let step = (far - near) / f32(CLOUD_SAMPLES);
    // A different start per pixel, against banding.
    let jitter = fract(sin(dot(in.clip.xy, vec2(12.9898, 78.233))) * 43758.5453);
    let p = palette();
    let lit_sky = open_sky() && !in_liquid();
    let dark = s.axes[0].y;
    let mu = max(dot(dir, scene.sun.xyz), 0.0);
    var through = 1.0;
    var light = vec3(0.0);
    var seen = far;
    // Lit as a volume (Research round 15, rec. 2; Ronald: "both, a setting", blocky by default):
    // two taps toward the light through the slab (Beer-Lambert, with a powder term), a two-lobe
    // phase for the silver lining and the backlit glow, and three octaves of multiple scattering.
    let l = light_dir();
    let mu_l = dot(dir, l);
    // The sun's side of the sky, by day: a sweep across the whole sky, not a glow about the sun.
    let flat_dir = normalize(vec2(dir.x, dir.z) + vec2(1e-4, 0.0));
    let flat_sun = normalize(vec2(scene.sun.x, scene.sun.z) + vec2(1e-4, 0.0));
    SUN_SIDE = smoothstep(-0.7, 0.9, dot(flat_dir, flat_sun)) * smoothstep(-0.02, 0.1, scene.sun.y);
    let wet = max(s.axes[0].x, storm);
    let phase = 0.7 * cloud_hg(mu_l, 0.8) + 0.3 * cloud_hg(mu_l, -0.2);
    for (var i = 0u; i < CLOUD_SAMPLES; i++) {
        let t = near + (f32(i) + jitter) * step;
        let rel = dir * t;
        let cellp = s.uv.xy + rel.xz / size;
        let along = (rel.y - low) / tall;
        let h = cloud_height(s, cellp, along, storm);
        if h > 1.0 {
            continue;
        }
        var density = cloud_density(s, cellp, h, dims);
        if density <= 0.0 {
            continue;
        }
        // A storm's deck is lumpy, its density varying from cell to cell, blended between them as
        // the density is (a step at each cell's edge showed as a seam running off to the horizon).
        if storm > 0.0 {
            density *= mix(1.0, 0.45 + 1.1 * cloud_lumps(s, cellp, along), storm * 0.8);
        }
        let a = 1.0 - exp(-density * step * 0.18);
        var c = vec3(1.0);
        if lit_sky {
            // How much of the light reaches here through the cloud toward it.
            var od = 0.0;
            for (var j = 1; j <= 2; j++) {
                let q = rel + l * (thick * 0.45 * f32(j));
                let qc = s.uv.xy + q.xz / size;
                let qh = cloud_height(s, qc, (q.y - low) / tall, storm);
                if qh <= 1.0 && qh >= 0.0 {
                    od += cloud_density(s, qc, qh, dims) * thick * 0.45 * 0.18;
                }
            }
            var scatter = 0.0;
            for (var o = 0; o < 3; o++) {
                let k = pow(0.5, f32(o));
                scatter += k * exp(-od * k) * mix(1.0, phase * 4.0, k);
            }
            let powder = 1.0 - exp(-2.0 * (od + density * 0.5));
            // Undersides darker by their albedo in a storm, not blackened.
            // By the height in the deck (the same at the same height everywhere), and darker under a
            // tower's whole column, smoothly, as the towers rise.
            var albedo = 1.0;
            if wet > 0.0 {
                let n = storm_field(s, cellp);
                let deep = mix(0.45, 1.0, smoothstep(0.0, 0.5, along)) * mix(1.0, 0.7, storm_tower(n));
                // Dark masses away from the sun, a brighter side toward it, and the thin deck about
                // the breaks there lit through (Bliss's storm: dark to bright across the sky).
                let thin = 1.0 - smoothstep(0.3, 0.6, n);
                let sweep = mix(0.6, 1.3, SUN_SIDE) * (1.0 + 0.8 * thin * SUN_SIDE);
                albedo = mix(1.0, deep, storm) * mix(1.0, sweep, wet);
            }
            let below = mix(p.horizon * 0.9 + p.ambient * 0.6, p.ambient * 1.6, h) * mix(1.0, 0.4, dark * (1.0 - h)) * albedo;
            c = below * mix(1.0, 0.72, cloud_low_sun()) + p.sun * cloud_sun_tint() * light_strength() * scatter * mix(0.6, 1.0, powder) * 0.55 * (1.0 - dark * 0.6) * albedo;
            c += p.glow * (pow(mu, 3.0) * 0.5 + pow(mu, 12.0) * 0.8) * light_strength() * (0.4 + 0.6 * h);
        } else {
            c = vec3(mix(0.7, 1.0, h));
        }
        if through > 0.5 && through * (1.0 - a) <= 0.5 {
            seen = t;
        }
        light += through * a * c;
        through *= 1.0 - a;
        if through < 0.02 {
            break;
        }
    }
    let alpha_cloud = 1.0 - through;
    if alpha_cloud < 0.01 {
        discard;
    }
    // The engine's color (`sky.rs`) brings rain's grey and thunder's dark; the palette the light.
    var color = s.color.rgb;
    let rel = dir * seen;
    let dist = length(rel.xz) / reach;
    if lit_sky {
        let d = clamp(scene.sun.y * 2.0 + 0.5, 0.0, 1.0);
        let dimmed = pow(vec3(d * 0.9 + 0.1, d * 0.9 + 0.1, d * 0.85 + 0.15), vec3(2.2));
        // A thunderstorm's deck floored at a mid grey: the engine darkens its colour to a fifth, and
        // the deck went near black over pale mist with a bright band of sky at the horizon between.
        // None of the packs lets a storm sky go that dark (Complementary floors it at about 0.65;
        // the Researcher's weather findings, 11-05); the bellies still darken (`dark`).
        let albedo = max(s.color.rgb / max(dimmed, vec3(0.005)), vec3(0.55, 0.58, 0.64) * scene.weather.w);
        color = albedo * light / alpha_cloud;
        sky_seen = 1.0;
        color = mix(color, sky_color(normalize(vec3(dir.x, max(dir.y, 0.0) + 1e-3, dir.z))), smoothstep(mix(0.3, 0.15, wet), mix(1.0, 0.85, wet), dist));
        // The rainbow stands in the falling rain under the clouds, in front of them: drawn in the sky
        // alone, the shower's clouds hid it (the after-rain check from under the clouds, 11-05).
        // Rain's mist between the eye and the cloud, as over the land (`wet_depth`), toward the
        // colour the land's mist takes: from the vista, 14 blocks under a storm's deck, all of it in
        // view was near and dark over land kilometres off and fully misted, and the two met in a hard
        // line at the horizon (fading by the deck's reach alone could not close it).
        let misted = 1.0 - exp(-wet_depth(length(rel)));
        color = mix(color, sky_color(normalize(vec3(dir.x, max(dir.y, 0.0) * 0.35 + 1e-3, dir.z))), misted);
        // A lightning flash glows inside the deck; its bolt hangs under the deck, in front of it.
        color += lightning_in_clouds(dir) * albedo + lightning_bolt(dir);
        color = display(fog_through_sky(rainbow_on(color, dir), dir * 220.0, 1.0));
    } else {
        color = mix(s.color.rgb * light / alpha_cloud, scene.fog_color.rgb, smoothstep(0.5, 1.0, dist));
    }
    // In rain the deck thins out over the second half of its reach into the low sky, whose colour
    // the land's mist takes too: faded only in its last fifth, a storm's deck ended in a hard
    // straight line at the horizon (Tester 2's rain and thunder shots, 11-05).
    let alpha = s.color.a * alpha_cloud * (1.0 - smoothstep(mix(0.8, 0.4, wet), 1.0, dist));
    let clip = scene.view_proj * vec4(rel, 1.0);
    return CloudPixel(vec4(color * alpha, alpha), clip.z / clip.w);
}

// A star as the pack sees it: round, of its own brightness (few bright, many faint) and color (its
// temperature: orange, white, blue-white), twinkling more low down, and showing only once the sky
// is dark enough for it (the brightest first at dusk). rgb tints, a scales the engine's star.
fn star_look(star: u32, uv: vec2<f32>, dir: vec3<f32>) -> vec4<f32> {
    let bright = pow(unit(star * 9u + 5u), 3.0);
    let warmth = unit(star * 9u + 6u);
    var tint = mix(vec3(1.0, 0.62, 0.38), vec3(1.0), smoothstep(0.0, 0.3, warmth));
    tint = mix(tint, vec3(0.66, 0.8, 1.0), smoothstep(0.55, 1.0, warmth));
    // Stars are a pixel or two across: no shape of their own, the size tells the bright ones.
    let shape = 1.0;
    let speed = 2.0 + 3.0 * unit(star * 9u + 7u);
    let twinkle = 1.0 - (0.08 + 0.2 * (1.0 - clamp(dir.y, 0.0, 1.0))) * (0.5 + 0.5 * sin(scene.params.w * speed + unit(star * 9u + 8u) * 40.0));
    let dark = night_sky_dark(0.05, -0.18);
    let needs = 1.0 - (0.25 + 0.75 * bright);
    let shows = smoothstep(needs, needs + 0.15, dark);
    return vec4(tint, shape * (1.0 + 1.6 * bright) * twinkle * shows);
}

// The Milky Way: a faint band across the night, fixed among the stars (it turns with the sky, as the
// sun does), mottled, with dark lanes along its middle; washed out by a bright moon and haze low down.
fn milky_way(dir: vec3<f32>) -> vec3<f32> {
    let dark = night_sky_dark(-0.08, -0.25);
    if dark <= 0.0 || dir.y <= 0.0 {
        return vec3(0.0);
    }
    let a = atan2(scene.sun.y, scene.sun.x);
    let local = vec3(dir.x * cos(a) + dir.y * sin(a), -dir.x * sin(a) + dir.y * cos(a), dir.z);
    let d = dot(local, normalize(vec3(0.25, 0.35, 0.9)));
    let band = exp(-(d / 0.16) * (d / 0.16));
    let mottle = noise3(local * 6.0) * 0.6 + noise3(local * 14.0) * 0.4;
    let lane = smoothstep(0.55, 0.75, noise3(local * 9.0 + vec3(3.0))) * exp(-(d / 0.05) * (d / 0.05));
    let glow = band * (0.4 + 0.8 * mottle) * (1.0 - 0.6 * lane);
    let clear = (1.0 - rain_amount()) * (1.0 - 0.6 * scene.moon.w) * smoothstep(0.0, 0.25, dir.y);
    var c = vec3(0.75, 0.78, 0.95) * glow * 0.03;
    // A magical night sky (round 17, rec. 3; `base:fx_night_sky`, 1 subtle, 2 vivid): coloured
    // clouds along the band, blue, violet and a little amber, pixel-snapped as the aurora is, and a
    // denser field of crisp pixel stars, thickest in the band. Still fainter than the moon.
    let vivid = fantasy_opt(OPT_NIGHT_SKY);
    if vivid > 0.0 {
        let q = normalize(floor(local * 180.0) / 180.0);
        let blue = smoothstep(0.45, 0.8, noise3(q * 4.0 + vec3(11.0)));
        let violet = smoothstep(0.5, 0.85, noise3(q * 5.0 + vec3(23.0)));
        let amber = smoothstep(0.62, 0.9, noise3(q * 6.0 + vec3(37.0)));
        let nebula = (vec3(0.25, 0.4, 1.0) * blue + vec3(0.65, 0.3, 0.95) * violet + vec3(1.0, 0.6, 0.3) * amber * 0.6) * band;
        c += nebula * mix(0.012, 0.03, vivid - 1.0) * (0.5 + mottle);
        // Pixel stars on a grid, a hash per cell: a few in the open sky, more in the band.
        let cell = vec3<i32>(floor(dir * 700.0));
        let h = hash(u32(cell.x * 73856093) ^ u32(cell.y * 19349663) ^ u32(cell.z * 83492791));
        let chance = mix(0.004, 0.014, vivid - 1.0) * (1.0 + 4.0 * band);
        if unit(h) < chance {
            let warmth = unit(h * 7u + 1u);
            let tint = mix(vec3(0.75, 0.85, 1.0), vec3(1.0, 0.85, 0.65), warmth);
            c += tint * mix(0.04, 0.4, pow(unit(h * 13u + 5u), 6.0));
        }
    }
    return c * dark * clear;
}

// An aurora on clear nights where the place lies under the auroral oval (`scene.ground.w`, by
// latitude): curtains of ridged noise in the northern sky, green low and purple higher up, drifting
// slowly, on a coarse grid of directions so they stay blocky.
fn aurora(dir: vec3<f32>) -> vec3<f32> {
    // An aurora storm (a sky event) reaches further and burns brighter; where it reaches comes with
    // the biomes' aurora shares the base mod widens for it.
    let storm = sky_event(4.0);
    let strength = max(scene.ground.w, storm * 0.6) * mix(1.0, 2.2, storm) * smoothstep(-0.1, -0.25, scene.sun.y) * (1.0 - rain_amount()) * (1.0 - air_mist());
    if strength <= 0.0 || dir.y <= 0.02 {
        return vec3(0.0);
    }
    let d = floor(dir * 160.0) / 160.0;
    let north = smoothstep(-0.1, 0.6, -d.z);
    let t = scene.params.w;
    // On a ceiling over the land, so the curtains run along the sky and close toward the horizon.
    let p = d.xz / max(d.y, 0.05);
    let ridge = 1.0 - abs(noise3(vec3(p.x * 0.35 + t * 0.03, t * 0.05, p.y * 0.12)) * 2.0 - 1.0);
    let curtain = pow(ridge, 6.0) * (0.6 + 0.4 * noise3(vec3(p.x * 1.3, t * 0.2, p.y * 0.4)));
    let height = smoothstep(0.02, 0.15, d.y) * (1.0 - smoothstep(0.35, 0.75, d.y));
    var color = mix(vec3(0.1, 0.9, 0.45), vec3(0.55, 0.25, 0.85), smoothstep(0.15, 0.55, d.y));
    // A palette per night (`base:fx_night_sky`; Photon's thirteen): a hash of the day picks a pair,
    // green-teal, green-violet, rose-violet, now and then red.
    if fantasy_opt(OPT_NIGHT_SKY) > 0.0 {
        let night_no = u32(floor((scene.light.z + 6000.0) / 24000.0));
        let pick = hash(night_no * 2654435761u + 17u) % 8u;
        let lows = array<vec3<f32>, 8>(vec3(0.1, 0.9, 0.45), vec3(0.1, 0.85, 0.7), vec3(0.15, 0.9, 0.4), vec3(0.95, 0.35, 0.6), vec3(0.1, 0.8, 0.55), vec3(0.2, 0.95, 0.5), vec3(0.9, 0.2, 0.2), vec3(0.3, 0.8, 0.9));
        let highs = array<vec3<f32>, 8>(vec3(0.55, 0.25, 0.85), vec3(0.2, 0.5, 0.95), vec3(0.75, 0.3, 0.95), vec3(0.6, 0.3, 0.95), vec3(0.9, 0.3, 0.7), vec3(0.3, 0.7, 0.95), vec3(0.7, 0.2, 0.6), vec3(0.6, 0.4, 0.95));
        color = mix(lows[pick], highs[pick], smoothstep(0.15, 0.55, d.y));
    }
    // A storm's palette: red low, violet above.
    color = mix(color, mix(vec3(0.95, 0.15, 0.25), vec3(0.6, 0.2, 0.95), smoothstep(0.1, 0.5, d.y)), storm * 0.8);
    // A storm reaches over the whole sky, not only the north.
    let reach = mix(north, max(north, 0.6), storm);
    return color * curtain * height * reach * strength * 0.12;
}

// Shooting stars on a meteor shower's night (a sky event): pixel-snapped streaks, as many as the
// shower's strength (1 at its peak), each a fraction of a second. In twelve layers of slots of
// 1.2 s, each slot holds one streak or none, from a hash of the slot alone: at four the whole sky
// held about one at a time, and a view rarely caught it (the sky-events check, 11-05).
fn meteors(dir: vec3<f32>) -> vec3<f32> {
    let shower = sky_event(2.0);
    if shower <= 0.0 {
        return vec3(0.0);
    }
    // The shower's own clock (seconds since it began, real time: tests pin the shaders' time).
    return streaks(dir, mix(0.04, 0.8, shower), scene.sky_event.z);
}

// Pixel streaks across the night sky: `rate` the share of slots that hold one (0..1), on clock `t`.
fn streaks(dir: vec3<f32>, rate: f32, t: f32) -> vec3<f32> {
    let dark = night_sky_dark(-0.1, -0.25) * (1.0 - rain_amount());
    if dark <= 0.0 || dir.y <= 0.05 {
        return vec3(0.0);
    }
    let d = normalize(floor(dir * 220.0) / 220.0);
    var c = vec3(0.0);
    for (var layer = 0u; layer < 12u; layer++) {
        let at = t / 1.2 + f32(layer) * 0.0833;
        let slot = u32(floor(at));
        let h = hash(slot * 4u + layer + 7u);
        // About two a second at the peak, a few a minute on a side night.
        if unit(h) > rate {
            continue;
        }
        let f = fract(at) / 0.45;
        if f > 1.0 {
            continue;
        }
        // Where it starts (above 25°) and which way it falls, from the slot's hash.
        let az = unit(h * 3u + 1u) * 6.2831853;
        let el = mix(0.45, 1.2, unit(h * 3u + 2u));
        let start = vec3(cos(az) * cos(el), sin(el), sin(az) * cos(el));
        let side = normalize(cross(start, vec3(0.0, 1.0, 0.0)) + vec3(0.0, 1e-4, 0.0));
        let fall = normalize(side * (unit(h * 5u + 3u) * 2.0 - 1.0) - vec3(0.0, 0.6, 0.0) * start.y);
        let head = normalize(start + fall * 0.3 * f);
        // Distance to the streak between where it began and its head.
        let ab = head - start;
        let k = clamp(dot(d - start, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
        let off = length(d - (start + ab * k));
        let line = 1.0 - smoothstep(0.003, 0.006, off);
        // Brightest at the head, fading along the trail and as it burns out.
        let fade = k * k * (1.0 - smoothstep(0.7, 1.0, f));
        c += vec3(0.95, 0.97, 1.0) * line * fade * 0.9;
    }
    return c * dark;
}

// Shooting stars on any clear night (`base:fx_shooting_stars`): about one a minute somewhere in the
// sky, a short pixel line (Solas's). The meteor shower's streaks at a fiftieth of a peak's rate, on
// the shaders' own clock.
fn shooting_stars(dir: vec3<f32>) -> vec3<f32> {
    if fantasy_opt(OPT_SHOOTING_STARS) <= 0.0 || sky_event(2.0) > 0.0 {
        return vec3(0.0);
    }
    return streaks(dir, 0.016, scene.params.w);
}

// A fireball or a big impact on its way (`scene.sky_landing`): a burning head and a long smoky
// trail coming down toward where it lands, by day too, from 10 s before until it lands.
fn fireball(dir: vec3<f32>) -> vec3<f32> {
    let left = scene.sky_landing.w;
    if left < -0.5 || left > 10.0 {
        return vec3(0.0);
    }
    // It comes in steep from the south-west at about 60 blocks a second.
    let v = normalize(vec3(0.35, 1.0, 0.25));
    let head = scene.sky_landing.xyz + v * 60.0 * max(left, 0.0);
    let tail = head + v * 240.0;
    let d = normalize(floor(dir * 220.0) / 220.0);
    let hd = normalize(head);
    let tl = normalize(tail);
    let ab = tl - hd;
    let k = clamp(dot(d - hd, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
    let off = length(d - (hd + ab * k));
    let trail = (1.0 - smoothstep(0.003, 0.009, off)) * (1.0 - k);
    let glow = exp(-length(d - hd) * 90.0);
    let flash = 1.0 - smoothstep(0.0, 0.5, -left);
    return (vec3(1.0, 0.55, 0.2) * trail * 1.5 + vec3(1.0, 0.85, 0.6) * glow * 6.0) * flash;
}

// A rainbow opposite the sun while a shower passes with the sun out (Research round 15, 5): the
// primary bow 39.5-42.5° from the point opposite the sun, red outside, and a faint second one at
// 50-53.6° with its colours the other way; the sky inside the primary a little brighter. The spectrum
// varies continuously as the camera turns.
const BOW: array<vec3<f32>, 6> = array<vec3<f32>, 6>(
    vec3(0.45, 0.2, 0.9), vec3(0.2, 0.35, 1.0), vec3(0.25, 0.9, 0.35), vec3(1.0, 0.95, 0.25), vec3(1.0, 0.55, 0.12), vec3(1.0, 0.18, 0.1),
);

// `c` the sky or cloud behind (linear) with the bow on it in `dir`: tinted by its band (on a white
// shower cloud a bow only added on top showed no colour) and brightened. Ronald, 11-05: "Rainbow
// stronger first": at a quarter of the sun's light, added, it was a faint thread on the sheet.
fn rainbow_on(c: vec3<f32>, dir: vec3<f32>) -> vec3<f32> {
    if dir.y <= 0.0 || in_liquid() || !open_sky() || (scene.storm_map.y <= 0.0 && scene.weather_flow.w <= 0.0 && local_rain() <= 0.0) {
        return c;
    }
    let low = smoothstep(0.0, 0.08, scene.sun.y) * (1.0 - smoothstep(0.5, 0.67, scene.sun.y));
    let light_k = low * light_strength() * (1.0 - smoothstep(0.55, 0.95, rain_amount()))
        * (1.0 - scene.weather.w) * (1.0 - cave_k());
    if light_k <= 0.0 {
        return c;
    }
    let deg = degrees(acos(clamp(dot(dir, -scene.sun.xyz), -1.0, 1.0)));
    if deg >= 53.6 {
        return c;
    }
    // Look for droplets in the direction of the bow, including
    // showers beyond a clearing. The observer can already be dry.
    var drops = max(local_rain(), scene.weather_flow.w * 0.72);
    if scene.storm_map.y > 0.0 && scene.eye.y < BC_L0 {
        let reach = clamp((BC_L0 - scene.eye.y) / max(dir.y, 0.01), 0.0, 640.0);
        drops = max(drops, max(storm_cell(dir.xz * reach * 0.45).g, storm_cell(dir.xz * reach).g));
    }
    let k = light_k * smoothstep(0.0, 0.07, dir.y) * smoothstep(0.0, 0.55, drops) * rain_fog_at(scene.eye.y);
    let second = deg > 46.0;
    let u = select((deg - 39.5) / 3.0, (53.6 - deg) / 3.6, second);
    let x = clamp(6.0 * u - 0.5, 0.0, 5.0);
    let i = min(u32(x), 4u);
    let band = mix(BOW[i], BOW[i + 1u], x - f32(i));
    let weight = select(1.0, 0.38, second) * smoothstep(0.0, 0.16, u) * (1.0 - smoothstep(0.84, 1.0, u));
    // Inside the bow the sky is lit a little by the light it bends there; between the two bows it
    // is darker (Alexander's band).
    var out = c * (1.0 + 0.18 * k * (1.0 - smoothstep(30.0, 40.0, deg)));
    out *= 1.0 - 0.12 * k * smoothstep(42.5, 43.5, deg) * (1.0 - smoothstep(49.0, 50.0, deg));
    let a = k * weight;
    return mix(out, out * band * 1.6, a * 0.55) + band * luma(palette().sun) * a * 0.35;
}

// Vanilla's sky is a disc 16 blocks above the eye fading into fog with distance.
fn gradient(dir: vec3<f32>, s: Sky) -> vec4<f32> {
    // Under water, the water's own color all round (`look.wgsl`), not the engine's dark fog.
    if in_water() {
        return vec4(display(underwater_color()), 1.0);
    }
    // In another liquid (lava): its fog all round (the engine draws the gradient alone then).
    if s.extra.x > 0.5 {
        return vec4(scene.fog_color.rgb, 1.0);
    }
    if open_sky() && !in_liquid() {
        sky_seen = 1.0;
        // The night sky's own lights (ours; Bliss has none of them) were set against the engine's
        // star at the screen's white: with the land lit from the physical sky they keep their place
        // against Bliss's stars (10 / 41 at a star's peak), as the stars took (lkmxS1's night
        // clouds: the Milky Way and the aurora stood out bright over Bliss's dark navy).
        // With Bliss's night (Ronald: "nearly one to one", delete extra layers) none of them: its
        // night is an even navy with its stars and moon alone (lkmoon1: our Milky Way a wide pink
        // band across Bliss's empty sky).
        let night_lights = select(1.0, 0.0, land_from_sky());
        var c = sky_color(dir) + (milky_way(dir) + aurora(dir) + meteors(dir) + shooting_stars(dir)) * night_lights + fireball(dir) + lightning_bolt(dir);
        if land_from_sky() {
            let m = bliss_moon(dir);
            c += bliss_stars(dir) * m.a + m.rgb;
        }
        // The rainbow in the rain, in front of the high cirrus.
        c = rainbow_on(cirrus(c, dir), dir);
        if dir.y < 0.0 {
            // From below sea level, vanilla's dark of the void.
            c *= 1.0 - s.uv.x * smoothstep(0.0, 0.08, -dir.y);
        }
        // The fog on the land hides the horizon and fades upward.
        // With `OPT_HORIZON_LIFT` the haze only lightens the sky, as Bliss's brightens to the horizon:
        // lit dimmer than the sky away from the sun, it drew a grey band above the land.
        let hazed = fog_through_sky(c, dir * 220.0, 1.0);
        c = mix(hazed, max(hazed, c), clamp(fantasy_opt(OPT_HORIZON_LIFT), 0.0, 1.0));
        // A held torch's glow in the mist goes on over the sky (`haze_lit` gives it the land's).
        c += held_in_fog(dir * 48.0, 1.0);
        return vec4(display(c), 1.0);
    }
    if dir.y <= 0.0 {
        // Under the horizon: fog, and from below sea level the dark of vanilla's void.
        let dark = s.uv.x * smoothstep(0.0, 0.08, -dir.y);
        return vec4(scene.fog_color.rgb * (1.0 - dark), 1.0);
    }
    return vec4(mix(s.color.rgb, scene.fog_color.rgb, clamp(0.0625 / dir.y, 0.0, 1.0)), 1.0);
}

// Bliss's stars (stars.glsl and composite1, method only), where the land is lit from the physical
// sky, in place of the engine's star quads: a field over the look scaled 300 times, one cell in a
// hundred a star (a hash over the cell's corner, the top 1 % stretched to 0..1), blended between the
// four corners across the look's x and y, then exp(-20 (1 - s)): sharp points that a pixel mostly
// misses the peak of, so most stars faint and few bright (lkmxBF1's night: 474 stars 50 over the
// sky round them against Bliss's 32). x 10 in its sky's units (/ 41 in ours) x clamp(-2 sun.y),
// turned with the day about the x-y plane, and darkened low as its ground darkens the sky.
fn bliss_star_hash(p_in: vec3<f32>) -> f32 {
    var p = fract(p_in * 0.1031);
    p += dot(p, p.zyx + 31.32);
    return fract((p.x + p.y) * p.z);
}
fn bliss_star_cell(p: vec3<f32>) -> f32 {
    return clamp(bliss_star_hash(p) / 0.01 - 0.99 / 0.01, 0.0, 1.0);
}
fn bliss_stars(dir: vec3<f32>) -> vec3<f32> {
    let night = clamp(-2.0 * normalize(scene.sun.xyz).y, 0.0, 1.0);
    if night <= 0.0 {
        return vec3(0.0);
    }
    let a = 2.39996 - day_ticks() / 24000.0;
    var o = dir;
    o = vec3(o.x * cos(a) + o.y * sin(a), -o.x * sin(a) + o.y * cos(a), o.z);
    let q = o * 300.0;
    let f = fract(q.xy);
    let b = floor(q);
    let v = bliss_star_cell(b) * (1.0 - f.x) * (1.0 - f.y) + bliss_star_cell(b + vec3(0.0, 1.0, 0.0)) * (1.0 - f.x) * f.y
        + bliss_star_cell(b + vec3(1.0, 0.0, 0.0)) * f.x * (1.0 - f.y) + bliss_star_cell(b + vec3(1.0, 1.0, 0.0)) * f.x * f.y;
    let star = exp(max(1.0 - v, 0.0) * -20.0);
    let ground = 1.0 - exp2(-50.0 * pow(clamp(dir.y + 0.025, 0.0, 1.0), 2.0));
    return vec3(star * 10.0 / BLISS_UNITS * night * ground);
}

// Bliss's moon (sky_gradient.glsl drawMoon, called in composite1, method only), with the land lit
// from the physical sky: no picture (its RESOURCEPACK_SKY 0 drops the pack's moon) but a disc about
// 2° across, exp(1 - 1000 (1 - cos)) - 1.5, lit by its phase's light vector through a mock normal, x
// the land's direct light x 20, plus a faint 0.004 rim; the stars hidden behind it (rgb, a: how
// much of the stars is left). Its light is the one that lights the land (`light_dir`), the disc
// drawn opposite it. Ours drew the pack's square moon picture, twice the size, with a wide glow
// (lkmoon1). The phase from the moon's light (`moon_light`), waning side only: the engine sends
// how full it is, not which side.
fn bliss_moon(dir: vec3<f32>) -> vec4<f32> {
    let l = -normalize(light_dir());
    let shape = clamp(exp(1.0 - 1000.0 * dot(l + dir, dir)) - 1.5, 0.0, 25.0);
    if shape <= 0.0 {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    let shape2 = pow(exp(shape * -10.0), 0.15) * 255.0;
    let n = vec3((l.x + dir.x) * shape2, (l.y + dir.y) * shape2, -dot(l, dir) * 15.0);
    let k = u32(clamp(round(acos(clamp(2.0 * moon_light() - 1.0, -1.0, 1.0)) * 4.0 / 3.14159), 0.0, 4.0));
    var ph = vec3(-1.0, -0.5, 1.0);
    switch k {
        case 1u: { ph = vec3(-1.0, -0.5, 0.35); }
        case 2u: { ph = vec3(-1.0, -0.5, 0.2); }
        case 3u: { ph = vec3(-1.0, -0.5, 0.1); }
        case 4u: { ph = vec3(1.0, 0.25, -1.0); }
        default: {}
    }
    let sun = normalize(scene.sun.xyz);
    let moon_k = moon_strength() * mix(1.0, 0.12, smoothstep(0.5, 1.0, blood_moon()));
    let c = land_sun(sun, moon_k) * 20.0;
    let lit = shape * pow(clamp(dot(n, ph) / 5.0, 0.0, 1.5), 5.0) * c + clamp(shape * 4.0 * pow(shape2 / 200.0, 2.0), 0.0, 1.0) * 0.004 / BLISS_UNITS;
    let ground = 1.0 - exp2(-50.0 * pow(clamp(dir.y + 0.025, 0.0, 1.0), 2.0));
    return vec4(lit * ground, max(1.0 - shape * 5.0, 0.0));
}

// A soft high layer of thin cloud, far above the blocky ones (Research round 15, rec. 2 slice 4:
// Bliss's altostratus plane at y 2000): wisps on a plane, drifting slowly with the wind, lit by the
// sky and taking the sunset's colours and the moon's light, thicker under rain. Behind the blocky
// clouds it gives the sky depth.
fn cirrus(c: vec3<f32>, dir: vec3<f32>) -> vec3<f32> {
    // Not under Bliss's clouds (`land_from_sky`): its altostratus is the high sheet there, and ours
    // stacked on it (feature audit B8, 11-26).
    if dir.y <= 0.02 || fantasy_opt(OPT_CIRRUS_OFF) > 0.5 || land_from_sky() {
        return c;
    }
    let p = palette();
    let t = scene.params.w;
    let at = dir.xz / dir.y * 2000.0 + atmosphere_eye().xz + wind_now() * t * 6.0;
    // Even both ways: stretched along one axis its wisps fanned out from the sun like a warp.
    let q = at / 600.0;
    let n = noise3(vec3(q, t * 0.002)) * 0.6 + noise3(vec3(q * 2.7 + 13.0, t * 0.003)) * 0.3 + noise3(vec3(q * 7.1 + 41.0, 0.0)) * 0.1;
    let rain = rain_amount();
    // Gone toward the horizon, where the plane's texture crowds into streaks.
    let cover = smoothstep(0.55 - 0.25 * rain, 0.85, n) * smoothstep(0.12, 0.4, dir.y);
    let mu = max(dot(dir, light_dir()), 0.0);
    if scene.frame.x > 0.5 {
        // In the HDR world Bliss's altostratus: a high thin sheet in wide soft banks, lit through
        // from the sun's side (its forward lobe), so it glows bright about a low sun and stays a
        // pale veil away from it (Bliss's 08:00 vista: the bright bank round the sun).
        let qa = at / 2400.0;
        let na = noise3(vec3(qa, t * 0.001)) * 0.7 + noise3(vec3(qa * 3.1 + 7.0, t * 0.002)) * 0.3;
        let sheet = smoothstep(0.5 - 0.2 * rain, 0.8, na) * smoothstep(0.06, 0.3, dir.y);
        let fwd = cloud_hg(dot(dir, light_dir()), 0.6) * 12.566;
        let lit_a = p.horizon * 0.5 + p.ambient * 0.6 + p.sun * light_strength() * (0.25 + 0.35 * fwd);
        let c2 = mix(c, lit_a, sheet * 0.45);
        let lit = p.horizon * 0.6 + p.ambient * 0.8 + p.sun * light_strength() * 0.35 + p.glow * pow(mu, 4.0) * light_strength() * 0.8;
        return mix(c2, lit, cover * 0.35);
    }
    let lit = p.horizon * 0.6 + p.ambient * 0.8 + p.sun * light_strength() * 0.35 + p.glow * pow(mu, 4.0) * light_strength() * 0.8;
    return mix(c, lit, cover * 0.55);
}

// Vanilla's sunset fan: an oval lying on the horizon on the side of the body.
fn glow(dir: vec3<f32>, s: Sky) -> vec4<f32> {
    let toward = dot(dir, s.axes[0].xyz);
    if toward <= 0.0 {
        return vec4(0.0);
    }
    let x = dot(dir, s.axes[2].xyz) / toward / 1.2;
    let y = dir.y / toward / max(0.4 * s.color.a, 0.001);
    var a = s.color.a * max(0.0, 1.0 - sqrt(x * x + y * y));
    if open_sky() {
        a *= 0.25;
    }
    return vec4(display(s.color.rgb), a);
}

// Panorama: longitude and latitude. Box: three by two faces; first row down, up, south; second
// west, north, east.
fn dome_uv(l: vec3<f32>, s: Sky) -> vec2<f32> {
    if s.uv.x == 0.0 {
        return vec2(atan2(l.x, -l.z) / 6.2831853 + 0.5, 0.5 - asin(clamp(l.y, -1.0, 1.0)) / 3.1415927);
    }
    let m = abs(l);
    var face: vec2<f32>;
    var cell: vec2<f32>;
    if m.y >= m.x && m.y >= m.z {
        face = vec2(l.x, select(-l.z, l.z, l.y > 0.0)) / m.y;
        cell = vec2(select(0.0, 1.0, l.y > 0.0), 0.0);
    } else if m.z >= m.x {
        face = vec2(select(l.x, -l.x, l.z > 0.0), -l.y) / m.z;
        cell = select(vec2(1.0, 1.0), vec2(2.0, 0.0), l.z > 0.0);
    } else {
        face = vec2(select(-l.z, l.z, l.x > 0.0), -l.y) / m.x;
        cell = select(vec2(0.0, 1.0), vec2(2.0, 1.0), l.x > 0.0);
    }
    return (cell + face * 0.5 + 0.5) / vec2(3.0, 2.0);
}

// The moon as a round disc lit by the sun (Bliss's moon is a sphere too), its markings from the
// full moon of the base game's picture, softened: the phase is where the sun stands, so it matches
// the night's light (the moon lags the day by its phase, `mods/base/src/lib.rs`). `local` is the
// pixel's direction in the body's frame (x toward it). By day a pale, see-through disc, as the real
// moon on a blue sky, only its lit part; at night the dark part keeps a faint earthshine. rgb is
// linear light before `display`, a how much of the pixel it covers.
fn moon_body(s: Sky, local: vec3<f32>) -> vec4<f32> {
    // The quad's half size as `vs` draws it (`base:moon_size`).
    var half = s.extra.x;
    half *= clamp(select(fantasy_opt(OPT_MOON_SIZE), 1.0, fantasy_opt(OPT_MOON_SIZE) <= 0.0), 1.0, 2.0);
    // Where in the quad, -1..1 along its up and its right; the picture's moon fills its middle half.
    let q = local.yz / max(local.x * half, 1e-5);
    let d = q / 0.5;
    let r2 = dot(d, d);
    let cover = 1.0 - smoothstep(0.94, 1.0, sqrt(r2));
    if cover <= 0.0 {
        return vec4(0.0);
    }
    // The sphere's face toward the eye, in the world, and how the sun lights it.
    let n = mat(s) * vec3(-sqrt(max(1.0 - r2, 0.0)), d.x, d.y);
    let lit = smoothstep(-0.04, 0.14, dot(n, scene.sun.xyz));
    // The full moon's picture (frame 0, top left) where this pixel lies: u along the quad's right,
    // v down its up, as `vs` lays the picture out.
    var albedo = vec3(0.85, 0.87, 0.9);
    if s.ids.x != 0xffffffffu {
        let c = vec2(q.y * 0.5 + 0.5, 0.5 - q.x * 0.5);
        let at = c * (s.uv.zw - s.uv.xy);
        albedo = textureSampleLevel(textures[s.ids.x], linear_clamp, at, 0.0).rgb;
    }
    // A little darker toward the rim (the real moon barely darkens; a hint reads as round).
    let rim = mix(0.78, 1.0, sqrt(max(1.0 - r2, 0.0)));
    let day = smoothstep(-0.05, 0.15, scene.sun.y);
    let shine = albedo * s.color.rgb * rim * (lit + 0.05 * (1.0 - day));
    // By day only the lit part shows, pale: a third of its night light over the blue.
    let a = cover * mix(1.0, lit, day);
    return vec4(shine * mix(1.0, 0.32, day), a);
}

// ---- plain (`scene.rt.x` 3: path traced with `core:pt_plain`) ----
//
// The engine's own sky (its `sky.wgsl`'s `fs`, `gradient` and `glow`), with none of the pack's: no
// atmosphere, haze, grade or round sun. With the pack's sky round a plain traced land the frame came
// out greyer and darker than raster without the pack, and the compare against vanilla measured the
// sky's look along with the tracing.

// Vanilla's sky disc fading into the fog toward the horizon, mixed in sRGB as the engine mixes it.
fn plain_gradient(dir: vec3<f32>, s: Sky) -> vec4<f32> {
    if s.extra.x > 0.5 {
        return vec4(scene.fog_color.rgb, 1.0);
    }
    if dir.y <= 0.0 {
        let dark = s.uv.x * smoothstep(0.0, 0.08, -dir.y);
        return vec4(scene.fog_color.rgb * (1.0 - dark) * s.color.a, s.color.a);
    }
    let g = clamp(0.0625 / dir.y, 0.0, 1.0);
    let srgb = mix(pow(s.color.rgb, vec3(1.0 / 2.2)), pow(scene.fog_color.rgb, vec3(1.0 / 2.2)), g);
    return vec4(pow(srgb, vec3(2.2)) * s.color.a, s.color.a);
}

// Every sky entry but the liquid overlay (which `fs` draws the same either way) as the engine draws
// it: the mist (`environment.w`) over all of it, the bodies and stars by their own shaders.
fn plain_sky(in: VOut, s: Sky, dir: vec3<f32>) -> vec4<f32> {
    let mist = scene.environment.w;
    if s.ids.y == SKY_GRADIENT {
        let c = plain_gradient(dir, s);
        return vec4(mix(c.rgb, scene.fog_color.rgb * c.a, mist), c.a);
    }
    if s.ids.y == SKY_GLOW {
        // Vanilla's sunset fan whole: the pack's `glow` keeps a quarter of it and grades it.
        let toward = dot(dir, s.axes[0].xyz);
        if toward <= 0.0 {
            return vec4(0.0);
        }
        let x = dot(dir, s.axes[2].xyz) / toward / 1.2;
        let y = dir.y / toward / max(0.4 * s.color.a, 0.001);
        let a = s.color.a * max(0.0, 1.0 - sqrt(x * x + y * y)) * (1.0 - mist);
        return vec4(s.color.rgb * a, a);
    }
    let local = dir * mat(s);
    var uv = in.uv;
    var albedo = vec4(1.0);
    if s.ids.y == SKY_DOME {
        uv = dome_uv(local, s);
        if s.ids.x != 0xffffffffu {
            albedo = textureSampleLevel(textures[s.ids.x], linear_clamp, uv, 0.0);
        }
    } else if s.ids.x != 0xffffffffu {
        albedo = textureSampleLevel(textures[s.ids.x], nearest_clamp, uv, 0.0);
    }
    let c = sky_shade(s.ids.z, SkyPixel(dir, local, uv, albedo, vec4(s.color.rgb, 1.0), scene.params.z, scene.params.w));
    let a = c.a * s.color.a * (1.0 - mist);
    return vec4(c.rgb * a, select(a, 0.0, s.ids.w != 0u));
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    look_init();
    NIGHT_SKY_SHARE = SKY_ROD_SHARE;
    let s = sky[in.index];
    if s.ids.y == SKY_OVERLAY {
        // Vanilla's: four tiles across the screen, sliding with the look. A texture with
        // animation frames shows its first.
        if s.extra.y != 0.0 && in.at.y > -0.25 {
            return vec4(0.0);
        }
        let tile = fract((in.at.xy * vec2(0.5, -0.5) + 0.5) * s.extra.x + s.uv.xy) * s.uv.zw + vec2(0.0, s.extra.z);
        let c = textureSampleLevel(textures[s.ids.x], nearest_clamp, tile, 0.0) * s.color;
        return vec4(c.rgb * c.a, c.a);
    }
    var dir = in.at;
    if s.ids.y == SKY_GRADIENT || s.ids.y == SKY_GLOW || s.ids.y == SKY_DOME {
        dir = mat(sky[0]) * in.at;
    }
    dir = normalize(dir);
    if scene.rt.x > 2.5 {
        return plain_sky(in, s, dir);
    }
    if s.ids.y == SKY_GRADIENT {
        return gradient(dir, s);
    }
    if s.ids.y == SKY_GLOW {
        let c = glow(dir, s);
        return vec4(c.rgb * c.a, c.a);
    }
    let local = dir * mat(s);
    var uv = in.uv;
    var albedo = vec4(1.0);
    if s.ids.y == SKY_DOME {
        uv = dome_uv(local, s);
        if s.ids.x != 0xffffffffu {
            albedo = textureSampleLevel(textures[s.ids.x], linear_clamp, uv, 0.0);
        }
    } else if s.ids.x != 0xffffffffu {
        albedo = textureSampleLevel(textures[s.ids.x], nearest_clamp, uv, 0.0);
    }
    var c = sky_shade(s.ids.z, SkyPixel(dir, local, uv, albedo, vec4(s.color.rgb, 1.0), scene.params.z, scene.params.w));
    var a = c.a * s.color.a;
    var rgb = c.rgb;
    if s.ids.y == SKY_STARS && open_sky() && !in_liquid() {
        let star = star_look(in.star, in.uv, dir);
        rgb *= star.rgb;
        a *= star.a;
        // With the land lit from the physical sky, Bliss's stars (composite1, method only): 10 at a
        // star's peak in its sky's units (/ 41 in ours), x clamp(-2 sun.y), in place of the engine's
        // star at the screen's white (4-10 x Bliss's: lkmxS1's night stars stood out bright).
        // (In its place, `bliss_stars` in the sky's gradient.)
        if land_from_sky() {
            discard;
        }
    }
    if open_sky() && !in_liquid() {
        // Bodies shine through the tone curve; stars dim in the haze low down.
        // The sun shines through the tone curve; the moon keeps its markings.
        var shape = 1.0;
        var tint_after = vec3(1.0);
        // Which body this is, by where the body itself stands (`axes[0]` points at it), not by how
        // near the pixel is to the sun: tested per pixel, a moon within 25° of the sun took the sun's
        // branch, and every other moon kept vanilla's square picture, which by day went white
        // through the curve as a big white square or, low down, a skewed one (Tester 2's
        // "square sun", 11-05: the moon of summer day 5, up by day).
        // Whichever of the two the body stands nearer, within 8°: the sky draws its bodies at the
        // smoothed clock (`smooth_time`, which runs on between the server's time updates) and
        // `scene.sun` follows the world's ticks, so the two drift apart by a degree or more; a match
        // within 1.8° missed the sun now and then, and its quad fell back to the square picture, a
        // tilted white square round a noon sun (Planner, 11-25, ambient life's look-up shots).
        let to_sun = dot(s.axes[0].xyz, normalize(scene.sun.xyz));
        let to_moon = dot(s.axes[0].xyz, normalize(scene.moon.xyz));
        let is_sun = s.ids.y == SKY_BODY && to_sun > 0.99 && to_sun >= to_moon;
        let is_moon = s.ids.y == SKY_BODY && !is_sun && to_moon > 0.99;
        // Bliss's moon (`bliss_moon`, in the gradient) in place of the body's picture.
        if is_moon && land_from_sky() {
            discard;
        }
        if is_moon {
            let m = moon_body(s, local);
            rgb = m.rgb;
            a = m.a * s.color.a;
        }
        // Bliss's own sun (`OPT_SUN_DISC` at 1, with the physical sky): drawSun's disc alone, no halo
        // or tints, its edge smoothstep cubed between 3.2 and 1.8 of its 0.0093 rad, at the land's
        // sun (its lightCol / 80, `land_sun`) / 0.000882 x 0.62, dark under the horizon as its
        // atmosphereGround; the air and the clouds over it redden and hide it as the rest of the
        // sky (feature audit B7, 11-26; method only).
        if is_sun && land_from_sky() && fantasy_opt(OPT_SUN_DISC) >= 0.5 {
            let cos_y = dot(dir, normalize(scene.sun.xyz));
            let edge = pow(smoothstep(cos(0.0093084 * 3.2), cos(0.0093084 * 1.8), cos_y), 3.0);
            let ground = 1.0 - exp2(-50.0 * pow(clamp(dir.y + 0.025, 0.0, 1.0), 2.0));
            let sun_rgb = land_sun(normalize(scene.sun.xyz), 0.0) / 0.0008821203 * edge * 0.62 * ground;
            return vec4(sun_rgb * s.color.a, select(s.color.a * edge, 0.0, s.ids.w != 0u));
        }
        if is_sun {
            // The sun as a round disc with a soft glow (Bliss's), not the picture's square: that
            // square, about 20° across with a pale border, went white through the curve, washed
            // out the golden hour (and the water's path with it), and turned into a diamond on the
            // leaned path. White-gold by day, a deep orange low down, the glow gone before the
            // quad's edges.
            let half = max(abs(s.uv.zw - s.uv.xy) * 0.5, vec2(1e-4));
            let r = length((in.uv - (s.uv.xy + s.uv.zw) * 0.5) / half);
            let disc = 1.0 - smoothstep(0.12, 0.15, r);
            let halo = exp(-r * 6.0) * (1.0 - smoothstep(0.55, 0.95, r)) * 0.7;
            let g = golden();
            // In the HDR world the disc is as bright as the sun is against the sky (about 16 times
            // what the screen's white could hold here), so the bloom spreads a wide glare round it
            // as Bliss's low sun has, and the curve keeps the disc itself white-gold.
            let hot = select(1.0, 16.0, scene.frame.x > 0.5);
            // With `OPT_SUN_DISC` as Bliss's: the disc near white at any height (a sun bright enough
            // to glare reads white; only its glow takes the low sun's gold) and the glow twice as
            // wide. Deep orange at 16 times the screen's white, ours clipped to a yellow-green blob.
            let soft = clamp(fantasy_opt(OPT_SUN_DISC), 0.0, 1.0);
            let wide = exp(-r * 3.0) * (1.0 - smoothstep(0.7, 1.0, r)) * 0.9;
            let glow = mix(halo, wide, soft);
            let core = mix(mix(vec3(1.0, 0.96, 0.86), vec3(1.0, 0.52, 0.2), g), mix(vec3(1.0, 0.97, 0.92), vec3(1.0, 0.86, 0.68), g), soft);
            let ring = mix(vec3(1.0, 0.96, 0.86), vec3(1.0, 0.52, 0.2), g);
            rgb = core * disc * mix(3.0, 1.5, g) * hot + ring * glow;
            shape = smoothstep(0.0, 0.004, disc + glow);
            // Before sunrise (`OPT_DAWN_SKY`) none of it under the horizon: from a high eye the land's
            // edge lies a few degrees down, and the sun 3.5° under the horizon showed over it.
            shape *= 1.0 - dawn_sky() * (1.0 - smoothstep(-0.012, 0.004, dir.y));
        }
        // A blood moon: copper, then a deep red disc, dimmer in totality.
        if is_moon && blood_moon() > 0.0 {
            // Tinted after the curve as well: the moon's bright picture went white through it, and a
            // copper moon showed only a faint pink (the sky-events check, 11-05).
            rgb *= blood_tint() * mix(1.0, 0.45, smoothstep(0.5, 1.0, blood_moon()));
            tint_after = blood_tint();
        }
        if is_moon {
            shape = smoothstep(0.0, 0.004, a);
        }
        a *= 1.0 - rain_amount() * 0.9;
        // `display` lifts black a little: outside the sun's shape nothing may be added.
        rgb = display(rgb) * shape * tint_after;
    }
    return vec4(rgb * a, select(a, 0.0, s.ids.w != 0u));
}

// The mist's volume (`client::froxels`, `look.wgsl`'s `froxel_fog`), filled before the world is
// drawn: its image holds the 32 slices eight to a row, each the cells across the view.
// The cell this pixel of the image is: x and y across the view, z the slice.
fn froxel_cell_of(px: vec2<f32>) -> vec3<i32> {
    let grid = vec2<i32>(scene.froxels.zw);
    let p = vec2<i32>(px);
    let tile = p / grid;
    return vec3(p - tile * grid, tile.x + tile.y * 8);
}

// The cells' own mist and light: toward the cell's middle, halfway through its slice. The mist's
// floor is that of what lay behind the cell last frame (the world's copy for water, `behind`):
// `fog_through` takes it from the surface it ends at.
@fragment
fn fs_froxel_light(in: CloudOut) -> @location(0) vec4<f32> {
    look_init();
    let c = froxel_cell_of(in.clip.xy);
    let uv = (vec2<f32>(c.xy) + 0.5) / scene.froxels.zw;
    let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let far = scene.inv_view_proj * vec4(ndc, 1e-6, 1.0);
    let dir = normalize(far.xyz / far.w);
    var end = dir * 220.0;
    if scene.behind.z > 0.5 {
        let depth = textures[u32(scene.behind.y)];
        let d = textureLoad(depth, vec2<i32>(uv * vec2<f32>(textureDimensions(depth))), 0).r;
        if d > 0.0 {
            let w = scene.inv_view_proj * vec4(ndc, d, 1.0);
            end = w.xyz / w.w;
        }
    }
    let k = f32(c.z);
    return froxel_cell(dir, 0.5 * (froxel_end(k - 1.0) + froxel_end(k)), fog_floor(end));
}

// The sums from the eye to each cell's far end, slice by slice as `fog_through` walks its steps:
// rgb the light gathered, a how much gets through.
@fragment
fn fs_froxel_sum(in: CloudOut) -> @location(0) vec4<f32> {
    let c = froxel_cell_of(in.clip.xy);
    let grid = vec2<i32>(scene.froxels.zw);
    let cells = textures[u32(scene.froxels.y)];
    var through = 1.0;
    var gained = vec3(0.0);
    for (var j = 0; j <= c.z; j++) {
        let v = textureLoad(cells, c.xy + vec2(j % 8, j / 8) * grid, 0);
        let kept = exp(-v.a * (froxel_end(f32(j)) - froxel_end(f32(j) - 1.0)));
        gained += through * (1.0 - kept) * v.rgb;
        through *= kept;
    }
    return vec4(gained, through);
}

// Last frame's solid world at full-size pixel `px` rebuilt in space (camera relative, through
// last frame's camera), and its depth; w 0 where there is none (the sky, off the image).
fn shade_point(px: vec2<i32>) -> vec4<f32> {
    let depth = textures[u32(scene.behind.y)];
    let dims = vec2<i32>(textureDimensions(depth));
    if any(px < vec2(0)) || any(px >= dims) {
        return vec4(0.0);
    }
    let d = textureLoad(depth, px, 0).r;
    if d <= 0.0 {
        return vec4(0.0);
    }
    let at = (vec2<f32>(px) + 0.5) / vec2<f32>(dims);
    let h = scene.taa_prev_inv * vec4(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, d, 1.0);
    return vec4(h.xyz / h.w, 1.0);
}

// The screen shade (`client::screen_shade`, Bliss's half-size SSAO): for each half-size pixel the
// solid world at its first full-size pixel, its face from the nearer neighbour each way (so an
// edge takes the face it stands on), and `screen_ao` there, its turn a 4x4 pattern
// (`fs_screen_shade_blur` sums each one whole). r the shade, g its depth (last frame's view w).
// The sky and its clouds over every direction (the engine's `client::sky_map`, 256 x 128, longitude
// across, the zenith at the top), as Bliss's sky map (method only; gap table #16, 11-26): what
// mirrors the sky reads it where the screen doesn't show it, so off-screen reflections have clouds.
// Bliss's three layers marched with a fixed dither (the panorama has no history to average a
// moving one), over the sky as the land's reflections see it. Where the land is not lit from the
// physical sky, or under cover or in a liquid, the sky alone.
@fragment
fn fs_sky_map(in: CloudOut) -> @location(0) vec4<f32> {
    look_init();
    // Drawn before the cloud shadow's map (`bc_map_on`).
    BC_MAP_OFF = true;
    let size = max(scene.sky_map.zw, vec2(1.0));
    let uv = in.clip.xy / size;
    let lon = (uv.x - 0.5) * 6.2831853;
    let theta = uv.y * 3.14159265;
    let dir = vec3(sin(theta) * cos(lon), cos(theta), sin(theta) * sin(lon));
    sky_seen = 1.0;
    let sky_c = sky_color(dir);
    sky_seen = 0.0;
    if !land_from_sky() || !open_sky() || in_liquid() || scene.rt.x > 2.5 || dir.y <= 0.0 {
        return vec4(sky_c, 1.0);
    }
    let ign = fract(52.9829189 * fract(dot(in.clip.xy, vec2(0.06711056, 0.00583715))));
    let ign_x = fract(52.9829189 * fract(dot(in.clip.xy + vec2(23.0, 61.0), vec2(0.06711056, 0.00583715))));
    let c = bc_clouds(dir, BC_SKY_FAR, vec2(ign_x, ign), palette().sun, bc_sky_read());
    return vec4(sky_c * c.a + c.rgb, 1.0);
}

@fragment
fn fs_screen_shade(in: CloudOut) -> @location(0) vec4<f32> {
    if fantasy_opt(OPT_SSAO) < 0.5 || !land_from_sky() || scene.behind.z < 0.5 || scene.taa.z < 0.5 {
        return vec4(1.0, 0.0, 1.0, 1.0);
    }
    let h = vec2<i32>(in.clip.xy);
    let px = h * 2;
    let p = shade_point(px);
    if p.w < 0.5 {
        return vec4(1.0, 0.0, 1.0, 1.0);
    }
    let z = (scene.taa_prev * vec4(p.xyz, 1.0)).w;
    var side = vec3(0.0);
    var up = vec3(0.0);
    for (var k = 0; k < 2; k++) {
        let s = select(-1, 1, k == 1);
        let a = shade_point(px + vec2(s, 0));
        let b = shade_point(px + vec2(0, s));
        let da = a.xyz - p.xyz;
        let db = b.xyz - p.xyz;
        if a.w > 0.5 && (dot(side, side) == 0.0 || dot(da, da) < dot(side, side)) {
            side = da * f32(s);
        }
        if b.w > 0.5 && (dot(up, up) == 0.0 || dot(db, db) < dot(up, up)) {
            up = db * f32(s);
        }
    }
    var n = cross(up, side);
    if dot(n, n) < 1e-12 {
        return vec4(1.0, z, 1.0, 1.0);
    }
    n = normalize(n);
    if dot(n, p.xyz) > 0.0 {
        n = -n;
    }
    let bayer = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);
    let b = vec2<i32>(h.x & 3, h.y & 3);
    AO_TURN = (bayer[b.x + b.y * 4] + 0.5) / 16.0;
    let ao = screen_ao(p.xyz, n);
    return vec4(ao, z, AO_SSS, 1.0);
}

// The screen shade's filter (Bliss's denoiser before its lighting's curve): the 4x4 half-size
// pixels around (one whole turn pattern), each weighed by how near its depth lies to this one's,
// so one surface's shade keeps off another's. r the shade, g the depth, b the second term
// (`AO_SSS`).
@fragment
fn fs_screen_shade_blur(in: CloudOut) -> @location(0) vec4<f32> {
    let raw = textures[u32(scene.screen_shade.y)];
    let size = vec2<i32>(textureDimensions(raw));
    let h = vec2<i32>(in.clip.xy);
    let own = textureLoad(raw, h, 0);
    if own.g <= 0.0 {
        return own;
    }
    var sum = vec2(0.0);
    var weight = 0.0;
    for (var k = 0; k < rolled(16); k++) {
        let t = textureLoad(raw, clamp(h + vec2(k % 4 - 1, k / 4 - 1), vec2(0), size - 1), 0);
        let w = exp(-abs(t.g - own.g) / (0.03 * own.g + 0.03)) * select(0.0, 1.0, t.g > 0.0);
        sum += t.rb * w;
        weight += w;
    }
    let m = sum / max(weight, 1e-4);
    return vec4(m.x, own.g, m.y, 1.0);
}

// The frame look's parts (the engine's `client::frame_look`, drawn just before `fs_frame_look`, which
// reads them by `scene.sky_map.y`): texel 4's nine looks, one a thread. That texel marched each look's
// clear sky, its clouds and its fog one after another, and the sky's average (`atm_mean`, 8 looks; in
// rain `atm_rain_mean`, 40) again in it, texel 5 and each of the sky view's 8192 texels (the 5090's
// frame_look 2.5 ms, cc5 12-04). Column i is look i. Rows 4-6: the air's march along it with no
// background (its once-scattered light, its multiple scattering per unit of background, its
// transmittance; `fl_look`), from which `fs_frame_look` sums the average and each look's clear sky
// exactly as the marches did (each look's light is linear in its background, `Atm::multi`, and
// `atm_rain` in the average). Rows 1-3, lit by the land's sky light as texel 4 lit them: its clouds
// (1, `bc_clouds`, rgb light, a through), its fog's light and the share of what lies behind it (2,
// `fog_march_parts`' light, air_grey x through) and the fog's light per unit of the sky light (3,
// air_k); that light from the clear average and the sky's average as the frame look kept them last
// frame (texels 10 and 11: one frame late, the same once the hour moves less than a frame).
@fragment
fn fs_frame_look_parts(in: CloudOut) -> @location(0) vec4<f32> {
    // Drawn before the cloud shadow's map (`bc_map_on`).
    BC_MAP_OFF = true;
    let i = i32(in.clip.x);
    let row = u32(in.clip.y);
    // Off for the A/B (`frame_look_parts_on`): nothing worked out here, as before the parts.
    if i >= 9 || i == ATM_MEAN_SKIP || row == 0u || row > 6u || !land_from_sky() || !frame_look_parts_on() {
        return vec4(0.0);
    }
    let sun = normalize(scene.sun.xyz);
    let moon = moon_light_dir();
    let sky_k = moon_strength() * smoothstep(0.0, -0.1, scene.sun.y);
    if row >= 4u {
        let a = atm_march(atm_mean_look(i, sun), sun, moon, sky_k, vec3(0.0), atm_mean_n(), atm_mean_nl());
        if row == 4u {
            return fl_pack(a.light);
        }
        return fl_pack(select(a.through, a.multi, row == 5u));
    }
    let mean = frame_look_mean(sun, moon, sky_k);
    let p = palette_made();
    let moon_k = moon_strength() * mix(1.0, 0.12, smoothstep(0.5, 1.0, blood_moon()));
    let clear = frame_look_clear_last();
    PAL = Palette(p.zenith, p.horizon, p.glow, land_sun(sun, moon_k), land_ambient(clear));
    let ground = bc_ground_sky(sun, moon, sky_k, select(clear, mean, rain_amount() > 0.0));
    let map_sun = land_sun(sun, moon_k) * (2.0 / 1.875);
    if row == 1u {
        if scene.frame_look.z > 0.5 && look_debug() != 14u {
            return bc_clouds(atm_mean_dir(i, sun), BC_SKY_FAR, vec2(0.5), map_sun, ground);
        }
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    let fog = fog_march_parts(atm_mean_dir(i, sun), 1024.0, 0.5, map_sun, ground, eye_sky_k(), false);
    if row == 2u {
        return vec4(fog.light, fog.air_grey * fog.through);
    }
    return vec4(fog.air_k, 1.0);
}
// A light kept in a half-float texel as mantissa (0.5-1 of the largest channel) and a whole power of
// two in a: the air's light at dusk and night is far under half floats' normal range (6e-5), where
// a plain texel kept a few bits (cc6: the sunset 1.1/255 bluer).
fn fl_pack(v: vec3<f32>) -> vec4<f32> {
    let e = clamp(ceil(log2(max(max(v.x, v.y), max(v.z, 1e-30)))), -120.0, 120.0);
    return vec4(v * exp2(-e), e);
}
fn fl_unpack(t: vec4<f32>) -> vec3<f32> {
    return t.rgb * exp2(t.a);
}
// Last frame's clear average (`fs_frame_look`'s texel 10), for the parts.
fn frame_look_clear_last() -> vec3<f32> {
    if scene.frame_look.x < 0.5 {
        return vec3(0.0);
    }
    return fl_unpack(textureLoad(textures[u32(scene.frame_look.x) - 1u], vec2(10, 0), 0));
}
// Whether this frame has the parts (`base:look_frame_look_parts` 0.5: texel 4's serial marches, for A/Bs).
fn frame_look_parts_on() -> bool {
    return scene.sky_map.y > 0.5 && look_opt(OPT_FRAME_LOOK_PARTS, 1.0) > 0.5;
}
// The sky's average (`atm_mean`, in rain `atm_rain_mean`) as the frame look kept it last frame (texel 11,
// `frame_look_mean_now`), for the sky's view and the parts; else worked out here (the first frame, no parts).
fn frame_look_mean(sun: vec3<f32>, moon: vec3<f32>, sky_k: f32) -> vec3<f32> {
    if frame_look_parts_on() && scene.frame_look.x > 0.5 {
        let t = textureLoad(textures[u32(scene.frame_look.x) - 1u], vec2(11, 0), 0);
        if any(t.rgb > vec3(0.0)) {
            return fl_unpack(t);
        }
    }
    if rain_amount() > 0.0 {
        return atm_rain_mean(sun, moon, sky_k);
    }
    return atm_mean(sun, moon, sky_k);
}
// Look i's march from the parts (rows 4-6).
struct FlLook {
    base: vec3<f32>,
    multi: vec3<f32>,
    through: vec3<f32>,
}
fn fl_look(i: i32) -> FlLook {
    return FlLook(fl_unpack(frame_look_part(i, 4)), fl_unpack(frame_look_part(i, 5)), fl_unpack(frame_look_part(i, 6)));
}
// Look i's clear sky under the average `m`: `atm_rain` of its march with `atm_background(m)`.
fn fl_wet(i: i32, sun: vec3<f32>, m: vec3<f32>) -> vec3<f32> {
    let a = fl_look(i);
    return atm_rain(a.base + a.multi * atm_background(m), atm_mean_look(i, sun), a.through, m);
}
// This frame's average from the parts, as `atm_mean` and `atm_rain_mean` work it out (the same sums).
fn frame_look_mean_now(sun: vec3<f32>) -> vec3<f32> {
    var base = vec3(0.0);
    var multi = vec3(0.0);
    for (var i = 0; i < 9; i++) {
        if i == ATM_MEAN_SKIP { continue; }
        let a = fl_look(i);
        base += a.base;
        multi += a.multi;
    }
    let s = multi / 9.0;
    let once = base / 9.0;
    let k = atm_multi_k();
    let settled = once / max(vec3(1.0) - k * s, vec3(0.05));
    var m = select(once + s * ATM_FLOOR, settled, k * settled > ATM_FLOOR);
    if rain_amount() > 0.0 {
        for (var r = 0; r < 4; r++) {
            var sum = vec3(0.0);
            for (var i = 0; i < 9; i++) {
                if i == ATM_MEAN_SKIP { continue; }
                sum += fl_wet(i, sun, m);
            }
            m = sum / 9.0;
        }
    }
    return m;
}
// This frame's parts along look `i`, row `row` (`fs_frame_look_parts`).
fn frame_look_part(i: i32, row: i32) -> vec4<f32> {
    return textureLoad(textures[u32(scene.sky_map.y) - 1u], vec2(i, row), 0);
}
// What the look works out once a frame (`client::frame_look`), drawn before the world: the palette,
// a member a texel (`look.wgsl`'s `palette`).
@fragment
fn fs_frame_look(in: CloudOut) -> @location(0) vec4<f32> {
    // Drawn before the cloud shadow's map (`bc_map_on`).
    BC_MAP_OFF = true;
    // Rows 1-64: the physical sky's view (`atm_sky`), in the HDR world with it on.
    if in.clip.y > 1.0 {
        if scene.frame.x < 0.5 || fantasy_opt(OPT_SKY_PHYS) < 0.5 || in.clip.x > 128.0 || in.clip.y > 65.0 {
            return vec4(0.0);
        }
        let dir = atm_dir_of(in.clip.x, in.clip.y - 1.0);
        // `base:look_remix_sun` 6: the Remix mod's sky (`rms_sky`), its moon opposite its sun as the mod's.
        if remix_sky_on() {
            let s = normalize(scene.sun.xyz);
            return vec4(rms_sky(dir, s, -s, rms_mean(s, -s)) * rms_units(), 1.0);
        }
        let sun = normalize(scene.sun.xyz);
        let moon = moon_light_dir();
        let sky_k = moon_strength() * smoothstep(0.0, -0.1, scene.sun.y);
        return vec4(atm_sky_by(dir, sun, moon, sky_k, frame_look_mean(sun, moon, sky_k)), 1.0);
    }
    let p = palette_made();
    // The land's sun and the sky's light from the same air as the sky, Bliss's (`land_sun`,
    // `land_ambient`), where the HDR chain draws the physical sky.
    let from_sky = land_from_sky();
    let sun = normalize(scene.sun.xyz);
    let moon_k = moon_strength() * mix(1.0, 0.12, smoothstep(0.5, 1.0, blood_moon()));
    // (pack-warm2, 12-05) Texel 4 without the parts (the land's light from the sky, Bliss's cloudy
    // average) and debug view 13/14's swatches (texels 6-9) march the same nine looks: one block for
    // both, so the clouds' march (74 k expressions inlined) and the fog's (44 k) are each in the
    // shader once, not twice. Texel 4 the same as before, line for line; the swatches the same
    // values (`fog_march` is the parts with the air's sky light added).
    let x = u32(in.clip.x);
    let swatch = x >= 6u && x <= 9u;
    if from_sky && ((x == 4u && !frame_look_parts_on()) || (swatch && (look_debug() == 13u || look_debug() == 14u))) {
        let moon = moon_light_dir();
        let sky_k = moon_strength() * smoothstep(0.0, -0.1, scene.sun.y);
        let raining = rain_amount() > 0.0;
        var rain_mean = vec3(0.0);
        if raining {
            rain_mean = atm_rain_mean(sun, moon, sky_k);
        }
        var mean = atm_mean(sun, moon, sky_k);
        // In rain the average Bliss settles on (`atm_rain_mean`); the swatches march the clear air.
        if raining && !swatch {
            mean = rain_mean;
        }
        var wet: array<vec3<f32>, 9>;
        var clear = vec3(0.0);
        for (var i = 0; i < 9; i++) {
            if i == ATM_MEAN_SKIP { continue; }
            let dir = atm_mean_look(i, sun);
            let a = atm_march(dir, sun, moon, sky_k, atm_background(mean), atm_mean_n(), atm_mean_nl());
            wet[i] = atm_rain(a.light, dir, a.through, mean);
            clear += wet[i];
        }
        // Bliss averages its sky with the clouds in it (deferred.vsh's skyCloudsFromTex,
        // method only): an overcast sky's light is the decks' grey-white, not the clear
        // air's blue behind them. The soft clouds marched along the same nine looks (this
        // pass is drawn with their entry, `frame_look.z`), lit by this frame's sun and the
        // clear sky's light (the palette set here: this pass may not read its own target).
        // Without them the land under rain and snow, and the caves, took the clear sky's
        // blue (lkmxS1: dark blue snow at noon, blue cave stone, a blue rain vista).
        // With the soft clouds off the looks are clear (`frame_look.z` 0: no clouds' entry), but the
        // fog and the air still go over them, as Bliss's map runs GetVolumetricFog with its clouds
        // off too. Ours had skipped the whole map then, and the land's night light lacked the haze's
        // blue (cap3, 11-27: Bliss's Haze_amount 0 takes its land light from 1.86 5.41 28.9 to 2.53
        // 6.80 23.0 e-3; ours did not move).
        // No night share here (`palette_now`): Bliss's night sky colours as marched. (The swatches
        // never set it, as before.)
        if !swatch {
            PAL = Palette(p.zenith, p.horizon, p.glow, land_sun(sun, moon_k), land_ambient(clear / 9.0));
        }
        // And the fog over both, as in Bliss's map (deferred.fsh: GetVolumetricFog 1024 blocks
        // along each look, lit by the same sun and sky light as its clouds, its air by the
        // cloudy average, here this frame's clear one: this pass may not read its own
        // target): in rain its deep, sunlit fog is what turns the cloudy average, and so
        // the land's light, warm grey (Bliss's rain ground INDIRECT, 1 : 0.73 : 0.39).
        // The fog's air is lit by the cloudy average itself, x 5 (deferred.fsh's
        // GetVolumetricFog(..., averageSkyCol_Clouds * 5): last frame's, so over frames it
        // settles where the two agree; `land_ambient` is that x 5 in ours). Settled here in
        // four rounds from the clear average, the clouds marched once. Lit by the clear
        // one alone, a rain's map stayed a dark blue-grey where Bliss's settles warm
        // (lkmxE2d: the sun's share 0.016 under the deck, the map's air all the light).
        let lit_mean = select(clear / 9.0, rain_mean, raining);
        let ground = bc_ground_sky(sun, moon, sky_k, lit_mean);
        // The map's clouds and fog take its light source x 2 (deferred.fsh's suncol * 2.0);
        // the screen's take its stored copy / 80 (composite2: x 150 / 80 = x 1.875), which
        // `land_sun` is: so x 2 / 1.875 here. Swatch 9: the clouds' light with no sun.
        let map_sun = land_sun(sun, moon_k) * (2.0 / 1.875);
        let cl_sun = select(map_sun, vec3(0.0), x == 9u);
        var cl: array<vec4<f32>, 9>;
        for (var i = 0; i < 9; i++) {
            if i == ATM_MEAN_SKIP { continue; }
            cl[i] = vec4(0.0, 0.0, 0.0, 1.0);
            if swatch || scene.frame_look.z > 0.5 {
                cl[i] = bc_clouds(atm_mean_dir(i, sun), BC_SKY_FAR, vec2(0.5), cl_sun, ground);
            }
            // Debug view 14: view 13's swatches with no clouds in this average (Bliss's capture 5
            // has its cloud cover at 0), to set the clear sky's fill against Bliss's.
            if !swatch && look_debug() == 14u {
                cl[i] = vec4(0.0, 0.0, 0.0, 1.0);
            }
        }
        // Lit as the screen's fog is, by the sky light at the eye (`eye_sky_k`): Bliss's map runs
        // the same GetVolumetricFog (deferred.fsh:292), whose fog and air take their sky light x
        // eyeBrightness^3 x 0.99 + 0.01 (overworld_fog.glsl:174, 240, 266). At 1 here, a cave mouth's
        // land light kept the open air's blue haze (icap, 11-27: icecave r:g:b 0.47 : 0.59 : 1, Bliss's
        // 0.74 : 0.93 : 1; at cherry_noon both 0.40-0.43 : 0.54-0.59 : 1). The swatches at 1.
        let eye_k = select(eye_sky_k(), 1.0, swatch);
        let air = land_ambient(lit_mean);
        // Each look's fog marched once: the rounds differ only in the air's sky light,
        // which its light takes linearly (`fog_march_parts`), so the sum splits into what
        // does not change (`fixed`) and what each round's light is multiplied by (`per`).
        var fixed = vec3(0.0);
        var per = vec3(0.0);
        var cl_rgb = vec3(0.0);
        var fog_rgb = vec3(0.0);
        var alphas = vec3(0.0);
        for (var i = 0; i < 9; i++) {
            if i == ATM_MEAN_SKIP { continue; }
            let dir = atm_mean_dir(i, sun);
            let fog = fog_march_parts(dir, 1024.0, 0.5, map_sun, ground, eye_k, false);
            // The sky and clouds dimmed by the air, then the fog over them (deferred.fsh: sky *=
            // atmosphereAlpha before the fog; method only).
            fixed += (wet[i] * cl[i].a + cl[i].rgb) * fog.air_grey * fog.through + fog.light;
            per += fog.air_k;
            if swatch {
                var sh = 0.0;
                for (var k = 0; k < 4; k++) {
                    sh += bc_shadow_of(dir * (64.0 * pow(2.0, f32(k))), true) / 4.0;
                }
                cl_rgb += cl[i].rgb / 9.0;
                fog_rgb += (fog.light + fog.air_k * air) / 9.0;
                alphas += vec3(cl[i].a, fog.through * fog.air_grey, sh) / 9.0;
            }
        }
        // For debug view 13 only, laid out as Bliss's capture 2 swatches: along the nine looks of the
        // cloudy average, 6 the clouds' light alone and 7 the fog's alone, in Bliss's raw units (x 12.3,
        // as `land_ambient` takes the mean); 8 the clouds' and the fog's mean transmittance and, where
        // Bliss has its atmosphereAlpha, our mean cloud shadow on the fog's steps.
        // 9 (11-26): the clouds' light with no sun, their sky light alone (Bliss's capture 4 has the same:
        // the sun's share is 6 less this).
        if swatch {
            return vec4(select(select(alphas, fog_rgb * 12.3, x == 7u), cl_rgb * 12.3, x == 6u || x == 9u), 1.0);
        }
        var amb = land_ambient(clear / 9.0);
        for (var k = 0; k < 4; k++) {
            amb = land_ambient((fixed + per * amb) / 9.0);
        }
        return vec4(amb, 1.0);
    }
    // chiacraft (shadow-speed, 12-05): this frame's average from the parts and each look's clear sky
    // under it, worked out once ahead of the switch for texels 4, 5, 10 and 11. They share one warp,
    // which ran each case's path in turn: the average four times over (in rain 4 rounds x 9 looks
    // each; the row 0.37 ms clear, 0.92 in rain on the 3060 at Medium, pw1b). The same sums.
    let parts_now = from_sky && frame_look_parts_on() && (x == 4u || x == 5u || x == 10u || x == 11u);
    var mean_now = vec3(0.0);
    var wet_now: array<vec3<f32>, 9>;
    var clear_now = vec3(0.0);
    if parts_now {
        mean_now = frame_look_mean_now(sun);
        for (var i = 0; i < 9; i++) {
            if i == ATM_MEAN_SKIP { continue; }
            wet_now[i] = fl_wet(i, sun, mean_now);
            clear_now += wet_now[i];
        }
    }
    switch x {
        case 0u: { return vec4(p.zenith, 1.0); }
        case 1u: { return vec4(p.horizon, 1.0); }
        case 2u: { return vec4(p.glow, 1.0); }
        case 3u: { return vec4(select(p.sun, land_sun(sun, moon_k), from_sky), 1.0); }
        case 4u: {
            // The nine looks from the parts, worked out a thread each (`fs_frame_look_parts`).
            if parts_now {
                var fixed = vec3(0.0);
                var per = vec3(0.0);
                for (var i = 0; i < 9; i++) {
                    if i == ATM_MEAN_SKIP { continue; }
                    let wet = wet_now[i];
                    let cl = frame_look_part(i, 1);
                    let fog = frame_look_part(i, 2);
                    fixed += (wet * cl.a + cl.rgb) * fog.a + fog.rgb;
                    per += frame_look_part(i, 3).rgb;
                }
                var amb = land_ambient(clear_now / 9.0);
                for (var k = 0; k < 4; k++) {
                    amb = land_ambient((fixed + per * amb) / 9.0);
                }
                return vec4(amb, 1.0);
            }
            return vec4(p.ambient, 1.0);
        }
        // The clouds' and the fog's sky light: the sky straight down (Bliss's skyGroundCol / 30, `bc_ground_sky`; `bc_sky_read`).
        case 5u, 10u, 11u: {
            if from_sky {
                let moon = moon_light_dir();
                let sky_k = moon_strength() * smoothstep(0.0, -0.1, scene.sun.y);
                // Texel 11: the sky's average for next frame (`frame_look_mean`).
                if u32(in.clip.x) == 11u {
                    if parts_now {
                        return fl_pack(mean_now);
                    }
                    return vec4(0.0);
                }
                // In rain the average Bliss settles on (`atm_rain_mean`) lights it.
                if rain_amount() > 0.0 && u32(in.clip.x) == 5u {
                    if parts_now {
                        return vec4(bc_ground_sky(sun, moon, sky_k, mean_now), 1.0);
                    }
                    return vec4(bc_ground_sky(sun, moon, sky_k, atm_rain_mean(sun, moon, sky_k)), 1.0);
                }
                // The clear average from the parts (`fs_frame_look_parts`); texel 10 keeps it for
                // next frame's parts.
                if parts_now {
                    if u32(in.clip.x) == 10u {
                        return fl_pack(clear_now / 9.0);
                    }
                    return vec4(bc_ground_sky(sun, moon, sky_k, clear_now / 9.0), 1.0);
                }
                if u32(in.clip.x) == 10u {
                    return vec4(0.0);
                }
                let mean = atm_mean(sun, moon, sky_k);
                var clear = vec3(0.0);
                for (var i = 0; i < 9; i++) {
                    if i == ATM_MEAN_SKIP { continue; }
                    let dir = atm_mean_look(i, sun);
                    let a = atm_march(dir, sun, moon, sky_k, atm_background(mean), atm_mean_n(), atm_mean_nl());
                    clear += atm_rain(a.light, dir, a.through, mean);
                }
                // In rain the average Bliss settles on (`atm_rain_mean`) lights it.
                if rain_amount() > 0.0 {
                    return vec4(bc_ground_sky(sun, moon, sky_k, atm_rain_mean(sun, moon, sky_k)), 1.0);
                }
                return vec4(bc_ground_sky(sun, moon, sky_k, clear / 9.0), 1.0);
            }
            return vec4(p.ambient, 1.0);
        }
        // For debug view 13 only, laid out as Bliss's capture 2 swatches: along the nine looks of the
        // cloudy average, 6 the clouds' light alone and 7 the fog's alone, in Bliss's raw units (x 12.3,
        // as `land_ambient` takes the mean); 8 the clouds' and the fog's mean transmittance and, where
        // Bliss has its atmosphereAlpha, our mean cloud shadow on the fog's steps.
        // 9 (11-26): the clouds' light with no sun, their sky light alone (Bliss's capture 4 has the same:
        // the sun's share is 6 less this).
        case 6u, 7u, 8u, 9u: { return vec4(0.0); }
        default: { return vec4(0.0); }
    }
}


// The soft clouds' cover around the eye (`client::cloud_cover`, cloud-cost 12-05): each cumulus layer's 2D
// cover in two spans (`bc_cover_fill`), once a frame before every pass that traces them (`bc_cover_read`).
// Drawn with the clouds' own sky entry. Nothing to fill without Bliss's clouds.
@fragment
fn fs_cloud_cover(in: CloudOut) -> @location(0) vec4<f32> {
    look_init();
    if !land_from_sky() || !bc_on() || !bc_cover_map_on() {
        return vec4(0.0);
    }
    return bc_cover_fill(in.clip.xy / BC_COVER_SIZE);
}

// Render after cover and before any view rays. The fill only uses
// analytic density, so it never reads its own target.
@fragment
fn fs_cloud_light_volume(in: CloudOut) -> @location(0) vec4<f32> {
    look_init();
    if !land_from_sky() || !bc_on() || !bc_cover_map_on() {
        return vec4(0.0);
    }
    return bc_light_fill(in.clip.xy);
}

// The soft clouds' shadow map (`client::cloud_shadow`, with the HDR world), drawn with the clouds'
// own entry: for each place on the plane through the layer's middle (`CLOUD_SHADOW_SPAN` blocks
// across about the camera), how much of the sun gets through the layer along the light, six steps
// through it; g that plane's height over the camera, for the surfaces' lookup.
@fragment
fn fs_cloud_shadow(in: CloudOut) -> @location(0) vec4<f32> {
    let s = sky[in.index];
    let storm = s.axes[0].z;
    let thick = mix(SOFT_THICK, SOFT_STORM_THICK, storm);
    let low = soft_low(s);
    let mid = low + thick * 0.5;
    let l = light_dir();
    // Where the land is lit from the physical sky nothing reads this map (`cloud_shadow` works
    // Bliss's out per pixel, `bc_shadow`): open, without marching the old clouds (gap table
    // extras, 11-26).
    // Where the land is lit from the physical sky: the cloud shadow's planes (`bc_shadow_of`).
    if land_from_sky() {
        BC_MAP_OFF = true;
        if !bc_on() {
            return vec4(0.0);
        }
        return bc_shadow_fill(in.clip.xy / scene.cloud_shadow.y);
    }
    if !open_sky() || l.y < 0.03 {
        return vec4(1.0, mid, 0.0, 1.0);
    }
    let q = (in.clip.xy / scene.cloud_shadow.y - 0.5) * CLOUD_SHADOW_SPAN;
    let cover = soft_cover(s, soft_at(s, vec3(q.x, mid, q.y)));
    var od = 0.0;
    for (var k = 0; k < 6; k++) {
        let h = low + thick * (f32(k) + 0.5) / 6.0;
        let p = vec3(q.x, h, q.y) + vec3(l.x, 0.0, l.z) * (h - mid) / l.y;
        od += soft_density(s, soft_at(s, p), (h - low) / thick, cover, false) * 0.55 * (thick / 6.0) / l.y;
    }
    // Light scattered on through the cloud keeps a cloud's shadow from going black (thin ones pass
    // much, thick ones a fifth or so): Beer's law and a slower tail.
    // (0.12, not 0.22: a thick cloud's shade too pale beside Bliss's, PC shcs_on, 11-06.)
    // (S2: the shadow's optical depth 2.5 times the light march's: the floor and the fill alone took
    // the shaded land only from 0.71 to 0.68 of its lit brightness, most of it under thin cloud,
    // PC shs1 against shcs_off.)
    let shade_od = od * 2.5;
    let through = max(exp(-shade_od), 0.12 * exp(-shade_od * 0.08));
    return vec4(through, mid, 0.0, 1.0);
}
