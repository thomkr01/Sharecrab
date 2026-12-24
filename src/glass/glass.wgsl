// The glass of glass.hlsl for Linux: the same steps with the same numbers. What the values mean
// stands there. A change goes into both files.

struct Pane {
    area: vec4f,
    shape: vec4f,
    tint: vec4f,
    tone: vec4f,
    more: vec4f,
    range: vec4f,
    detail: vec4f,
    outline: vec4f,
    form: vec4f,
}

struct Look {
    frame: vec4f,
    step: vec4f,
    panes: array<Pane, 4>,
}

@group(0) @binding(0) var<uniform> look: Look;
@group(0) @binding(1) var smooth_: sampler;
@group(0) @binding(2) var soft: texture_2d<f32>;
@group(0) @binding(3) var clearer: texture_2d<f32>;

const eye = vec3f(0.2126, 0.7152, 0.0722);

@vertex
fn whole(@builtin(vertex_index) id: u32) -> @builtin(position) vec4f {
    return vec4f(select(-1.0, 3.0, id == 1), select(1.0, -3.0, id == 2), 0.0, 1.0);
}

fn read(uv: vec2f) -> vec4f {
    return textureSampleLevel(soft, smooth_, uv, 0.0);
}

@fragment
fn cut(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let p = look.step.xy + at.xy * look.step.z;
    let known = all(p >= look.panes[0].area.xy) && all(p <= look.panes[0].area.zw);
    // (Here the picture itself can have places where nothing is known.)
    return select(vec4f(0.0), read(p / look.frame.zw), known);
}

@fragment
fn down(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let uv = at.xy / look.frame.xy;
    let o = look.step.xy;
    var c = read(uv) * 4.0;
    c += read(uv + o * vec2f(-1.0, -1.0)) + read(uv + o * vec2f(1.0, -1.0));
    c += read(uv + o * vec2f(-1.0, 1.0)) + read(uv + o * vec2f(1.0, 1.0));
    return c / 8.0;
}

@fragment
fn up(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let uv = at.xy / look.frame.xy;
    let o = look.step.xy * 0.5;
    var c = read(uv + o * vec2f(-2.0, 0.0)) + read(uv + o * vec2f(2.0, 0.0));
    c += read(uv + o * vec2f(0.0, -2.0)) + read(uv + o * vec2f(0.0, 2.0));
    c += 2.0 * (read(uv + o * vec2f(-1.0, -1.0)) + read(uv + o * vec2f(1.0, -1.0)));
    c += 2.0 * (read(uv + o * vec2f(-1.0, 1.0)) + read(uv + o * vec2f(1.0, 1.0)));
    return c / 12.0;
}

/// The finished glass, as it is.
@fragment
fn lay(@builtin(position) at: vec4f) -> @location(0) vec4f {
    return textureLoad(soft, vec2i(at.xy), 0);
}

