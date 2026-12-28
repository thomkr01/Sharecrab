//! What the tools do with the files, on a thread of its own.

use super::choices::{Choices, SMALL_WIDTH};
use super::table::{Does, Ending, Saves, Takes, Tool};
use super::Outcome;
use crate::cores;
use crate::imgtools as it;
use crate::movie::Look;
use image::RgbaImage;
use std::path::{Path, PathBuf};

/// Said of an animation where one picture is worked on.
pub const FIRST_ONLY: &str = "Only the first picture of a moving one is used.";

pub(super) struct Job {
    pub tool: Tool,
    pub files: Vec<PathBuf>,
    pub with: Choices,
    pub look: Look,
}

fn open(p: &Path) -> Result<RgbaImage, String> {
    it::open(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// The file's own kind where it can be written. iPhone photos, AVIF and JPEG XL become what suits the picture
/// that is made (`written_as`). Everything else becomes PNG.
fn same_kind(p: &Path, made: &RgbaImage) -> String {
    let e = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ["png", "jpg", "jpeg", "webp", "bmp"].contains(&e.as_str()) {
        e
    } else if ["heic", "heif", "avif", "jxl"].contains(&e.as_str()) {
        it::written_as(made).into()
    } else {
        "png".into()
    }
}

impl Job {
    pub fn run(&self, out: &mut Outcome) -> Result<(), String> {
        let facts = self.tool.facts();
        if facts.takes != Takes::Nothing {
            self.first()?;
        }
        let done = match facts.does {
            Does::Run(_, work) => work(self, out),
            Does::Here(_) | Does::Answers(_) => Ok(()),
        };
        // (Also when some of the files failed.)
        let made = !out.files.is_empty() || !out.text.is_empty();
        if matches!(facts.takes, Takes::Pictures(_)) && self.tool != Tool::Strip && made && self.files.iter().any(|f| crate::picturefiles::moves(f)) {
            out.text += if out.text.is_empty() { "" } else { "\n" };
            out.text += FIRST_ONLY;
        }
        done
    }

    fn first(&self) -> Result<&Path, String> {
        Ok(self.files.first().ok_or("no file chosen")?)
    }

    /// Run one picture through `f` for every file, saved beside it as `what`.
    fn each(&self, out: &mut Outcome, what: &str, ext: Option<&str>, f: impl Fn(RgbaImage) -> Result<RgbaImage, String> + Sync) -> Result<(), String> {
        self.each_on(self.at_once(|size| size), out, what, ext, f)
    }

    /// The same for so many files side by side. They are saved in their order, and one that can't be read doesn't stop
    /// the others.
    fn each_on(&self, at_once: usize, out: &mut Outcome, what: &str, ext: Option<&str>, f: impl Fn(RgbaImage) -> Result<RgbaImage, String> + Sync) -> Result<(), String> {
        let mut failed = Failed::default();
        cores::in_order(at_once, self.files.iter(), |p| {
            let img = f(open(p)?).map_err(|e| format!("{}: {e}", p.display()))?;
            Ok(Made::new(&img, p, ext.map(|e| e.to_string()).unwrap_or_else(|| same_kind(p, &img))))
        }, |made: Result<Made, String>| {
            failed.note(made.and_then(|m| m.save(out, what)));
            Ok::<_, String>(())
        })?;
        failed.end()
    }

    /// So many of the files are opened at the same time, by the larger one of a picture and what `made` says it
    /// becomes. (One whose size its file doesn't tell at once uses all cores by itself.)
    fn at_once(&self, made: impl Fn((u32, u32)) -> (u32, u32)) -> usize {
        let pixels = |(w, h): (u32, u32)| u64::from(w) * u64::from(h);
        // (By what is in it: an ending can be wrong.)
        let size = |p: &PathBuf| {
            let size = image::ImageReader::open(p).and_then(|r| r.with_guessed_format()).ok().and_then(|r| r.into_dimensions().ok());
            size.map_or(u64::MAX, |size| pixels(size).max(pixels(made(size))))
        };
        if self.files.len() < 2 || cores::usable(2) == 1 { 1 } else { cores::pictures(4, self.files.iter().map(size).max().unwrap_or(0)) }
    }

    /// All the pictures, for a tool that needs them at the same time.
    fn open_all(&self) -> Result<Vec<RgbaImage>, String> {
        cores::each(self.at_once(|size| size), &self.files, |p| open(p)).into_iter().collect()
    }

    /// A picture beside `file`.
    fn save(&self, out: &mut Outcome, img: &RgbaImage, file: &Path, what: &str, ext: &str) -> Result<(), String> {
        Made::new(img, file, ext.into()).save(out, what)
    }

    /// The first file, what the one made from it is called, and its ending: as the page says it.
    fn one(&self) -> Result<(&Path, &'static str, &'static str), String> {
        let first = self.first()?;
        let Saves::One(what, ending) = self.tool.facts().saves else { return Err("this tool saves no single file".into()) };
        let ext = match ending {
            Ending::Always(ext) => ext,
            Ending::Part => crate::vidtools::part_ext(first),
            Ending::Chosen(ext) => ext(&self.with),
        };
        Ok((first, what, ext))
    }

    /// Make that one file; it's there only when it's whole. `look` stops it, where it can be stopped.
    fn make_one(&self, out: &mut Outcome, look: &Look, make: impl FnOnce(&Path, &Path) -> Result<String, String>) -> Result<(), String> {
        let (first, what, ext) = self.one()?;
        let (file, text) = it::make_beside(first, what, ext, look, |to| make(first, to))?;
        out.files.push(file);
        out.text = text;
        Ok(())
    }
}

/// What went wrong with some files, while the others went on.
#[derive(Default)]
struct Failed(Vec<String>);

impl Failed {
    fn note(&mut self, done: Result<(), String>) {
        self.0.extend(done.err());
    }

    /// The first ones are told, and of the others how many there are.
    fn end(mut self) -> Result<(), String> {
        const TOLD: usize = 5;
        let more = self.0.len().saturating_sub(TOLD);
        self.0.truncate(TOLD);
        if more > 0 {
            self.0.push(format!("\u{2026} and {more} more"));
        }
        if self.0.is_empty() { Ok(()) } else { Err(self.0.join("\n")) }
    }
}

/// A picture packed as the file it is saved as.
struct Made<'a> {
    beside: &'a Path,
    ext: String,
    bytes: Result<Vec<u8>, String>,
}

impl<'a> Made<'a> {
    fn new(img: &RgbaImage, beside: &'a Path, ext: String) -> Self {
        Made { beside, bytes: it::file_of(img, &ext, 100), ext }
    }

    fn save(self, out: &mut Outcome, what: &str) -> Result<(), String> {
        let bytes = self.bytes.map_err(|e| format!("{}: {e}", self.beside.display()))?;
        let to = it::beside(self.beside, what, &self.ext);
        crate::savefile::write_whole(&to, &bytes).map_err(|e| format!("{}: {e}", self.beside.display()))?;
        out.files.push(to);
        Ok(())
    }
}

const TOO_BIG: &str = "the result would be too big";

pub(super) fn resize(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let at_once = job.at_once(|size| it::new_size(size, job.with.w, job.with.h));
    job.each_on(at_once, out, "resized", None, |i| it::resize(&i, job.with.w, job.with.h).ok_or(TOO_BIG.into()))
}

pub(super) fn thumbnail(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let Choices { small, h, .. } = job.with;
    // (The side that isn't given has no limit.)
    let (w, h) = match (small, h) {
        (0, 0) => (SMALL_WIDTH, SMALL_WIDTH),
        (w, h) => (if w == 0 { u32::MAX } else { w }, if h == 0 { u32::MAX } else { h }),
    };
    job.each(out, "thumbnail", None, |i| {
        let (w, h) = (w.min(i.width()), h.min(i.height()));
        Ok(crate::shrink::thumbnail(i, w, h))
    })
}

pub(super) fn convert(job: &Job, out: &mut Outcome) -> Result<(), String> {
    job.each(out, "converted", Some(job.with.format), Ok)
}

pub(super) fn combine(job: &Job, out: &mut Outcome) -> Result<(), String> {
    // (Before all of them take their memory. Some files don't say their size here: they count after that.)
    it::combined(job.files.iter().filter_map(|p| it::size(p)), job.with.vertical, job.with.gap).ok_or(TOO_BIG)?;
    let img = it::combine(&job.open_all()?, job.with.vertical, job.with.gap).ok_or(TOO_BIG)?;
    job.save(out, &img, job.first()?, "combined", "png")
}

pub(super) fn split(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let mut failed = Failed::default();
    for p in &job.files {
        failed.note(open(p).and_then(|img| {
            let (parts, mut n) = (it::split(&img, job.with.cols, job.with.rows), 0);
            cores::in_order(cores::usable(4), parts.iter(), |part| Made::new(part, p, same_kind(p, part)), |made| {
                n += 1;
                made.save(out, &format!("part {n}"))
            })
        }));
    }
    failed.end()
}

pub(super) fn watermark(job: &Job, out: &mut Outcome) -> Result<(), String> {
    job.each(out, "watermark", None, |i| it::watermark(&i, &job.with.text, job.with.size, job.with.opacity).ok_or("that didn't work for this picture".into()))
}

pub(super) fn effect(job: &Job, out: &mut Outcome) -> Result<(), String> {
    job.each(out, "effect", None, |i| Ok(it::effect(&i, job.with.effect, job.with.strength)))
}

pub(super) fn beautify(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let [a, b] = job.with.colours;
    let edge = 2 * job.with.pad;
    job.each_on(job.at_once(|(w, h)| (w.saturating_add(edge), h.saturating_add(edge))), out, "beautified", None, |i| {
        let pixels = |(w, h): (u32, u32)| u64::from(w) * u64::from(h);
        // (One that couldn't be opened again.)
        if pixels((i.width() + edge, i.height() + edge)) > crate::colours::LARGEST {
            return Err(TOO_BIG.into());
        }
        Ok(it::beautify(&i, job.with.pad, job.with.radius, a, b))
    })
}

pub(super) fn compare(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let [a, _] = &job.files[..] else {
        out.error = Some("Choose exactly two pictures.".into());
        return Ok(());
    };
    let both = job.open_all()?;
    let (same, diff) = it::compare(&both[0], &both[1])?;
    // (Rounded down: 100 is said only when all are.)
    out.text = format!("{:.3} % of the pixels are identical", (same * 100_000.0).floor() / 1000.0);
    if same < 1.0 {
        job.save(out, &diff, a, "differences", "png")?;
    }
    Ok(())
}

pub(super) fn icon(job: &Job, out: &mut Outcome) -> Result<(), String> {
    job.each(out, "icon", Some("ico"), Ok)
}

pub(super) fn metadata(job: &Job, out: &mut Outcome) -> Result<(), String> {
    out.text = it::metadata(job.first()?).iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
    Ok(())
}

pub(super) fn strip(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let mut failed = Failed::default();
    for p in &job.files {
        failed.note(it::strip(p).map(|made| out.files.push(made)).map_err(|e| format!("{}: {e}", p.display())));
    }
    failed.end()
}

pub(super) fn hash(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let expected = job.with.expected.trim().to_ascii_lowercase();
    // (It can have the name of its kind or of the file beside it, as it is published.)
    let words: Vec<&str> = expected.split(|c: char| !c.is_ascii_hexdigit()).collect();
    let h = it::hashes(job.first()?, words.iter().any(|word| word.len() == 128))?;
    out.text = h.iter().map(|(k, v)| format!("{k:8} {v}\n")).collect();
    if !expected.is_empty() {
        match h.iter().find(|x| words.contains(&x.1.as_str())) {
            Some((k, _)) => out.text.push_str(&format!("\nMatches ({k}).")),
            None => out.error = Some("It doesn't match the expected fingerprint.".into()),
        }
    }
    Ok(())
}

pub(super) fn folder_list(job: &Job, out: &mut Outcome) -> Result<(), String> {
    out.text = it::folder_list(job.first()?);
    Ok(())
}

pub(super) fn video_trim(job: &Job, out: &mut Outcome) -> Result<(), String> {
    job.make_one(out, &Look::default(), |first, to| crate::vidtools::trim(first, to, job.with.from, job.with.to))
}

pub(super) fn video_gif(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let Choices { from, to: end, fps, w, .. } = job.with;
    let secs = if end > from { end - from } else { 0.0 };
    let edit = crate::mf::Edit { look: job.look.clone(), plain_colours: job.with.plain_colours, ..Default::default() };
    job.make_one(out, &job.look, |first, to| crate::vidtools::to_gif(first, to, from, secs, fps, w, &edit))
}

pub(super) fn video_sheet(job: &Job, out: &mut Outcome) -> Result<(), String> {
    job.make_one(out, &Look::default(), |first, to| crate::vidtools::sheet(first, to, job.with.cols, job.with.rows))
}

pub(super) fn gif_trim(job: &Job, out: &mut Outcome) -> Result<(), String> {
    job.make_one(out, &Look::default(), |first, to| crate::vidtools::gif_trim(first, to, job.with.from, job.with.to))
}

pub(super) fn clipboard(_: &Job, out: &mut Outcome) -> Result<(), String> {
    let (text, img) = crate::inspect::clipboard();
    out.text = text;
    if let Some(i) = img {
        let to = crate::os::files::working_folder().join(format!("Sharecrab clipboard {}.png", crate::naming::random_u64() % 100_000));
        it::save(&i, &to, 100)?;
        out.files.push(to);
    }
    Ok(())
}

pub(super) fn window(job: &Job, out: &mut Outcome) -> Result<(), String> {
    out.text = if job.with.later {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::inspect::front()
    } else {
        crate::inspect::windows()
    };
    Ok(())
}

pub(super) fn background(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let (model, card) = &job.with.model;
    if model.is_empty() {
        out.error = Some("Choose a model first (or download the small one).".into());
        return Ok(());
    }
    // (The model uses all cores by itself.)
    job.each_on(1, out, "no background", Some("png"), |i| crate::bgremove::remove(&i, Path::new(model), *card))
}

pub(super) fn video_convert(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let c = &job.with;
    // (The page can still be looking for it.)
    let ffmpeg = if c.video_format() == crate::convert::Format::Av1 { crate::convert::find_ffmpeg(&c.ffmpeg) } else { None };
    let o = crate::convert::Options { format: c.video_format(), quality: c.vquality, width: c.vwidth, start: c.from, end: c.to, fps: c.fps, sound: c.sound, ffmpeg, plain_colours: c.plain_colours };
    job.make_one(out, &job.look, |first, to| crate::convert::convert(first, to, &o, &job.look))
}
