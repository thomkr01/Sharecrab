//! Small drawing jobs on the graphics card for recordings: turning an HDR screen's picture into
//! the normal colours a video has, and laying the webcam's picture over it.
//!
//! HDR screens hand over linear light (scRGB, 1.0 = 80 nits). Everything normal programs draw sits
//! between black and the screen's "SDR white"; dividing by that and using the sRGB curve gives
//! back exactly the colours the programs drew. Only highlights brighter than SDR white don't fit
//! a normal video: they are either brought down to white keeping their hue (`Exact`), or the
//! upper brightness range is rolled off so their detail stays visible (`Bright`).

crate::every::every! {
    /// What to do with highlights brighter than a normal video can show.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
    pub enum HdrMode {
        /// `Bright` for fullscreen games, `Exact` for everything else.
        #[default]
        Auto,
        /// Normal programs look exactly right; highlights become white (or the full colour).
        Exact,
        /// Highlight detail stays; bright whites get a little darker.
        Bright,
    }
}

impl HdrMode {
    pub fn label(self) -> &'static str {
        match self {
            HdrMode::Auto => "Automatic (games: keep highlights, else exact colours)",
            HdrMode::Exact => "Exact desktop colours",
            HdrMode::Bright => "Keep bright highlights",
        }
    }
}

/// The numbers the conversion works with.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Tone {
    /// scRGB value to "1.0 = SDR white".
    pub scale: f32,
    /// The brightest the screen shows, in SDR whites.
    pub peak: f32,
    /// Where the roll-off starts (1 = none).
    pub knee: f32,
    pub pad: f32,
}

impl Tone {
    #[cfg(windows)]
    pub fn new(mode: HdrMode, game: bool, white_nits: f32, peak_nits: f32) -> Tone {
        let white = white_nits.clamp(80.0, 1000.0);
        let bright = mode == HdrMode::Bright || (mode == HdrMode::Auto && game);
        let peak = (peak_nits / white).clamp(1.0, 125.0);
        // Nothing can be brighter than SDR white: nothing to roll off.
        Tone { scale: 80.0 / white, peak, knee: if bright && peak > 1.02 { 0.75 } else { 1.0 }, pad: 0.0 }
    }

    /// For a picture of light values, where 1 is white: brighter ones up to `peak` keep their detail.
    pub fn picture(peak: f32) -> Tone {
        Tone { scale: 1.0, peak, knee: if peak > 1.02 { 0.75 } else { 1.0 }, pad: 0.0 }
    }

    /// The conversion of one linear colour, as the graphics card does it.
    pub fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        self.light(c).map(|v| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 })
    }

    /// The same, still as light: 0 to 1, where 1 is the brightest that is left.
    pub fn light(&self, c: [f32; 3]) -> [f32; 3] {
        let mut c = c.map(|v| (v * self.scale).max(0.0));
        let m = c[0].max(c[1]).max(c[2]);
        if self.knee < 1.0 {
            if m > self.knee {
                let s = 1.0 - self.knee;
                let (u, p) = ((m - self.knee) / s, (self.peak - self.knee) / s);
                let to = (self.knee + s * u * (1.0 + u / (p * p)) / (1.0 + u)).min(1.0);
                c = c.map(|v| v * to / m);
            }
        } else if m > 1.0 {
            c = c.map(|v| v / m);
        }
        c.map(|v| v.min(1.0))
    }
}

#[cfg(windows)]
const SHADERS: &str = r#"
Texture2D<float4> t : register(t0);
cbuffer P : register(b0) { float a0; float a1; float a2; float a3; };
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 p = float2((id << 1) & 2, id & 2);
    return float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
}
float4 tone(float4 pos : SV_Position) : SV_Target {
    float3 c = max(t.Load(int3(pos.xy, 0)).rgb * a0, 0);
    float m = max(c.r, max(c.g, c.b));
    if (a2 < 1) {
        if (m > a2) {
            float s = 1 - a2;
            float u = (m - a2) / s;
            float p = (a1 - a2) / s;
            c *= min(a2 + s * u * (1 + u / (p * p)) / (1 + u), 1) / m;
        }
    } else if (m > 1) {
        c /= m;
    }
    c = min(c, 1);
    float3 hi = 1.055 * pow(max(c, 0.003), 1 / 2.4) - 0.055;
    return float4(c <= 0.0031308 ? c * 12.92 : hi, 1);
}
// The video's colours: BT.709, 16-235, with half the colour detail (H.264's usual format). Colour
// samples sit on the left of each pixel pair and between two rows, where players expect them.
float4 luma(float4 pos : SV_Position) : SV_Target {
    float y = dot(t.Load(int3(pos.xy, 0)).rgb, float3(0.2126, 0.7152, 0.0722));
    return (16 + 219 * y) / 255;
}
float4 chroma(float4 pos : SV_Position) : SV_Target {
    uint w, h;
    t.GetDimensions(w, h);
    int2 p = int2(pos.xy) * 2;
    float3 c = 0;
    for (int dy = 0; dy < 2; dy++) {
        for (int dx = -1; dx <= 1; dx++) {
            int2 q = clamp(p + int2(dx, dy), 0, int2(w, h) - 1);
            c += t.Load(int3(q, 0)).rgb * (dx == 0 ? 0.25 : 0.125);
        }
    }
    float y = dot(c, float3(0.2126, 0.7152, 0.0722));
    return float4(128 + 224 * (c.b - y) / 1.8556, 128 + 224 * (c.r - y) / 1.5748, 0, 0) / 255;
}
float4 over(float4 pos : SV_Position) : SV_Target {
    return t.Load(int3(pos.xy - float2(a0, a1), 0));
}
"#;

/// From a video's colours back to the screen's.
#[derive(Clone, Copy)]
pub struct Yuv {
    low: i32,
    y: i32,
    rv: i32,
    gu: i32,
    gv: i32,
    bu: i32,
}

