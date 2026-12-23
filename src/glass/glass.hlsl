// Glass: what is behind the window, softened, bent at the edges of each pane, toned so that text on
// it can be read, and lit along the rim. Lengths are in pixels of the window; y goes down.

struct Pane {
    float4 box;     // left, top, right, bottom
    float4 shape;   // corner radius, width of the bent edge, how far the edge bends, strength of the rim
    float4 tint;    // colour (sRGB), how much of it
    float4 tone;    // brightness, saturation, how sharp the middle is (0 to 1), shadow around it
    float4 more;    // how even the brightness is (0 to 1), strength of the grain, how far the rim's light reaches,
                    // its kind: towards white (0) or added to the colour, which keeps more of it (1)
    // All zero below: the glass looks as it does without them. `detail` replaces how sharp the middle is.
    float4 range;   // brightness over black, over white if the curve is 1, curve between them (1 = straight), how much of this (0 to 1)
    float4 detail;  // clearer picture kept where it goes with the glass, and against it; 1 light glass, -1 dark, 0 off;
                    // change of the saturation from dark to bright
    float4 outline; // darkness of the line at the sides, at the lit faces, its width, colour from just outside on the rim
    float4 form;    // how square the corners are (0 = round, up to 1), light on the lit faces only (0 to 1), its angle from the upper left,
                    // the most light the glass may have behind white text, before the rim's light (0 = no limit)
};

cbuffer Look : register(b0) {
    float4 frame;   // size of the target, size of the picture behind it in window pixels
    float4 step;    // one texel of the source, margin of the picture around the window, number of panes
    Pane panes[4];
};

Texture2D soft : register(t0);
Texture2D clearer : register(t1);
SamplerState smooth : register(s0);

static const float3 eye = float3(0.2126, 0.7152, 0.0722); // how bright each colour looks

float4 whole(uint id : SV_VertexID) : SV_Position {
    return float4(id == 1 ? 3 : -1, id == 2 ? -3 : 1, 0, 1);
}

// Cut out of the screen: step.xy is the first pixel, frame.zw the screen's size. Nothing is known
// outside panes[0].box (alpha 0; the colours are multiplied by it).
float4 cut(float4 at : SV_Position) : SV_Target {
    float2 p = step.xy + at.xy * step.z;
    bool known = all(p >= panes[0].box.xy) && all(p <= panes[0].box.zw);
    return known ? float4(soft.Sample(smooth, p / frame.zw).rgb, 1) : 0;
}

// Half the size, and back: together a wide, smooth blur for a few reads per pixel.
float4 down(float4 at : SV_Position) : SV_Target {
    float2 uv = at.xy / frame.xy, o = step.xy;
    float4 c = soft.Sample(smooth, uv) * 4;
    c += soft.Sample(smooth, uv + o * float2(-1, -1)) + soft.Sample(smooth, uv + o * float2(1, -1));
    c += soft.Sample(smooth, uv + o * float2(-1, 1)) + soft.Sample(smooth, uv + o * float2(1, 1));
    return c / 8;
}

float4 up(float4 at : SV_Position) : SV_Target {
    float2 uv = at.xy / frame.xy, o = step.xy * 0.5;
    float4 c = soft.Sample(smooth, uv + o * float2(-2, 0)) + soft.Sample(smooth, uv + o * float2(2, 0));
    c += soft.Sample(smooth, uv + o * float2(0, -2)) + soft.Sample(smooth, uv + o * float2(0, 2));
    c += 2 * (soft.Sample(smooth, uv + o * float2(-1, -1)) + soft.Sample(smooth, uv + o * float2(1, -1)));
    c += 2 * (soft.Sample(smooth, uv + o * float2(-1, 1)) + soft.Sample(smooth, uv + o * float2(1, 1)));
    return c / 12;
}

// Distance to a rounded box (negative inside).
float away(float2 p, float2 h, float r) {
    float2 q = abs(p) - h + r;
    return length(max(q, 0)) + min(max(q.x, q.y), 0) - r;
}

// How far inside a box with superellipse corners: the straight sides run into them without a joint.
float inside(float2 p, float2 h, float r, float power) {
    float2 q = (abs(p) - h) / r + 1;
    if (min(q.x, q.y) <= 0) return (1 - max(q.x, q.y)) * r;
    float2 a = pow(abs(q), power - 1);
    float level = pow(abs(dot(a, q)), 1 / power);
    return (1 - level) * r * pow(level, power - 1) / length(a);
}

// The way out of it, turning evenly around a corner.
float2 outward(float2 p, float2 h, float r) {
    float2 q = max(abs(p) - h + r, 0);
    float2 n = dot(q, q) > 0 ? normalize(q) : (abs(p.x) - h.x > abs(p.y) - h.y ? float2(1, 0) : float2(0, 1));
    return n * float2(p.x < 0 ? -1 : 1, p.y < 0 ? -1 : 1);
}

