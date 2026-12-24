// The picture in cells of 4x4 pixels (the coding grid's smallest block): the
// cell's mean, and in alpha how flat it is, from 1 to 0. Cells with an edge
// or texture inside say nothing about the level of a flat area.
layout(local_size_x = 8, local_size_y = 8) in;
layout(binding = 0) uniform sampler2D u_fine;
layout(binding = 0) writeonly uniform image2D o_image;

void main() {
    ivec2 base = ivec2(gl_GlobalInvocationID.xy) * 4;
    ivec2 last = textureSize(u_fine, 0) - 1;
    vec3 sum = vec3(0.0);
    float square = 0.0;
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 4; x++) {
            vec3 c = texelFetch(u_fine, min(base + ivec2(x, y), last), 0).rgb;
            sum += c;
            square += c.x * c.x;
        }
    }
    vec3 mean = sum / 16.0;
    float spread = sqrt(max(square / 16.0 - mean.x * mean.x, 0.0));
    float flatness = 1.0 - smoothstep(FLAT_FULL, FLAT_NONE, spread);
    imageStore(o_image, ivec2(gl_GlobalInvocationID.xy), vec4(mean, flatness));
}