impl Yuv {
    /// `matrix` is H.264's number for the colour standard. A video that doesn't say which has the old
    /// one (BT.601) up to 576 rows, as players take it.
    pub fn new(matrix: u8, full: bool, h: u32) -> Yuv {
        let (kr, kb) = match matrix {
            1 => (0.2126, 0.0722),
            4 => (0.30, 0.11),
            5 | 6 => (0.299, 0.114),
            7 => (0.212, 0.087),
            9 | 10 => (0.2627, 0.0593),
            _ if h <= 576 => (0.299, 0.114),
            _ => (0.2126, 0.0722),
        };
        let (low, ys, cs) = if full { (0, 1.0, 1.0) } else { (16, 255.0 / 219.0, 255.0 / 224.0) };
        // 16.14 fixed point.
        let f = |v: f64| (v * 16384.0).round() as i32;
        let (r, b): (f64, f64) = (2.0 - 2.0 * kr, 2.0 - 2.0 * kb);
        Yuv { low, y: f(ys), rv: f(r * cs), gu: f(b * kb / (1.0 - kr - kb) * cs), gv: f(r * kr / (1.0 - kr - kb) * cs), bu: f(b * cs) }
    }

    /// The same for a shader: red, green and blue are the rows times (y, u, v, 1), all from 0 to 1.
    #[cfg(windows)]
    pub fn matrix(&self) -> [[f32; 4]; 3] {
        let f = |v: i32| v as f32 / 16384.0;
        let (low, mid) = (self.low as f32 / 255.0, 128.0 / 255.0);
        [(0, self.rv), (-self.gu, -self.gv), (self.bu, 0)].map(|(u, v)| [f(self.y), f(u), f(v), -low * f(self.y) - mid * (f(u) + f(v))])
    }

    /// One row as B,G,R,X: `y` has a value for each pixel, `u` and `v` one for each two.
    pub fn row(&self, y: &[u8], u: &[u8], v: &[u8], out: &mut [u8]) {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2.
            return unsafe { self.row_avx2(y, u, v, out) };
        }
        self.row_any(y, u, v, out)
    }

    /// A whole picture `w` wide as B,G,R,X, on all cores. For an odd width or height the last colour is for one.
    pub fn picture(&self, w: usize, y: &[u8], u: &[u8], v: &[u8]) -> Vec<u8> {
        let (h, half) = (y.len() / w.max(1), w.div_ceil(2));
        let mut bgrx = vec![0; w * h * 4];
        crate::cores::rows(&mut bgrx, w * 4, |first, part| {
            let mut wide = vec![0; if w % 2 == 0 { 0 } else { half * 8 }];
            for (n, out) in (first..).zip(part.chunks_exact_mut(w * 4)) {
                let (y, c) = (&y[n * w..][..w], n / 2 * half);
                let (u, v) = (&u[c..][..half], &v[c..][..half]);
                if w % 2 == 0 {
                    self.row(y, u, v, out);
                } else {
                    self.row(&[y, &y[w - 1..]].concat(), u, v, &mut wide);
                    out.copy_from_slice(&wide[..w * 4]);
                }
            }
        });
        bgrx
    }

    /// The same code, built for processors that do eight pixels at a time.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn row_avx2(&self, y: &[u8], u: &[u8], v: &[u8], out: &mut [u8]) {
        self.row_any(y, u, v, out)
    }

    #[inline(always)]
    fn row_any(&self, y: &[u8], u: &[u8], v: &[u8], out: &mut [u8]) {
        let clip = |v: i32| ((v + 8192) >> 14).clamp(0, 255) as u8;
        for (((o, y), u), v) in out.chunks_exact_mut(8).zip(y.chunks_exact(2)).zip(u).zip(v) {
            let (u, v) = (*u as i32 - 128, *v as i32 - 128);
            let (r, g, b) = (self.rv * v, self.gu * u + self.gv * v, self.bu * u);
            for (o, y) in o.chunks_exact_mut(4).zip(y) {
                let l = (*y as i32 - self.low) * self.y;
                o.copy_from_slice(&[clip(l + b), clip(l - g), clip(l + r), 255]);
            }
        }
    }
}

/// The size of a picture after `turn` quarter turns.
pub fn turned_size((w, h): (u32, u32), turn: u8) -> (u32, u32) {
    if turn % 2 == 1 { (h, w) } else { (w, h) }
}

/// A picture of 4-byte pixels at another size.
pub fn stretched(px: Vec<u8>, (w, h): (u32, u32), to: (u32, u32)) -> Result<Vec<u8>, String> {
    if (w, h) == to {
        return Ok(px);
    }
    let img = image::RgbaImage::from_raw(w, h, px).ok_or("bad picture")?;
    Ok(crate::shrink::resize(&img, to.0, to.1, image::imageops::FilterType::Lanczos3).into_raw())
}

/// Cut 4-byte pixels to an area.
pub fn cut(px: Vec<u8>, w: u32, area: (u32, u32, u32, u32)) -> Vec<u8> {
    let (x, y, cw, ch) = area;
    if x == 0 && y == 0 && cw == w && px.len() == (cw * ch * 4) as usize {
        return px;
    }
    let mut out = Vec::with_capacity((cw * ch * 4) as usize);
    for row in y..y + ch {
        let at = ((row * w + x) * 4) as usize;
        out.extend_from_slice(&px[at..at + (cw * 4) as usize]);
    }
    out
}

/// A picture of 4-byte pixels at another size: all of it is seen, with black beside it when the
/// shape is another one. (Some videos change the size of their pictures, what's made of them can't.)
pub fn fit(px: Vec<u8>, (w, h): (u32, u32), to: (u32, u32)) -> Result<Vec<u8>, String> {
    if (w, h) == to {
        return Ok(px);
    }
    let k = (to.0 as f64 / w as f64).min(to.1 as f64 / h as f64);
    // (Two pixels less than all of a side is how sizes are rounded.)
    let side = |v: u32, most: u32| Some((v as f64 * k).round() as u32).filter(|s| s + 2 < most).unwrap_or(most).max(1);
    let size = (side(w, to.0), side(h, to.1));
    let px = stretched(px, (w, h), size)?;
    if size == to {
        return Ok(px);
    }
    let ((w, h), img) = (size, image::RgbaImage::from_raw(size.0, size.1, px).ok_or("bad picture")?);
    let mut all = image::RgbaImage::from_pixel(to.0, to.1, image::Rgba([0, 0, 0, 255]));
    image::imageops::replace(&mut all, &img, ((to.0 - w) / 2).into(), ((to.1 - h) / 2).into());
    Ok(all.into_raw())
}

