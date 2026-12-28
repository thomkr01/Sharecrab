//! Which colours a GIF gets, and which of them a pixel becomes.

use super::{Bin, Scene, COLOURS, MOST};

/// Colours are compared where equal distances look about equally different: a little brighter
/// than the screen's own scale, green counting most, then red, then blue.
fn space(c: [f32; 3]) -> [f32; 3] {
    let v = |x: f32, w: f32| (x / 255.0).powf(1.2) * w;
    [v(c[0], 0.6), v(c[1], 1.0), v(c[2], 0.5)]
}

fn unspace(p: [f32; 3]) -> [u8; 3] {
    let v = |x: f32, w: f32| ((x / w).max(0.0).powf(1.0 / 1.2) * 255.0).round().clamp(0.0, 255.0) as u8;
    [v(p[0], 0.6), v(p[1], 1.0), v(p[2], 0.5)]
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

/// Below 1: big plain areas count less than proportionally, so small details keep their colours.
const COUNT_POWER: f32 = 0.85;

/// A colour's place and how much it counts.
type Point = ([f32; 3], f32);

fn points(s: &Scene) -> Vec<Point> {
    if let Some(e) = &s.exact {
        return e
            .iter()
            .map(|(c, n)| {
                let [b, g, r, _] = c.to_le_bytes();
                (space([r as f32, g as f32, b as f32]), (*n as f32).powf(COUNT_POWER))
            })
            .collect();
    }
    s.bins
        .iter()
        .map(|b| {
            let n = b.n as f32;
            (space([b.sum[0] as f32 / n, b.sum[1] as f32 / n, b.sum[2] as f32 / n]), n.powf(COUNT_POWER))
        })
        .collect()
}

fn merge(a: &Scene, b: &Scene) -> Scene {
    let mut map: std::collections::HashMap<u32, Bin> = a.bins.iter().map(|b| (b.place, *b)).collect();
    for n in &b.bins {
        let m = map.entry(n.place).or_insert(Bin { place: n.place, ..Default::default() });
        m.n += n.n;
        for c in 0..3 {
            m.sum[c] += n.sum[c];
        }
        if n.votes > m.votes {
            m.cand = n.cand;
            m.votes = n.votes;
        }
    }
    let exact = match (&a.exact, &b.exact) {
        (Some(x), Some(y)) => {
            let mut m: std::collections::BTreeMap<u32, u64> = x.iter().copied().collect();
            for (c, n) in y {
                *m.entry(*c).or_default() += n;
            }
            (m.len() <= MOST).then(|| m.into_iter().collect())
        }
        _ => None,
    };
    let mut bins: Vec<Bin> = map.into_values().collect();
    bins.sort_unstable_by_key(|b| b.place);
    Scene { bins, exact }
}

fn error(pal: &[[u8; 3]], pts: &[Point]) -> f64 {
    let near = Nearest::new(pal);
    let (mut e, mut w) = (0f64, 0f64);
    for (p, n) in pts {
        e += near.find(*p).1 as f64 * *n as f64;
        w += *n as f64;
    }
    e / w.max(1.0)
}

/// The colours of a recording, chosen for one scene after the other. Those that were chosen stay once
/// there are two scenes, so that pictures can be written with them at once.
#[derive(Default)]
pub(super) struct Palettes {
    pub all: Vec<Vec<[u8; 3]>>,
    /// Which one each scene uses.
    of: Vec<usize>,
    /// All that uses the newest one so far.
    group: Option<Scene>,
}

impl Palettes {
    /// The colours of this scene, if they are chosen.
    pub fn of(&self, scene: usize) -> Option<usize> {
        self.of.get(scene).copied()
    }

    /// Of how many scenes they are chosen.
    pub fn stretches(&self) -> usize {
        self.of.len()
    }

    /// One palette for as many scenes as it serves well.
    pub fn add(&mut self, s: &Scene) {
        let own = palette(s);
        // Sharing is fine while a scene isn't visibly worse for it.
        let serves = |shared: &[[u8; 3]], own: &[[u8; 3]], s: &Scene| {
            let pts = points(s);
            error(shared, &pts) <= error(own, &pts) * 1.1 + 2e-6
        };
        let (group, new) = match (self.group.take(), self.all.last()) {
            (Some(g), Some(newest)) => {
                let both = merge(&g, s);
                // (So few are all kept exactly.)
                let few = both.exact.as_ref().is_some_and(|e| e.len() <= COLOURS);
                if if few { own.iter().all(|c| newest.contains(c)) } else { serves(newest, &own, s) } {
                    (both, None)
                } else {
                    // One for this scene and those before it: more of what comes is served by it.
                    let shared = palette(&both);
                    if self.of.len() == 1 && (few || serves(&shared, &own, s) && serves(&shared, newest, &g)) {
                        // (Nothing is written with the first ones yet.)
                        self.all.clear();
                    }
                    if few || serves(&shared, &own, s) { (both, Some(shared)) } else { (s.clone(), Some(own)) }
                }
            }
            _ => (s.clone(), Some(own)),
        };
        self.group = Some(group);
        self.all.extend(new);
        self.of.push(self.all.len() - 1);
    }
}

/// The colours (at most 255) that serve a scene best.
fn palette(s: &Scene) -> Vec<[u8; 3]> {
    let rgb = |c: u32| {
        let [b, g, r, _] = c.to_le_bytes();
        [r, g, b]
    };
    if let Some(e) = s.exact.as_ref().filter(|e| e.len() <= COLOURS) {
        let mut v: Vec<[u8; 3]> = e.iter().map(|(c, _)| rgb(*c)).collect();
        if v.is_empty() {
            v.push([0, 0, 0]);
        }
        return v;
    }
    let pts = points(s);
    // Plain areas (a window's background, a title bar) keep their exact colour.
    let total: u64 = s.bins.iter().map(|b| b.n).sum();
    let mut plain: Vec<(u64, u32)> = s.bins.iter().filter(|b| b.votes * 400 > total && b.votes * 2 > b.n).map(|b| (b.votes, b.cand)).collect();
    plain.sort_unstable_by(|a, b| b.cmp(a));
    plain.truncate(64);
    let fixed: Vec<[f32; 3]> = plain.iter().map(|(_, c)| space(rgb(*c).map(|v| v as f32))).collect();
    let mut centres = split(&pts, COLOURS - fixed.len());
    let rounds = if pts.len() > 80_000 { 5 } else { 12 };
    for _ in 0..rounds {
        let all: Vec<[f32; 3]> = fixed.iter().chain(&centres).copied().collect();
        let near = Nearest::of(&all);
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16);
        let part = pts.len().div_ceil(cores).max(1);
        let sums: Vec<Vec<[f64; 4]>> = std::thread::scope(|sc| {
            let jobs: Vec<_> = pts
                .chunks(part)
                .map(|c| {
                    let near = &near;
                    let k = all.len();
                    sc.spawn(move || {
                        let mut t = vec![[0f64; 4]; k];
                        for (p, n) in c {
                            let (i, _) = near.find(*p);
                            for a in 0..3 {
                                t[i][a] += p[a] as f64 * *n as f64;
                            }
                            t[i][3] += *n as f64;
                        }
                        t
                    })
                })
                .collect();
            jobs.into_iter().filter_map(|j| j.join().ok()).collect()
        });
        let mut moved = 0f32;
        for (k, c) in centres.iter_mut().enumerate() {
            let i = fixed.len() + k;
            let mut t = [0f64; 4];
            for s in &sums {
                for a in 0..4 {
                    t[a] += s[i][a];
                }
            }
            if t[3] > 0.0 {
                let n = [(t[0] / t[3]) as f32, (t[1] / t[3]) as f32, (t[2] / t[3]) as f32];
                moved = moved.max(dist(n, *c));
                *c = n;
            }
        }
        if moved < 1e-7 {
            break;
        }
    }
    let mut out: Vec<[u8; 3]> = plain.iter().map(|(_, c)| rgb(*c)).collect();
    out.extend(centres.iter().map(|c| unspace(*c)));
    out.sort_unstable();
    out.dedup();
    out
}

