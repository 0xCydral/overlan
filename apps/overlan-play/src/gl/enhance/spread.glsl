// Evens out the steps between flat cells. Run with growing distances, so it
// reaches far beyond a 16x16 block; a cell only listens to cells whose level
// is within what a coarse quantizer gets wrong, so real edges stay.
layout(local_size_x = 8, local_size_y = 8) in;
layout(binding = 0) uniform sampler2D u_cells;
layout(binding = 0) writeonly uniform image2D o_image;
uniform int u_step;

void main() {
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    ivec2 last = textureSize(u_cells, 0) - 1;
    vec4 here = texelFetch(u_cells, min(at, last), 0);
    // The nearest steps are gone by the time it looks further: a smaller limit
    // then keeps soft shading from gathering into plateaus.
    vec3 scale = level_scale(here.x) * (1.0 + 0.5 * float(u_step - 1));
    const float KERNEL[3] = float[3](0.375, 0.25, 0.0625);
    vec4 sum = vec4(0.0);
    for (int y = -2; y <= 2; y++) {
        for (int x = -2; x <= 2; x++) {
            vec4 other = texelFetch(u_cells, clamp(at + ivec2(x, y) * u_step, ivec2(0), last), 0);
            vec3 d = (other.xyz - here.xyz) * scale;
            float w = max(1.0 - dot(d, d), 0.0);
            w *= w * KERNEL[abs(x)] * KERNEL[abs(y)] * (other.a + 1e-4);
            sum += vec4(other.xyz, 1.0) * w;
        }
    }
    imageStore(o_image, at, vec4(sum.w > 0.0 ? sum.xyz / sum.w : here.xyz, here.a));
}
