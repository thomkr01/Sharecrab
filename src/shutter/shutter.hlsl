// The shutter: the logo's iris, seen from far away or from close by, its six blades each a flat side that
// rises towards its middle. The blades are made here, without a picture, so they are sharp at every size.
// Only at first there is the loading animation's own picture of them, as the card shows it.
// Lengths on the screen are in pixels and y goes down; the blades have units of their own (R).

cbuffer Pose : register(b0) {
    float4 frame;    // the window's width and height, how large the blades are drawn, how round its corners are
    float4 blades;   // how far away they are, how far they are turned and their angle (degrees), how much of the sixth is there (0 to 1)
    float4 place;    // their middle, from the window's middle; the light on their sides; how solid the card is (0 to 1)
    float4 card;     // left, top, right, bottom: nothing is drawn outside
    float4 lean;     // how far the blades lean to the side and to the back: sine and cosine of each
    float4 loading;  // the loading animation's picture: half its width, how much of it is there (0 to 1); how far from the blades' middle the card's letters are covered
    float4 glow[2];  // the colours of the card's two glows (sRGB)
    float4 lit[6];   // each blade's colour where the light falls on it (linear)
    float4 shade[6]; // and away from it
};

Texture2D turning : register(t0); // premultiplied
SamplerState smooth_ : register(s0);

static const float R = 70;        // from the middle to the round rim
static const float PI = 3.14159265;
static const float RISE = 0.10;   // how steep a blade is, how far it is bent, and over what length
static const float BEND = 20;
static const float LONG = 75;
static const float LIP = 6;       // so far a blade goes on under the next one
static const float THICK = 4.5;
static const float VIEW = 1800;   // pixels of one unit at a distance of 1

float4 whole(uint id : SV_VertexID) : SV_Position {
    return float4(id == 1 ? 3 : -1, id == 2 ? -3 : 1, 0, 1);
}

// Where a look at this place, given at the height of the blades' middle, meets a leaning blade at height z.
float2 leant(float2 at, float z) {
    at -= float2(lean.x * lean.w, -lean.z) * z;
    return float2((at.x - at.y * lean.x * lean.z / lean.w) / lean.y, at.y / lean.w);
}

// How high a blade is, so far from its straight edge.
float height(float d) {
    float x = clamp(d / LONG, -0.25, 1);
    return d * RISE + BEND * x * (1 - x);
}

float hash(float2 p) {
    return frac(sin(dot(p, float2(127.1, 311.7))) * 43758.5453);
}

float noise(float2 p) {
    float2 i = floor(p), f = p - i;
    f = f * f * (3 - 2 * f);
    return lerp(lerp(hash(i), hash(i + float2(1, 0)), f.x), lerp(hash(i + float2(0, 1)), hash(i + 1), f.x), f.y);
}

// Bright light without a change of its colour (Khronos PBR Neutral).
float3 neutral(float3 c) {
    float x = min(c.r, min(c.g, c.b));
    c -= x < 0.08 ? x - 6.25 * x * x : 0.04;
    float p = max(c.r, max(c.g, c.b));
    if (p < 0.76) return c;
    float n = 1 - 0.24 * 0.24 / (p + 0.24 - 0.76);
    float g = 1 - 1 / (0.15 * (p - n) + 1);
    return lerp(c * n / p, n, g);
}

// The light of a lamp at this place, from varnished metal.
float3 lamp(float3 P, float3 N, float3 V, float3 base, float rough, float3 at, float power, float wide) {
    float3 L = at - P;
    float far2 = dot(L, L);
    L /= sqrt(far2);
    float n = max(dot(N, L), 0), face = max(dot(normalize(at), L), 0);
    float E = power / PI * n * face / far2;
    float3 H = normalize(L + V);
    float a = clamp(rough * rough + wide, 0, 1), nh = max(dot(N, H), 0), nv = max(dot(N, V), 0.05);
    float q = nh * nh * (a * a - 1) + 1, D = a * a / (PI * q * q), k = a / 2;
    float G = 1 / ((n * (1 - k) + k) * (nv * (1 - k) + k)) / 4;
    float f = pow(1 - max(dot(H, V), 0), 5);
    float3 F0 = lerp(0.04, base, 0.55), F = F0 + (1 - F0) * f;
    float ca = 0.02 + wide, cq = nh * nh * (ca * ca - 1) + 1;
    float coat = ca * ca / (PI * cq * cq) * 0.25 * (0.04 + 0.96 * f) * 0.5;
    return E * (base * 0.45 / PI + F * D * G + coat);
}