/// First guess: keep splitting the group whose colours differ most, along its widest direction.
fn split(pts: &[Point], k: usize) -> Vec<[f32; 3]> {
    struct Group {
        ids: Vec<u32>,
        mean: [f32; 3],
        axis: usize,
        spread: f64,
    }
    let make = |ids: Vec<u32>| -> Group {
        let (mut w, mut m, mut q) = (0f64, [0f64; 3], [0f64; 3]);
        for i in &ids {
            let (p, n) = pts[*i as usize];
            w += n as f64;
            for a in 0..3 {
                m[a] += p[a] as f64 * n as f64;
                q[a] += (p[a] as f64).powi(2) * n as f64;
            }
        }
        let w1 = w.max(1e-12);
        let var = [0, 1, 2].map(|a| (q[a] - m[a] * m[a] / w1).max(0.0));
        let axis = (0..3).max_by(|a, b| var[*a].total_cmp(&var[*b])).unwrap_or(0);
        Group { ids, mean: m.map(|v| (v / w1) as f32), axis, spread: var.iter().sum() }
    };
    let mut groups = vec![make((0..pts.len() as u32).collect())];
    while groups.len() < k {
        let Some(g) = (0..groups.len()).filter(|g| groups[*g].ids.len() > 1).max_by(|a, b| groups[*a].spread.total_cmp(&groups[*b].spread)) else { break };
        if groups[g].spread <= 0.0 {
            break;
        }
        let Group { ids, mean, axis, .. } = groups.swap_remove(g);
        let (a, b): (Vec<u32>, Vec<u32>) = ids.into_iter().partition(|i| pts[*i as usize].0[axis] <= mean[axis]);
        if a.is_empty() || b.is_empty() {
            // All in one place along every direction that matters: not worth more colours.
            let mut g = make(if a.is_empty() { b } else { a });
            g.spread = 0.0;
            groups.push(g);
            continue;
        }
        groups.push(make(a));
        groups.push(make(b));
    }
    groups.into_iter().map(|g| g.mean).collect()
}