/// Added to a number of quarter turns: the picture is mirrored (left is right) before it's turned.
pub const MIRRORED: u8 = 4;

/// A picture of 4-byte pixels, `w` wide, after 0 to 3 quarter turns to the right (and `MIRRORED`).
pub fn turned(px: Vec<u8>, w: usize, turn: u8) -> Vec<u8> {
    if turn == 0 { px } else { turned_from(&px, w, turn) }
}

/// The same from a picture that stays.
pub fn turned_from(px: &[u8], w: usize, turn: u8) -> Vec<u8> {
    let h = px.len() / 4 / w.max(1);
    if px.is_empty() {
        return Vec::new();
    }
    // Where a pixel comes from.
    let (right, bottom) = (w as isize - 1, h as isize - 1);
    let from = |x: isize, y: isize| {
        let (column, line) = match turn % MIRRORED {
            1 => (y, bottom - x),
            2 => (right - x, bottom - y),
            3 => (right - y, x),
            _ => (x, y),
        };
        line * w as isize + if turn < MIRRORED { column } else { right - column }
    };
    // The first one, and how far from there the next one and the next row are.
    let first = from(0, 0);
    let (next, row, wide) = (from(1, 0) - first, from(0, 1) - first, if turn % 2 == 0 { w } else { h });
    let mut out = vec![0; px.len()];
    // In blocks: one long column after the other would leave the processor's cache each time.
    const BLOCK: usize = 32;
    // (Up to full HD, one core is done before others have started.)
    crate::cores::rows_on((px.len() >> 23).min(crate::cores::MOST), &mut out, wide * 4, |top, part| {
        for (n, rows) in part.chunks_mut(wide * 4 * BLOCK).enumerate() {
            for left in (0..wide).step_by(BLOCK) {
                for (y, line) in rows.chunks_exact_mut(wide * 4).enumerate() {
                    let mut from = first + (top + n * BLOCK + y) as isize * row + left as isize * next;
                    for to in line[left * 4..(left + BLOCK).min(wide) * 4].chunks_exact_mut(4) {
                        to.copy_from_slice(&px[from as usize * 4..][..4]);
                        from += next;
                    }
                }
            }
        }
    });
    out
}

/// The same conversion by the processor (top-down B,G,R,X in, NV12 out), for PCs where the
/// graphics card can't.
pub fn to_nv12(px: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::new();
    to_nv12_in(px, w, h, &mut out);
    out
}

/// The same in a buffer that can be used again.
pub fn to_nv12_in(px: &[u8], w: usize, h: usize, out: &mut Vec<u8>) {
    out.resize(w * h + w * (h / 2), 0);
    let (ys, uvs) = out.split_at_mut(w * h);
    // One core is too slow for 4K at 60 pictures a second, so two make half of the picture each.
    if w * h > 4_000_000 {
        let half = h / 4 * 2;
        let ((y1, y2), (uv1, uv2)) = (ys.split_at_mut(w * half), uvs.split_at_mut(w * half / 2));
        std::thread::scope(|s| {
            s.spawn(|| nv12_rows(px, w, half, y1, uv1));
            nv12_rows(&px[w * half * 4..], w, h - half, y2, uv2);
        });
    } else {
        nv12_rows(px, w, h, ys, uvs);
    }
}

/// The same for an even number of a picture's rows, into their places in its two planes.
pub fn nv12_rows(px: &[u8], w: usize, h: usize, ys: &mut [u8], uvs: &mut [u8]) {
    let (px, ys, uvs) = (&px[..w * h * 4], &mut ys[..w * h], &mut uvs[..h / 2 * w]);
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has AVX2.
        return unsafe { nv12_avx2(px, w, h, ys, uvs) };
    }
    nv12_any(px, w, h, ys, uvs, 0)
}

/// What red, green and blue give to the brightness, to U and to V, in 16.16 fixed point. (U and V are for
/// four pixels added up with their neighbours, eight parts in all, so theirs are divided by 8.)
fn nv12_parts() -> [[i32; 3]; 3] {
    let y = 219.0 / 255.0;
    let c = 224.0 / 255.0 / 8.0;
    [
        [0.2126 * y, 0.7152 * y, 0.0722 * y],
        [-0.2126 / 1.8556 * c, -0.7152 / 1.8556 * c, (1.0 - 0.0722) / 1.8556 * c],
        [(1.0 - 0.2126) / 1.5748 * c, -0.7152 / 1.5748 * c, -0.0722 / 1.5748 * c],
    ]
    .map(|parts| parts.map(|v: f64| (v * 65536.0).round() as i32))
}

