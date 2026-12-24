// Shared by every effect: one patch of the window, and its numbers.
// Lengths are physical pixels; colors are written premultiplied.

struct Patch {
    place: vec4<f32>,   // the patch itself: x, y, width, height
    body: vec4<f32>,    // the plane, face or line it belongs to
    first: vec4<f32>,   // a color, and one number
    second: vec4<f32>,  // a color, and one number
    third: vec4<f32>,   // a color, and one number
    points: vec4<f32>,  // positions that move
    more: vec4<f32>,    // corner radius, size of a pixel, and two numbers
}

@group(0) @binding(0) var<uniform> it: Patch;

// One triangle that covers the whole patch.
@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

fn hash(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

// Under one step of an 8 bit channel, so that a faint gradient has no bands.
fn dither(at: vec2<f32>) -> f32 {
    return (hash(at) + hash(at + 17.3) - 1.0) / 255.0;
}

// Distance to the edge of a rounded box, negative inside.
fn edge_of(at: vec2<f32>, plane: vec4<f32>, radius: f32) -> f32 {
    let extent = plane.zw * 0.5;
    let q = abs(at - plane.xy - extent) - extent + radius;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}
