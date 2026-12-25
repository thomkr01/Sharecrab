//! What the viewer shows: the picture, the buttons at the bottom, the time line and the questions.

use super::files::is_gif;
use super::video::{Shown, FINISHED, LOADING};
use super::{Media, Viewer, BAR};
use crate::convert::Format;
use crate::icons::{geo::Color32, icon, lit, mouse_used, pal, text_font, Tipped, BODY};
use crate::timeline::{self, Scrub, SIDE, SMALL_TEXT};
use gpui::{div, img, prelude::*, px, rgb, Context, ObjectFit, StyledImage, Window};
use std::sync::Arc;

const WHITE: Color32 = Color32::from_rgb(0xf1, 0xf5, 0xfa);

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

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A click on a list's button leaves no one with the keyboard: the viewer takes it back.
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        crate::icons::begin_view(window);
        self.hold_sign_out(window);
        for old in self.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        self.edit_tick(window);
        self.video_rests(window, cx);
        if let (Some(scrub), Media::Video(video)) = (&mut self.scrub, &mut self.media) {
            video.follow(scrub, window);
        }
        self.refit(window, cx);
        let view = cx.weak_entity();
        let measure = self.room.measure(move |_, cx| {
            let _ = view.update(cx, |_, cx| cx.notify());
        });
        let mut stage = div()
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
        let editing = self.edit.is_some();
        // At the bottom: what it says and the buttons on the left, in the middle and on the right.
        let mut says = String::new();
        let (mut left, mut middle, mut right) = (Vec::new(), Vec::new(), Vec::new());
        // Where the time line is held, and the player's time line: its length once known, and how far it is.
        let held = self.scrub.as_ref().map(Scrub::at);
        let mut played = None;
        match &mut self.media {
            Media::Video(video) => {
                video.tick(window);
                if let Some(frame) = &video.frame {
                    stage = stage.child(match frame {
                        Shown::Memory(p, _) => img(p.drawn().clone()).size_full().object_fit(ObjectFit::Contain).into_any_element(),
                        #[cfg(windows)]
                        Shown::Card(p) => crate::sys::card::drawn(p.clone()),
                    });
                } else {
                    stage = stage.child(div().p_6().child(video.status.clone()));
                }
                let gif = is_gif(&video.path);
                let still = video.stands_still();
                let play = Button::new(Act::PlayPause, if still { "\u{E768}" } else { "\u{E769}" }, "Play or pause (Space)").main();
                let sound = Button::new(Act::Mute, if video.muted { "\u{E74F}" } else { "\u{E767}" }, "Sound on or off");
                if let Some(edit) = &self.edit {
                    left.extend([play, sound]);
                    let (at, length) = edit.times();
                    says = format!("{} / {}", timeline::clock(at), timeline::clock(length));
                    middle.push(Button::new(Act::Split, "\u{E8C6}", "Cut at the playhead (S)").word("Split"));
                    middle.push(Button::new(Act::Delete, "\u{E74D}", "Delete what is selected (Delete)").word("Delete").off(!edit.can_delete()));
                    middle.push(Button::new(Act::Undo, "\u{E7A7}", "Undo (Ctrl+Z)").off(!edit.list.can_undo()));
                    middle.push(Button::new(Act::Redo, "\u{E7A6}", "Redo (Ctrl+Y)").off(!edit.list.can_redo()));
                    middle.push(if edit.cropping { Button::new(Act::WholePicture, "\u{E7A8}", "").word("Whole picture") } else { Button::new(Act::Crop, "\u{E7A8}", "").word("Crop") });
                    right.push(Button::new(Act::SaveAs, "", "").word("Save as\u{2026}").main());
                    right.push(Button::new(Act::Cancel, "", "").word("Cancel"));
                } else if gif {
                    // A GIF of one picture has nothing to play.
                    if !video.ended || video.pictures > 1 {
                        middle.push(play);
                    }
                } else {
                    let whole = |t: f64| crate::videothumb::clock(t as u64);
                    let length = video.length.get().copied();
                    let now = held.unwrap_or_else(|| match length {
                        Some(length) if video.ended => length,
                        _ => video.time().min(length.unwrap_or(f64::MAX)),
                    });
                    says = match length {
                        Some(length) => format!("{} / {}", whole(now), whole(length)),
                        None => whole(now),
                    };
                    played = Some((length, now));
                    middle.push(Button::new(Act::Back, "", "Back 10 seconds").word("\u{2212}10 s"));
                    middle.push(play);
                    middle.push(Button::new(Act::Forward, "", "Forward 10 seconds").word("+10 s"));
                    right.push(sound);
                    right.push(Button::new(Act::EditVideo, "\u{E70F}", "").word("Edit video"));
                }
                if video.frame.is_some() && held.is_none() && !["", FINISHED, LOADING].contains(&video.status.as_str()) {
                    says = format!("{says}  {}", video.status);
                }
                // Stopped: a large play button in the middle. (While editing it would be in the way.)
                if video.frame.is_some() && !editing && held.is_none() && (video.paused || video.ended && !gif) {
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
                        .border_color(rgb(0xf1f5fa))
                        .hover(|s| s.bg(pal().button_hover))
                        // The triangle looks centred a little to the right.
                        .child(icon("\u{E768}", 48., WHITE).ml(px(6.)))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.clicked = false;
                            view.press(Act::PlayPause, window, cx);
                        }));
                    stage = stage.child(div().absolute().inset_0().flex().items_center().justify_center().child(big));
                }
            }
            Media::Picture(image) => {
                // (An id of its own: an animation's place in its frames is kept under it.)
                let photo = img(image.drawn().clone()).id(("photo", Arc::as_ptr(&image.full) as usize));
                stage = stage.child(photo.size_full().object_fit(ObjectFit::Contain));
                if image.full.frame_count() == 1 {
                    right.push(Button::new(Act::EditPhoto, "\u{E70F}", "").word("Edit photo"));
                }
            }
            // (Narrow enough for the arrows at the sides.)
            Media::Note(text) => stage = stage.child(div().p_6().max_w(px(480.)).text_center().child(text.clone())),
        }
        if !editing {
            right.push(Button::new(Act::FullScreen, if window.is_fullscreen() { "\u{E73F}" } else { "\u{E740}" }, "Full screen (F11)"));
            right.push(Button::new(Act::FileLocation, "\u{E8B7}", "Open file location"));
        }
        let video = match &self.media {
            Media::Video(video) => Some((video.time(), video.frame.as_ref().map(Shown::size))),
            _ => None,
        };
        let view = cx.weak_entity();
        let line = played.map(|(length, now)| {
            timeline::line(length, now, held.is_some(), move |press, to, cx| {
                let _ = view.update(cx, |viewer, cx| {
                    viewer.scrubbed(press, to, length.unwrap_or(0.));
                    cx.notify();
                });
            })
            .into_any_element()
        });
        let mut crop = None;
        if let (Some(edit), Some((_, size))) = (&self.edit, video) {
            crop = size.filter(|_| edit.cropping).map(|s| self.crop_box(edit, s.0 as f32, s.1 as f32, cx).into_any_element());
        }
        // The editor's time line, under its buttons, with what it says below.
        let mut below = None;
        if let Some(edit) = &mut self.edit {
            let width = f32::from(window.viewport_size().width);
            let touched = cx.weak_entity();
            let timeline = edit.element(width, &mut self.retired, window, move |t, _, cx| {
                let _ = touched.update(cx, |viewer, cx| viewer.edit_touch(t, cx));
            });
            let says = edit.look.says().filter(|_| edit.saving).unwrap_or_else(|| edit.status());
            let timeline = div().flex_none().w_full().child(timeline).on_scroll(cx.listener(|view, e: &gpui::ScrollEvent, _, cx| {
                let by = e.delta.pixel_delta(px(20.));
                let lines = if f32::from(by.y) != 0. { f32::from(by.y) } else { f32::from(by.x) } / 20.;
                if let Some(edit) = &mut view.edit {
                    edit.wheel(e.position.x.into(), lines, e.modifiers.control);
                    cx.notify();
                }
            }));
            let status = div().flex().flex_none().justify_between().gap_4().px(px(SIDE)).py_1().text_size(px(SMALL_TEXT)).text_color(pal().weak)
                .child(div().min_w_0().truncate().child(says))
                .child(div().flex_none().child("Ctrl + wheel: zoom    Wheel: scroll"));
            below = Some(div().flex().flex_col().flex_none().bg(pal().bg).child(timeline).child(status));
        }
        let saving = self.edit.as_ref().is_some_and(|e| e.saving);
        let last = self.format();
        let group = |tools: Vec<Button>| {
            div().flex().flex_none().items_center().gap_1().children(tools.into_iter().map(|tool| {
                let act = tool.act;
                let (back, over, ink) = if tool.main { (gpui::Hsla::from(pal().accent), lit(pal().accent, pal().on_accent()), pal().on_accent()) } else { (gpui::Hsla::from(gpui::rgba(0)), pal().button_hover, WHITE) };
                let ink = if tool.off { pal().weak } else { ink };
                let button = div()
                    .id(("act", act as usize))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .h(px(40.))
                    .min_w(px(40.))
                    .when(!tool.word.is_empty(), |d| d.px_3())
                    .map(|d| if tool.main { d.rounded_full() } else { d.rounded_md() })
                    .whitespace_nowrap()
                    .bg(back)
                    .text_color(ink)
                    .when(!tool.off, |d| d.cursor_pointer().hover(move |s| s.bg(over)))
                    .when(!tool.icon.is_empty(), |d| d.child(icon(tool.icon, 16., ink)))
                    .when(!tool.word.is_empty(), |d| d.child(tool.word))
                    .when(act == Act::SaveAs, |d| d.child(icon("\u{E70D}", 10., ink)))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        if !tool.off {
                            view.press(act, window, cx)
                        }
                    }))
                    .tip(tool.tip);
                // (No list while a file is being saved.)
                if act == Act::SaveAs && !saving { save_as(button, last, cx).into_any_element() } else { button.into_any_element() }
            }))
        };
        // The sides are equally wide, so the middle stays in the middle.
        let bar = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .min_h(px(BAR))
            .px_3()
            .py_1()
            .bg(pal().bg)
            .child(div().flex().flex_1().items_center().child(group(left)).child(div().min_w_0().truncate().text_color(pal().weak).child(says)))
            .child(group(middle))
            .child(div().flex().flex_1().justify_end().child(group(right)));
        let arrow = |id: &'static str, sign: &'static str, forward: bool| {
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
                .rounded_md()
                .text_2xl()
                .bg(pal().panel.gamma_multiply(0.69))
                .hover(|s| s.bg(pal().button_hover))
                .child(sign)
                .on_click(cx.listener(move |view, _, window, cx| view.step(forward, window, cx)))
        };
        let question = (self.asking || self.asks_to_close()).then(|| {
            use crate::icons::{ask_buttons, ask_delete, ask_head, col, over};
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
            div().absolute().inset_0().text_color(pal().text).child(asks)
        });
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
            .text_color(rgb(0xf1f5fa))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(stage)
                    .when(!editing, |d| {
                        d.child(arrow("previous", "‹", false).left(px(12.))).child(arrow("next", "›", true).right(px(12.)))
                    })
                    .children(crop),
            )
            .children(line)
            .child(bar)
            .children(below)
            .children(question);
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        crate::sys::window::framed(&name, crate::ui::titlebar::Bar::Other, page, window)
    }
}