/// The conversion for processors that do eight pixels at a time. Brightness and colours are made in one go, because
/// a large picture takes long to come out of the memory.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn nv12_avx2(px: &[u8], w: usize, h: usize, ys: &mut [u8], uvs: &mut [u8]) {
    use std::arch::x86_64::*;
    let whole = w / 8 * 8;
    // SAFETY: each of them reads or writes just the bytes of the array it gets.
    let pixels = |from: &[u8; 32]| unsafe { _mm256_loadu_si256(from.as_ptr().cast()) };
    let sums = |from: &[i32]| unsafe { _mm256_loadu_si256(from[..8].as_ptr().cast()) };
    let keep = |to: &mut [i32; 8], v| unsafe { _mm256_storeu_si256(to.as_mut_ptr().cast(), v) };
    let write = |to: &mut [u8; 8], v| unsafe { _mm_storel_epi64(to.as_mut_ptr().cast(), v) };
    // Blue and red share a number, green has its own. Green's part of the brightness is too large for one half
    // of a number, so it is in both.
    let two = |low: i32, high: i32| _mm256_set1_epi32(high << 16 | low & 0xFFFF);
    let [y, u, v] = nv12_parts();
    let (y_br, y_g) = (two(y[2], y[0]), two(y[1] / 2, y[1] - y[1] / 2));
    let [(u_br, u_g), (v_br, v_g)] = [u, v].map(|c| (two(c[2], c[0]), two(c[1], 0)));
    let (y_more, c_more) = (_mm256_set1_epi32((16 << 16) + 32768), _mm256_set1_epi32((128 << 16) + 32768));
    let split = |p| (_mm256_and_si256(p, _mm256_set1_epi32(0xFF00FF)), _mm256_and_si256(_mm256_srli_epi32::<8>(p), _mm256_set1_epi32(0xFF)));
    let add = |a, b, c| _mm256_add_epi32(_mm256_add_epi32(a, b), c);
    let bright = |(br, g)| {
        let y = add(_mm256_madd_epi16(br, y_br), _mm256_madd_epi16(_mm256_or_si256(g, _mm256_slli_epi32::<16>(g)), y_g), y_more);
        let y = _mm256_srli_epi32::<16>(y);
        let y = _mm_packs_epi32(_mm256_castsi256_si128(y), _mm256_extracti128_si256::<1>(y));
        _mm_packus_epi16(y, y)
    };
    // Two rows added up, with the pixel left of the first one before them, and room after the last.
    let (mut brs, mut gs) = (vec![0i32; whole + 2], vec![0i32; whole + 2]);
    for ((rows, ys), uvs) in px.chunks_exact(w * 8).zip(ys.chunks_exact_mut(w * 2)).zip(uvs.chunks_exact_mut(w)) {
        let (top, low) = rows.split_at(w * 4);
        let (y_top, y_low) = ys.split_at_mut(w);
        let ins = top.as_chunks().0.iter().zip(low.as_chunks().0);
        let outs = y_top.as_chunks_mut().0.iter_mut().zip(y_low.as_chunks_mut().0);
        let added = brs[1..].as_chunks_mut().0.iter_mut().zip(gs[1..].as_chunks_mut().0);
        for (((top, low), (y_top, y_low)), (br, g)) in ins.zip(outs).zip(added) {
            let (top, low) = (split(pixels(top)), split(pixels(low)));
            write(y_top, bright(top));
            write(y_low, bright(low));
            keep(br, _mm256_add_epi32(top.0, low.0));
            keep(g, _mm256_add_epi32(top.1, low.1));
        }
        (brs[0], gs[0]) = (brs[1], gs[1]);
        for (n, to) in uvs[..whole].as_chunks_mut().0.iter_mut().enumerate() {
            let of = |all: &[i32]| {
                let all: &[i32; 10] = all[n * 8..].first_chunk().expect("there is room after the last");
                let (left, here, right) = (sums(&all[..8]), sums(&all[1..9]), sums(&all[2..]));
                add(left, right, _mm256_slli_epi32::<1>(here))
            };
            let (br, g) = (of(&brs), of(&gs));
            let colour = |c_br, c_g| _mm256_srai_epi32::<16>(add(_mm256_madd_epi16(br, c_br), _mm256_madd_epi16(g, c_g), c_more));
            // Only every second place counts: V comes into the ones between.
            let both = _mm256_blend_epi32::<0xAA>(colour(u_br, u_g), _mm256_slli_epi64::<32>(colour(v_br, v_g)));
            let both = _mm_packs_epi32(_mm256_castsi256_si128(both), _mm256_extracti128_si256::<1>(both));
            write(to, _mm_packus_epi16(both, both));
        }
    }
    // The pixels that are left at the right, and the last row of an odd number.
    let even = h / 2 * 2;
    if whole < w && even > 0 {
        nv12_any(px, w, even, &mut ys[..w * even], uvs, whole);
    }
    if even < h {
        nv12_any(&px[w * even * 4..], w, 1, &mut ys[w * even..], &mut [], 0);
    }
}

