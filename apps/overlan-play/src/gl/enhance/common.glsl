// What the passes share: put before each of them.

// Half precision where it is enough, when the card has it.
#ifdef HALF_FLOATS
#define H float16_t
#define H2 f16vec2
#define H3 f16vec3
#define H4 f16vec4
#else
#define H float
#define H2 vec2
#define H3 vec3
#define H4 vec4
#endif

// Steps the cleanup takes for a coarse quantizer's, as parts of full scale.
const float FINE_BASE = 3.0 / 255.0;
const float FINE_CONTRAST = 0.35;
const vec2 FINE_CLEAR = vec2(0.3, 0.75);
const float COLOUR_BASE = 6.0 / 255.0;
const float COLOUR_CONTRAST = 0.35;
const float SHARPEN = 2.0;
const float LEVEL = 3.0 / 255.0;
const float FLAT_FULL = 1.5 / 255.0;
const float FLAT_NONE = 4.0 / 255.0;

vec3 to_ycc(vec3 c) {
    float y = dot(c, vec3(0.299, 0.587, 0.114));
    return vec3(y, (c.b - y) / 1.772, (c.r - y) / 1.402);
}

vec3 to_rgb(vec3 c) {
    float r = c.x + 1.402 * c.z;
    float b = c.x + 1.772 * c.y;
    return vec3(r, (c.x - 0.299 * r - 0.114 * b) / 0.587, b);
}

// One over the difference in level (luma, colour) that still counts as the
// same flat area. Dark areas get more: blocks show most there.
vec3 level_scale(float luma) {
    float limit = mix(9.0, 6.0, smoothstep(0.1, 0.4, luma)) / 255.0;
    return 1.0 / vec3(limit, limit * 1.6, limit * 1.6);
}
