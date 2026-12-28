//! An edited picture is saved and copied beside the window, which goes on meanwhile.

use super::*;

/// What came of it.
pub struct Edited {
    /// The number that the picture has in the editor until then.
    pub id: u64,
    pub img: Arc<RgbaImage>,
    pub done: Done,
}

pub enum Done {
    /// A new picture for the history, and what to say.
    Saved(Item, Said),
    /// It's this one, which was saved before.
    There(Item, Said),
    /// It was never changed, and the file is there: nothing is saved.
    Unchanged(Said),
    /// Nowhere to put it.
    Not(Trouble),
    /// The job broke off, which the person knows by now.
    BrokeOff,
}

/// None: nothing. True: it's about something that went wrong.
pub type Said = Option<(String, bool)>;

pub struct Edit {
    pub id: u64,
    pub img: Arc<RgbaImage>,
    /// The picture in the history that holds all of this already.
    pub before: Option<Item>,
    /// The file that was opened.
    pub source: Option<PathBuf>,
    /// Nothing was changed in it.
    pub untouched: bool,
    /// Copied too, as "Save" does. (Then one that wasn't changed isn't saved again.)
    pub copy: bool,
    /// How it's taken into the history.
    pub taken: crate::editor::Pending,
}

/// Save it after all captures before it. The answer is `Event::Edited`, in any case.
pub fn save_edit(shared: &Arc<Shared>, edit: Edit) {
    let (shared, texts) = (shared.clone(), texts());
    save_later(move || {
        let (id, img) = (edit.id, edit.img.clone());
        let done = faults::run(Code::Capture, || edit.save(&shared.settings(), texts)).unwrap_or(Done::BrokeOff);
        shared.send(Event::Edited(Box::new(Edited { id, img, done })));
    });
}

impl Edit {
    /// `texts`: how many were copied when it was asked for (`copy_image_after`).
    fn save(self, s: &Settings, texts: u64) -> Done {
        // (Its file can be gone since: this is all there is of it then.)
        let original = self.source.as_ref().is_some_and(|p| p.is_file());
        let before = self.before.as_ref().filter(|i| Path::new(&i.path).is_file());
        if self.copy && self.untouched && original && before.is_none() {
            let copied = faults::attempt(Code::CopyPicture, || copy_image_after(&self.img, None, texts)) == Some(true);
            let says = if copied { "Nothing was changed, so no new picture was saved. Copied to clipboard" } else { "Nothing was changed, so no new picture was saved" };
            return Done::Unchanged(Some((says.into(), false)));
        }
        let (item, wrong, png) = match before {
            Some(item) => (item.clone(), None, None),
            None => match new_picture(s, &self.img, self.taken) {
                Ok(new) => new,
                Err(t) => return Done::Not(t),
            },
        };
        let is_wrong = wrong.is_some();
        let says = if self.copy {
            let copied = if faults::attempt(Code::CopyPicture, || copy_image_after(&self.img, png.as_deref(), texts)) == Some(true) { " and copied" } else { "" };
            let kept = if original { ". The original is kept" } else { "" };
            Some(wrong.unwrap_or_else(|| format!("Saved as {}{copied}{kept}", item.file_name())))
        } else {
            wrong
        };
        let says = says.map(|s| (s, is_wrong));
        if before.is_some() { Done::There(item, says) } else { Done::Saved(item, says) }
    }
}

/// The picture in the history, what to say when its folder didn't take it, and the file's bytes when it's a PNG.
type New = (Item, Option<String>, Option<Vec<u8>>);

/// Save a picture as a new capture in the screenshots folder. With what to say when that folder
/// didn't take it and another one did.
pub fn new_picture(s: &Settings, img: &RgbaImage, taken: crate::editor::Pending) -> Result<New, Trouble> {
    let (bytes, ext) = encode_somehow(img, s).ok_or_else(|| Trouble { path: s.screenshots_root(), error: std::io::Error::other("no picture format can hold it") })?;
    let info = NameInfo { width: img.width(), height: img.height(), ..taken.info };
    let (path, wrong) = keep(new_path(s, &info, taken.window, ext), &bytes, &other_folders(), false)?;
    let says = wrong.map(|t| format!("{} {}", t.says(s), is_in("capture", &path)));
    let item = Item {
        id: history::new_id(),
        kind: Kind::Image,
        path: path.to_string_lossy().into_owned(),
        time: naming::now().text(),
        unix: naming::unix_time(),
        url: String::new(),
        uploads: Vec::new(),
        source: taken.source,
        width: img.width(),
        height: img.height(),
        bytes: bytes.len() as u64,
        window: info.window(),
        more: Default::default(),
    };
    Ok((item, says, (ext == "png").then_some(bytes)))
}
