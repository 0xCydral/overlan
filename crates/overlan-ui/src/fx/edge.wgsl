// Light on the 1 px edge of a plane, around the pointer.
// body = the plane; points = the pointer and the reach of the light;
// first = the color and its strength.

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = position.xy;
    let pixel = it.more.y;
    let ring = clamp(1.0 - abs(edge_of(at, it.body, it.more.x) + 0.5 * pixel) / pixel, 0.0, 1.0);
    let near = smoothstep(1.0, 0.0, distance(at, it.points.xy) / it.points.z);
    let light = ring * near * near * it.first.w;
    return vec4<f32>(it.first.rgb * light, light);
}
