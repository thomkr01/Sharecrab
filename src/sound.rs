//! Sound as samples: any rate and number of channels to the 48 kHz stereo of recordings, several tracks
//! to one, and peaks held at full scale. It hears and plays nothing itself (`audio` and `speaker` do).

use std::collections::VecDeque;

/// The sound tracks' format: 48 kHz, stereo, 16 bit.
pub const RATE: u32 = 48_000;

/// A piece of one track: interleaved stereo samples starting at `start` (in 48 kHz frames).
pub struct Chunk {
    pub track: usize,
    pub start: u64,
    pub samples: Vec<i16>,
}

/// A track that is kept without holes, for what takes sound without times: silence stands where nothing came, and
/// what comes for a moment that is there already is left out.
#[derive(Default)]
pub struct Unbroken {
    /// How far it goes (frames).
    end: u64,
}

impl Unbroken {
    /// Gives on what comes for frame `start`, with the silence before it.
    pub fn put<E>(&mut self, start: u64, samples: &[i16], mut give: impl FnMut(u64, &[i16]) -> Result<(), E>) -> Result<(), E> {
        // (A second at a time: a file can leave hours of silence, which is gigabytes at once.)
        while self.end < start {
            let n = (start - self.end).min(RATE.into());
            give(self.end, &vec![0; n as usize * 2])?;
            self.end += n;
        }
        let late = usize::try_from(self.end - start).map_or(samples.len(), |n| n.saturating_mul(2).min(samples.len()));
        if late < samples.len() {
            give(self.end, &samples[late..])?;
            self.end += (samples.len() - late) as u64 / 2;
        }
        Ok(())
    }
}

/// Makes one track of several: their sounds are added by their place in time, and what doesn't
/// come in time is silence.
pub struct Mixer {
    /// The next frame to give.
    at: u64,
    /// Each track's samples from there on.
    tracks: Vec<VecDeque<i16>>,
    limit: Limiter,
    /// For so many frames it waits for a track that is late.
    wait: u64,
}

impl Mixer {
    pub const WAIT: u64 = RATE as u64 / 5;
    /// Sound of a recording comes at most so many frames after it was heard.
    pub const LATEST: u64 = RATE as u64 * 3 / 2;
    /// The sounds of a file are stored at most so many frames apart.
    pub const APART: u64 = RATE as u64 * 10;

    pub fn new(tracks: usize) -> Mixer {
        Mixer::starting(tracks, 0)
    }

    /// One whose first frame is `at`.
    pub fn starting(tracks: usize, at: u64) -> Mixer {
        Mixer { at, tracks: vec![VecDeque::new(); tracks], limit: Limiter::new(), wait: Self::WAIT }
    }

    /// One that waits for so many frames.
    pub fn waiting(self, wait: u64) -> Mixer {
        Mixer { wait, ..self }
    }

    /// The frame the next taken sound begins at.
    pub fn at(&self) -> u64 {
        self.at
    }

    /// Whether sound at frame `start` is so far on that the silence before it needs much memory.
    pub fn far_from(&self, start: u64) -> bool {
        self.at + 10 * u64::from(RATE) < start
    }

    /// Adds a sound, and gives what's complete with it, each piece with where it starts.
    pub fn through<E>(&mut self, c: Chunk, mut give: impl FnMut(u64, Vec<i16>) -> Result<(), E>) -> Result<(), E> {
        while self.far_from(c.start) {
            let from = self.at;
            give(from, self.take(from + u64::from(RATE) + self.wait))?;
        }
        let now = c.start + c.samples.len() as u64 / 2;
        self.add(c);
        let from = self.at;
        give(from, self.take(now))
    }

    /// Everything that's still held, at the end.
    pub fn rest(&mut self) -> Vec<i16> {
        let end = self.tracks.iter().map(|t| self.at + t.len() as u64 / 2).max().unwrap_or(self.at);
        self.take(end + self.wait)
    }

