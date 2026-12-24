// The face of a person, the same picture as the SVG of `widget::avatar`,
// whose two lights drift a little.
// body = the face; first, second, third = the light, the body, the shade;
// points = where the light and the shade are, as parts of the face;
// more.z = 1 to cut out and draw the mark of someone online, whose color is in
// the fourth numbers of the three colors.

fn disc(at: vec2<f32>, center: vec2<f32>, radius: f32) -> f32 {
    return clamp(0.5 + radius - distance(at, center), 0.0, 1.0);
}

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = position.xy;
    let size = it.body.z;
    let p = (at - it.body.xy) / size;
    let pixel = it.more.y;

    var color = it.second.rgb;
    color = mix(color, it.third.rgb, clamp(1.0 - distance(p, it.points.zw) / 0.86, 0.0, 1.0));
    color = mix(color, it.first.rgb, clamp(1.0 - distance(p, it.points.xy) / 0.7, 0.0, 1.0));
    color += dither(at) * 0.5;

    // The 1 px ring, brighter at the top.
    let middle = it.body.xy + size * 0.5;
    let reach = size * 0.5;
    let ring = disc(at, middle, reach) - disc(at, middle, reach - pixel);
    let shine = select(
        mix(0.14, 0.10, clamp((p.y - 0.3) / 0.7, 0.0, 1.0)),
        mix(0.32, 0.14, clamp(p.y / 0.3, 0.0, 1.0)),
        p.y < 0.3,
    );
    color = mix(color, vec3<f32>(1.0), ring * shine);

    let corner = it.body.xy + size * 0.875;
    let online = it.more.z;
    let shape = disc(at, middle, reach) * (1.0 - online * disc(at, corner, size * 0.2));
    let mark = online * disc(at, corner, size * 0.125);
    let tone = vec3<f32>(it.first.w, it.second.w, it.third.w);
    return vec4<f32>(color * shape + tone * mark, shape + mark);
}