float4 glass(float4 at : SV_Position) : SV_Target {
    float3 all = 0;
    for (int i = 0; i < (int)step.w; i++) {
        Pane g = panes[i];
        float2 h = (g.box.zw - g.box.xy) / 2, p = at.xy - (g.box.xy + g.box.zw) / 2;
        float r = min(g.shape.x, min(h.x, h.y));
        float d = g.form.x > 0 ? -inside(p, h, max(r, 1), 2 + g.form.x) : away(p, h, r);
        // Its shadow lies on the glass below it.
        all *= 1 - g.tone.w * exp(-max(away(p - float2(0, 4), h, r), 0) / 9) * saturate(d + 0.5);
        // A fine dark line just outside, one strength at the sides, one at the faces towards and opposite the light.
        float2 n = outward(p, h, min(max(r, max(g.shape.y, 1)), min(h.x, h.y)));
        float2 sun;
        sincos(-2.3561945 + g.form.z, sun.y, sun.x);
        float face = dot(n, sun);
        all = max(all - lerp(g.outline.x, g.outline.y, face * face) * saturate(d + 0.5) * saturate(g.outline.z + 0.5 - d), 0);
        float cover = i == 0 ? 1 : saturate(0.5 - d);
        if (cover <= 0) continue;

        // A round edge: steep outside, flat inside. The steeper, the further in the light comes from.
        float wide = max(g.shape.y, 1), t = saturate(1 + d / wide);
        float bend = 1 - sqrt(max(1 - t * t, 0));
        float open = max(g.tone.z, 0.6 * t * t * saturate(g.shape.z));
        float2 uv = (at.xy - n * bend * g.shape.z + step.z) / frame.zw;
        float4 wideOne = soft.SampleLevel(smooth, uv, 0), fineOne = clearer.SampleLevel(smooth, uv, 0);
        float4 behind = lerp(wideOne, fineOne, open);
        float3 c = behind.rgb / max(behind.a, 0.01);
        if (g.detail.z != 0) {
            // A bright spot stays on light glass and fades on dark glass, a dark spot the other way round,
            // so that the glass never comes close to the colour of the text on it.
            c = wideOne.rgb / max(wideOne.a, 0.01);
            float3 spot = fineOne.rgb / max(fineOne.a, 0.01) - c;
            behind.a = min(wideOne.a, fineOne.a);
            c += spot * (spot * g.detail.z > 0 ? g.detail.x : g.detail.y);
        }
        if (g.outline.w > 0 && d > -g.outline.z * 2) {
            float4 beside = clearer.SampleLevel(smooth, (at.xy + n * wide * 0.6 + step.z) / frame.zw, 0);
            c = lerp(c, beside.rgb / max(beside.a, 0.01), g.outline.w * beside.a * saturate(1 + d / (g.outline.z * 2)));
        }

        float bright = dot(c, eye);
        float level = g.range.x + (g.range.y - g.range.x) * bright * lerp(1, g.range.z, bright);
        float3 ranged = saturate(level + (c - bright) * (g.tone.y + g.detail.w * bright));

        c = lerp(bright, c, g.tone.y);
        c = saturate(c);
        // The colours behind, all as bright as the tint, as far as there is room for them.
        float wanted = dot(g.tint.rgb, eye);
        float3 far = c - dot(c, eye);
        float3 part = far < 0 ? wanted / max(-far, 1e-4) : (1 - wanted) / max(far, 1e-4);
        float3 even = min(wanted + far * min(1, min(part.x, min(part.y, part.z))), g.tone.x);
        c = lerp(c * g.tone.x, even, g.more.x);
        c = lerp(c, ranged, g.range.w);
        // Where nothing is known, only the tint.
        c = lerp(c, g.tint.rgb, 1 - (1 - g.tint.a) * saturate(behind.a));

        // Only where the text on it could not be read: darker, by as little as it takes.
        if (g.form.w > 0) c *= sqrt(min(1, g.form.w / max(dot(c * c, eye), 1e-4)));

        // Light on the rim, and a weaker one where it leaves the glass again.
        float lit = 0.25 + 0.75 * (face > 0 ? face * face : 0.55 * face * face);
        lit = lerp(lit, abs(face * face * face) * (face > 0 ? 1 : 0.85), g.form.y);
        float near = saturate(1 + d / max(g.more.z, 1));
        float rim = exp(-pow((d + 1.1) / 0.9, 2)) + 0.16 * near * near;
        rim *= lit * g.shape.w;
        c = lerp(lerp(c, 1, saturate(rim)), saturate(c + rim), g.more.w);
        c += (frac(sin(dot(floor(at.xy), float2(12.9898, 78.233))) * 43758.5453) - 0.5) * g.more.y;
        all = lerp(all, c, cover);
    }
    return float4(all, 1);
}