    pub fn add(&mut self, c: Chunk) {
        let Some(t) = self.tracks.get_mut(c.track) else { return };
        let have = self.at + t.len() as u64 / 2;
        t.resize(t.len() + c.start.saturating_sub(have) as usize * 2, 0);
        // (What came too late has its silence already.)
        t.extend(c.samples.iter().skip(have.saturating_sub(c.start) as usize * 2));
    }

    /// The sound that's complete at frame `now`: it goes on where the last one ended.
    pub fn take(&mut self, now: u64) -> Vec<i16> {
        let all = self.tracks.iter().map(|t| self.at + t.len() as u64 / 2).min().unwrap_or(0);
        let n = all.max(now.saturating_sub(self.wait)).saturating_sub(self.at);
        let mut sum = vec![0f32; n as usize * 2];
        for t in &mut self.tracks {
            for (s, v) in sum.iter_mut().zip(t.drain(..t.len().min(n as usize * 2))) {
                *s += f32::from(v) / 32767.0;
            }
        }
        self.at += n;
        self.limit.run(&mut sum, 1.0);
        sum.iter().map(|v| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16).collect()
    }
}

/// How much of each device channel goes to the left and the right: stereo as it is, mono to both,
/// surround folded down the standard way (ITU-R BS.775: centre and surrounds at -3 dB), so a
/// film's voices (the centre speaker) aren't lost.
pub fn downmix(channels: usize, mask: u32) -> Vec<[f32; 2]> {
    if channels == 1 {
        return vec![[1.0, 1.0]];
    }
    const H: f32 = std::f32::consts::FRAC_1_SQRT_2;
    // Windows' usual layouts where the device doesn't say.
    let mask = match (mask, channels) {
        (0, 2) => 0x3,
        (0, 3) => 0x7,
        (0, 4) => 0x33,
        (0, 5) => 0x37,
        (0, 6) => 0x3F,
        (0, 7) => 0x70F,
        (0, 8) => 0x63F,
        // (Whatever it is: heard, and not silent.)
        (0, n) => u32::MAX >> (32 - n.clamp(1, 18)),
        (m, _) => m,
    };
    let mut bits = (0..32).filter(|b| mask & (1 << b) != 0);
    (0..channels)
        .map(|_| match bits.next() {
            Some(0) => [1.0, 0.0],                          // front left
            Some(1) => [0.0, 1.0],                          // front right
            Some(2) => [H, H],                              // front centre
            Some(3) => [0.0, 0.0],                          // subwoofer (left out, as the standard says)
            Some(4) | Some(9) => [H, 0.0],                  // back / side left
            Some(5) | Some(10) => [0.0, H],                 // back / side right
            Some(6) => [1.0, H * 0.5],                      // front left of centre
            Some(7) => [H * 0.5, 1.0],                      // front right of centre
            Some(8) => [0.5, 0.5],                          // back centre
            Some(12) | Some(15) => [H, 0.0],                // height, left
            Some(14) | Some(17) => [0.0, H],                // height, right
            Some(_) => [0.5, 0.5],
            None => [0.0, 0.0],
        })
        .collect()
}

/// Where a track's pieces go that a file gives with rounded times: each after the one before, unless it
/// comes after a gap in the track.
#[derive(Default)]
pub struct Follows(Option<i64>);

impl Follows {
    /// A piece this much (48 kHz frames) after the end of the one before comes after a gap. Anything less
    /// is how times are rounded.
    const GAP: i64 = RATE as i64 / 20;

    /// Where so many frames begin that the file puts at `place`. No sound comes after `end`, whatever a
    /// damaged file says.
    pub fn start(&mut self, place: i64, frames: usize, end: i64) -> i64 {
        let start = self.0.filter(|next| place <= next + Self::GAP || place > end).unwrap_or(place.min(end));
        self.0 = Some(start + frames as i64);
        start
    }
}