// What is seen at a place, and how many pixels away the nearest edge of a blade is.
float4 seen(float2 px, out float near_) {
    float away = blades.x, sixth = blades.w;
    float2 ray = (px - place.xy) / (frame.z * VIEW);
    near_ = 1e5;
    if (length(ray) * away > R * 1.3) return 0;
    float a = R * sin(radians(blades.z));
    // Each blade turns around the place where its straight edge meets the rim.
    float pin = degrees(acos(a / R));
    float zero = 63.98 - pin + blades.y;
    float k = frame.z * VIEW / away;
    float top = -1e5, deep = 0, over_edge = 0;
    int blade = 0;
    float2 way = 0, edge_way = 0;
    float3 at = 0;
    bool is_side = false;
    [unroll] for (int i = 0; i < 6; i++) {
        if (i == 5 && sixth <= 0) continue;
        // The sixth comes out from under the fifth.
        float last = i == 5 ? 1 - sixth : 0, low = -7 * last;
        float b0 = radians(zero + 60.0 * i - 30 - 60 * last), b1 = b0 + PI / 3;
        float2 n0 = float2(cos(b0), sin(b0)), n1 = float2(cos(b1), sin(b1)), p = 0;
        float z = low, d = 0;
        [unroll] for (int j = 0; j < 4; j++) {
            p = leant(ray * (away - z), z);
            d = a - dot(p, n0);
            z = low + height(max(d, -LIP));
        }
        float edge = dot(p, n1) - a, rim = R - length(p), least = i == 0 && sixth < 1 ? 0 : -LIP;
        bool on = edge > 0 && rim > 0 && d > least;
        float2 q = leant(ray * (away - z + THICK), z - THICK);
        float edge_q = dot(q, n1) - a, rim_q = R - length(q);
        bool side = !on && edge_q > 0 && rim_q > 0 && d > 0;
        near_ = min(near_, k * min(min(abs(edge), abs(rim)), min(min(abs(edge_q), abs(rim_q)), min(abs(d - least), abs(d)))));
        // A side is seen only where no blade lies in front of it.
        float level = side ? z - 1e3 : z;
        if (!(on || side) || level < top) continue;
        top = level;
        blade = i;
        way = n0;
        edge_way = n1;
        at = float3(p, z);
        deep = d;
        over_edge = edge;
        is_side = side;
    }
    if (top == -1e5) return 0;
    bool first = blade == 0, lone = first && sixth < 1;
    float part = clamp(deep / 26, 0, 1);
    if (first) part = lerp(1, part, sixth);
    float3 dark = shade[blade].rgb;
    float3 base = part < 0.35 ? lerp(dark * 0.45, dark, smoothstep(0, 0.35, part)) : lerp(dark, lit[blade].rgb, smoothstep(0.35, 1, part));
    float slope = RISE + BEND / LONG * (1 - 2 * clamp(deep / LONG, 0, 1));
    float2 up = -way, run = float2(-up.y, up.x);
    float3 N = normalize(float3(-up * slope, 1));
    // Brushed along the blade, seen from close by.
    float2 g = float2(dot(at.xy, run) * 0.044, deep * 3.5) + blade * 7.3;
    float grain = (noise(g) - 0.5 + (noise(g * float2(2, 2.1)) - 0.5) * 0.5) * (1 - smoothstep(150, 420, away));
    N = normalize(N + float3(up, 0) * grain * 0.055);
    if (is_side) N = normalize(float3(-edge_way, 0.12));
    else N = normalize(N - float3(edge_way, 0) * (1 - smoothstep(0, 0.9, over_edge)) * 0.45);
    // The lights were placed with y going up.
    N.y = -N.y;
    float3 P = float3(at.x, -at.y, at.z), V = normalize(float3(0, 0, away) - P);
    float rough = 0.35 + grain * 0.1;
    // The shadow that the blade above it throws from the first light.
    float3 K = normalize(float3(-200, 300, 240) - P);
    float over = dot(float2(K.x, -K.y) / K.z, way);
    float wide = max(over, 0) * height(min(length(at.xy) * 0.8, 60));
    float sun = lone ? 1 : lerp(1, smoothstep(wide * 0.55 - 0.5, wide * 1.35 + 1.5, deep), step(0.02, over));
    float open = lerp(1, lerp(0.35, 1, smoothstep(0, 14, deep)), first ? sixth : 1);
    float3 c = lamp(P, N, V, base, rough, float3(-200, 300, 240), 2.6e6, 0.16) * sun;
    c += lamp(P, N, V, base, rough, float3(290, 110, 80), 9e5, 0.20) * open;
    c += lamp(P, N, V, base, rough, float3(-240, -230, 150), 6e5, 0.18) * open;
    c += float3(0.17, 0.18, 0.19) * (base * 0.9 + 0.03) * open;
    if (is_side) c += place.z * float3(0.45, 0.9, 1) * (base * 0.6 + 0.25) * 0.8;
    float3 toned = max(neutral(max(c * 0.98, 0)), 0);
    return float4(toned < 0.0031308 ? 12.92 * toned : 1.055 * pow(max(toned, 1e-6), 1 / 2.4) - 0.055, 1);
}

