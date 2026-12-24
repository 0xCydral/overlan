// A soft pulse on the line in use, longer behind than ahead.
// body = the line; points = where the pulse is, which way it goes and how
// long it is; first = its edge and its strength; second = its middle.

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = position.xy;
    let pixel = it.more.y;
    let along = at.x - it.body.x - it.points.x;
    let behind = along * it.points.y < 0.0;
    let reach = select(it.points.z * 0.3, it.points.z, behind);
    let near = exp(-along * along / (reach * reach));
    let y = (at.y - it.body.y - it.body.w * 0.5) / pixel;
    let core = exp(-y * y * 1.1);
    let halo = exp(-y * y * 0.09) * 0.14;
    let ends = 14.0 * pixel;
    let line = smoothstep(0.0, ends, at.x - it.body.x)
        * smoothstep(0.0, ends, it.body.x + it.body.z - at.x);
    let light = clamp((core + halo) * near * line * it.first.w, 0.0, 1.0);
    return vec4<f32>(mix(it.first.rgb, it.second.rgb, core * near) * light, light);
}