/// Any sound (float samples, any rate, any number of channels) to 48 kHz stereo 16-bit, a piece
/// at a time, the way recorded sound is made: surround folded down, the same sinc resampler, and
/// peaks held instead of cut off.
pub struct Converter {
    channels: usize,
    mix: Vec<[f32; 2]>,
    resampler: Resampler,
    limiter: Limiter,
}

impl Converter {
    pub fn new(rate: u32, channels: usize, mask: u32) -> Converter {
        let channels = channels.max(1);
        Converter { channels, mix: downmix(channels, mask), resampler: Resampler::new(rate.max(1)), limiter: Limiter::new() }
    }

    /// Interleaved samples in, interleaved 48 kHz stereo out.
    pub fn run(&mut self, samples: &[f32]) -> Vec<i16> {
        let frames = samples.len() / self.channels;
        let mut stereo = vec![0f32; frames * 2];
        for (f, o) in stereo.chunks_exact_mut(2).enumerate() {
            for (c, m) in self.mix.iter().enumerate().take(self.channels) {
                let v = samples[f * self.channels + c];
                o[0] += v * m[0];
                o[1] += v * m[1];
            }
        }
        let mut out = self.resampler.run(&stereo);
        self.limiter.run(&mut out, 1.0);
        out.iter().map(|v| (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16).collect()
    }
}

/// The volume, with peaks held at full scale instead of cut off: sound that fits passes through
/// unchanged (at 100 % exactly), too loud moments are turned down and come back within 0.2 s.
pub struct Limiter {
    gain: f32,
}

impl Limiter {
    pub fn new() -> Limiter {
        Limiter { gain: 1.0 }
    }

    pub fn run(&mut self, stereo: &mut [f32], volume: f32) {
        let back = 1.0 / (RATE as f32 * 0.2);
        for f in stereo.chunks_exact_mut(2) {
            let (l, r) = (f[0] * volume, f[1] * volume);
            let peak = l.abs().max(r.abs());
            self.gain = (self.gain + back).min(1.0);
            if peak * self.gain > 1.0 {
                self.gain = 1.0 / peak;
            }
            f[0] = l * self.gain;
            f[1] = r * self.gain;
        }
    }
}

/// Any device rate to 48 kHz with a windowed-sinc filter (Kaiser, about 100 dB of rejection), keeping its
/// place between pieces. 48 kHz sound passes through untouched.
pub struct Resampler {
    /// 48 kHz positions advance by `num`/`den` device frames.
    num: u64,
    den: u64,
    /// Filter reach to each side, in device frames.
    half: usize,
    /// One filter per position between two device frames.
    phases: Vec<Vec<f32>>,
    /// Device frames still needed (stereo), the first at `base`.
    hist: Vec<f32>,
    /// Next output's position: device frame index into `hist`, and the part of `den` after it.
    at: usize,
    part: u64,
}

impl Resampler {
    pub fn new(rate: u32) -> Resampler {
        // A file can say any rate. At 1 Hz one piece of its sound is hours long, and at 4 GHz the filter alone
        // takes all memory.
        let rate = rate.clamp(4_000, 768_000);
        let gcd = |mut a: u64, mut b: u64| {
            while b != 0 {
                (a, b) = (b, a % b);
            }
            a
        };
        let g = gcd(rate as u64, RATE as u64);
        let (num, den) = (rate as u64 / g, RATE as u64 / g);
        let step = num as f64 / den as f64;
        // Downwards, the filter gets wider and cuts what 48 kHz can't hold.
        let wide = step.max(1.0);
        let half = (32.0 * wide).ceil() as usize;
        let cut = 0.955 / wide;
        let phases = if num == den {
            Vec::new()
        } else {
            // Bessel I0, for the Kaiser window.
            let i0 = |x: f64| {
                let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
                while term > 1e-12 * sum {
                    term *= (x / (2.0 * k)).powi(2);
                    sum += term;
                    k += 1.0;
                }
                sum
            };
            let beta = 10.0;
            let table = den.min(2048);
            (0..table)
                .map(|p| {
                    let frac = p as f64 / table as f64;
                    let mut taps: Vec<f64> = (0..half * 2)
                        .map(|i| {
                            let x = i as f64 - (half as f64 - 1.0) - frac;
                            let s = if x.abs() < 1e-9 { cut } else { (std::f64::consts::PI * x * cut).sin() / (std::f64::consts::PI * x) };
                            let w = x / half as f64;
                            s * i0(beta * (1.0 - w * w).max(0.0).sqrt()) / i0(beta)
                        })
                        .collect();
                    let sum: f64 = taps.iter().sum();
                    taps.iter_mut().for_each(|t| *t /= sum);
                    taps.into_iter().map(|t| t as f32).collect()
                })
                .collect()
        };
        // Silence before the first frame, so the sound starts in its place.
        Resampler { num, den, half, phases, hist: vec![0.0; (half - 1) * 2], at: half - 1, part: 0 }
    }

