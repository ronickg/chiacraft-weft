// Depth of field (chiacraft's shader pack turns it on, `mods/base/src/shaderpack.rs`; the setting
// `base:fx_dof`): Bliss's method (its composite11 with DOF_QUALITY 3, method only; Ronald's profile:
// focal 1.9, f-stop 2.8, autofocus), written anew. Focus defaults to the centre of the view.
// each pixel is spread over a disc as wide as its circle of confusion,
//   |aperture x f x (z - focus)| / (z x (focus - f)),  f = focal / 100, aperture = focal / f-stop,
// at most 15 pixels of the screen's width, round on the screen. Vistas stay nearly sharp; a close
// focus blurs what lies behind it (gap table #9, 11-26).
// Gathered from the world's own picture (`p.scene`) over a golden-angle disc of taps (ours, in place
// of Bliss's bokeh pattern and its mip reads), with what the effects before this one added to this
// pixel kept on top: Bliss blurs its whole picture before the bloom.

const DOF_FOCAL: f32 = 1.9;
const DOF_FSTOP: f32 = 2.8;

// The player's strength (`base:dof_strength`, pack slot 172 = options[43].x; 12-05): the circle of
// confusion and its cap as a multiple, 1 as made (and before the options are there).
fn dof_strength() -> f32 {
    let s = scene.options[43][0];
    return select(clamp(s, 0.25, 2.0), 1.0, s == 0.0);
}

// How far the world at `uv` is (blocks); the sky very far.
fn dof_distance(p: PostPixel, uv: vec2<f32>) -> f32 {
    if post_depth(p, uv) <= 0.0 {
        return 100000.0;
    }
    return max(length(post_position(p, uv)), 0.05);
}

fn apply(p: PostPixel) -> vec4<f32> {
    // None of the pack's look path traced plain (`scene.rt.x` 3, `core:pt_plain`): the picture as
    // the engine draws it with no pack.
    if scene.rt.x > 2.5 {
        return p.color;
    }
    let f = DOF_FOCAL / 100.0;
    let aperture = DOF_FOCAL / DOF_FSTOP;
    // Slot 173 locks focus in blocks. Zero keeps autofocus. In these
    // modes a flat wall parallel to the lens is in focus all the way
    // to its edges. Inverse clip w gives axial distance in this camera.
    let bokeh = scene.options[39][3] > 0.5;
    let lock = scene.options[43][1];
    var focus = lock;
    if lock <= 0.0 {
        focus = max(dof_distance(p, vec2(0.5)), f * 2.0);
    }
    var depth = 0.0;
    var z = 0.0;
    if lock > 0.0 || bokeh {
        depth = post_depth(p, p.uv);
        z = max(0.05, 1.0 / max(1e-5, scene.inv_view_proj[2].w * depth + scene.inv_view_proj[3].w));
    } else {
        z = dof_distance(p, p.uv);
    }
    let k = dof_strength();
    let coc = min(abs(aperture * f * (z - focus)) / (z * (focus - f)) * k, 15.0 * k / p.size.x);
    if coc * p.size.x < 0.5 {
        return p.color;
    }
    // Low (strength under 0.75): fewer taps.
    let n = select(64, 24, p.strength < 0.75);
    // Slightly oval highlights with the same aperture area.
    let aperture_shape = vec2(1.0, p.size.x / p.size.y) * select(vec2(1.0), vec2(0.8, 1.25), bokeh);
    var sum = vec3(0.0);
    var total = 0.0;
    for (var i = 0; i < n; i++) {
        let r = sqrt((f32(i) + 0.5) / f32(n));
        let a = f32(i) * 2.39996323;
        let at = clamp(p.uv + vec2(cos(a), sin(a)) * r * coc * aperture_shape, vec2(0.0), vec2(1.0));
        let tap = textureSampleLevel(textures[render_target(p.scene)], linear_clamp, at, 0.0).rgb;
        var weight = 1.0;
        if bokeh {
            // Reverse depth. Reject nearer silhouettes in a blurred
            // background and distant highlights across a foreground edge.
            let other = post_depth(p, at);
            let separation = abs(other - depth) / max(max(other, depth), 1e-6);
            let same = 1.0 - smoothstep(0.08, 0.35, separation);
            let lum = max(0.0, dot(tap, vec3(0.2126, 0.7152, 0.0722)));
            weight = same * (1.0 + 1.5 * lum / (1.0 + lum));
        }
        sum += tap * weight;
        total += weight;
    }
    let here = textureSampleLevel(textures[render_target(p.scene)], linear_clamp, p.uv, 0.0).rgb;
    let added = p.color.rgb - here;
    // Narrow foreground features can reject the entire disc.
    let blurred = mix(here, sum / max(total, 0.001), min(total, 1.0));
    return vec4(max(blurred + added, vec3(0.0)), p.color.a);
}