/// Finds the closest colour (checked against every one; laid out so the processor does several
/// at once).
struct Nearest {
    x: Vec<f32>,
    y: Vec<f32>,
    z: Vec<f32>,
}

impl Nearest {
    fn new(pal: &[[u8; 3]]) -> Nearest {
        Self::of(&pal.iter().map(|c| space(c.map(|v| v as f32))).collect::<Vec<_>>())
    }

    fn of(c: &[[f32; 3]]) -> Nearest {
        Nearest { x: c.iter().map(|c| c[0]).collect(), y: c.iter().map(|c| c[1]).collect(), z: c.iter().map(|c| c[2]).collect() }
    }

    fn find(&self, p: [f32; 3]) -> (usize, f32) {
        let n = self.x.len();
        let mut d = [f32::MAX; 256];
        let (x, y, z) = (&self.x[..n], &self.y[..n], &self.z[..n]);
        for i in 0..n {
            let (a, b, c) = (x[i] - p[0], y[i] - p[1], z[i] - p[2]);
            d[i] = a * a + b * b + c * c;
        }
        let best = d[..n].iter().fold(f32::MAX, |a, b| a.min(*b));
        (d[..n].iter().position(|v| *v == best).unwrap_or(0), best)
    }
}

// ---------------------------------------------------------------- colours to indexes

/// The 8×8 ordered pattern, 0..64.
const BAYER: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// How strongly mixing two colours counts against how far apart they are (higher = less pattern).
/// Measured: 0.35 looked closest from further away but was further from the recording up close;
/// 0.85 is at least as close as the old per-frame colours either way.
const PATTERN_COST: f32 = 0.85;

pub(super) struct Mapper {
    near: Nearest,
    pub(super) rgb: Vec<u32>,
    dither: bool,
    cost: f32,
    exact: std::collections::HashMap<u32, u8>,
}

