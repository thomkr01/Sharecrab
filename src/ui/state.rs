//! What the questions and results over the page hold.

use super::*;

/// "Bring over your ShareX setup?" with what was found and what to take.
pub(super) struct ImportPrompt {
    pub(super) found: crate::sharex_import::Found,
    pub(super) choices: crate::sharex_import::Choices,
    pub(super) running: bool,
    /// Asked by itself at start (offers "Don't ask again").
    pub(super) automatic: bool,
}

/// A QR code shown for a link or typed text.
pub(super) struct QrView {
    pub(super) text: String,
    pub(super) shown_for: String,
    pub(super) img: Option<image::RgbaImage>,
    pub(super) pic: Option<Pic>,
    pub(super) editable: bool,
}

impl QrView {
    pub(super) fn new(text: String, editable: bool) -> QrView {
        QrView { text, shown_for: String::from("\u{0}"), img: None, pic: None, editable }
    }
}

/// A red line over the page that something is done with.
pub(super) fn strip(id: &'static str, says: String, act: impl Fn(&mut Window, &mut gpui::App) + 'static) -> impl IntoElement {
    reach(row().id(id).relative())
        .flex_none()
        .h(px(34.0))
        .px(px(SPACE_XL))
        .mr(px(SPACE_M))
        .mb(px(SPACE_M))
        .rounded(px(ROUND))
        .bg(STRIP_ERROR)
        .text_color(Color32::WHITE)
        .cursor_pointer()
        .child("●")
        .child(says)
        .on_click(move |_, w, cx| act(w, cx))
}

/// Said at the next start (after the reason) when there was no room until the end.
pub(super) const LOST: &str = "A capture was lost when Sharecrab had to close.";

/// What couldn't be saved.
pub(super) struct Waiting {
    pub(super) full: bool,
    pub(super) folder: PathBuf,
    pub(super) says: String,
    /// They are only here, with the steps that are left.
    pub(super) captures: Vec<(Arc<image::RgbaImage>, crate::editor::Pending)>,
    /// What `captures` need on the drive.
    pub(super) size: u64,
    /// Recordings that had no room for more.
    pub(super) files: Vec<Partial>,
    /// The question is open (else a line over the page leads back to it).
    pub(super) open: bool,
    /// The window was brought forward for it.
    pub(super) shown: bool,
    /// Where Sharecrab was going: on when it's answered.
    pub(super) then: Option<Leave>,
}

pub(super) struct Partial {
    pub(super) files: Vec<(PathBuf, Option<u64>)>,
    pub(super) rest: Box<dyn FnOnce() + Send>,
}

/// The steps for a picture that is only to be saved.
pub(super) fn as_it_is(source: &str) -> crate::editor::Pending {
    let steps = tasks::Steps { save: true, ..Default::default() };
    crate::editor::Pending { info: Default::default(), window: false, source: source.into(), steps: Some(steps), held: None }
}

/// The after-capture window's capture.
pub(super) struct AfterView {
    pub(super) img: Arc<image::RgbaImage>,
    pub(super) pending: crate::editor::Pending,
}

/// What goes when something is deleted.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Gone {
    /// The file on this PC.
    File,
    /// Its uploads.
    Online,
    /// Its line in the history.
    Entry,
}

/// The after-upload window's file and link.
pub(super) struct AfterUploadView {
    pub(super) item: Item,
    pub(super) url: String,
    pub(super) by_itself: tasks::ByItself,
}

/// Old pictures on their way to the new screenshots folder.
pub(super) struct Moving {
    pub(super) control: Arc<movefiles::Control>,
    pub(super) from: Vec<PathBuf>,
    pub(super) to: PathBuf,
    /// Made from the items when they had this version.
    pub(super) places: Option<(u64, movefiles::Places)>,
}

impl Moving {
    fn places(&mut self, items: &Items) -> &mut (u64, movefiles::Places) {
        if self.places.as_ref().is_some_and(|(version, _)| *version != items.version()) {
            self.places = None;
        }
        self.places.get_or_insert_with(|| (items.version(), movefiles::Places::of(items)))
    }
}

