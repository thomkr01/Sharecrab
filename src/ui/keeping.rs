//! When changed settings are written to their file: at once, but only one time for a slider that is dragged.
//!
//! All parts of the program that runs see each step at once (`Shared::settings`). Exit, a shutdown and a fault of
//! the window (`rescue`) write what isn't written yet.

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// A drag that rests for so long is written before the person lets go, and also when nobody hears that they did.
const RESTS: Duration = Duration::from_secs(1);

/// A write is asked for and hasn't begun.
static WAITS: AtomicBool = AtomicBool::new(false);
/// Held while one writes.
static WRITES: crate::locks::Mutex<()> = crate::locks::Mutex::new(());

impl App {
    /// The settings have changed: write them now, or when the person lets go of what changes them.
    pub(super) fn keep_settings(&mut self, cx: &mut Context<Self>) {
        if self.shot.is_some() {
            return;
        }
        // (On the way out nothing comes after this.)
        if !crate::held::still() || self.quitting {
            return self.write_settings(cx);
        }
        self.unwritten = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESTS).await;
            // (Whoever left the window with the key down lets go of it unheard.)
            crate::held::key(false);
            let _ = this.update(cx, |app, cx| app.write_settings(cx));
        }));
    }

    /// The window is drawn: was that the end of a drag?
    pub(super) fn write_let_go(&mut self, cx: &mut Context<Self>) {
        if self.unwritten.is_some() && !crate::held::still() {
            self.write_settings(cx);
        }
    }

    /// Beside the window: the drive with the settings can be slow. What comes meanwhile is written by the same
    /// write, or by one more after it. On the way out it's written before anything else is done.
    pub(super) fn write_settings(&mut self, cx: &mut Context<Self>) {
        self.unwritten = None;
        let shared = self.shared.clone();
        if self.quitting {
            return shared.settings().save();
        }
        shared.settings().tell_all();
        if WAITS.swap(true, Ordering::SeqCst) {
            return;
        }
        faults::background(cx.background_executor(), Code::Background, move || {
            let _only = WRITES.lock();
            WAITS.store(false, Ordering::SeqCst);
            // (Its turn is taken under the lock: replay can go off by itself, and an older copy would switch it on
            // again in the file.)
            let now = shared.settings.lock().ok().map(|s| (s.clone(), settings::turn()));
            if let Some((now, turn)) = now {
                now.save_at(turn);
            }
        })
        .detach();
    }
}

/// The settings in the file, once all that was asked for is written.
#[cfg(all(test, target_os = "linux"))]
pub(super) fn written() -> Settings {
    while WAITS.load(Ordering::SeqCst) {
        std::thread::yield_now();
    }
    let _writes = WRITES.lock();
    Settings::load()
}

/// (Only Linux has a window without a screen, for a test.)
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use gpui::{Keystroke, KeyDownEvent, KeyUpEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};

    /// A slider for the quality of JPEG pictures.
    struct One(gpui::Entity<App>);
    impl Render for One {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (app, now) = (self.0.clone(), self.0.read(cx).shared.settings().jpeg_quality);
            num("quality", now.into(), 0.0..=100.0, move |v, _, cx| app.update(cx, |app, cx| app.edit(cx, |s| s.jpeg_quality = v as u8))).bare(214.0)
        }
    }

    /// The page that is drawn after a drag writes what it changed.
    #[test]
    fn the_page_writes_when_it_is_drawn() {
        if crate::oldfiles::in_a_folder_of_its_own("ui::keeping::tests::the_page_writes_when_it_is_drawn").is_none() {
            return;
        }
        super::ways_out::beside_a_window(|app, window, cx| {
            let draw = |cx: &mut Cx| {
                window.update(cx, |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                }).unwrap();
                written().jpeg_quality
            };
            draw(cx);
            let area = crate::held::Held::default();
            area.set(Some(MouseButton::Left));
            app.update(cx, |app, cx| app.edit(cx, |s| s.jpeg_quality = 33));
            assert_ne!(draw(cx), 33);
            // (The area can also go without a word.)
            drop(area);
            assert_eq!(draw(cx), 33);
        });
    }

    /// Each step counts at once, and only the last one is written: when the button or the key comes up.
    #[test]
    fn a_dragged_slider_is_written_once() {
        const NAME: &str = "ui::keeping::tests::a_dragged_slider_is_written_once";
        if crate::oldfiles::in_a_folder_of_its_own(NAME).is_none() {
            return;
        }
        super::ways_out::beside_a_window(|app, window, cx| {
            window.update(cx, |_, window, cx| window.replace_root(cx, |_, _| One(app.clone()))).unwrap();
            let written = || written().jpeg_quality;
            let used = |cx: &Cx| app.read(cx).shared.settings().jpeg_quality;
            let does = |input: PlatformInput, cx: &mut Cx| {
                window.update(cx, |_, window, cx| {
                    window.dispatch_event(input, cx);
                    window.draw(cx).clear(cx);
                }).unwrap();
                // (As Sharecrab's own page does when it is drawn.)
                app.update(cx, |app, cx| app.write_let_go(cx));
            };
            let at = |x: f32| gpui::point(px(7.0 + 2.0 * x), px(10.0));
            let left = MouseButton::Left;
            app.update(cx, |app, cx| app.edit(cx, |s| s.jpeg_quality = 20));
            assert_eq!(written(), 20, "at once, when nothing is held");
            does(PlatformInput::MouseMove(MouseMoveEvent { position: at(30.0), ..Default::default() }), cx);
            does(PlatformInput::MouseDown(MouseDownEvent { position: at(30.0), button: left, click_count: 1, ..Default::default() }), cx);
            for x in 31..=60u8 {
                does(PlatformInput::MouseMove(MouseMoveEvent { position: at(x.into()), pressed_button: Some(left), ..Default::default() }), cx);
                assert_eq!((used(cx), written()), (x, 20));
            }
            does(PlatformInput::MouseUp(MouseUpEvent { position: at(60.0), button: left, click_count: 1, ..Default::default() }), cx);
            assert_eq!(written(), 60);
            // On the way out it's written also in the middle of a drag.
            does(PlatformInput::MouseDown(MouseDownEvent { position: at(70.0), button: left, click_count: 1, ..Default::default() }), cx);
            assert_eq!((used(cx), written()), (70, 60));
            app.update(cx, |app, cx| {
                app.quitting = true;
                app.edit(cx, |s| s.jpeg_quality = 71);
                app.quitting = false;
            });
            assert_eq!(written(), 71);
            does(PlatformInput::MouseUp(MouseUpEvent { position: at(70.0), button: left, click_count: 1, ..Default::default() }), cx);
            // A held arrow key.
            window.update(cx, |_, window, cx| window.focus_next(cx)).unwrap();
            let right = Keystroke::parse("right").unwrap();
            for n in 0..20u8 {
                does(PlatformInput::KeyDown(KeyDownEvent { keystroke: right.clone(), is_held: n > 0, prefer_character_input: false }), cx);
                assert_eq!((used(cx), written()), (72 + n, 72));
            }
            does(PlatformInput::KeyUp(KeyUpEvent { keystroke: right }), cx);
            assert_eq!(written(), 91);
        });
    }
}