/// The conversion for every processor, from column `from` on, which is an even one.
#[inline(always)]
fn nv12_any(px: &[u8], w: usize, h: usize, ys: &mut [u8], uvs: &mut [u8], from: usize) {
    let [y, u, v] = nv12_parts();
    for (ys, px) in ys.chunks_exact_mut(w).zip(px.chunks_exact(w * 4)) {
        for (to, p) in ys[from..].iter_mut().zip(px[from * 4..].chunks_exact(4)) {
            *to = ((p[2] as i32 * y[0] + p[1] as i32 * y[1] + p[0] as i32 * y[2] + (16 << 16) + 32768) >> 16) as u8;
        }
    }
    for (j, line) in uvs.chunks_exact_mut(w).enumerate() {
        let rows = [&px[j * 2 * w * 4..][..w * 4], &px[(j * 2 + 1).min(h - 1) * w * 4..][..w * 4]];
        for (i, o) in line.chunks_exact_mut(2).enumerate().skip(from / 2) {
            let x = i * 2;
            let mut s = [0i32; 3];
            for row in rows {
                for (q, k) in [(x.saturating_sub(1), 1), (x, 2), (x + 1, 1)] {
                    let p = &row[q * 4..][..3];
                    s[0] += p[2] as i32 * k;
                    s[1] += p[1] as i32 * k;
                    s[2] += p[0] as i32 * k;
                }
            }
            let m = |k: &[i32; 3]| ((s[0] * k[0] + s[1] * k[1] + s[2] * k[2] + (128 << 16) + 32768) >> 16).clamp(0, 255) as u8;
            o[0] = m(&u);
            o[1] = m(&v);
        }
    }
}

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use super::*;
    use windows::core::{s, Interface, PCSTR};
    use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCOMPILE_SKIP_OPTIMIZATION};
    use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    pub struct Painter {
        device: ID3D11Device,
        ctx: ID3D11DeviceContext,
        lock: Option<ID3D11Multithread>,
        vs: ID3D11VertexShader,
        tone: ID3D11PixelShader,
        over: ID3D11PixelShader,
        luma: ID3D11PixelShader,
        chroma: ID3D11PixelShader,
        params: ID3D11Buffer,
        blend: ID3D11BlendState,
        /// The HDR picture, copied from the screen's own (which may not be usable as an input).
        hdr: Option<(ID3D11Texture2D, u32, u32)>,
        /// Pictures laid over frames: the webcam's (0) and the pointer's ring (1).
        cam: [Option<(ID3D11Texture2D, u32, u32)>; 2],
    }

    /// One shader of this source, compiled.
    pub fn compile(source: &str, entry: PCSTR, target: PCSTR) -> Result<Vec<u8>, String> {
        compile_as(source, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3)
    }

    /// For a large shader, in a third of the time: only the graphics driver makes it fast then.
    pub fn compile_soon(source: &str, entry: PCSTR, target: PCSTR) -> Result<Vec<u8>, String> {
        compile_as(source, entry, target, D3DCOMPILE_SKIP_OPTIMIZATION)
    }

    fn compile_as(source: &str, entry: PCSTR, target: PCSTR, how: u32) -> Result<Vec<u8>, String> {
        unsafe {
            let mut code: Option<ID3DBlob> = None;
            let mut err: Option<ID3DBlob> = None;
            let r = D3DCompile(source.as_ptr() as _, source.len(), PCSTR::null(), None, None, entry, target, how, 0, &mut code, Some(&mut err));
            if let Err(e) = r {
                let why = err.map(|b| String::from_utf8_lossy(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize())).to_string());
                return Err(why.unwrap_or_else(|| e.to_string()));
            }
            let b = code.ok_or("no shader")?;
            Ok(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec())
        }
    }

    impl Painter {
        pub fn new(device: &ID3D11Device) -> Result<Painter, String> {
            unsafe {
                let e = |e: windows::core::Error| e.to_string();
                let ctx = device.GetImmediateContext().map_err(e)?;
                let (mut vs, mut tone, mut over, mut luma, mut chroma) = (None, None, None, None, None);
                device.CreateVertexShader(&compile(SHADERS, s!("vs"), s!("vs_4_0"))?, None, Some(&mut vs)).map_err(e)?;
                device.CreatePixelShader(&compile(SHADERS, s!("tone"), s!("ps_4_0"))?, None, Some(&mut tone)).map_err(e)?;
                device.CreatePixelShader(&compile(SHADERS, s!("over"), s!("ps_4_0"))?, None, Some(&mut over)).map_err(e)?;
                device.CreatePixelShader(&compile(SHADERS, s!("luma"), s!("ps_4_0"))?, None, Some(&mut luma)).map_err(e)?;
                device.CreatePixelShader(&compile(SHADERS, s!("chroma"), s!("ps_4_0"))?, None, Some(&mut chroma)).map_err(e)?;
                let mut params = None;
                let bd = D3D11_BUFFER_DESC { ByteWidth: 16, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
                device.CreateBuffer(&bd, None, Some(&mut params)).map_err(e)?;
                // The webcam's picture is premultiplied (its round edge fades out).
                let mut b = D3D11_BLEND_DESC::default();
                b.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: true.into(),
                    SrcBlend: D3D11_BLEND_ONE,
                    DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ONE,
                    DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOpAlpha: D3D11_BLEND_OP_ADD,
                    RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                };
                let mut blend = None;
                device.CreateBlendState(&b, Some(&mut blend)).map_err(e)?;
                Ok(Painter {
                    device: device.clone(),
                    ctx,
                    lock: device.cast().ok(),
                    vs: vs.ok_or("no shader")?,
                    tone: tone.ok_or("no shader")?,
                    over: over.ok_or("no shader")?,
                    luma: luma.ok_or("no shader")?,
                    chroma: chroma.ok_or("no shader")?,
                    params: params.ok_or("no buffer")?,
                    blend: blend.ok_or("no blending")?,
                    hdr: None,
                    cam: [None, None],
                })
            }
        }

        fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT) -> Option<ID3D11Texture2D> {
            let d = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut t = None;
            unsafe { self.device.CreateTexture2D(&d, None, Some(&mut t)).ok()? };
            t
        }

        /// One full draw; the video pipeline shares the card's state, so it's kept out meanwhile.
        unsafe fn draw(&self, ps: &ID3D11PixelShader, src: &ID3D11Texture2D, dst: &ID3D11Texture2D, at: (i32, i32, u32, u32), p: [f32; 4], blend: bool) -> bool {
            self.draw_to(ps, src, dst, DXGI_FORMAT_UNKNOWN, at, p, blend)
        }

        /// `plane`: one plane of a video picture (its format), or unknown for the whole texture.
        #[allow(clippy::too_many_arguments)]
        unsafe fn draw_to(&self, ps: &ID3D11PixelShader, src: &ID3D11Texture2D, dst: &ID3D11Texture2D, plane: DXGI_FORMAT, at: (i32, i32, u32, u32), p: [f32; 4], blend: bool) -> bool {
            let (mut srv, mut rtv) = (None, None);
            let desc = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: plane,
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } },
            };
            let desc = (plane != DXGI_FORMAT_UNKNOWN).then_some(&desc as *const _);
            if self.device.CreateShaderResourceView(src, None, Some(&mut srv)).is_err() || self.device.CreateRenderTargetView(dst, desc, Some(&mut rtv)).is_err() {
                return false;
            }
            if let Some(l) = &self.lock {
                l.Enter();
            }
            let c = &self.ctx;
            c.UpdateSubresource(&self.params, 0, None, p.as_ptr() as _, 0, 0);
            c.IASetInputLayout(None);
            c.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vs, None);
            c.GSSetShader(None, None);
            c.PSSetShader(ps, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            c.PSSetShaderResources(0, Some(&[srv]));
            c.RSSetState(None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: at.0 as f32, TopLeftY: at.1 as f32, Width: at.2 as f32, Height: at.3 as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
            c.OMSetDepthStencilState(None, 0);
            if blend {
                c.OMSetBlendState(&self.blend, None, u32::MAX);
            } else {
                c.OMSetBlendState(None, None, u32::MAX);
            }
            c.OMSetRenderTargets(Some(&[rtv]), None);
            c.Draw(3, 0);
            c.OMSetRenderTargets(Some(&[None]), None);
            c.PSSetShaderResources(0, Some(&[None]));
            if let Some(l) = &self.lock {
                l.Leave();
            }
            true
        }

        /// Convert part (`bx`) of an HDR screen picture into `dst` (normal colours).
        pub fn tone(&mut self, src: &ID3D11Texture2D, bx: &D3D11_BOX, dst: &ID3D11Texture2D, t: Tone) -> bool {
            let (w, h) = (bx.right - bx.left, bx.bottom - bx.top);
            let mut d = D3D11_TEXTURE2D_DESC::default();
            unsafe { src.GetDesc(&mut d) };
            if !matches!(&self.hdr, Some((_, a, b)) if (*a, *b) == (w, h)) {
                self.hdr = self.texture(w, h, d.Format).map(|t| (t, w, h));
            }
            let Some((copy, _, _)) = self.hdr.clone() else { return false };
            self.tone_through(&copy, src, bx, dst, t)
        }

        /// The same with a copy of its own: the last picture of `tone` stays (see `last_hdr`).
        pub fn tone_apart(&self, src: &ID3D11Texture2D, bx: &D3D11_BOX, dst: &ID3D11Texture2D, t: Tone) -> bool {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            unsafe { src.GetDesc(&mut d) };
            self.texture(bx.right - bx.left, bx.bottom - bx.top, d.Format).is_some_and(|copy| self.tone_through(&copy, src, bx, dst, t))
        }

        fn tone_through(&self, copy: &ID3D11Texture2D, src: &ID3D11Texture2D, bx: &D3D11_BOX, dst: &ID3D11Texture2D, t: Tone) -> bool {
            unsafe {
                self.ctx.CopySubresourceRegion(copy, 0, 0, 0, 0, src, 0, Some(bx));
                self.draw(&self.tone, copy, dst, (0, 0, bx.right - bx.left, bx.bottom - bx.top), [t.scale, t.peak, t.knee, 0.0], false)
            }
        }

        /// The HDR picture `tone` converted last, as it came from the screen.
        pub fn last_hdr(&self) -> Option<ID3D11Texture2D> {
            self.hdr.as_ref().map(|h| h.0.clone())
        }

        /// The next pictures come from another reader, perhaps without HDR.
        pub fn forget_hdr(&mut self) {
            self.hdr = None;
        }

        /// A video picture (NV12) the encoder can take and the card can draw into.
        pub fn video_texture(&self, w: u32, h: u32) -> Option<ID3D11Texture2D> {
            let d = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                ..Default::default()
            };
            let mut t = None;
            unsafe { self.device.CreateTexture2D(&d, None, Some(&mut t)).ok()? };
            t
        }

        /// A picture for memory uploads (B,G,R,X).
        pub fn picture_texture(&self, w: u32, h: u32) -> Option<ID3D11Texture2D> {
            self.texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM)
        }

        pub fn upload(&self, t: &ID3D11Texture2D, px: &[u8], w: u32) {
            unsafe { self.ctx.UpdateSubresource(t, 0, None, px.as_ptr() as _, w * 4, 0) };
        }

        /// Turn a screen picture into a video picture (BT.709, 16-235).
        pub fn to_video(&self, src: &ID3D11Texture2D, dst: &ID3D11Texture2D, w: u32, h: u32) -> bool {
            unsafe {
                self.draw_to(&self.luma, src, dst, DXGI_FORMAT_R8_UNORM, (0, 0, w, h), [0.0; 4], false)
                    && self.draw_to(&self.chroma, src, dst, DXGI_FORMAT_R8G8_UNORM, (0, 0, w / 2, h / 2), [0.0; 4], false)
            }
        }

        /// A new webcam picture (premultiplied B,G,R,A).
        pub fn set_overlay(&mut self, px: &[u8], w: u32, h: u32) {
            self.set_picture(0, px, w, h);
        }

        /// The pointer's ring (premultiplied B,G,R,A).
        pub fn set_mark(&mut self, px: &[u8], w: u32, h: u32) {
            self.set_picture(1, px, w, h);
        }

        /// Lay the pointer's ring over `dst` at (x, y), which may be partly outside it.
        pub fn mark(&self, dst: &ID3D11Texture2D, x: i32, y: i32) {
            if let Some((t, w, h)) = &self.cam[1] {
                unsafe { self.draw(&self.over, t, dst, (x, y, *w, *h), [x as f32, y as f32, 0.0, 0.0], true) };
            }
        }

        fn set_picture(&mut self, slot: usize, px: &[u8], w: u32, h: u32) {
            if !matches!(&self.cam[slot], Some((_, a, b)) if (*a, *b) == (w, h)) {
                self.cam[slot] = self.texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM).map(|t| (t, w, h));
            }
            if let Some((t, _, _)) = &self.cam[slot] {
                unsafe { self.ctx.UpdateSubresource(t, 0, None, px.as_ptr() as _, w * 4, 0) };
            }
        }

        /// Lay the webcam's picture over `dst` at (x, y).
        pub fn overlay(&self, dst: &ID3D11Texture2D, x: u32, y: u32) {
            if let Some((t, w, h)) = &self.cam[0] {
                unsafe { self.draw(&self.over, t, dst, (x as i32, y as i32, *w, *h), [x as f32, y as f32, 0.0, 0.0], true) };
            }
        }
    }

    /// The screen's HDR state: None when it shows normal colours, else (SDR white, peak) in nits.
    pub fn hdr_state(output: &windows::Win32::Graphics::Dxgi::IDXGIOutput1) -> Option<(f32, f32)> {
        use windows::Win32::Graphics::Dxgi::IDXGIOutput6;
        let o6: IDXGIOutput6 = output.cast().ok()?;
        let d = unsafe { o6.GetDesc1().ok()? };
        if d.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
            return None;
        }
        let peak = if d.MaxLuminance > 0.0 { d.MaxLuminance } else { 1000.0 };
        Some((sdr_white(&d.DeviceName).unwrap_or(200.0), peak))
    }

    /// Windows' "SDR content brightness" of the screen, in nits.
    fn sdr_white(device: &[u16; 32]) -> Option<f32> {
        use windows::Win32::Devices::Display::*;
        unsafe {
            let (mut np, mut nm) = (0u32, 0u32);
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).0 != 0 {
                return None;
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
            if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None).0 != 0 {
                return None;
            }
            for p in paths.iter().take(np as usize) {
                let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
                name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
                name.header.size = std::mem::size_of_val(&name) as u32;
                name.header.adapterId = p.sourceInfo.adapterId;
                name.header.id = p.sourceInfo.id;
                if DisplayConfigGetDeviceInfo(&mut name.header) != 0 || name.viewGdiDeviceName != *device {
                    continue;
                }
                let mut w = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
                w.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
                w.header.size = std::mem::size_of_val(&w) as u32;
                w.header.adapterId = p.targetInfo.adapterId;
                w.header.id = p.targetInfo.id;
                if DisplayConfigGetDeviceInfo(&mut w.header) == 0 {
                    return Some(w.SDRWhiteLevel as f32 * 80.0 / 1000.0);
                }
            }
            None
        }
    }
}