fn away(p: vec2f, h: vec2f, r: f32) -> f32 {
    let q = abs(p) - h + r;
    return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn inside(p: vec2f, h: vec2f, r: f32, power: f32) -> f32 {
    let q = (abs(p) - h) / r + 1.0;
    if min(q.x, q.y) <= 0.0 {
        return (1.0 - max(q.x, q.y)) * r;
    }
    let a = pow(abs(q), vec2f(power - 1.0));
    let level = pow(abs(dot(a, q)), 1.0 / power);
    return (1.0 - level) * r * pow(level, power - 1.0) / length(a);
}

fn outward(p: vec2f, h: vec2f, r: f32) -> vec2f {
    let q = max(abs(p) - h + r, vec2f(0.0));
    var n = select(vec2f(0.0, 1.0), vec2f(1.0, 0.0), abs(p.x) - h.x > abs(p.y) - h.y);
    if dot(q, q) > 0.0 {
        n = normalize(q);
    }
    return n * select(vec2f(1.0), vec2f(-1.0), p < vec2f(0.0));
}

@fragment
fn glass(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let margin = look.step.z;
    var whole = vec3f(0.0);
    for (var i = 0; i < i32(look.step.w); i++) {
        let g = look.panes[i];
        let h = (g.area.zw - g.area.xy) / 2.0;
        let p = at.xy - (g.area.xy + g.area.zw) / 2.0;
        let r = min(g.shape.x, min(h.x, h.y));
        var d = 0.0;
        if g.form.x > 0.0 {
            d = -inside(p, h, max(r, 1.0), 2.0 + g.form.x);
        } else {
            d = away(p, h, r);
        }
        // Its shadow lies on the glass below it.
        whole *= 1.0 - g.tone.w * exp(-max(away(p - vec2f(0.0, 4.0), h, r), 0.0) / 9.0) * saturate(d + 0.5);
        // The dark line outside.
        let n = outward(p, h, min(max(r, max(g.shape.y, 1.0)), min(h.x, h.y)));
        let turn = -2.3561945 + g.form.z;
        let face = dot(n, vec2f(cos(turn), sin(turn)));
        whole = max(whole - mix(g.outline.x, g.outline.y, face * face) * saturate(d + 0.5) * saturate(g.outline.z + 0.5 - d), vec3f(0.0));
        let cover = select(saturate(0.5 - d), 1.0, i == 0);
        if cover <= 0.0 {
            continue;
        }

        // The bent edge.
        let wide = max(g.shape.y, 1.0);
        let t = saturate(1.0 + d / wide);
        let bend = 1.0 - sqrt(max(1.0 - t * t, 0.0));
        let open = max(g.tone.z, 0.6 * t * t * saturate(g.shape.z));
        let uv = (at.xy - n * bend * g.shape.z + margin) / look.frame.zw;
        let wide_one = textureSampleLevel(soft, smooth_, uv, 0.0);
        let fine_one = textureSampleLevel(clearer, smooth_, uv, 0.0);
        let mixed = mix(wide_one, fine_one, open);
        var known = mixed.a;
        var c = mixed.rgb / max(mixed.a, 0.01);
        if g.detail.z != 0.0 {
            c = wide_one.rgb / max(wide_one.a, 0.01);
            let spot = fine_one.rgb / max(fine_one.a, 0.01) - c;
            known = min(wide_one.a, fine_one.a);
            c += spot * select(vec3f(g.detail.y), vec3f(g.detail.x), spot * g.detail.z > vec3f(0.0));
        }
        if g.outline.w > 0.0 && d > -g.outline.z * 2.0 {
            let beside = textureSampleLevel(clearer, smooth_, (at.xy + n * wide * 0.6 + margin) / look.frame.zw, 0.0);
            c = mix(c, beside.rgb / max(beside.a, 0.01), g.outline.w * beside.a * saturate(1.0 + d / (g.outline.z * 2.0)));
        }

        // Its tones.
        let bright = dot(c, eye);
        let level = g.range.x + (g.range.y - g.range.x) * bright * mix(1.0, g.range.z, bright);
        let ranged = saturate(level + (c - bright) * (g.tone.y + g.detail.w * bright));
        c = saturate(mix(vec3f(bright), c, g.tone.y));
        let wanted = dot(g.tint.rgb, eye);
        let far = c - dot(c, eye);
        let part = select((1.0 - wanted) / max(far, vec3f(1e-4)), wanted / max(-far, vec3f(1e-4)), far < vec3f(0.0));
        let even = min(wanted + far * min(1.0, min(part.x, min(part.y, part.z))), vec3f(g.tone.x));
        c = mix(c * g.tone.x, even, g.more.x);
        c = mix(c, ranged, g.range.w);
        c = mix(c, g.tint.rgb, 1.0 - (1.0 - g.tint.a) * saturate(known));
        if g.form.w > 0.0 {
            c *= sqrt(min(1.0, g.form.w / max(dot(c * c, eye), 1e-4)));
        }

        // The light on the rim.
        var lit = 0.25 + 0.75 * select(0.55 * face * face, face * face, face > 0.0);
        lit = mix(lit, abs(face * face * face) * select(0.85, 1.0, face > 0.0), g.form.y);
        let near = saturate(1.0 + d / max(g.more.z, 1.0));
        let off = (d + 1.1) / 0.9;
        let rim = (exp(-off * off) + 0.16 * near * near) * lit * g.shape.w;
        c = mix(mix(c, vec3f(1.0), saturate(rim)), saturate(c + rim), g.more.w);
        c += (fract(sin(dot(floor(at.xy), vec2f(12.9898, 78.233))) * 43758.5453) - 0.5) * g.more.y;
        if i == 0 {
            // Not every desktop rounds the window, so its corners show what is behind it. (Only here: Windows cuts them off.)
            let behind = textureSampleLevel(clearer, smooth_, (at.xy + margin) / look.frame.zw, 0.0);
            c = mix(c, behind.rgb / max(behind.a, 0.01), behind.a * saturate(d + 0.5));
        }
        whole = mix(whole, c, cover);
    }
    return vec4f(whole, 1.0);
}
