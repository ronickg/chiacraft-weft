// Motion blur (Shader settings' lens rows, `base:fx_motion_blur`, 12-05; off by default): the
// camera's own (turning, walking, flying), not each creature's. Each pixel's surface is put through
// last frame's camera (`scene.taa_prev`, without the jitter, so only with temporal anti-aliasing on:
// `scene.taa.z`), and the picture is gathered along the way it moved, half the frame's travel (a
// 180 degree shutter, on) or a quarter (low), at most 32 pixels of a 1080p screen. Bliss's method
// (method only), written anew. Read from the world's own picture (`p.scene`), with what the effects
// before this one added to this pixel kept on top, as the depth of field does.
fn apply(p: PostPixel) -> vec4<f32> {
    // `--motion-debug` (strength 3): red the way this pixel moved over 32 px, green whether last
    // frame's camera is held (`scene.taa.z`), blue where its point falls behind that camera.
    if p.strength > 2.5 {
        let a = post_position(p, p.uv);
        let b = scene.taa_prev * vec4(a, 1.0);
        let w = vec2(b.x / b.w * 0.5 + 0.5, 0.5 - b.y / b.w * 0.5);
        return vec4(min(length((p.uv - w) * p.size) / 32.0, 1.0), scene.taa.z, select(0.0, 1.0, b.w <= 0.0), 1.0);
    }
    if scene.rt.x > 2.5 || scene.taa.z < 0.5 {
        return p.color;
    }
    let at = post_position(p, p.uv);
    let then = scene.taa_prev * vec4(at, 1.0);
    if then.w <= 0.0 {
        return p.color;
    }
    let was = vec2(then.x / then.w * 0.5 + 0.5, 0.5 - then.y / then.w * 0.5);
    var way = (p.uv - was) * 0.5 * min(p.strength, 1.0);
    // The first-person hand moves with the camera: nothing within arm's reach blurs.
    way *= smoothstep(1.5, 3.0, length(at));
    let longest = 32.0 / 1080.0 * p.size.y / p.size.x;
    let px = length(way * p.size);
    if px < 0.5 {
        return p.color;
    }
    way *= min(1.0, longest * p.size.x / px);
    let n = select(16, 8, p.strength < 0.75);
    // Centred on the pixel, a jittered start so the steps do not band.
    let j = fract(52.9829189 * fract(dot(p.uv * p.size, vec2(0.06711056, 0.00583715))) + scene.frame.w * 0.618034);
    var sum = vec3(0.0);
    for (var i = 0; i < n; i++) {
        let t = (f32(i) + j) / f32(n) - 0.5;
        sum += textureSampleLevel(textures[p.scene], linear_clamp, clamp(p.uv + way * t, vec2(0.0), vec2(1.0)), 0.0).rgb;
    }
    let here = textureSampleLevel(textures[p.scene], linear_clamp, p.uv, 0.0).rgb;
    let added = p.color.rgb - here;
    return vec4(max(sum / f32(n) + added, vec3(0.0)), p.color.a);
}