#[cfg(test)]
mod conversion {
    use super::*;

    /// The processor's conversion gives what the formulas say.
    #[test]
    fn video_conversion_is_exact() {
        for c in [[30u8, 200, 20], [255, 0, 255], [255, 255, 255], [0, 0, 0], [12, 99, 240]] {
            let px = [c[2], c[1], c[0], 255].repeat(16);
            let n = to_nv12(&px, 4, 4);
            let [r, g, b] = c.map(|v| v as f64 / 255.0);
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let want = [16.0 + 219.0 * y, 128.0 + 224.0 * (b - y) / 1.8556, 128.0 + 224.0 * (r - y) / 1.5748];
            for (got, w) in [n[5], n[16], n[17]].iter().zip(want) {
                assert!((*got as f64 - w).abs() <= 0.51, "{c:?}: {got} for {w:.2}");
            }
        }
    }

    /// Every processor gives the same, also in a buffer that was used before.
    #[test]
    fn video_conversion_is_the_same_on_every_processor() {
        let mut out = vec![7; 9999];
        let sizes = [(1, 1), (2, 2), (3, 5), (6, 4), (8, 2), (9, 3), (15, 7), (16, 5), (17, 4), (64, 6), (70, 34), (321, 51), (322, 50), (2562, 1602), (2563, 1603)];
        // (Also where every colour is at one of its ends.)
        for ((w, h), ends) in sizes.into_iter().flat_map(|size| [(size, false), (size, true)]) {
            let px: Vec<u8> = (0..w * h * 4).map(|i| (i as u32).wrapping_mul(0x9E37_79B1) >> 21).map(|v| if ends { (v as u8 >> 7) * 255 } else { v as u8 }).collect();
            to_nv12_in(&px, w, h, &mut out);
            // (The last place of a row of colours belongs to no pixel in an odd width, and keeps what it has.)
            let mut plain = out.clone();
            let (ys, uvs) = plain.split_at_mut(w * h);
            nv12_any(&px, w, h, ys, uvs, 0);
            assert!(out == plain, "{w} x {h}, ends {ends}");
        }
    }