    pub fn run(&mut self, stereo: &[f32]) -> Vec<f32> {
        if self.num == self.den {
            return stereo.to_vec();
        }
        self.hist.extend_from_slice(stereo);
        let frames = self.hist.len() / 2;
        let mut out = Vec::with_capacity((stereo.len() as u64 * self.den / self.num) as usize + 4);
        let table = self.phases.len() as u64;
        while self.at + self.half < frames {
            let taps = &self.phases[(self.part * table / self.den) as usize];
            let first = self.at + 1 - self.half;
            let src = &self.hist[first * 2..(first + taps.len()) * 2];
            let (mut l, mut r) = (0f32, 0f32);
            for (t, s) in taps.iter().zip(src.chunks_exact(2)) {
                l += t * s[0];
                r += t * s[1];
            }
            out.push(l);
            out.push(r);
            self.part += self.num;
            self.at += (self.part / self.den) as usize;
            self.part %= self.den;
        }
        // Drop what no later output reaches back to.
        let drop = (self.at + 1 - self.half).min(frames);
        self.hist.drain(..drop * 2);
        self.at -= drop;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_no_sound_has_takes_no_memory() {
        assert!(Resampler::new(1).run(&[0.0; 2000]).len() <= 2 * 13 * 1000);
        assert!(Resampler::new(u32::MAX).run(&[0.0; 2000]).len() < 2000);
    }

    #[test]
    fn resampler_keeps_time() {
        // One second at 44.1 kHz becomes about one second at 48 kHz.
        let mut r = Resampler::new(44_100);
        let mut total = 0;
        for _ in 0..10 {
            total += r.run(&vec![0.25f32; 4410 * 2]).len() / 2;
        }
        assert!((total as i64 - 48_000).abs() < 60, "{total} frames");
        // 48 kHz passes straight through.
        let mut same = Resampler::new(48_000);
        assert_eq!(same.run(&[0.5, -0.5]), vec![0.5, -0.5]);
    }

    /// A pure tone stays pure through the rate change: everything that isn't the tone is at
    /// least 90 dB below it (joining the dots with straight lines left about 45 dB).
    #[test]
    fn resampler_keeps_tones_pure() {
        for (rate, hz) in [(44_100u32, 1000.0f64), (44_100, 10_000.0), (96_000, 5000.0), (16_000, 3000.0), (192_000, 15_000.0)] {
            let tone: Vec<f32> = (0..rate as usize).flat_map(|i| {
                let v = (i as f64 * hz * std::f64::consts::TAU / rate as f64).sin() as f32 * 0.8;
                [v, v]
            }).collect();
            let mut r = Resampler::new(rate);
            let mut out = Vec::new();
            for piece in tone.chunks(882) {
                out.extend(r.run(piece));
            }
            // Fit the tone (sine and cosine) to a middle stretch; what's left over is error.
            let left: Vec<f64> = out.chunks_exact(2).skip(4800).take(38_400).map(|f| f[0] as f64).collect();
            let w = hz * std::f64::consts::TAU / RATE as f64;
            let n = left.len() as f64;
            let s = left.iter().enumerate().map(|(i, v)| v * (w * i as f64).sin()).sum::<f64>() * 2.0 / n;
            let c = left.iter().enumerate().map(|(i, v)| v * (w * i as f64).cos()).sum::<f64>() * 2.0 / n;
            let err = left.iter().enumerate().map(|(i, v)| (v - s * (w * i as f64).sin() - c * (w * i as f64).cos()).powi(2)).sum::<f64>() / n;
            let db = 10.0 * ((s * s + c * c) / 2.0 / err.max(1e-30)).log10();
            eprintln!("{rate} Hz, {hz} Hz tone: {db:.0} dB clean, level {:.4}", (s * s + c * c).sqrt());
            assert!(db > 90.0, "{rate} Hz: only {db:.0} dB");
            assert!(((s * s + c * c).sqrt() - 0.8).abs() < 0.002);
        }
    }

    #[test]
    fn a_mixer_adds_by_place() {
        let chunk = |track, start: u64, n: usize, v: i16| Chunk { track, start, samples: vec![v; n * 2] };
        let mut m = Mixer::new(2);
        m.add(chunk(0, 0, 4800, 1000));
        assert!(m.take(4800).is_empty(), "the other one may still come");
        // It starts later: silence before it, and only what both have is given.
        m.add(chunk(1, 2400, 1200, 500));
        let got = m.take(4800);
        assert_eq!((got.len(), got[0], got[2 * 2400 - 1], got[2 * 2400]), (3600 * 2, 1000, 1000, 1500));
        // Nothing more of the second one: after 0.2 s the first goes on alone.
        assert!(m.take(3600 + 9600).is_empty());
        let got = m.take(4800 + 9600);
        assert_eq!((got.len(), got[0]), (1200 * 2, 1000));
        // What comes too late is left out, the rest is in its place.
        m.add(chunk(1, 4700, 200, 700));
        m.add(chunk(0, 4800, 100, 100));
        assert_eq!(m.take(4900), vec![800; 200]);
        // Loud ones don't go over.
        m.add(chunk(0, 4900, 100, 30_000));
        m.add(chunk(1, 4900, 100, 30_000));
        assert!(m.take(5000).iter().all(|v| *v > 32_000));
        // No source at all is silence.
        assert_eq!(Mixer::new(0).take(9700), vec![0; 200]);
        // One source alone comes out as it was.
        let mut m = Mixer::new(1);
        let samples: Vec<i16> = (-32767..=32767).collect::<Vec<i16>>()[..65_534].to_vec();
        m.add(Chunk { track: 0, start: 0, samples: samples.clone() });
        assert_eq!(m.take(0), samples);
    }

    #[test]
    fn volume_and_peaks() {
        let mut a = [0.25f32, -0.5, 0.1, 0.2];
        let same = a;
        Limiter::new().run(&mut a, 1.0);
        assert_eq!(a, same, "100 % changes nothing");
        let mut a = [0.25f32, -0.5];
        Limiter::new().run(&mut a, 0.5);
        assert_eq!(a, [0.125, -0.25]);
        let mut loud: Vec<f32> = (0..9600).flat_map(|i| { let v = (i as f32 * 0.05).sin(); [v, v] }).collect();
        Limiter::new().run(&mut loud, 2.0);
        assert!(loud.iter().all(|v| v.abs() <= 1.0001), "never over full scale");
        let mut mute = [0.5f32, 0.5];
        Limiter::new().run(&mut mute, 0.0);
        assert_eq!(mute, [0.0, 0.0]);
    }
}
