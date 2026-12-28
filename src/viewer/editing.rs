//! The viewer while a video is edited: its playhead, its buttons, its crop, and saving it.

use super::look::Act;
use super::shown::Shown;
use super::video::last_time;
use super::{Media, Viewer};
use crate::convert::Format;
use crate::faults::{self, Code};
use crate::mixfirst::Layout;
use crate::videoedit::{VideoEdit, SHORTEST, SMALL};
use gpui::{div, prelude::*, Context, Window};

impl Viewer {
    pub(super) fn start_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.format = Format::named(&crate::settings::Settings::kept_editor_format());
        let path = self.path.clone();
        let job = faults::background(cx.background_executor(), Code::Action, {
            let path = path.clone();
            move || crate::mf::facts(&path).filter(|f| f.0 > SHORTEST).map(|f| (f, Layout::of(&path)))
        });
        cx.spawn_in(window, async move |this, cx| {
            let facts = job.await.flatten();
            let _ = this.update_in(cx, |view, window, cx| {
                // (The button can be pressed twice: an open edit isn't replaced.)
                if view.path != path || view.edit.is_some() {
                    return;
                }
                let Media::Video(video) = &mut view.media else { return };
                match facts {
                    Some(((length, sounds, step), layout)) => {
                        let at = if video.ended { 0. } else { video.time().min(last_time(length)) };
                        let size = video.frame.as_ref().map_or((16, 9), Shown::size);
                        let mut edit = VideoEdit::new(path.clone(), length, sounds, size.0 as f32 / size.1.max(1) as f32, step);
                        edit.head = at;
                        edit.belong(layout);
                        // (Only taken now that they have an editor to go into.)
                        if let Some(kept) = crate::keptedits::take(&crate::settings::data_dir(), &path) {
                            edit.go_on(kept);
                        }
                        video.view.levels = Some(edit.levels.clone());
                        video.seek(at, false);
                        (view.edit, view.scrub) = (Some(edit), None);
                    }
                    None => view.say("This video can't be edited".into(), true, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Leave the editor, if it's open.
    pub(super) fn end_edit(&mut self) {
        self.quits = false;
        if let Some(mut edit) = self.edit.take() {
            self.retired.extend(edit.close());
        }
    }

    /// Play from the playhead, over what's cut away, to the end of what's kept; or pause.
    fn edit_play(&mut self) {
        let (Some(edit), Media::Video(video)) = (&mut self.edit, &mut self.media) else { return };
        if !video.stands_still() {
            return video.play_pause();
        }
        let (at, length) = edit.times();
        let from = edit.list.goes_on(edit.head).filter(|_| at < length - 0.05).or_else(|| edit.list.kept().first().map(|p| p.from));
        if let Some(from) = from {
            edit.head = from;
            video.seek(from, true);
        }
    }

    /// Keeps the playhead and the picture together, and playing on what's kept. Gives where that ends.
    pub(super) fn edit_tick(&mut self, window: &mut Window) -> Option<f64> {
        let (Some(edit), Media::Video(video)) = (&mut self.edit, &mut self.media) else { return None };
        if !video.waiting {
            if let Some(t) = edit.want.take() {
                video.step(t.min(last_time(video.length.get().copied().unwrap_or(f64::MAX))).max(0.), edit.step);
                window.request_animation_frame();
            }
        }
        if video.stands_still() || self.scrub.is_some() {
            // (A video that ran out stands at the end of what's kept.)
            return None;
        }
        let t = video.time();
        let end = edit.list.stops(t);
        if end.is_some() {
            edit.follow(t);
        } else if let Some(next) = edit.list.goes_on(t) {
            edit.head = next;
            video.seek(next, true);
        } else {
            video.play_pause();
            edit.head = edit.list.kept().last().map_or(0., |p| (p.to - edit.step).max(p.from));
        }
        end
    }

    /// One picture back or forward; with `pictures` larger, more of them. `held`: by a key that is held down.
    pub(super) fn edit_step(&mut self, pictures: f64, held: bool) {
        let (Some(edit), Media::Video(video)) = (&mut self.edit, &mut self.media) else { return };
        if edit.saving {
            return;
        }
        // (Each picture is shown: the next step comes after the one before has arrived.)
        if held && (video.waiting || edit.want.is_some()) {
            return;
        }
        if !video.stands_still() {
            video.play_pause();
        }
        // (Made when the jump before has arrived, so quick presses don't keep starting over.)
        edit.want = Some(edit.step_by(pictures));
    }

    pub(super) fn save_edit(&mut self, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(edit), Media::Video(video)) = (&mut self.edit, &mut self.media) else { return };
        if edit.saving {
            return;
        }
        // Marked in the list the next time.
        self.format = format;
        // (The running Sharecrab writes the settings it holds, so it's told; without one, the file is written here.)
        let name = format!("{format:?}");
        if !crate::native::format_to_running(&name) {
            crate::settings::Settings::keep_editor_format(&name);
        }
        // (The time line or a handle can still be held.)
        if let Some(scrub) = self.scrub.take() {
            video.release(scrub);
        }
        edit.let_go();
        if !video.stands_still() {
            video.play_pause();
        }
        let units = |t: f64| (t * 1e7) as i64;
        let how = crate::mf::Edit {
            crop: edit.list.crop(),
            parts: edit.list.kept().iter().map(|p| (units(p.from), units(p.to), p.silent)).collect(),
            volumes: edit.list.rows().iter().map(|r| r.heard()).collect(),
            plain_colours: crate::settings::Settings::kept_plain_gifs(),
            look: Default::default(),
        };
        edit.saving = true;
        edit.look = how.look.clone();
        edit.look.saved(0, 1);
        edit.note.clear();
        let from = self.path.clone();
        let sound = !edit.silent;
        // (Closed meanwhile: it's still finished.)
        let work = crate::working::Work::start();
        let job = faults::background(cx.background_executor(), Code::Convert, move || {
            let _work = work;
            // (What the person stopped is no fault.)
            let done = crate::vidtools::export(&from, format, sound, &how).map_err(|e| if how.look.stopped() { e } else { faults::noted(Code::Convert, &e) });
            if done.is_ok() {
                crate::keptedits::drop_own(&from);
            }
            done
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = job.await.unwrap_or_else(|| Err(faults::says(Code::Convert)));
            let _ = this.update_in(cx, |view, window, cx| {
                match done {
                    Ok(_) if view.closes => window.remove_window(),
                    // The new file is shown.
                    Ok(to) => {
                        view.path = to;
                        view.load(window, cx);
                    }
                    Err(e) => {
                        if view.closes {
                            view.set_closes(false, window);
                            crate::sys::window::raise_window(crate::sys::window::hwnd_of(window));
                        }
                        if let Some(edit) = &mut view.edit {
                            edit.saving = false;
                            edit.note = if view.path.is_file() { e } else { "This file was moved or deleted. Open it again from Sharecrab.".into() };
                        }
                    }
                }
                // (A minimised window isn't drawn.)
                view.hold_sign_out(window);
                cx.notify();
            });
        })
        .detach();
    }

    /// The pointer on the editor's time line.
    pub(super) fn edit_touch(&mut self, t: crate::icons::Touch, cx: &mut Context<Self>) {
        let Some(edit) = &mut self.edit else { return };
        if t.press == crate::icons::Press::Over {
            return;
        }
        let moved = edit.touch(t);
        if let Some((press, to)) = moved {
            let length = match &self.media {
                Media::Video(video) => video.length.get().copied(),
                _ => None,
            };
            self.scrubbed(press, to, length.unwrap_or(f64::MAX));
        }
        cx.notify();
    }

    /// The crop on the picture, which is `width` by `height` and as big as fits.
    pub(super) fn crop_box(&self, edit: &VideoEdit, width: f32, height: f32, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::icons::{geo::*, pad, Press, Touch};
        let crop = edit.list.crop();
        let place = move |r: Rect| {
            let k = (r.width() / width).min(r.height() / height);
            Rect::from_center_size(r.center(), vec2(width * k, height * k))
        };
        let view = cx.weak_entity();
        div().absolute().inset_0().occlude().child(
            pad(
                "crop",
                move |b, r, _| {
                    let Some([x0, y0, x1, y1]) = crop else { return };
                    let p = place(r);
                    let at = |x: f32, y: f32| pos2(p.left() + x * p.width(), p.top() + y * p.height());
                    let kept = Rect::from_min_max(at(x0, y0), at(x1, y1));
                    let dim = Color32::from_black_alpha(150);
                    b.fill(Rect::from_min_max(p.min, pos2(p.right(), kept.top())), 0., dim);
                    b.fill(Rect::from_min_max(pos2(p.left(), kept.bottom()), p.max), 0., dim);
                    b.fill(Rect::from_min_max(pos2(p.left(), kept.top()), kept.left_bottom()), 0., dim);
                    b.fill(Rect::from_min_max(kept.right_top(), pos2(p.right(), kept.bottom())), 0., dim);
                    b.edge(kept, 0., 2., Color32::from_rgb(0xff, 0xd2, 0x4d));
                },
                move |t: Touch, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        let Some(edit) = view.edit.as_mut().filter(|e| !e.saving) else { return };
                        let p = place(t.rect);
                        let (x, y) = (((t.at.x - p.left()) / p.width()).clamp(0., 1.), ((t.at.y - p.top()) / p.height()).clamp(0., 1.));
                        match t.press {
                            Press::Down => {
                                edit.anchor = (x, y);
                                edit.list.hold();
                            }
                            Press::Drag => {
                                let (ax, ay) = edit.anchor;
                                let new = [ax.min(x), ay.min(y), ax.max(x), ay.max(y)];
                                // A click, or a slip of the hand, marks nothing.
                                if (new[2] - new[0]) * width >= SMALL as f32 && (new[3] - new[1]) * height >= SMALL as f32 {
                                    edit.set_crop(Some(new));
                                    cx.notify();
                                }
                            }
                            Press::Up => edit.list.let_go(),
                            Press::Over => {}
                        }
                    });
                },
            )
            .cursor(gpui::CursorStyle::Crosshair),
        )
    }

    /// The buttons while a video is edited.
    pub(super) fn edit_action(&mut self, act: Act) {
        let (Some(edit), Media::Video(video)) = (&mut self.edit, &mut self.media) else { return };
        if edit.saving {
            if act == Act::Cancel {
                edit.look.stop();
            }
            return;
        }
        match act {
            Act::PlayPause => self.edit_play(),
            Act::Mute => {
                video.mute();
                (self.muted, edit.silent) = (video.muted, video.muted);
            }
            Act::Split => edit.split(),
            Act::Delete => {
                let gone = edit.selected.is_some_and(|s| s.1.is_none());
                if edit.delete() && gone {
                    // (The playhead goes to what took the piece's place.)
                    if let Some(next) = edit.list.goes_on(edit.head) {
                        edit.head = next;
                    } else {
                        edit.head = edit.step_by(0.);
                    }
                    edit.want = Some(edit.head);
                }
            }
            Act::Undo => edit.undo(false),
            Act::Redo => edit.undo(true),
            Act::Crop => edit.cropping = true,
            Act::WholePicture => {
                edit.cropping = false;
                edit.set_crop(None);
            }
            // (The button itself: its list does the rest.)
            Act::SaveAs => {}
            // (Also by Esc.) It asks first when there's something to lose.
            Act::Cancel if edit.list.changed() => self.quits = true,
            Act::Cancel => self.drop_edit(),
            // (The player's: pressed in the moment the editor opened.)
            Act::Back | Act::Forward | Act::EditVideo | Act::EditPhoto | Act::FullScreen | Act::FileLocation => {}
        }
    }

    /// Leave the editor without saving: the video plays as it is in the file.
    pub(super) fn drop_edit(&mut self) {
        if let Media::Video(video) = &mut self.media {
            video.edited_no_more(self.scrub.take());
        }
        self.end_edit();
    }
}