    #[test]
    fn pictures_turn_to_the_right() {
        let px = |v: &[u8]| v.iter().flat_map(|&v| [v; 4]).collect::<Vec<u8>>();
        // 1 2 3
        // 4 5 6
        let from = px(&[1, 2, 3, 4, 5, 6]);
        for (turn, to) in [(0, [1, 2, 3, 4, 5, 6]), (1, [4, 1, 5, 2, 6, 3]), (2, [6, 5, 4, 3, 2, 1]), (3, [3, 6, 2, 5, 1, 4])] {
            assert_eq!(turned(from.clone(), 3, turn), px(&to), "{turn}");
        }
        // Larger than the blocks it's done in: four quarter turns are none.
        let from: Vec<u8> = (0..70 * 45u32).flat_map(u32::to_le_bytes).collect();
        let mut now = from.clone();
        for w in [70, 45, 70, 45] {
            now = turned(now, w, 1);
        }
        assert!(now == from && turned(turned(from.clone(), 70, 1), 45, 1) == turned(from.clone(), 70, 2) && turned(turned(from.clone(), 70, 3), 45, 1) == from);
        // So large that several cores do it.
        let (w, h) = (2200, 2001);
        let from: Vec<u8> = (0..(w * h) as u32).flat_map(u32::to_le_bytes).collect();
        let to = turned(from, w, 1);
        assert!(to.as_chunks::<4>().0.iter().enumerate().all(|(n, p)| u32::from_le_bytes(*p) as usize == (h - 1 - n % h) * w + n / h));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::*;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    fn half(f: f32) -> u16 {
        // Enough for this test's values (0 and 2^-14..65504), rounded to nearest.
        if f == 0.0 {
            return 0;
        }
        let s = if f < 0.0 { 0x8000 } else { 0 };
        let f = f.abs();
        let e = f.log2().floor() as i32;
        if e < -14 {
            return s | (f * 2f32.powi(24)).round() as u16;
        }
        let m = ((f / 2f32.powi(e) - 1.0) * 1024.0).round() as i32;
        s | (((e + 15) << 10) + m) as u16
    }

    fn device() -> (ID3D11Device, ID3D11DeviceContext) {
        let (mut d, mut c) = (None, None);
        unsafe {
            for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
                if D3D11CreateDevice(None, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c)).is_ok() {
                    break;
                }
            }
        }
        (d.unwrap(), c.unwrap())
    }

    unsafe fn texture(d: &ID3D11Device, w: u32, h: u32, f: DXGI_FORMAT, bind: u32, data: Option<(&[u8], u32)>, staging: bool) -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: f,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
            BindFlags: bind,
            CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
            MiscFlags: 0,
        };
        let init = data.map(|(b, pitch)| D3D11_SUBRESOURCE_DATA { pSysMem: b.as_ptr() as _, SysMemPitch: pitch, SysMemSlicePitch: 0 });
        let mut t = None;
        d.CreateTexture2D(&desc, init.as_ref().map(|i| i as *const _), Some(&mut t)).unwrap();
        t.unwrap()
    }

    unsafe fn read(d: &ID3D11Device, c: &ID3D11DeviceContext, t: &ID3D11Texture2D, w: u32, h: u32) -> Vec<u8> {
        let st = texture(d, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, 0, None, true);
        c.CopyResource(&st, t);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        c.Map(&st, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
        let mut v = Vec::new();
        for y in 0..h as usize {
            v.extend_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w as usize * 4));
        }
        c.Unmap(&st, 0);
        v
    }

    /// A made-up HDR screen: every normal colour comes back exactly as the program drew it, and
    /// highlights do what the mode says. Off screen; no HDR screen needed.
    #[test]
    fn hdr_pictures_become_the_colours_programs_drew() {
        let (d, c) = device();
        let mut p = Painter::new(&d).unwrap();
        let linear = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        for white in [80.0f32, 200.0, 280.0, 480.0] {
            // 256 × 3 pixels: grey ramp, colours, and one row of highlights.
            let (w, h) = (256u32, 3u32);
            let mut want = Vec::new();
            let mut fp = Vec::new();
            let mut lin = Vec::new();
            for y in 0..h {
                for x in 0..w {
                    let sdr = match y {
                        0 => [x as u8; 3],
                        1 => [x as u8, (x * 7) as u8, 255 - x as u8],
                        _ => [0; 3],
                    };
                    let l = if y < 2 { sdr.map(|v| linear(v) * white / 80.0) } else { [x as f32 / 20.0, x as f32 / 40.0, 0.1] };
                    want.push(sdr);
                    lin.push(l);
                    for v in [l[0], l[1], l[2], 1.0] {
                        fp.extend_from_slice(&half(v).to_le_bytes());
                    }
                }
            }
            unsafe {
                let src = texture(&d, w, h, DXGI_FORMAT_R16G16B16A16_FLOAT, 0, Some((&fp, w * 8)), false);
                let dst = texture(&d, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32, None, false);
                let bx = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
                let exact = Tone::new(HdrMode::Exact, false, white, 1000.0);
                assert!(p.tone(&src, &bx, &dst, exact));
                let got = read(&d, &c, &dst, w, h);
                for (g, s) in got.chunks_exact(4).zip(&want).take(512) {
                    assert_eq!([g[2], g[1], g[0]], *s, "white at {white} nits");
                }
                // Highlights keep their hue and never overflow; `Bright` still tells them apart.
                let bright = Tone::new(HdrMode::Auto, true, white, 1000.0);
                assert!(bright.knee < 1.0);
                for t in [exact, bright] {
                    assert!(p.tone(&src, &bx, &dst, t));
                    let got = read(&d, &c, &dst, w, h);
                    for (g, l) in got.chunks_exact(4).zip(&lin) {
                        let a = t.apply(*l);
                        for k in 0..3 {
                            assert!((g[2 - k] as f32 - a[k] * 255.0).abs() < 1.3, "{t:?} {l:?}: {g:?} for {a:?}");
                        }
                    }
                    if t == bright {
                        // 2 and 4 SDR whites: both at full red when exact, different here.
                        let (one, two) = (t.apply([white / 80.0 * 1.2; 3]), t.apply([white / 80.0 * 1.9; 3]));
                        assert!(two[0] > one[0] + 0.005 && two[0] <= 1.0);
                    }
                }
            }
        }
    }

    /// The webcam's picture lands where it should, solid inside and see-through outside.
    #[test]
    fn overlay_is_laid_over_exactly() {
        let (d, c) = device();
        let mut p = Painter::new(&d).unwrap();
        let (w, h) = (64u32, 48u32);
        let base = vec![100u8; (w * h * 4) as usize];
        unsafe {
            let dst = texture(&d, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32, Some((&base, w * 4)), false);
            // 8 × 4: left half solid (10, 20, 30), next quarter half see-through, the rest nothing.
            let px: Vec<u8> = (0..32).flat_map(|i| match i % 8 { 0..=3 => [10u8, 20, 30, 255], 4 | 5 => [64, 64, 64, 128], _ => [0; 4] }).collect();
            p.set_overlay(&px, 8, 4);
            p.overlay(&dst, 40, 30);
            let got = read(&d, &c, &dst, w, h);
            let at = |x: u32, y: u32| &got[((y * w + x) * 4) as usize..][..3];
            assert_eq!(at(40, 30), [10, 20, 30]);
            assert_eq!(at(43, 33), [10, 20, 30]);
            assert!((at(44, 31)[0] as i32 - 114).abs() <= 1, "{:?}", at(44, 31));
            assert_eq!(at(46, 31), [100, 100, 100]);
            assert_eq!(at(39, 30), [100, 100, 100]);
            assert_eq!(at(40, 34), [100, 100, 100]);
            // The pointer's ring, partly over the top-left edge: drawn where it overlaps, nothing breaks.
            let r = crate::webcam::ring_at(true, 1.0);
            p.set_mark(&r.px, r.w, r.h);
            p.mark(&dst, -20, -20);
            let got = read(&d, &c, &dst, w, h);
            let at = |x: u32, y: u32| &got[((y * w + x) * 4) as usize..][..3];
            let cpu = {
                let mut f = base.clone();
                crate::webcam::blend_clipped(&mut f, w as usize, h as usize, &r, (-20, -20));
                f
            };
            for (x, y) in [(2u32, 2u32), (4, 1), (25, 4)] {
                let c = &cpu[((y * w + x) * 4) as usize..][..3];
                for k in 0..3 {
                    assert!((at(x, y)[k] as i32 - c[k] as i32).abs() <= 1, "({x},{y}): {:?} against {c:?}", at(x, y));
                }
            }
            assert_eq!(at(60, 40), [100, 100, 100]);
        }
    }
}
