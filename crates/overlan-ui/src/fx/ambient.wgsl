// Ambient light: two wide falloffs from above the sheet, in one color.
// first = the color and its strength.

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = position.xy;
    let p = (at - it.place.xy) / it.place.zw;
    let wide = it.place.z / it.place.w;
    let near = vec2<f32>((p.x - 0.60) * wide * 0.42, p.y + 0.12);
    let far = vec2<f32>((p.x - 0.16) * wide * 0.55, p.y + 0.20);
    let fade = smoothstep(1.0, 0.2, p.y);
    let fall = (exp(-dot(near, near) * 3.2) + 0.5 * exp(-dot(far, far) * 4.5)) * fade * fade;
    let inside = clamp(0.5 - edge_of(at, it.body, it.more.x), 0.0, 1.0);
    let light = max(0.0, fall * it.first.w + dither(at)) * inside;
    return vec4<f32>(it.first.rgb * light, light);
}
