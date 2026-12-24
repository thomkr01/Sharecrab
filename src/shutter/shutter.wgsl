// The shutter of shutter.hlsl for Linux: the same steps with the same numbers. What the values mean
// stands there. A change goes into both files.

struct Pose {
    frame: vec4f,
    blades: vec4f,
    place: vec4f,
    card: vec4f,
    lean: vec4f,
    loading: vec4f,
    glow: array<vec4f, 2>,
    lit: array<vec4f, 6>,
    shade: array<vec4f, 6>,
}

@group(0) @binding(0) var<uniform> pose: Pose;
@group(0) @binding(1) var turning: texture_2d<f32>;
@group(0) @binding(2) var smooth_: sampler;

const R = 70.0;
const PI = 3.14159265;
const RISE = 0.10;
const BEND = 20.0;
const LONG = 75.0;
const LIP = 6.0;
const THICK = 4.5;
const VIEW = 1800.0;

@vertex
fn whole(@builtin(vertex_index) id: u32) -> @builtin(position) vec4f {
    return vec4f(select(-1.0, 3.0, id == 1), select(1.0, -3.0, id == 2), 0.0, 1.0);
}

fn leant(off: vec2f, z: f32) -> vec2f {
    let at = off - vec2f(pose.lean.x * pose.lean.w, -pose.lean.z) * z;
    return vec2f((at.x - at.y * pose.lean.x * pose.lean.z / pose.lean.w) / pose.lean.y, at.y / pose.lean.w);
}

fn height(d: f32) -> f32 {
    let x = clamp(d / LONG, -0.25, 1.0);
    return d * RISE + BEND * x * (1.0 - x);
}

fn hash(p: vec2f) -> f32 {
    return fract(sin(dot(p, vec2f(127.1, 311.7))) * 43758.5453);
}

fn noise(p: vec2f) -> f32 {
    let i = floor(p);
    var f = p - i;
    f = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), f.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), f.x), f.y);
}

fn neutral(light: vec3f) -> vec3f {
    let x = min(light.r, min(light.g, light.b));
    let c = light - select(0.04, x - 6.25 * x * x, x < 0.08);
    let p = max(c.r, max(c.g, c.b));
    if p < 0.76 {
        return c;
    }
    let n = 1.0 - 0.24 * 0.24 / (p + 0.24 - 0.76);
    let g = 1.0 - 1.0 / (0.15 * (p - n) + 1.0);
    return mix(c * n / p, vec3f(n), g);
}

fn lamp(P: vec3f, N: vec3f, V: vec3f, base: vec3f, rough: f32, at: vec3f, power: f32, wide: f32) -> vec3f {
    var L = at - P;
    let far2 = dot(L, L);
    L /= sqrt(far2);
    let n = max(dot(N, L), 0.0);
    let face = max(dot(normalize(at), L), 0.0);
    let E = power / PI * n * face / far2;
    let H = normalize(L + V);
    let a = clamp(rough * rough + wide, 0.0, 1.0);
    let nh = max(dot(N, H), 0.0);
    let nv = max(dot(N, V), 0.05);
    let q = nh * nh * (a * a - 1.0) + 1.0;
    let D = a * a / (PI * q * q);
    let k = a / 2.0;
    let G = 1.0 / ((n * (1.0 - k) + k) * (nv * (1.0 - k) + k)) / 4.0;
    let f = pow(1.0 - max(dot(H, V), 0.0), 5.0);
    let F0 = mix(vec3f(0.04), base, 0.55);
    let F = F0 + (1.0 - F0) * f;
    let ca = 0.02 + wide;
    let cq = nh * nh * (ca * ca - 1.0) + 1.0;
    let coat = ca * ca / (PI * cq * cq) * 0.25 * (0.04 + 0.96 * f) * 0.5;
    return E * (base * 0.45 / PI + F * D * G + coat);
}

struct Seen {
    colour: vec4f,
    near: f32,
}