/// So many bits of answers: 1 MB for each thread while a GIF is written.
const KEPT: u32 = 17;

/// Answers kept for one thread and one palette: colour → (index, second index, how many of 64 places get the second).
pub(super) struct Cache(Vec<(u32, u8, u8, u8)>);

impl Mapper {
    pub(super) fn new(pal: &[[u8; 3]], dither: bool) -> Mapper {
        let rgb: Vec<u32> = pal.iter().map(|c| u32::from_le_bytes([c[0], c[1], c[2], 0])).collect();
        let exact = rgb.iter().enumerate().map(|(i, c)| (*c, i as u8)).collect();
        Mapper { near: Nearest::new(pal), rgb, dither, cost: PATTERN_COST, exact }
    }

    pub(super) fn cache(&self) -> Cache {
        Cache(vec![(u32::MAX, 0, 0, 0); 1 << KEPT])
    }

    #[inline]
    pub(super) fn pick(&self, cache: &mut Cache, c: [u8; 3], x: usize, y: usize) -> u8 {
        let key = u32::from_le_bytes([c[0], c[1], c[2], 0]);
        let slot = &mut cache.0[(key.wrapping_mul(0x9E37_79B1) >> (32 - KEPT)) as usize];
        if slot.0 != key {
            let (a, b, t) = self.mix(c, key);
            *slot = (key, a, b, t);
        }
        let (_, a, b, t) = *slot;
        if BAYER[y & 7][x & 7] < t { b } else { a }
    }

    /// The closest colour, and another to mix in (in `t` of 64 places) when that gets closer.
    fn mix(&self, c: [u8; 3], key: u32) -> (u8, u8, u8) {
        if let Some(i) = self.exact.get(&key) {
            return (*i, *i, 0);
        }
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2.
            return unsafe { self.mix_avx2(c) };
        }
        self.mix_any(c)
    }

    /// The same code, built for processors that do eight numbers at a time.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn mix_avx2(&self, c: [u8; 3]) -> (u8, u8, u8) {
        self.mix_any(c)
    }

    #[inline(always)]
    fn mix_any(&self, c: [u8; 3]) -> (u8, u8, u8) {
        let p = space(c.map(|v| v as f32));
        let (a, best) = self.near.find(p);
        // Less than about two steps of a channel away: no need.
        if !self.dither || best < 6e-5 {
            return (a as u8, a as u8, 0);
        }
        let n = self.near.x.len().min(256);
        let (x, y, z) = (&self.near.x[..n], &self.near.y[..n], &self.near.z[..n]);
        let o = [x[a], y[a], z[a]];
        let e = [p[0] - o[0], p[1] - o[1], p[2] - o[2]];
        // (All of them without a branch, and the best one after that: then several are done at once.)
        let (mut shares, mut costs) = ([0f32; 256], [f32::MAX; 256]);
        let (shares, costs) = (&mut shares[..n], &mut costs[..n]);
        let price = self.cost;
        for i in 0..n {
            let d = [x[i] - o[0], y[i] - o[1], z[i] - o[2]];
            let dd = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            // (Not a number for the colour itself, which then costs too much.)
            let t = (e[0] * d[0] + e[1] * d[1] + e[2] * d[2]) / dd;
            let t = if t > 0.5 { 0.5 } else { t };
            let left = [e[0] - t * d[0], e[1] - t * d[1], e[2] - t * d[2]];
            let k = left[0] * left[0] + left[1] * left[1] + left[2] * left[2] + price * t * (1.0 - t) * dd;
            shares[i] = t;
            costs[i] = if t > 0.0 && dd > 0.0 { k } else { f32::MAX };
        }
        let least = costs.iter().fold(best, |a, b| if *b < a { *b } else { a });
        match costs.iter().position(|k| *k == least && least < best) {
            Some(pick) => (a as u8, pick as u8, (shares[pick] * 64.0).round() as u8),
            None => (a as u8, a as u8, 0),
        }
    }
}
