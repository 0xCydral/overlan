// Puts the evened level under each pixel. What the pixel has beyond that
// level is detail when it is more than a quantizer's error, and goes
// otherwise. Pixels near no flat cell of their own level are left alone.
layout(local_size_x = 8, local_size_y = 8) in;
layout(binding = 0) uniform sampler2D u_fine;
layout(binding = 1) uniform sampler2D u_cells;
layout(binding = 0) writeonly uniform image2D o_image;

void main() {
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    vec3 here = texelFetch(u_fine, min(at, textureSize(u_fine, 0) - 1), 0).rgb;
    ivec2 last = textureSize(u_cells, 0) - 1;
    vec3 scale = level_scale(here.x);
    // A quadratic B-spline over 3x3 cells: smooth from cell to cell.
    vec2 p = (vec2(at) + 0.5) / 4.0 - 0.5;
    ivec2 middle = ivec2(floor(p + 0.5));
    vec2 f = p - vec2(middle);
    vec2 wx[3] = vec2[3](0.5 * (0.5 - f) * (0.5 - f), 0.75 - f * f, 0.5 * (0.5 + f) * (0.5 + f));
    vec4 sum = vec4(0.0);
    for (int y = 0; y < 3; y++) {
        for (int x = 0; x < 3; x++) {
            vec4 cell = texelFetch(u_cells, clamp(middle + ivec2(x, y) - 1, ivec2(0), last), 0);
            vec3 d = (cell.xyz - here) * scale;
            float w = max(1.0 - dot(d, d), 0.0);
            w *= w * wx[x].x * wx[y].y * cell.a;
            sum += vec4(cell.xyz, 1.0) * w;
        }
    }
    vec3 result = here;
    if (sum.w > 0.0) {
        vec3 level = sum.xyz / sum.w;
        vec3 beyond = here - level;
        vec3 size = abs(beyond) * scale;
        vec3 kept = level + beyond * smoothstep(vec3(0.35), vec3(0.9), size);
        result = mix(here, kept, smoothstep(0.02, 0.25, sum.w));
    }
    imageStore(o_image, at, vec4(result, 1.0));
}
