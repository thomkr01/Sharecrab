//! A recording as a WebM file: VP9 pictures and one Opus track. For builds without the H.264 encoder.

use super::coder::Coded;
use crate::sound::{Chunk, Mixer, RATE};
use rusty_webm::CodedMovie;
use std::fs::File;
use std::io::{self, BufWriter};

/// Sound comes at most so many samples after it was heard.
pub const LATEST: u64 = RATE as u64 * 3 / 2;

type Answer<T> = Result<T, String>;

pub struct WebM {
    /// None once no more could be written.
    movie: Option<CodedMovie<BufWriter<File>>>,
    /// The same file, to see how much it holds.
    file: File,
    /// The first picture is there: the video begins with it.
    begun: bool,
    /// The file has one sound track, so several are mixed.
    mix: Option<Mixer>,
    /// Why no more could be written.
    broken: Option<String>,
}

impl WebM {
    pub fn new(file: File, (w, h): (u32, u32), sounds: usize) -> Answer<WebM> {
        let same = file.try_clone().map_err(|e| e.to_string())?;
        let movie = CodedMovie::new(BufWriter::new(file), w as usize, h as usize, sounds > 0).map_err(|e| e.to_string())?;
        // (A track of its own may have sound that comes late, so the mix waits for that as well.)
        let mix = (sounds > 0).then(|| Mixer::new(sounds).waiting(LATEST));
        Ok(WebM { movie: Some(movie), file: same, begun: false, mix, broken: None })
    }

    fn step(&mut self, step: impl FnOnce(&mut CodedMovie<BufWriter<File>>) -> io::Result<()>) -> Answer<()> {
        // (It says so each time, as not everyone looks at the first.)
        let Some(movie) = &mut self.movie else { return Err(self.broken.clone().unwrap_or_default()) };
        step(movie).map_err(|e| {
            self.movie = None;
            self.broken.insert(e.to_string()).clone()
        })
    }

    pub fn picture(&mut self, coded: Coded) -> Answer<()> {
        // (No data: the one before it stays.)
        if coded.data.is_empty() {
            return Ok(());
        }
        let time = if self.begun { coded.time.max(0) as u64 * 100 } else { 0 };
        self.begun = true;
        self.step(|movie| movie.picture(coded.data, time, coded.key))
    }

    pub fn sound(&mut self, track: usize, start: u64, samples: &[i16]) -> Answer<()> {
        let Some(mut mix) = self.mix.take() else { return Ok(()) };
        let result = mix.through(Chunk { track, start, samples: samples.to_vec() }, |start, pcm| self.step(|movie| movie.sound(start, &pcm)));
        self.mix = Some(mix);
        result
    }

    /// `end`: when the last picture ends (100 ns). Why the file holds less than it was given, if no more could
    /// be written: what's there can be played, only without an index.
    pub fn finish(mut self, end: i64) -> Answer<Option<String>> {
        if let Some(mut mix) = self.mix.take() {
            let from = mix.at();
            let _ = self.step(|movie| movie.sound(from, &mix.rest()));
        }
        if let Some(movie) = self.movie.take() {
            if let Err(e) = movie.finish(end.max(0) as u64 * 100) {
                self.broken = Some(format!("Couldn't finish the video: {e}"));
            }
        }
        match self.broken {
            // (Only the head of the file, which is smaller than this.)
            Some(why) if self.file.metadata().map_or(0, |m| m.len()) < 1000 => Err(why),
            broken => Ok(broken),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movie::Codec;
    use crate::mf::{decode, Setup, Writer};

    /// Pictures at 30 a second; the first one comes a little after the beginning.
    fn film(file: &std::path::Path, seconds: i64) -> Answer<()> {
        let writer = Writer::set_up(file, 320, 180, 30, 8000, 2, Setup { codec: Codec::Vp9, live: true })?;
        let mut written = Ok(());
        for i in 0..seconds * 30 {
            let px: Vec<u8> = (0..320 * 180 * 4i64).map(|p| (p * (i + 7) >> 6) as u8).collect();
            written = written.and(writer.write(&px, 3_000_000 + i * 333_333, 333_333));
        }
        written.and(writer.finish())
    }

    #[test]
    fn a_video_begins_with_its_first_picture() {
        let file = std::env::temp_dir().join(format!("sharecrab-begins-{}.webm", crate::naming::random_u64()));
        film(&file, 1).unwrap();
        let mut times = Vec::new();
        decode(&file, |_, _, _, t| times.push(t)).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!((times.len(), times[0]), (30, 0));
        assert!((times[1] - 3_333_333).abs() < 10_000, "{}", times[1]);
    }

    #[test]
    fn a_full_drive_is_said() {
        // (A device that is always full.)
        assert!(film(std::path::Path::new("/dev/full"), 5).is_err());
    }
}
