//! Videos with several sounds have a mix of them as their first track, as most players take one track only. The
//! sounds follow, each by itself, for the editor. Here is how a file says so, how such a file is written, and which
//! of its tracks Sharecrab plays: never a sound twice.

use crate::mp4meta::{self, Heard};
use crate::sound::{Chunk, Mixer};
use std::path::Path;

/// The group of a mix and its sounds. No other program is known to use this number, so it names our files.
const MIX: u16 = 0x5343;
/// The one that others use.
const USUAL: u16 = 1;

/// How the sound tracks of a video belong together.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Layout {
    /// All are played at once.
    Together,
    /// The first is played, and the others are there to choose from. It's another program's file, so what the
    /// first holds isn't known.
    First,
    /// The first is the mix of the others.
    #[default]
    Mix,
}

impl Layout {
    /// The one of a video. (Together, when it doesn't say.)
    pub fn of(path: &Path) -> Layout {
        if let Some((tracks, recorder)) = mp4meta::heard(path) {
            return Layout::among(&tracks, recorder);
        }
        match crate::matroska::sounds_on(path).as_deref() {
            Some([true, others @ ..]) if !others.is_empty() && !others.contains(&true) => Layout::First,
            _ => Layout::Together,
        }
    }

    /// The same from what an MP4 says of each sound track. `recorder`: it's of the one that leaves all switched on
    /// though only the first is meant to play.
    fn among(tracks: &[Heard], recorder: bool) -> Layout {
        let [first, others @ ..] = tracks else { return Layout::Together };
        // (The group alone isn't enough: others use it for sounds that belong together.)
        let chosen = first.on && (recorder || others.iter().all(|t| !t.on));
        if others.is_empty() || first.group == 0 || !chosen || others.iter().any(|t| t.group != first.group) {
            Layout::Together
        } else if first.group == MIX && others.len() > 1 {
            Layout::Mix
        } else {
            Layout::First
        }
    }

    /// The same for so many sounds: one alone needs nothing.
    pub fn with(self, sounds: usize) -> Layout {
        if sounds > 1 { self } else { Layout::Together }
    }

    /// So many tracks at the beginning are left out by Sharecrab, which mixes the sounds itself.
    pub fn left_out(self) -> usize {
        usize::from(self == Layout::Mix)
    }

    /// The same by what an MP4 says of a track, for a list that may lack damaged ones.
    #[cfg(not(windows))]
    pub fn leaves_out(self, track: Heard) -> bool {
        self == Layout::Mix && track == self.heard(0)
    }

    /// So many tracks an MP4 gets for these sounds.
    pub fn tracks(self, sounds: usize) -> usize {
        sounds + self.with(sounds).left_out()
    }

    /// Whether only the first track is heard, with the sounds this loud (none: as they are). When it's turned down
    /// all the way, the others are.
    pub fn only_first(self, volumes: &[f32]) -> bool {
        self == Layout::First && volumes.first() != Some(&0.)
    }

    /// What the file says of its sound track number `n`.
    pub fn heard(self, n: usize) -> Heard {
        match self {
            Layout::Together => Heard::ALWAYS,
            Layout::First => Heard { on: n == 0, group: USUAL },
            Layout::Mix => Heard { on: n == 0, group: MIX },
        }
    }

    /// The rate that the first track states, when it has `own` and the highest of the others is `most`. Windows' own
    /// players take the track with the highest one, and of several the last.
    pub fn states(self, own: u32, most: u32) -> u32 {
        if self == Layout::Together { own } else { own.max(most.saturating_add(1000)) }
    }

    /// Writes it into an MP4 that is finished.
    pub fn mark(self, path: &Path) -> Result<(), String> {
        if self == Layout::Together { Ok(()) } else { mp4meta::set_heard(path, |n| self.heard(n), |own, most| self.states(own, most)) }
    }
}

/// Makes the sound tracks of a file out of the sounds that go into it.
pub struct MixFirst {
    layout: Layout,
    mix: Option<Mixer>,
}

