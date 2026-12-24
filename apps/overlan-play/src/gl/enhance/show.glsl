// Last pass, a fragment shader: the cleaned picture at the window's size.
// Luma comes from the model at twice the size, or is enlarged here along the
// edges' direction.
layout(binding = 0) uniform sampler2D u_clean;
layout(binding = 1) uniform sampler2D u_double;
uniform vec2 u_origin; // the shown picture's corner in the window
uniform vec2 u_out;    // and its size
uniform float u_flip;  // 1 when the picture's first row is its top
uniform int u_way;    // 2: the model's luma, 1: along edges, 0: plain
out vec4 o_color;

// Luma of the model's picture with a Catmull-Rom spline (nine reads that
// the card's bilinear filter turns into sixteen).
float doubled(vec2 uv) {
    vec2 size = vec2(textureSize(u_double, 0));
    vec2 p = uv * size;
    vec2 middle = floor(p - 0.5) + 0.5;
    vec2 f = p - middle;
    if (all(lessThan(abs(f - round(f)), vec2(0.01)))) {
        return texelFetch(u_double, clamp(ivec2(p), ivec2(0), ivec2(size) - 1), 0).x;
    }
    vec2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    vec2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    vec2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    vec2 w3 = f * f * (-0.5 + 0.5 * f);
    vec2 w12 = w1 + w2;
    vec2 p0 = (middle - 1.0) / size;
    vec2 p12 = (middle + w2 / w12) / size;
    vec2 p3 = (middle + 2.0) / size;
    float middle_row = texture(u_double, vec2(p0.x, p12.y)).x * w0.x
        + texture(u_double, vec2(p12.x, p12.y)).x * w12.x
        + texture(u_double, vec2(p3.x, p12.y)).x * w3.x;
    float top = texture(u_double, vec2(p0.x, p0.y)).x * w0.x
        + texture(u_double, vec2(p12.x, p0.y)).x * w12.x
        + texture(u_double, vec2(p3.x, p0.y)).x * w3.x;
    float bottom = texture(u_double, vec2(p0.x, p3.y)).x * w0.x
        + texture(u_double, vec2(p12.x, p3.y)).x * w12.x
        + texture(u_double, vec2(p3.x, p3.y)).x * w3.x;
    return top * w0.y + middle_row * w12.y + bottom * w3.y;
}

// The enlargement along edges is the EASU pass of AMD FidelityFX Super
// Resolution 1.0, rewritten for luma alone. Its notice:
//
// Copyright (c) 2021 Advanced Micro Devices, Inc. All rights reserved.
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
void tap(inout H sum, inout H weight, H2 off, H2 dir, H2 len, H lob, H clp, H c) {
    H2 v = H2(dot(off, dir), dot(off, H2(-dir.y, dir.x))) * len;
    H d2 = min(dot(v, v), clp);
    H wb = H(0.4) * d2 - H(1.0);
    H wa = lob * d2 - H(1.0);
    H w = (H(1.5625) * wb * wb - H(0.5625)) * wa * wa;
    sum += c * w;
    weight += w;
}

