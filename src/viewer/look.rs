//! What the viewer shows: the picture, the buttons at the bottom, the time line and the questions.

use super::alarm::Alarm;
use super::files::is_gif;
use super::shown::Shown;
use super::video::{Video, FINISHED, LOADING};
use super::{Media, Viewer, BAR};
use crate::convert::Format;
use crate::icons::{ask_buttons, ask_delete, ask_head, col, icon, lend, lit, mouse_used, over, pal, screen_palette, text_font, Tipped, BODY};
use crate::style::{LIGHT_INK, ROUND, SPACE_M, SPACE_WIDE, SPACE_XL, SPACE_XS, SPACE_XXL};
use crate::timeline::{self, Scrub, SIDE, SMALL_TEXT};
use gpui::{div, img, prelude::*, px, AnyElement, Context, Div, ObjectFit, StyledImage, Window};

/// What the buttons at the bottom do (`Viewer::press`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Act {
    PlayPause,
    Mute,
    Back,
    Forward,
    EditVideo,
    EditPhoto,
    FullScreen,
    FileLocation,
    // Only while a video is edited:
    Split,
    Delete,
    Undo,
    Redo,
    Crop,
    WholePicture,
    /// The save button, which opens the list of file types.
    SaveAs,
    Cancel,
}

/// A button at the bottom: an icon, a word, or both.
struct Button {
    act: Act,
    icon: &'static str,
    word: &'static str,
    tip: &'static str,
    main: bool,
    off: bool,
}

impl Button {
    fn new(act: Act, icon: &'static str, tip: &'static str) -> Self {
        Self { act, icon, word: "", tip, main: false, off: false }
    }
    fn word(self, word: &'static str) -> Self {
        Self { word, ..self }
    }
    /// It can't be used now.
    fn off(self, off: bool) -> Self {
        Self { off, ..self }
    }
    /// The round one that stands out.
    fn main(self) -> Self {
        Self { main: true, ..self }
    }
}

/// The buttons on the left, in the middle and on the right.
#[derive(Default)]
struct Buttons {
    left: Vec<Button>,
    middle: Vec<Button>,
    right: Vec<Button>,
}

/// The save button with its list: the kinds this PC can make, the last one marked.
fn save_as(button: impl IntoElement, last: Format, cx: &Context<Viewer>) -> impl IntoElement {
    let formats: Vec<Format> = Format::EDITED.into_iter().filter(|f| f.possible(|| {})).collect();
    let (labels, notes): (Vec<_>, Vec<_>) = formats.iter().map(|f| (f.label(), f.note())).unzip();
    let at = formats.iter().position(|f| *f == last);
    let view = cx.weak_entity();
    crate::icons::dropdown("save-as", labels, at, move |i, window, cx| {
        let format = formats[i];
        let _ = view.update(cx, |view, cx| view.save_edit(format, window, cx));
    })
    .notes(notes)
    .face(button)
}