impl MixFirst {
    /// `live`: for a recording, and not for sounds that come out of a file.
    pub fn of(sounds: usize, layout: Layout, live: bool) -> MixFirst {
        let layout = layout.with(sounds);
        // (A track of its own may have sound that comes late, so the mix waits for that as well.)
        let wait = if live { Mixer::LATEST } else { Mixer::APART };
        MixFirst { layout, mix: (layout == Layout::Mix).then(|| Mixer::new(sounds).waiting(wait)) }
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// The track that sound number `n` gets.
    pub fn track(&self, n: usize) -> usize {
        n + self.layout.left_out()
    }

    /// The next samples of sound number `n`. `give` gets what goes into the file: the track, where it starts (48 kHz
    /// frames) and the samples.
    pub fn put<E>(&mut self, n: usize, start: u64, samples: &[i16], mut give: impl FnMut(usize, u64, &[i16]) -> Result<(), E>) -> Result<(), E> {
        give(self.track(n), start, samples)?;
        let Some(mix) = &mut self.mix else { return Ok(()) };
        mix.through(Chunk { track: n, start, samples: samples.to_vec() }, |start, pcm| give(0, start, &pcm))
    }

    /// No more sound comes: what's left of the mix.
    pub fn end<E>(&mut self, mut give: impl FnMut(usize, u64, &[i16]) -> Result<(), E>) -> Result<(), E> {
        let Some(mut mix) = self.mix.take() else { return Ok(()) };
        give(0, mix.at(), &mix.rest())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::Format;
    use crate::mf::{self, Edit, Setup, Writer, OURS};
    use crate::sound::RATE;
    use crate::testvideos::temp;
    use crate::vidtools::{export, trim};
    use std::path::PathBuf;

    /// What the computer plays, and the microphone (Hz).
    const TONES: [f64; 2] = [500., 2000.];
    const LOUD: f64 = 8000.;

    /// Three seconds with a tone in each of two sounds, which begins half a second in.
    fn film(name: &str, setup: Setup) -> PathBuf {
        let file = temp(name);
        let to = Writer::set_up(&file, 320, 240, 30, 2000, 2, setup).unwrap();
        for i in 0..90u64 {
            to.write(&[128; 320 * 240 * 4], i as i64 * 333_333, 333_333).unwrap();
            for (n, hz) in TONES.into_iter().enumerate() {
                let at = |k: u64| if k < 24_000 { 0 } else { ((std::f64::consts::TAU * hz * k as f64 / 48_000.).sin() * LOUD) as i16 };
                let pcm: Vec<i16> = (i * 1600..(i + 1) * 1600).flat_map(|k| [at(k); 2]).collect();
                to.write_audio(n, i * 1600, &pcm).unwrap();
            }
        }
        to.finish().unwrap();
        file
    }

    /// The whole film, with its sounds this loud.
    fn loud(volumes: &[f32]) -> Edit {
        Edit { parts: vec![(0, 30_000_000, 0)], volumes: volumes.to_vec(), ..Default::default() }
    }

    /// How loud each tone is in sound from the middle of a film, 1 being as it went in.
    fn tones(pcm: &[i16]) -> [f64; 2] {
        TONES.map(|hz| {
            let (mut s, mut c, mut n) = (0., 0., 0.);
            for (k, v) in pcm.chunks(2).map(|f| f64::from(f[0])).enumerate() {
                let w = std::f64::consts::TAU * hz * k as f64 / f64::from(RATE);
                (s, c, n) = (s + v * w.sin(), c + v * w.cos(), n + 0.5);
            }
            f64::hypot(s, c) / n / LOUD
        })
    }

    fn is(got: [f64; 2], want: [f64; 2]) -> bool {
        got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.06)
    }

    /// The tones of a second of each track in the file from `from` on (none is left out), and where its sound begins.
    fn tracks(file: &Path, from: f64) -> Vec<([f64; 2], f64)> {
        let all = file.with_extension("all.mp4");
        std::fs::copy(file, &all).unwrap();
        mp4meta::set_heard(&all, |_| Heard::ALWAYS, |own, _| own).unwrap();
        let mut sounds: Vec<Vec<i16>> = Vec::new();
        mf::every_sound(&all, &Default::default(), |_| {}, |n, start, pcm| {
            sounds.resize(sounds.len().max(n + 1), Vec::new());
            let end = start as usize * 2 + pcm.len();
            let all = &mut sounds[n];
            all.resize(all.len().max(end), 0);
            all[end - pcm.len()..end].copy_from_slice(pcm);
        })
        .unwrap();
        std::fs::remove_file(all).unwrap();
        let first = (from * f64::from(RATE)) as usize * 2;
        sounds.iter().map(|s| (tones(&s[first..first + 96_000]), s.iter().position(|v| v.unsigned_abs() > 2000).map_or(-1., |n| n as f64 / 96_000.))).collect()
    }

    /// The tones that are played in a second from `from` on.
    fn played(file: &Path, from: f64) -> [f64; 2] {
        let mut heard = Vec::new();
        crate::playback::play(file, from, |_, out| {
            if let crate::playback::Output::Sound(a) = out {
                heard.extend(a.samples);
            }
            true
        })
        .unwrap();
        tones(&heard[9600..105_600])
    }

    /// The highest and the average rate that the last three sound tracks state.
    fn rates(file: &Path) -> Vec<[u32; 2]> {
        let d = std::fs::read(file).unwrap();
        let four = |at: usize| u32::from_be_bytes(d[at..at + 4].try_into().unwrap());
        let mut all: Vec<_> = d.windows(4).enumerate().filter(|w| w.1 == b"esds").map(|(esds, _)| {
            // (Part 4 begins with its size, a kind and 4 bytes.)
            let part = esds + d[esds..].iter().position(|b| *b == 4).unwrap() + 1;
            let at = part + d[part..].iter().position(|b| b & 0x80 == 0).unwrap() + 6;
            [four(at), four(at + 4)]
        }).collect();
        all.split_off(all.len() - 3)
    }

    /// The file has the mix first, its sounds are as loud as these from `from` on, and nothing plays twice.
    fn has_all(file: &Path, from: f64, want: [f64; 2]) {
        let what = file.display();
        assert_eq!(Layout::of(file), Layout::Mix, "{what}");
        let (heard, _) = mp4meta::heard(file).unwrap();
        assert_eq!(heard, [0, 1, 2].map(|n| Layout::Mix.heard(n)), "{what}");
        let got = tracks(file, from);
        assert!(got.len() == 3 && is(got[0].0, want) && is(got[1].0, [want[0], 0.]) && is(got[2].0, [0., want[1]]), "{what}: {got:?}");
        let first = got[1].1.max(got[2].1);
        assert!(got.iter().all(|t| t.1 < 0. || (t.1 - first).abs() < 0.0005), "the mix isn't in step in {what}: {got:?}");
        assert!(is(played(file, from), want), "{what}: {:?}", played(file, from));
        assert_eq!(rates(file), [[193_000; 2], [192_000; 2], [192_000; 2]], "{what}");
        assert_eq!(mf::facts(file).unwrap().1, 2, "{what}");
    }

    #[test]
    #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
    fn both_sounds_are_in_the_first_track() {
        let _s = mf::Session::start().unwrap();
        for setup in [OURS, mf::RECORDING] {
            let file = film("mix", setup);
            has_all(&file, 1., [1., 1.]);
            let copy = temp("copy");
            trim(&file, &copy, 0., 2.9).unwrap();
            has_all(&copy, 1., [1., 1.]);
            // Saved from the editor: with a cut, a sound that is silent in one part, and one turned down.
            let parts = vec![(0, 10_000_000, 0), (15_000_000, 29_000_000, 0)];
            has_all(&export(&file, Format::H264, true, &Edit { parts, ..Default::default() }).unwrap(), 1., [1., 1.]);
            has_all(&export(&file, Format::H264, true, &loud(&[0.5, 1.])).unwrap(), 1., [0.5, 1.]);
            let parts = vec![(0, 10_000_000, 0), (10_000_000, 29_000_000, 2)];
            has_all(&export(&file, Format::H264, true, &Edit { parts, ..Default::default() }).unwrap(), 1.5, [1., 0.]);
            // Kinds with one track.
            for format in [Format::Vp9, #[cfg(windows)] Format::Wmv] {
                let to = export(&file, format, true, &loud(&[])).unwrap();
                assert!(is(played(&to, 1.), [1., 1.]), "{to:?}");
            }
        }
    }

    /// A voice that is muted in the editor is in none of the tracks: not in the mix either.
    #[test]
    #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
    fn a_muted_voice_is_gone_from_the_mix() {
        let _s = mf::Session::start().unwrap();
        let file = film("muted", OURS);
        let to = export(&file, Format::H264, true, &loud(&[1., 0.])).unwrap();
        for (got, _) in tracks(&to, 1.) {
            assert!(got[1] < 0.001, "{got:?}");
        }
        has_all(&to, 1., [1., 0.]);
        let to = export(&file, Format::Vp9, true, &loud(&[1., 0.])).unwrap();
        assert!(played(&to, 1.)[1] < 0.001);
    }

    /// Recordings of before have two tracks that are played together. Saved again they get a mix.
    #[test]
    #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
    fn older_recordings_play_and_get_a_mix() {
        let _s = mf::Session::start().unwrap();
        let file = film("older", Setup { sounds: Layout::Together, ..OURS });
        for group in [0, USUAL] {
            mp4meta::set_heard(&file, |_| Heard { on: true, group }, |own, _| own).unwrap();
            assert_eq!((Layout::of(&file), mf::facts(&file).unwrap().1), (Layout::Together, 2));
            assert!(is(played(&file, 1.), [1., 1.]));
            has_all(&export(&file, Format::H264, true, &loud(&[])).unwrap(), 1., [1., 1.]);
            let copy = temp("older-copy");
            trim(&file, &copy, 0., 2.9).unwrap();
            assert!(is(played(&copy, 1.), [1., 1.]) && Layout::of(&copy) == Layout::Together);
        }
    }

    /// A file of another program whose first track is a mix, as far as it says: only that is played, until it's muted.
    #[test]
    #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
    fn tracks_to_choose_from_are_not_played_at_once() {
        let _s = mf::Session::start().unwrap();
        let file = film("choose", OURS);
        Layout::First.mark(&file).unwrap();
        assert_eq!((Layout::of(&file), mf::facts(&file).unwrap().1), (Layout::First, 3));
        assert!(is(played(&file, 1.), [1., 1.]), "{:?}", played(&file, 1.));
        // Saved, it's as it was: all tracks, and the first is on.
        let to = export(&file, Format::H264, true, &loud(&[])).unwrap();
        let got: Vec<_> = tracks(&to, 1.).iter().map(|t| t.0).collect();
        assert!(Layout::of(&to) == Layout::First && got.len() == 3 && is(got[0], [1., 1.]) && is(got[1], [1., 0.]) && is(got[2], [0., 1.]), "{got:?}");
        let to = export(&file, Format::Vp9, true, &loud(&[])).unwrap();
        assert!(is(played(&to, 1.), [1., 1.]));
        let copy = temp("choose-copy");
        trim(&file, &copy, 0., 2.9).unwrap();
        assert!(Layout::of(&copy) == Layout::First && is(played(&copy, 1.), [1., 1.]));
        // Without the first one, the others are heard, here and in what is saved.
        for format in [Format::H264, Format::Vp9] {
            let to = export(&file, format, true, &loud(&[0., 1., 0.5])).unwrap();
            assert!(is(played(&to, 1.), [1., 0.5]), "{format:?}: {:?}", played(&to, 1.));
        }
    }

    #[test]
    fn a_group_alone_silences_nothing() {
        let t = |on, group| Heard { on, group };
        for (tracks, recorder, want) in [
            (vec![], true, Layout::Together),
            (vec![t(true, 1)], true, Layout::Together),
            (vec![t(true, 1), t(true, 1)], false, Layout::Together),
            (vec![t(true, 1), t(true, 1)], true, Layout::First),
            (vec![t(true, 0), t(true, 0)], true, Layout::Together),
            (vec![t(true, 1), t(false, 1)], false, Layout::First),
            (vec![t(true, 1), t(false, 2)], false, Layout::Together),
            (vec![t(false, 1), t(false, 1)], false, Layout::Together),
            (vec![t(false, 1), t(true, 1)], false, Layout::Together),
            (vec![t(true, MIX), t(false, MIX), t(false, MIX)], false, Layout::Mix),
            // Another program took one of them out.
            (vec![t(true, MIX), t(false, MIX)], false, Layout::First),
        ] {
            assert_eq!(Layout::among(&tracks, recorder), want, "{tracks:?} {recorder}");
        }
    }

    /// The recorder that switches all tracks on is known by the name it gives them.
    #[test]
    fn the_recorder_is_known_by_name() {
        use crate::mp4file::sized;
        let file = temp("recorder");
        for (name, want) in [(&b"OBS Audio Handler\0"[..], Layout::First), (b"SoundHandler\0", Layout::Together)] {
            let mut tkhd = [0; 84];
            (tkhd[3], tkhd[35]) = (3, 1);
            let trak = sized(b"trak", &[&sized(b"tkhd", &[&tkhd]), &sized(b"mdia", &[&sized(b"hdlr", &[&[0; 8], b"soun", &[0; 12], name])])]);
            std::fs::write(&file, sized(b"moov", &[&trak, &trak])).unwrap();
            assert_eq!(Layout::of(&file), want);
        }
        std::fs::remove_file(file).unwrap();
    }

    /// In an MKV the mark for the tracks that play by themselves says it.
    #[test]
    fn an_mkv_says_which_track_plays() {
        use crate::matroska::{el, num};
        let file = temp("default").with_extension("mkv");
        for (on, want) in [([Some(1), Some(0)], Layout::First), ([None, Some(0)], Layout::First), ([None, None], Layout::Together), ([Some(0), Some(0)], Layout::Together), ([Some(0), None], Layout::Together)] {
            let tracks: Vec<u8> = on.iter().flat_map(|on| el(0xAE, &[num(0x83, 2), on.map_or(Vec::new(), |on| num(0x88, on))].concat())).collect();
            std::fs::write(&file, [el(0x1A45_DFA3, &[]), el(0x1853_8067, &el(0x1654_AE6B, &tracks))].concat()).unwrap();
            assert_eq!(Layout::of(&file), want, "{on:?}");
        }
        std::fs::remove_file(file).unwrap();
    }

    /// A recording that ended before there was a mix: what is there isn't switched off.
    #[test]
    fn without_the_mix_the_others_are_on() {
        use crate::mp4file::{Holds, Mp4};
        let file = temp("no-mix");
        for (mixed, want) in [(true, vec![Layout::Mix.heard(0), Layout::Mix.heard(2)]), (false, vec![Heard::ALWAYS])] {
            let sound = || Holds::Aac { config: vec![0x11, 0x90], rate: RATE, channels: 2, bits: 192_000 };
            let mut to = Mp4::new(std::fs::File::create(&file).unwrap(), vec![sound(), sound(), sound()]).unwrap().sounds(Layout::Mix);
            for track in [0, 2].into_iter().skip(usize::from(!mixed)) {
                to.add(track, &[0; 9], 1024, true).unwrap();
            }
            to.finish().unwrap();
            assert_eq!(mp4meta::heard(&file).unwrap().0, want);
        }
        std::fs::remove_file(file).unwrap();
    }

    /// Sounds that come late, stop or have nothing: the mix goes on, in step, and never over full scale.
    #[test]
    fn the_mix_waits_for_no_sound() {
        let mut first = MixFirst::of(2, Layout::Mix, true);
        let mut mix: Vec<i16> = Vec::new();
        let mut give = |track: usize, start: u64, pcm: &[i16]| {
            if track == 0 {
                assert_eq!(start as usize * 2, mix.len());
                mix.extend(pcm);
            }
            Ok::<_, ()>(())
        };
        // The second begins after a second, comes up to a second late and ends two seconds early.
        for s in 0..5u64 {
            first.put(0, s * 48_000, &[20_000; 96_000], &mut give).unwrap();
            if (1..3).contains(&s) {
                first.put(1, s * 48_000, &[10_000; 96_000], &mut give).unwrap();
            }
        }
        first.end(&mut give).unwrap();
        assert_eq!(mix.len(), 5 * 96_000);
        for (s, want) in [20_000, 30_000, 30_000, 20_000, 20_000].into_iter().enumerate() {
            assert!(mix[s * 96_000..(s + 1) * 96_000].iter().all(|v| *v == want), "second {s}");
        }
        // In a file, sounds of the same time can be far apart.
        for (live, lost) in [(true, true), (false, false)] {
            let (mut first, mut mix) = (MixFirst::of(2, Layout::Mix, live), Vec::new());
            let mut give = |track: usize, _: u64, pcm: &[i16]| {
                mix.extend(pcm.iter().filter(|_| track == 0));
                Ok::<_, ()>(())
            };
            for (n, s) in [(0, 0), (0, 1), (0, 2), (0, 3), (1, 0), (1, 1), (1, 2), (1, 3)] {
                first.put(n, s * 48_000, &[1000; 96_000], &mut give).unwrap();
            }
            first.end(&mut give).unwrap();
            assert_eq!((mix.len(), mix.contains(&1000)), (4 * 96_000, lost));
        }
        // One sound needs no mix.
        let mut one = MixFirst::of(1, Layout::Mix, true);
        one.put(0, 5, &[1, 2], |track, start, pcm| { assert_eq!((track, start, pcm), (0, 5, &[1, 2][..])); Ok::<_, ()>(()) }).unwrap();
        one.end(|_, _, _| Err(())).unwrap();
    }
}