fn seen(px: vec2f) -> Seen {
    let far = pose.blades.x;
    let sixth = pose.blades.w;
    let ray = (px - pose.place.xy) / (pose.frame.z * VIEW);
    var result = Seen(vec4f(0.0), 1e5);
    if length(ray) * far > R * 1.3 {
        return result;
    }
    let a = R * sin(radians(pose.blades.z));
    let pin = degrees(acos(a / R));
    let zero = 63.98 - pin + pose.blades.y;
    // Pixels of the screen for one unit at the blades.
    let k = pose.frame.z * VIEW / far;
    var top = -1e5;
    var blade = 0;
    var way = vec2f(0.0);
    var edge_way = vec2f(0.0);
    var at = vec3f(0.0);
    var deep = 0.0;
    var over_edge = 0.0;
    var is_side = false;
    for (var i = 0; i < 6; i++) {
        if i == 5 && sixth <= 0.0 {
            continue;
        }
        let last = select(0.0, 1.0 - sixth, i == 5);
        let low = -7.0 * last;
        let b0 = radians(zero + 60.0 * f32(i) - 30.0 - 60.0 * last);
        let b1 = b0 + PI / 3.0;
        let n0 = vec2f(cos(b0), sin(b0));
        let n1 = vec2f(cos(b1), sin(b1));
        var z = low;
        var p = vec2f(0.0);
        var d = 0.0;
        for (var j = 0; j < 4; j++) {
            p = leant(ray * (far - z), z);
            d = a - dot(p, n0);
            z = low + height(max(d, -LIP));
        }
        let edge = dot(p, n1) - a;
        let rim = R - length(p);
        let least = select(-LIP, 0.0, i == 0 && sixth < 1.0);
        let on = edge > 0.0 && rim > 0.0 && d > least;
        let q = leant(ray * (far - z + THICK), z - THICK);
        let edge_q = dot(q, n1) - a;
        let rim_q = R - length(q);
        let side = !on && edge_q > 0.0 && rim_q > 0.0 && d > 0.0;
        result.near = min(result.near, k * min(min(abs(edge), abs(rim)), min(min(abs(edge_q), abs(rim_q)), min(abs(d - least), abs(d)))));
        // A side is seen only where no blade lies in front of it.
        let level = select(z, z - 1e3, side);
        if !(on || side) || level < top {
            continue;
        }
        top = level;
        blade = i;
        way = n0;
        edge_way = n1;
        at = vec3f(p, z);
        deep = d;
        over_edge = edge;
        is_side = side;
    }
    if top == -1e5 {
        return result;
    }
    let first = blade == 0;
    let lone = first && sixth < 1.0;
    let part = select(clamp(deep / 26.0, 0.0, 1.0), mix(1.0, clamp(deep / 26.0, 0.0, 1.0), sixth), first);
    let shade = pose.shade[blade].rgb;
    let base = select(mix(shade, pose.lit[blade].rgb, smoothstep(0.35, 1.0, part)), mix(shade * 0.45, shade, smoothstep(0.0, 0.35, part)), part < 0.35);
    let x = clamp(deep / LONG, 0.0, 1.0);
    let slope = RISE + BEND / LONG * (1.0 - 2.0 * x);
    let up = -way;
    var N = normalize(vec3f(-up * slope, 1.0));
    let run = vec2f(-up.y, up.x);
    let g = vec2f(dot(at.xy, run) * 0.044, deep * 3.5) + f32(blade) * 7.3;
    let grain = (noise(g) - 0.5 + (noise(g * vec2f(2.0, 2.1)) - 0.5) * 0.5) * (1.0 - smoothstep(150.0, 420.0, far));
    N = normalize(N + vec3f(up, 0.0) * grain * 0.055);
    if is_side {
        N = normalize(vec3f(-edge_way, 0.12));
    } else {
        N = normalize(N - vec3f(edge_way, 0.0) * (1.0 - smoothstep(0.0, 0.9, over_edge)) * 0.45);
    }
    // The lights were placed with y going up.
    N.y = -N.y;
    let P = vec3f(at.x, -at.y, at.z);
    let V = normalize(vec3f(0.0, 0.0, far) - P);
    let rough = 0.35 + grain * 0.1;
    // The shadow that the blade above it throws from the first light.
    let K = normalize(vec3f(-200.0, 300.0, 240.0) - P);
    let over = dot(vec2f(K.x, -K.y) / K.z, way);
    let wide = max(over, 0.0) * height(min(length(at.xy) * 0.8, 60.0));
    let sun = select(mix(1.0, smoothstep(wide * 0.55 - 0.5, wide * 1.35 + 1.5, deep), step(0.02, over)), 1.0, lone);
    let open = mix(1.0, mix(0.35, 1.0, smoothstep(0.0, 14.0, deep)), select(1.0, sixth, first));
    var c = lamp(P, N, V, base, rough, vec3f(-200.0, 300.0, 240.0), 2.6e6, 0.16) * sun;
    c += lamp(P, N, V, base, rough, vec3f(290.0, 110.0, 80.0), 9e5, 0.20) * open;
    c += lamp(P, N, V, base, rough, vec3f(-240.0, -230.0, 150.0), 6e5, 0.18) * open;
    c += vec3f(0.17, 0.18, 0.19) * (base * 0.9 + 0.03) * open;
    if is_side {
        c += pose.place.z * vec3f(0.45, 0.9, 1.0) * (base * 0.6 + 0.25) * 0.8;
    }
    let toned = max(neutral(max(c * 0.98, vec3f(0.0))), vec3f(0.0));
    let screen = select(1.055 * pow(max(toned, vec3f(1e-6)), vec3f(1.0 / 2.4)) - 0.055, 12.92 * toned, toned < vec3f(0.0031308));
    result.colour = vec4f(screen, 1.0);
    return result;
}