// All that is over the middle of this pixel, smooth at the edges.
float4 all_blades(float2 px) {
    float near_, unused;
    float4 sum = seen(px, near_);
    [branch] if (near_ > 1.5) return sum;
    [loop] for (uint i = 0; i < 9; i++) {
        if (i != 4) sum += seen(px + (float2(i % 3, i / 3) - 1) / 3, unused);
    }
    return sum / 9;
}

// The setup's card without its letters, as banner_back in icons.rs draws it.
float3 card_at(float2 px) {
    float2 size = card.zw - card.xy;
    float k = max(size.x / 1600, size.y / 520);
    float2 p = (px - (card.xy + card.zw) / 2) / k + float2(800, 260);
    float along = saturate(dot(p, float2(1600, 520)) / dot(float2(1600, 520), float2(1600, 520))) * 2;
    float3 c = along < 1 ? lerp(float3(27, 36, 51), float3(16, 22, 31), along) : lerp(float3(16, 22, 31), float3(10, 13, 20), along - 1);
    c = lerp(c / 255, glow[0].rgb, 0.38 * saturate(1 - distance(p, float2(330, 120)) / 560));
    return lerp(c, glow[1].rgb, 0.36 * saturate(1 - distance(p, float2(1260, 420)) / 600));
}

float4 shutter(float4 at : SV_Position) : SV_Target {
    float2 middle = (card.xy + card.zw) / 2, size = (card.zw - card.xy) / 2;
    float2 past = abs(at.xy - middle) - size + frame.w;
    float inside = saturate(0.5 - (length(max(past, 0)) + min(max(past.x, past.y), 0) - frame.w));
    if (inside <= 0) return 0;
    float2 px = at.xy - frame.xy / 2, off = px - place.xy;
    float4 c = all_blades(px);
    float covered = saturate(loading.z - length(off));
    if (loading.y > 0) {
        float4 seen_ = 0;
        if (max(abs(off.x), abs(off.y)) < loading.x) seen_ = turning.SampleLevel(smooth_, off / loading.x / 2 + 0.5, 0);
        // (Its shadow on the letters is on the card already.)
        c = lerp(c, seen_ * covered, loading.y);
    }
    float solid = max(place.w, covered);
    if (solid > 0) c += float4(card_at(at.xy), 1) * solid * (1 - c.a);
    return c * inside;
}