/// The app, for a file mover.
pub(super) struct Holding<'a> {
    pub(super) app: &'a mut App,
    /// The gallery's pictures of these paths aren't needed any more.
    pub(super) old: Vec<String>,
}

impl movefiles::Held for Holding<'_> {
    fn items(&self) -> &[Item] {
        &self.app.items
    }

    fn at(&mut self, file: &Path) -> Vec<usize> {
        let App { moving, items, .. } = &mut *self.app;
        match moving {
            Some(m) => m.places(items).1.at(file),
            None => movefiles::Places::of(items).at(file),
        }
    }

    fn asks_about(&self, file: &Path) -> bool {
        let (app, name) = (&self.app, crate::os::files::one_name(file));
        let same = |p: &str| crate::os::files::one_name(Path::new(p)) == name;
        // (An import of a ShareX setup changes the history's paths itself.)
        app.import.as_ref().is_some_and(|i| i.running)
            || app.before_view.iter().flat_map(|v| &v.items).any(|i| same(&i.path))
            || app.deleting.iter().flat_map(|(_, all)| all).any(|i| same(&i.path))
            || app.waiting.iter().flat_map(|w| &w.files).flat_map(|f| &f.files).any(|(p, _)| crate::os::files::one_name(p) == name)
    }

    fn moved(&mut self, entries: &[usize], old: &Path, new: &Path) {
        let App { moving, items, .. } = &mut *self.app;
        let places = moving.as_mut().map(|m| m.places(items));
        let list: &mut Vec<Item> = items;
        list.moved(entries, old, new);
        if let Some((version, places)) = places {
            places.moved(old, new);
            *version = items.version();
        }
        let is_it = |i: &Item| crate::os::files::one_name(Path::new(&i.path)) == crate::os::files::one_name(old);
        for v in self.app.after_upload.iter_mut().filter(|v| is_it(&v.item)) {
            v.item.path = new.to_string_lossy().into_owned();
        }
        // (Removed ones can come back.)
        for it in self.app.undo.iter_mut().flat_map(|u| u.items()).filter(|i| is_it(i)) {
            it.moved_to(new);
        }
        self.old.push(old.to_string_lossy().into_owned());
    }
}

/// The before-upload window's file, or several that were selected.
pub(super) struct BeforeView {
    pub(super) items: Vec<Item>,
    pub(super) delete: bool,
    /// Pictures of auto capture: later ones are put to the same question.
    pub(super) by_itself: tasks::ByItself,
}

/// The clipboard upload's preview.
pub(super) struct ClipView {
    pub(super) content: tasks::ClipContent,
    /// A text as it's shown, and what's said about it: counted once, it can be very long.
    pub(super) text: (String, String),
    /// `ClipContent::sizes`.
    pub(super) sizes: Vec<Option<u64>>,
}

impl ClipView {
    pub(super) fn new((content, sizes): (tasks::ClipContent, Vec<Option<u64>>)) -> ClipView {
        let text = match &content {
            tasks::ClipContent::Text(t) => {
                let (letters, lines) = (t.chars().count(), t.lines().count().max(1));
                (t.chars().take(50_000).collect(), format!("Text · {letters} character{} · {lines} line{} · uploaded as a .txt file", s_of(letters), s_of(lines)))
            }
            _ => Default::default(),
        };
        ClipView { content, text, sizes }
    }
}

/// Where uploads go now, in words.
pub(super) fn self_dest(shared: &Arc<Shared>) -> String {
    let s = shared.settings();
    s.service.short().to_string()
}

/// The text read from a picture, shown for copying.
pub(super) struct OcrView {
    pub(super) title: &'static str,
    pub(super) text: String,
    pub(super) copied: bool,
    pub(super) link: usize,
    pub(super) by_itself: tasks::ByItself,
}

#[test]
fn a_copied_text_is_counted() {
    let says = |t: &str| ClipView::new((tasks::ClipContent::Text(t.into()), Vec::new())).text.1;
    assert!(says("a").starts_with("Text · 1 character · 1 line · ") && says("ab\nc").starts_with("Text · 4 characters · 2 lines · "));
}
