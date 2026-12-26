//! What the tools do with the files, on a thread of its own.

use super::choices::{Choices, SMALL_WIDTH};
use super::table::{Does, Ending, Saves, Takes, Tool};
use super::Outcome;
use crate::imgtools as it;
use crate::movie::Look;
use image::RgbaImage;
use std::path::{Path, PathBuf};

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
        match facts.does {
            Does::Run(_, work) => work(self, out),
            Does::Here(_) | Does::Answers(_) => Ok(()),
        }
    }

    fn first(&self) -> Result<&Path, String> {
        Ok(self.files.first().ok_or("no file chosen")?)
    }

    /// Run one picture through `f` for every file, saved beside it as `what`.
    fn each(&self, out: &mut Outcome, what: &str, ext: Option<&str>, f: impl Fn(RgbaImage) -> Result<RgbaImage, String>) -> Result<(), String> {
        for p in &self.files {
            let img = f(open(p)?)?;
            self.save(out, &img, p, what, &ext.map(|e| e.to_string()).unwrap_or_else(|| same_kind(p, &img)))?;
        }
        Ok(())
    }

    /// A picture beside `file`.
    fn save(&self, out: &mut Outcome, img: &RgbaImage, file: &Path, what: &str, ext: &str) -> Result<(), String> {
        let to = it::beside(file, what, ext);
        it::save(img, &to, 100)?;
        out.files.push(to);
        Ok(())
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

pub(super) fn resize(job: &Job, out: &mut Outcome) -> Result<(), String> {
    job.each(out, "resized", None, |i| Ok(it::resize(&i, job.with.w, job.with.h)))
}

pub(super) fn thumbnail(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let Choices { small, h, .. } = job.with;
    let (w, h) = (if small == 0 { SMALL_WIDTH } else { small }, if h == 0 { small.max(SMALL_WIDTH) } else { h });
    job.each(out, "thumbnail", None, |i| {
        let (w, h) = (w.min(i.width()), h.min(i.height()));
        Ok(image::DynamicImage::ImageRgba8(i).thumbnail(w, h).into_rgba8())
    })
}

pub(super) fn convert(job: &Job, out: &mut Outcome) -> Result<(), String> {
    job.each(out, "converted", Some(job.with.format), Ok)
}

pub(super) fn combine(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let list = job.files.iter().map(|p| open(p)).collect::<Result<Vec<_>, _>>()?;
    let img = it::combine(&list, job.with.vertical, job.with.gap).ok_or("the result would be too big")?;
    job.save(out, &img, job.first()?, "combined", "png")
}

pub(super) fn split(job: &Job, out: &mut Outcome) -> Result<(), String> {
    for p in &job.files {
        for (n, part) in it::split(&open(p)?, job.with.cols, job.with.rows).iter().enumerate() {
            job.save(out, part, p, &format!("part {}", n + 1), &same_kind(p, part))?;
        }
    }
    Ok(())
}

pub(super) fn watermark(job: &Job, out: &mut Outcome) -> Result<(), String> {
    job.each(out, "watermark", None, |i| it::watermark(&i, &job.with.text, job.with.size, job.with.opacity).ok_or("that didn't work for this picture".into()))
}

pub(super) fn effect(job: &Job, out: &mut Outcome) -> Result<(), String> {
    job.each(out, "effect", None, |i| Ok(it::effect(&i, job.with.effect, job.with.strength)))
}

pub(super) fn beautify(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let [a, b] = job.with.colours;
    job.each(out, "beautified", None, |i| Ok(it::beautify(&i, job.with.pad, job.with.radius, a, b)))
}

pub(super) fn compare(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let [a, b] = &job.files[..] else {
        out.error = Some("Choose exactly two pictures.".into());
        return Ok(());
    };
    let (same, diff) = it::compare(&open(a)?, &open(b)?)?;
    out.text = format!("{:.3} % of the pixels are identical", same * 100.0);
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
    for p in &job.files {
        out.files.push(it::strip(p)?);
    }
    Ok(())
}

pub(super) fn hash(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let h = it::hashes(job.first()?)?;
    out.text = h.iter().map(|(k, v)| format!("{k:8} {v}\n")).collect();
    let expected = job.with.expected.trim().to_ascii_lowercase();
    if !expected.is_empty() {
        match h.iter().find(|x| x.1 == expected) {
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
    let (first, what, ext) = job.one()?;
    let to = it::beside(first, what, ext);
    out.text = crate::vidtools::sheet(first, &to, job.with.cols, job.with.rows)?;
    out.files.push(to);
    Ok(())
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
    job.each(out, "no background", Some("png"), |i| crate::bgremove::remove(&i, Path::new(model), *card))
}

pub(super) fn video_convert(job: &Job, out: &mut Outcome) -> Result<(), String> {
    let c = &job.with;
    let o = crate::convert::Options { format: c.video_format(), quality: c.vquality, width: c.vwidth, start: c.from, end: c.to, fps: c.fps, sound: c.sound, ffmpeg: c.ffmpeg.clone(), plain_colours: c.plain_colours };
    job.make_one(out, &job.look, |first, to| crate::convert::convert(first, to, &o, &job.look))
}