// All that is over the middle of this pixel, smooth at the edges.
fn blades(px: vec2f) -> vec4f {
    let middle = seen(px);
    if middle.near > 1.5 {
        return middle.colour;
    }
    var sum = middle.colour;
    for (var i = 0; i < 9; i++) {
        if i != 4 {
            sum += seen(px + (vec2f(f32(i % 3), f32(i / 3)) - 1.0) / 3.0).colour;
        }
    }
    return sum / 9.0;
}

fn card_at(px: vec2f) -> vec3f {
    let size = pose.card.zw - pose.card.xy;
    let k = max(size.x / 1600.0, size.y / 520.0);
    let p = (px - (pose.card.xy + pose.card.zw) / 2.0) / k + vec2f(800.0, 260.0);
    let slant = vec2f(1600.0, 520.0);
    let along = saturate(dot(p, slant) / dot(slant, slant)) * 2.0;
    var c = select(mix(vec3f(16.0, 22.0, 31.0), vec3f(10.0, 13.0, 20.0), along - 1.0), mix(vec3f(27.0, 36.0, 51.0), vec3f(16.0, 22.0, 31.0), along), along < 1.0) / 255.0;
    c = mix(c, pose.glow[0].rgb, 0.38 * saturate(1.0 - distance(p, vec2f(330.0, 120.0)) / 560.0));
    return mix(c, pose.glow[1].rgb, 0.36 * saturate(1.0 - distance(p, vec2f(1260.0, 420.0)) / 600.0));
}

@fragment
fn shutter(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let middle = (pose.card.xy + pose.card.zw) / 2.0;
    let size = (pose.card.zw - pose.card.xy) / 2.0;
    let past = abs(at.xy - middle) - size + pose.frame.w;
    let inside = saturate(0.5 - (length(max(past, vec2f(0.0))) + min(max(past.x, past.y), 0.0) - pose.frame.w));
    if inside <= 0.0 {
        return vec4f(0.0);
    }
    let px = at.xy - pose.frame.xy / 2.0;
    let off = px - pose.place.xy;
    var c = blades(px);
    let covered = saturate(pose.loading.z - length(off));
    if pose.loading.y > 0.0 {
        var seen_ = vec4f(0.0);
        if max(abs(off.x), abs(off.y)) < pose.loading.x {
            seen_ = textureSampleLevel(turning, smooth_, off / pose.loading.x / 2.0 + 0.5, 0.0);
        }
        c = mix(c, seen_ * covered, pose.loading.y);
    }
    let solid = max(pose.place.w, covered);
    if solid > 0.0 {
        c += vec4f(card_at(at.xy), 1.0) * solid * (1.0 - c.a);
    }
    return c * inside;
}