/// The large play button in the middle of a video that stands still.
fn large_play(cx: &Context<Viewer>) -> Div {
    let big = div()
        .id("play-here")
        .occlude()
        .size(px(112.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(pal().field.gamma_multiply(0.78))
        .border_2()
        .border_color(LIGHT_INK)
        .hover(|s| s.bg(pal().button_hover))
        // The triangle looks centred a little to the right.
        .child(icon("\u{E768}", 48., LIGHT_INK).ml(px(6.)))
        .on_click(cx.listener(|view, _, window, cx| {
            view.clicked = false;
            view.press(Act::PlayPause, window, cx);
        }));
    div().absolute().inset_0().flex().items_center().justify_center().child(big)
}

/// To the next picture in the folder, or the one before, at a side of the picture.
fn arrow(id: &'static str, sign: &'static str, forward: bool, cx: &Context<Viewer>) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .absolute()
        .top_0()
        .bottom_0()
        .my_auto()
        .h(px(72.))
        .w(px(44.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .rounded(px(ROUND))
        .text_2xl()
        .bg(pal().panel.gamma_multiply(0.69))
        .hover(|s| s.bg(pal().button_hover))
        .child(sign)
        .on_click(cx.listener(move |view, _, window, cx| view.step(forward, window, cx)))
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // It's dark in every theme, like the viewer that's a program of its own.
        let lent = lend(screen_palette(), pal().dark);
        self.catch_up(window, cx);
        let played = self.played();
        let stage = self.stage(cx);
        let bar = self.bar(played, window, cx);
        let page = div()
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .capture_any_mouse_down(|_, _, _| mouse_used())
            .on_key_down(cx.listener(Self::key))
            .flex()
            .flex_col()
            .bg(pal().field)
            .font_family(text_font())
            .text_size(px(BODY))
            .text_color(LIGHT_INK)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .map(|d| Self::looks(d, cx))
                    .child(stage)
                    .when(self.edit.is_none(), |d| {
                        d.child(Self::looks(arrow("previous", "‹", false, cx), cx).left(px(SPACE_XL))).child(Self::looks(arrow("next", "›", true, cx), cx).right(px(SPACE_XL)))
                    })
                    .children(self.crop(cx))
                    .children(self.message.as_ref().filter(|_| window.is_fullscreen()).zip(self.says.clone()).map(|((failed, _), says)| {
                        div().absolute().right(px(SPACE_XL)).bottom(px(SPACE_XL)).max_w(px(404.)).child(crate::icons::message(*failed, pal().tile_hover).child(says))
                    })),
            )
            .children(played.map(|(length, now)| self.time_line(length, now, cx)))
            .child(bar)
            .children(self.edit_line(window, cx))
            .children(self.question(cx))
            .child(lent);
        let name = self.says.clone().unwrap_or_else(|| self.path.file_name().unwrap_or_default().to_string_lossy().into_owned());
        crate::sys::window::framed(&name, crate::titlebar::Bar::Other, page, window)
    }
}

impl Viewer {
    /// Everything that has gone on since the window was last drawn.
    fn catch_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A click on a list's button leaves no one with the keyboard: the viewer takes it back.
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        crate::icons::begin_view(window);
        self.look.follow();
        // (Nothing draws the near part any more.)
        if !self.look.zoomed() {
            self.look.free(cx);
        }
        self.hold_sign_out(window);
        for old in self.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        let stop = self.edit_tick(window);
        self.video_rests(window, cx);
        if let (Some(scrub), Media::Video(video)) = (&mut self.scrub, &mut self.media) {
            video.follow(scrub, window);
        }
        self.refit(window, cx);
        // (A GIF can go round for ever.)
        self.awake.keep(matches!(&self.media, Media::Video(video) if video.plays() && !is_gif(&video.path)));
        let Media::Video(video) = &mut self.media else {
            self.alarm = None;
            return;
        };
        match video.tick(stop, window) {
            Some(at) => self.alarm.get_or_insert_with(|| Alarm::new(cx)).ring(at),
            // (`edit_line` needs it while something is on its way.)
            None if video.stands_still() && self.edit.is_none() => self.alarm = None,
            None => {}
        }
    }

    /// The player's time line: its length once known, and how far it is, or where it's held.
    /// A GIF has none, and the editor has its own.
    fn played(&self) -> Option<(Option<f64>, f64)> {
        let Media::Video(video) = &self.media else { return None };
        if self.edit.is_some() || is_gif(&video.path) {
            return None;
        }
        let length = video.length.get().copied();
        let now = self.scrub.as_ref().map(Scrub::at).unwrap_or_else(|| match length {
            Some(length) if video.ended => length,
            _ => video.time().min(length.unwrap_or(f64::MAX)),
        });
        Some((length, now))
    }

    /// The picture, or what is said in its place.
    fn stage(&self, cx: &mut Context<Self>) -> Div {
        let view = cx.weak_entity();
        let measure = self.room.measure(move |_, cx| {
            let _ = view.update(cx, |_, cx| cx.notify());
        });
        let stage = div()
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|view, e: &gpui::MouseDownEvent, window, _| {
                // Both clicks on the picture: the first one may have been on the play button.
                if e.click_count == 1 {
                    view.clicked = true;
                } else if std::mem::take(&mut view.clicked) {
                    view.full_screen(window);
                }
            }))
            .min_w_0()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .relative()
            .overflow_hidden()
            .child(measure);
        match &self.media {
            Media::Video(video) => {
                let Some(frame) = &video.frame else { return stage.child(div().p(px(SPACE_WIDE)).child(video.status.clone())) };
                let picture = match frame {
                    Shown::Memory(p, _) => img(p.drawn().clone()).size_full().object_fit(ObjectFit::Contain).into_any_element(),
                    #[cfg(windows)]
                    Shown::Card(p) => crate::sys::card::drawn(p.clone()),
                };
                // (While editing the large button would be in the way.)
                let stopped = self.edit.is_none() && self.scrub.is_none() && (video.paused || video.ended && !is_gif(&video.path));
                stage.child(picture).when(stopped, |d| d.child(large_play(cx)))
            }
            Media::Picture(image) => self.picture(stage, image, cx),
            // (Narrow enough for the arrows at the sides.)
            Media::Note(text) => stage.child(div().p(px(SPACE_WIDE)).max_w(px(480.)).text_center().child(text.clone())),
        }
    }

    fn buttons(&self, window: &Window) -> Buttons {
        let mut b = Buttons::default();
        match &self.media {
            Media::Video(video) => self.video_buttons(video, &mut b),
            Media::Picture(image) if image.full.frame_count() == 1 => b.right.push(Button::new(Act::EditPhoto, "\u{E70F}", "").word("Edit photo")),
            Media::Picture(_) | Media::Note(_) => {}
        }
        if self.edit.is_none() {
            b.right.push(Button::new(Act::FullScreen, if window.is_fullscreen() { "\u{E73F}" } else { "\u{E740}" }, "Full screen (F11)"));
            b.right.push(Button::new(Act::FileLocation, "\u{E8B7}", "Open file location"));
        }
        b
    }

    fn video_buttons(&self, video: &Video, b: &mut Buttons) {
        let play = Button::new(Act::PlayPause, if video.stands_still() { "\u{E768}" } else { "\u{E769}" }, "Play or pause (Space)").main();
        let sound = Button::new(Act::Mute, if video.muted { "\u{E74F}" } else { "\u{E767}" }, "Sound on or off");
        if let Some(edit) = &self.edit {
            b.left.extend([play, sound]);
            b.middle.extend([
                Button::new(Act::Split, "\u{E8C6}", "Cut at the playhead (S)").word("Split"),
                Button::new(Act::Delete, "\u{E74D}", "Delete what is selected (Delete)").word("Delete").off(!edit.can_delete()),
                Button::new(Act::Undo, "\u{E7A7}", "Undo (Ctrl+Z)").off(!edit.list.can_undo()),
                Button::new(Act::Redo, "\u{E7A6}", "Redo (Ctrl+Y)").off(!edit.list.can_redo()),
                if edit.cropping { Button::new(Act::WholePicture, "\u{E7A8}", "").word("Whole picture") } else { Button::new(Act::Crop, "\u{E7A8}", "").word("Crop") },
            ]);
            b.right.extend([Button::new(Act::SaveAs, "", "").word("Save as\u{2026}").main(), Button::new(Act::Cancel, "", "").word("Cancel")]);
        } else if is_gif(&video.path) {
            // A GIF of one picture has nothing to play.
            if !video.ended || video.pictures > 1 {
                b.middle.push(play);
            }
        } else {
            b.middle.extend([
                Button::new(Act::Back, "", "Back 10 seconds").word("\u{2212}10 s"),
                play,
                Button::new(Act::Forward, "", "Forward 10 seconds").word("+10 s"),
            ]);
            b.right.extend([sound, Button::new(Act::EditVideo, "\u{E70F}", "").word("Edit video")]);
        }
    }

    /// How far it is, and what the video has to say, beside the buttons.
    fn says(&self, played: Option<(Option<f64>, f64)>) -> String {
        let Media::Video(video) = &self.media else { return String::new() };
        let whole = |t: f64| timeline::whole_clock(t as u64);
        let says = match (&self.edit, played) {
            (Some(edit), _) => {
                let (at, length) = edit.times();
                format!("{} / {}", timeline::clock(at), timeline::clock(length))
            }
            (None, Some((Some(length), now))) => format!("{} / {}", whole(now), whole(length)),
            (None, Some((None, now))) => whole(now),
            (None, None) => String::new(),
        };
        if video.frame.is_some() && self.scrub.is_none() && !["", FINISHED, LOADING].contains(&video.status.as_str()) {
            return format!("{says}  {}", video.status);
        }
        says
    }

    /// The bar at the bottom.
    fn bar(&self, played: Option<(Option<f64>, f64)>, window: &Window, cx: &Context<Self>) -> Div {
        let Buttons { left, middle, right } = self.buttons(window);
        // The sides are equally wide, so the middle stays in the middle.
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_M))
            .min_h(px(BAR))
            .px(px(SPACE_XL))
            .py(px(SPACE_XS))
            .bg(pal().bg)
            .child(div().flex().flex_1().items_center().child(self.group(left, cx)).child(div().min_w_0().truncate().text_color(pal().weak).child(self.says(played))).children(self.shown_size()))
            .child(self.group(middle, cx))
            .child(div().flex().flex_1().justify_end().child(self.group(right, cx)))
    }

    fn group(&self, buttons: Vec<Button>, cx: &Context<Self>) -> Div {
        div().flex().flex_none().items_center().gap(px(SPACE_XS)).children(buttons.into_iter().map(|b| self.button(b, cx)))
    }

    fn button(&self, b: Button, cx: &Context<Self>) -> AnyElement {
        let act = b.act;
        let (back, over, ink) = if b.main { (gpui::Hsla::from(pal().accent), lit(pal().accent, pal().on_accent()), pal().on_accent()) } else { (gpui::Hsla::from(gpui::rgba(0)), pal().button_hover, LIGHT_INK) };
        let ink = if b.off { pal().weak } else { ink };
        let button = div()
            .id(("act", act as usize))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(SPACE_M))
            .h(px(40.))
            .min_w(px(40.))
            .when(!b.word.is_empty(), |d| d.px(px(SPACE_XL)))
            .map(|d| if b.main { d.rounded_full() } else { d.rounded(px(ROUND)) })
            .whitespace_nowrap()
            .bg(back)
            .text_color(ink)
            .when(!b.off, |d| d.cursor_pointer().hover(move |s| s.bg(over)))
            .when(!b.icon.is_empty(), |d| d.child(icon(b.icon, 16., ink)))
            .when(!b.word.is_empty(), |d| d.child(b.word))
            .when(act == Act::SaveAs, |d| d.child(icon("\u{E70D}", 10., ink)))
            .on_click(cx.listener(move |view, _, window, cx| {
                if !b.off {
                    view.press(act, window, cx)
                }
            }))
            .tip(b.tip);
        // (No list while a file is being saved.)
        let saving = self.edit.as_ref().is_some_and(|e| e.saving);
        if act == Act::SaveAs && !saving { save_as(button, self.format(), cx).into_any_element() } else { button.into_any_element() }
    }

    fn time_line(&self, length: Option<f64>, now: f64, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        timeline::line(length, now, self.scrub.is_some(), move |press, to, cx| {
            let _ = view.update(cx, |viewer, cx| {
                viewer.scrubbed(press, to, length.unwrap_or(0.));
                cx.notify();
            });
        })
    }

    /// The crop on the picture, while it's being set.
    fn crop(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let edit = self.edit.as_ref().filter(|e| e.cropping)?;
        let Media::Video(video) = &self.media else { return None };
        let (w, h) = video.frame.as_ref()?.size();
        Some(self.crop_box(edit, w as f32, h as f32, cx))
    }

    /// The editor's time line, under the buttons, with what it says below.
    fn edit_line(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let edit = self.edit.as_mut()?;
        let width = f32::from(window.viewport_size().width);
        let touched = cx.weak_entity();
        let timeline = edit.element(width, &mut self.retired, move |t, _, cx| {
            let _ = touched.update(cx, |viewer, cx| viewer.edit_touch(t, cx));
        });
        // (So often is enough for how far a save is, and for pictures and sound that come one by one.)
        const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(50);
        if edit.waits() && matches!(&self.media, Media::Video(video) if video.stands_still()) {
            self.alarm.get_or_insert_with(|| Alarm::new(cx)).ring(std::time::Instant::now() + LOOK_AGAIN);
        }
        let says = edit.look.says().filter(|_| edit.saving).unwrap_or_else(|| edit.status());
        let muted = !edit.saving && matches!(&self.media, Media::Video(video) if video.muted);
        let says = says + edit.sound_note(muted);
        let timeline = div().flex_none().w_full().child(timeline).on_scroll(cx.listener(|view, e: &gpui::ScrollEvent, _, cx| {
            let by = e.delta.pixel_delta(px(20.));
            let lines = if f32::from(by.y) != 0. { f32::from(by.y) } else { f32::from(by.x) } / 20.;
            if let Some(edit) = &mut view.edit {
                edit.wheel(e.position.x.into(), lines, e.modifiers.control);
                cx.notify();
            }
        }));
        let status = div().flex().flex_none().justify_between().gap(px(SPACE_XXL)).px(px(SIDE)).py(px(SPACE_XS)).text_size(px(SMALL_TEXT)).text_color(pal().weak)
            .child(div().min_w_0().truncate().child(says))
            .child(div().flex_none().child("Ctrl + wheel: zoom    Wheel: scroll"));
        Some(div().flex().flex_col().flex_none().bg(pal().bg).child(timeline).child(status))
    }

    /// Whether the file is to be deleted, or what becomes of an edit that isn't saved.
    fn question(&self, cx: &Context<Self>) -> Option<Div> {
        if !self.asking && !self.asks_to_close() {
            return None;
        }
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let view = cx.weak_entity();
        let asks = if self.asking {
            ask_delete(format!("{name} goes to {}.", crate::sys::words::BIN), "Delete", move |yes, window, cx| {
                let _ = view.update(cx, |view, cx| view.answer(yes, window, cx));
            })
        } else {
            let stay = cx.listener(|view, _: &(), window, cx| view.answer_close(0, window, cx));
            let buttons = ask_buttons(&[("Cancel", false), ("Don't save", false), (crate::movie::by_kind("Save as MP4", "Save as WebM"), true)], move |k, window, cx| {
                let _ = view.update(cx, |view, cx| view.answer_close(k, window, cx));
            });
            let head = ask_head("\u{E74E}", "Save your changes?", format!("{name} has changes that aren't saved yet."));
            over("leave-edit", 440.0, move |window, cx| stay(&(), window, cx), col().child(head).child(buttons))
        };
        Some(div().absolute().inset_0().text_color(pal().text).child(asks))
    }
}
