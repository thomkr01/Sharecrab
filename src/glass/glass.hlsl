// Glass: what is behind the window, softened, bent at the edges of each pane, toned so that text on
// it can be read, and lit along the rim. Lengths are in pixels of the window; y goes down.

struct Pane {
    float4 box;     // left, top, right, bottom
    float4 shape;   // corner radius, width of the bent edge, how far the edge bends, strength of the rim
    float4 tint;    // colour (sRGB), how much of it
    float4 tone;    // brightness, saturation, how sharp the middle is (0 to 1), shadow around it
    float4 more;    // how even the brightness is (0 to 1), strength of the grain, how far the rim's light reaches
};

cbuffer Look : register(b0) {
    float4 frame;   // size of the target, size of the picture behind it in window pixels
    float4 step;    // one texel of the source, margin of the picture around the window, number of panes
    Pane panes[4];
};

Texture2D soft : register(t0);
Texture2D clearer : register(t1);
SamplerState smooth : register(s0);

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
        float r = min(g.shape.x, min(h.x, h.y)), d = away(p, h, r);
        // Its shadow lies on the glass below it.
        all *= 1 - g.tone.w * exp(-max(away(p - float2(0, 4), h, r), 0) / 9) * saturate(d + 0.5);
        float cover = i == 0 ? 1 : saturate(0.5 - d);
        if (cover <= 0) continue;

        // A round edge: steep outside, flat inside. The steeper, the further in the light comes from.
        float wide = max(g.shape.y, 1), t = saturate(1 + d / wide);
        float2 n = outward(p, h, min(max(r, wide), min(h.x, h.y)));
        float bend = 1 - sqrt(max(1 - t * t, 0));
        float open = max(g.tone.z, 0.6 * t * t * saturate(g.shape.z));
        float2 uv = (at.xy - n * bend * g.shape.z + step.z) / frame.zw;
        float4 behind = lerp(soft.Sample(smooth, uv), clearer.Sample(smooth, uv), open);
        float3 c = behind.rgb / max(behind.a, 0.01);

        c = lerp(dot(c, float3(0.2126, 0.7152, 0.0722)), c, g.tone.y);
        c = saturate(c);
        // The colours behind, all as bright as the tint, as far as there is room for them.
        float wanted = dot(g.tint.rgb, float3(0.2126, 0.7152, 0.0722));
        float3 far = c - dot(c, float3(0.2126, 0.7152, 0.0722));
        float3 part = far < 0 ? wanted / max(-far, 1e-4) : (1 - wanted) / max(far, 1e-4);
        float3 even = min(wanted + far * min(1, min(part.x, min(part.y, part.z))), g.tone.x);
        c = lerp(c * g.tone.x, even, g.more.x);
        // Where nothing is known, only the tint.
        c = lerp(c, g.tint.rgb, 1 - (1 - g.tint.a) * saturate(behind.a));

        // Light from the upper left on the rim, and a weaker one where it leaves the glass again.
        float face = dot(n, float2(-0.7071, -0.7071));
        float lit = 0.25 + 0.75 * (face > 0 ? face * face : 0.55 * face * face);
        float near = saturate(1 + d / max(g.more.z, 1));
        float rim = exp(-pow((d + 1.1) / 0.9, 2)) + 0.16 * near * near;
        c = lerp(c, 1, saturate(rim * lit * g.shape.w));
        c += (frac(sin(dot(floor(at.xy), float2(12.9898, 78.233))) * 43758.5453) - 0.5) * g.more.y;
        all = lerp(all, c, cover);
    }
    return float4(all, 1);
}
