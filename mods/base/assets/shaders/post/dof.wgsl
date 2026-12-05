// Depth of field (chiacraft's shader pack turns it on, `mods/base/src/shaderpack.rs`; the setting
// `base:fx_dof`): Bliss's method (its composite11 with DOF_QUALITY 3, method only; Ronald's profile:
// focal 1.9, f-stop 2.8, autofocus), written anew. The focus is what the middle of the view shows;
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
    let focus = max(dof_distance(p, vec2(0.5)), f * 2.0);
    let z = dof_distance(p, p.uv);
    let k = dof_strength();
    let coc = min(abs(aperture * f * (z - focus)) / (z * (focus - f)) * k, 15.0 * k / p.size.x);
    if coc * p.size.x < 0.5 {
        return p.color;
    }
    // Low (strength under 0.75): fewer taps.
    let n = select(64, 24, p.strength < 0.75);
    let round = vec2(1.0, p.size.x / p.size.y);
    var sum = vec3(0.0);
    for (var i = 0; i < n; i++) {
        let r = sqrt((f32(i) + 0.5) / f32(n));
        let a = f32(i) * 2.39996323;
        let at = clamp(p.uv + vec2(cos(a), sin(a)) * r * coc * round, vec2(0.0), vec2(1.0));
        sum += textureSampleLevel(textures[render_target(p.scene)], linear_clamp, at, 0.0).rgb;
    }
    let here = textureSampleLevel(textures[render_target(p.scene)], linear_clamp, p.uv, 0.0).rgb;
    let added = p.color.rgb - here;
    return vec4(max(sum / f32(n) + added, vec3(0.0)), p.color.a);
}
