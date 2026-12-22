// The user's voice as light: a few ribbons flowing through each other, drawn per pixel on every
// frame. params[0]: the voice now, its quick, middle and slow echo, and how far it has pushed
// the ribbons along. params[1..5]: the ribbons' colours (linear), front one first.

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let size = u_rune.size;
    let p = (in.uv - vec2<f32>(0.5)) * size;
    let voice = u_rune.params[0];
    let u = 2.0 * p.x / size.x;
    // Pinned at both ends, fullest in the middle.
    let taper = pow(max(1.0 - u * u, 0.0), 1.7);
    let ends = smoothstep(1.0, 0.8, abs(u));
    // A narrow line gets fewer waves, not squeezed ones.
    let long = clamp(size.x * 0.5, 34.0, 74.0);
    let tall = size.y * 0.5 - 2.5;

    var light = vec3<f32>(0.0);
    var sum = 0.0;
    var clear = 1.0;
    for (var i = 0; i < 4; i++) {
        let n = f32(i);
        // Each ribbon has its own length, pace and way of following the voice, so they part and
        // meet and never repeat.
        let echo = array<f32, 4>(voice.x, voice.y, voice.z, voice.y * 0.7)[i];
        let amp = tall * taper * (0.07 + 0.93 * echo) * array<f32, 4>(1.0, 0.82, 0.74, 0.9)[i];
        let k = 6.2831853 / (long * array<f32, 4>(1.0, 1.36, 0.78, 1.9)[i]);
        let way = array<f32, 4>(1.0, -0.8, 1.25, -0.55)[i];
        let at = k * p.x - way * (u_rune.time * 2.6 + voice.w) + n * 1.9;
        // A slow swell across it, so no two crests are alike.
        let swell = 0.78 + 0.22 * sin(0.045 * p.x + u_rune.time * (0.9 + 0.3 * n) + n * 2.4);
        let y = amp * swell * sin(at);
        let slope = amp * swell * k * cos(at);
        // The distance to the curve itself, so steep parts are no thinner.
        let d = abs(p.y - y) / sqrt(1.0 + slope * slope);

        let front = 1.0 - 0.2 * n;
        let half_width = mix(0.75, 0.5, n / 3.0);
        let px = 0.75 / max(u_rune.scale, 1.0);
        let line = 1.0 - smoothstep(half_width - px, half_width + px, d);
        let glow = 0.34 * exp(-d * d / 7.0) * (0.35 + 0.65 * echo);
        // Lit from its crest down to the middle.
        let inside = smoothstep(-0.8, 0.8, p.y * sign(y)) * smoothstep(0.8, -0.8, abs(p.y) - abs(y));
        let body = 0.2 * inside * abs(p.y) / max(tall, 1.0);
        let a = clamp(max(line, glow) + body, 0.0, 1.0) * front * ends;

        light += rune_linear_to_srgb(u_rune.params[1 + i].rgb) * a;
        sum += a;
        clear *= 1.0 - a;
    }
    // Where they cross it gets brighter.
    let colour = light / max(sum, 0.0001);
    let cross = clamp(sum - 1.0, 0.0, 1.0) * 0.45;
    return rune_from_srgb(vec4<f32>(mix(colour, vec3<f32>(1.0), cross), 1.0 - clear));
}
