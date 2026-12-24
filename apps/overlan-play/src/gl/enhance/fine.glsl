// First pass: the picture as luma and colour difference (BT.601, full range),
// without the ringing and ragged edges a low bitrate leaves.
//
// Luma is averaged along the direction of the edge it is on, never across,
// so edges come out clean and as sharp as they were; where there is no clear
// direction (corners, small text, texture) it stays. Colour, which arrives at
// half the size, is averaged over the pixels around with a similar luma, so
// it ends where luma's edge is.
layout(local_size_x = 16, local_size_y = 16) in;
layout(binding = 0) uniform sampler2D u_picture;
layout(binding = 0) writeonly uniform image2D o_image;
uniform ivec2 u_src; // the picture is the top-left part of its texture

const int R = 3;
const int N = 16 + 2 * R;
shared H3 near[N][N];

H luma(ivec2 p) {
    return near[p.y][p.x].x;
}

// Luma between pixels.
H luma_at(vec2 p) {
    ivec2 b = ivec2(floor(p));
    H2 f = H2(p - vec2(b));
    return mix(mix(luma(b), luma(b + ivec2(1, 0)), f.x),
        mix(luma(b + ivec2(0, 1)), luma(b + ivec2(1, 1)), f.x), f.y);
}

// `here` averaged along the direction of the edge it is on.
H along_edge(ivec2 at, H here, H contrast) {
    // The structure of the 3x3 around: how much luma changes, and which way.
    vec3 tensor = vec3(0.0);
    for (int y = -1; y <= 1; y++) {
        for (int x = -1; x <= 1; x++) {
            ivec2 p = at + ivec2(x, y);
            vec2 g = vec2(luma(p + ivec2(1, 0)) - luma(p - ivec2(1, 0)),
                luma(p + ivec2(0, 1)) - luma(p - ivec2(0, 1)));
            float w = float((2 - abs(x)) * (2 - abs(y)));
            tensor += vec3(g.x * g.x, g.y * g.y, g.x * g.y) * w;
        }
    }
    vec2 turn = vec2(0.5 * (tensor.x - tensor.y), tensor.z);
    float apart = length(turn);
    float clear = apart / (0.5 * (tensor.x + tensor.y) + 1e-6);
    // The direction across the edge is half the angle of `turn`.
    vec2 across = turn.x >= 0.0 ? vec2(turn.x + apart, turn.y) : vec2(turn.y, apart - turn.x);
    float size = length(across);
    if (size < 1e-7 || clear <= FINE_CLEAR.x) {
        return here;
    }
    vec2 along = vec2(-across.y, across.x) / size;
    H narrow = H(1.0) / (H(FINE_BASE) + H(FINE_CONTRAST) * contrast);
    H2 sum = H2(here, 1.0);
    for (int k = 1; k <= 2; k++) {
        H2 both = H2(luma_at(vec2(at) + along * float(k)), luma_at(vec2(at) - along * float(k)));
        H2 d = (both - H2(here)) * narrow;
        H2 same = max(H2(1.0) - d * d, H2(0.0)) * (k == 1 ? H(0.8) : H(0.45));
        sum += H2(dot(both, same), same.x + same.y);
    }
    return mix(here, sum.x / sum.y, H(smoothstep(FINE_CLEAR.x, FINE_CLEAR.y, clear)));
}

void main() {
    ivec2 base = ivec2(gl_WorkGroupID.xy) * 16 - R;
    // Each invocation reads its share of the group's window.
    for (int y = int(gl_LocalInvocationID.y); y < N; y += 16) {
        for (int x = int(gl_LocalInvocationID.x); x < N; x += 16) {
            ivec2 p = clamp(base + ivec2(x, y), ivec2(0), u_src - 1);
            near[y][x] = H3(to_ycc(texelFetch(u_picture, p, 0).rgb));
        }
    }
    barrier();
    ivec2 at = ivec2(gl_LocalInvocationID.xy) + R;
    H3 here = near[at.y][at.x];

    H low = here.x;
    H high = here.x;
    for (int y = -1; y <= 1; y++) {
        for (int x = -1; x <= 1; x++) {
            low = min(low, luma(at + ivec2(x, y)));
            high = max(high, luma(at + ivec2(x, y)));
        }
    }
    H contrast = high - low;
    // Steps of a level or two are the next passes' work.
    H result = contrast < H(LEVEL) ? here.x : along_edge(at, here.x, contrast);

    H3 colour = H3(here.yz, 1.0);
    H narrow = H(1.0) / (H(COLOUR_BASE) + H(COLOUR_CONTRAST) * contrast);
    for (int y = -3; y <= 3; y += 2) {
        for (int x = -3; x <= 3; x += 2) {
            if (x * x + y * y == 18) {
                continue; // the far corners
            }
            H3 other = near[at.y + y][at.x + x];
            H d = (other.x - here.x) * narrow;
            H w = max(H(1.0) - d * d, H(0.0));
            w *= w * (x * x + y * y == 2 ? H(0.67) : H(0.29));
            colour += H3(other.yz, 1.0) * w;
        }
    }
    imageStore(o_image, ivec2(gl_GlobalInvocationID.xy), vec4(result, colour.xy / colour.z, 1.0));
}
