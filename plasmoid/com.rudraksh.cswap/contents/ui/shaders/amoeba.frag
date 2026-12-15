#version 440
// Claude amoeba, alive. A rotating spiral mask subtracts the outer part of
// each shard, so shards read as shrinking and regrowing one after another
// ("mask" = depth, "spin" = rotation). A gentle radial warp ("breath") adds
// overshoot as they come back.
//
// The cut is per lobe: every pixel takes the length of the shard it belongs
// to (nearest lobe by angle), so a shard is shortened as one piece with a
// clean edge; borders between lobes are blended over a pixel. The hub is
// never cut.
layout(location = 0) in vec2 qt_TexCoord0;
layout(location = 0) out vec4 fragColor;
layout(std140, binding = 0) uniform buf {
    mat4 qt_Matrix;
    float qt_Opacity;
    vec4 tint;
    float breath;   // shard length scale, 1 = rest, ~0.15 = blob
    float wobble;   // per-shard unevenness
    float phase;    // drifts which shards lead
    float hub;      // radius (uv) of the solid core that never warps
    float mask;     // spiral subtraction depth, 0 = whole logo, 1 = full effect
    float spin;     // spiral rotation, turns
    float rot;      // whole-logo rotation, radians
    float aa;       // edge softness, uv
    float minLen;   // shortest a shard gets, as a fraction of its length
    // each shard's axis in uv: base (midpoint of its two notches), tip
    vec4 l0; vec4 l1; vec4 l2; vec4 l3; vec4 l4; vec4 l5;
    vec4 l6; vec4 l7; vec4 l8; vec4 l9; vec4 l10; vec4 l11;
    // a round hole through the logo for a status badge: uv centre xy,
    // radius z, edge softness w (z = 0: none)
    vec4 cut;
};
layout(binding = 1) uniform sampler2D source;

const float TAU = 6.28318530718;
const float PI = 3.14159265359;

float shardScale(float a) {
    return clamp(breath * (1.0 + wobble * (0.6 * sin(3.0 * a + phase) + 0.4 * sin(5.0 * a - 1.7 * phase))), 0.04, 1.16);
}

float angDist(float x, float y) {
    float d = mod(x - y + PI, TAU) - PI;
    return abs(d);
}

vec4 lobe(int i) {
    return i == 0 ? l0 : i == 1 ? l1 : i == 2 ? l2 : i == 3 ? l3 : i == 4 ? l4 : i == 5 ? l5
         : i == 6 ? l6 : i == 7 ? l7 : i == 8 ? l8 : i == 9 ? l9 : i == 10 ? l10 : l11;
}

// Spiral profile around the circle: a slow grow, then a quick retract.
float spiral(float ph) {
    return smoothstep(0.0, 0.78, ph) * (1.0 - smoothstep(0.86, 1.0, ph));
}

// Kept fraction of shard i at uv (1 = kept, 0 = subtracted). The shard is
// shortened along its own axis, and the cut is domed across its width so it
// keeps a round end.
float shardKeep(int i, vec2 uv) {
    vec4 L = lobe(i);
    vec2 axis = L.zw - L.xy;
    float len = length(axis);
    vec2 dir = axis / len;
    vec2 pb = uv - L.xy;
    float along = dot(pb, dir);
    float lat = abs(dot(pb, vec2(-dir.y, dir.x)));
    float ang = atan(L.w - 0.5, L.z - 0.5) + rot;
    float prof = minLen + (1.0 - minLen) * spiral(fract(ang / TAU + spin));
    float frac = 1.0 - mask * (1.0 - prof);
    if (frac >= 0.999) return 1.0;
    const float w = 0.03;   // shard half-width
    float cut = (len + 0.03) * frac - (w - sqrt(max(0.0, w * w - lat * lat)));
    return 1.0 - smoothstep(cut - aa, cut + aa, along);
}

// Distance from uv to shard i's axis segment.
float shardDist(int i, vec2 uv) {
    vec4 L = lobe(i);
    vec2 axis = L.zw - L.xy;
    vec2 pb = uv - L.xy;
    float t = clamp(dot(pb, axis) / dot(axis, axis), 0.0, 1.0);
    return length(pb - axis * t);
}

void main() {
    vec2 p = qt_TexCoord0 - vec2(0.5);
    float r = length(p);
    float a = atan(p.y, p.x);

    float k = shardScale(a);
    float rs = r <= hub ? r : hub + (r - hub) / k;
    float sa = a - rot;
    vec2 q = vec2(cos(sa), sin(sa)) * rs + vec2(0.5);
    float inside = step(0.0, q.x) * step(0.0, q.y) * step(q.x, 1.0) * step(q.y, 1.0);
    float alpha = texture(source, q).a * inside;

    if (mask > 0.001 && alpha > 0.0 && r > hub * 1.1) {
        // which shard this pixel belongs to: the nearest axis
        int b = 0, c = 0;
        float db = 1e3, dc = 1e3;
        for (int i = 0; i < 12; i++) {
            float d = shardDist(i, qt_TexCoord0);
            if (d < db) { c = b; dc = db; b = i; db = d; }
            else if (d < dc) { c = i; dc = d; }
        }
        // equidistant between two shards: blend their cuts over a pixel
        float m = 0.5 * (1.0 - clamp((dc - db) / (aa * 2.0), 0.0, 1.0));
        alpha *= mix(shardKeep(b, qt_TexCoord0), shardKeep(c, qt_TexCoord0), m);
    }
    if (cut.z > 0.0)
        alpha *= smoothstep(cut.z, cut.z + cut.w, distance(qt_TexCoord0, cut.xy));
    fragColor = vec4(tint.rgb * tint.a, tint.a) * alpha * qt_Opacity;
}