float along_edges(vec2 uv) {
    vec2 size = vec2(textureSize(u_clean, 0));
    vec2 p = uv * size - 0.5;
    vec2 corner = floor(p);
    H2 pp = H2(p - corner);
    //    b c
    //  e f g h
    //  i j k l
    //    n o
    // A gather gives x: (0,1), y: (1,1), z: (1,0), w: (0,0) of its square.
    H4 bc = H4(textureGather(u_clean, (corner + vec2(1.0, 0.0)) / size, 0)).wzxy;
    H4 ef = H4(textureGather(u_clean, (corner + vec2(0.0, 1.0)) / size, 0)).wzxy;
    H4 gh = H4(textureGather(u_clean, (corner + vec2(2.0, 1.0)) / size, 0)).wzxy;
    H4 no = H4(textureGather(u_clean, (corner + vec2(1.0, 2.0)) / size, 0)).wzxy;
    H b = bc.x, c = bc.y, e = ef.x, f = ef.y, i = ef.z, j = ef.w;
    H g = gh.x, h = gh.y, k = gh.z, l = gh.w, n = no.z, o = no.w;
    H low = min(min(f, g), min(j, k));
    H high = max(max(f, g), max(j, k));
    H4 share = H4((H(1.0) - pp.x) * (H(1.0) - pp.y), pp.x * (H(1.0) - pp.y), (H(1.0) - pp.x) * pp.y, pp.x * pp.y);
    H lowest = min(low, min(min(min(b, c), min(e, h)), min(min(i, l), min(n, o))));
    H highest = max(high, max(max(max(b, c), max(e, h)), max(max(i, l), max(n, o))));
    // Most of a picture is level or close to it: any scaling looks the same.
    if (highest - lowest < H(LEVEL)) {
        return texture(u_clean, uv).x;
    }
    // The change across each of the middle four, and how one-sided it is.
    H4 middle = H4(f, g, j, k);
    H4 left = H4(e, f, i, j);
    H4 right = H4(g, h, k, l);
    H4 above = H4(b, c, f, g);
    H4 below = H4(j, k, n, o);
    H4 dx = right - left;
    H4 dy = below - above;
    H4 tiny = H4(1e-3);
    H4 lx = min(abs(dx) / max(max(abs(right - middle), abs(middle - left)), tiny), H4(1.0));
    H4 ly = min(abs(dy) / max(max(abs(below - middle), abs(middle - above)), tiny), H4(1.0));
    vec2 way = vec2(dot(dx, share), dot(dy, share));
    float r = dot(way, way);
    H2 dir = r < 1.0 / 32768.0 ? H2(1.0, 0.0) : H2(way * inversesqrt(r));
    H len = dot(lx * lx + ly * ly, share) * H(0.5);
    len *= len;
    H stretch = H(1.0) / max(abs(dir.x), abs(dir.y));
    H2 len2 = H2(H(1.0) + (stretch - H(1.0)) * len, H(1.0) - H(0.5) * len);
    H lob = H(0.5) - H(0.29) * len;
    H clp = H(1.0) / lob;
    H sum = H(0.0);
    H w = H(0.0);
    tap(sum, w, H2(0.0, -1.0) - pp, dir, len2, lob, clp, b);
    tap(sum, w, H2(1.0, -1.0) - pp, dir, len2, lob, clp, c);
    tap(sum, w, H2(-1.0, 1.0) - pp, dir, len2, lob, clp, i);
    tap(sum, w, H2(0.0, 1.0) - pp, dir, len2, lob, clp, j);
    tap(sum, w, H2(0.0, 0.0) - pp, dir, len2, lob, clp, f);
    tap(sum, w, H2(-1.0, 0.0) - pp, dir, len2, lob, clp, e);
    tap(sum, w, H2(1.0, 1.0) - pp, dir, len2, lob, clp, k);
    tap(sum, w, H2(2.0, 1.0) - pp, dir, len2, lob, clp, l);
    tap(sum, w, H2(2.0, 0.0) - pp, dir, len2, lob, clp, h);
    tap(sum, w, H2(1.0, 0.0) - pp, dir, len2, lob, clp, g);
    tap(sum, w, H2(1.0, 2.0) - pp, dir, len2, lob, clp, o);
    tap(sum, w, H2(0.0, 2.0) - pp, dir, len2, lob, clp, n);
    return float(clamp(sum / w, low, high));
}

// Steeper edges, never brighter or darker than what is beside them: no halo.
float sharpened(float luma, vec2 uv) {
    vec2 px = 1.0 / vec2(textureSize(u_double, 0));
    float a = texture(u_double, uv + vec2(px.x, 0.0)).x;
    float b = texture(u_double, uv - vec2(px.x, 0.0)).x;
    float c = texture(u_double, uv + vec2(0.0, px.y)).x;
    float d = texture(u_double, uv - vec2(0.0, px.y)).x;
    float low = min(luma, min(min(a, b), min(c, d)));
    float high = max(luma, max(max(a, b), max(c, d)));
    // Soft shading is not an edge: sharpening would turn it into steps.
    float amount = SHARPEN * smoothstep(0.03, 0.12, high - low);
    return clamp(luma + amount * (luma - 0.25 * (a + b + c + d)), low, high);
}

void main() {
    vec2 uv = (gl_FragCoord.xy - u_origin) / u_out;
    uv.y = mix(uv.y, 1.0 - uv.y, u_flip);
    vec3 c = texture(u_clean, uv).rgb;
    if (u_way == 2) {
        c.x = sharpened(doubled(uv), uv);
    } else if (u_way == 1) {
        c.x = along_edges(uv);
    }
    c = to_rgb(c);
    // Eight bits are too few for the evened gradients: a fixed pattern
    // (it does not move, so it does not flicker) hides their steps.
    float noise = fract(52.9829189 * fract(dot(floor(gl_FragCoord.xy), vec2(0.06711056, 0.00583715))));
    o_color = vec4(c + (noise - 0.5) / 255.0, 1.0);
}
