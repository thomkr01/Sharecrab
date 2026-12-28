//! The preview of a capture in the corner of the screen. Where the desktop lets no window lie over all
//! others, it's a message of the desktop with the picture in it.

use super::over::{self, Spot, TakesKeys};
use super::window::{for_desktop, later};
use crate::capture::Rect;
use crate::overlays::preview::{self, card, opacity, Next, Then, MARGIN};
use gpui::layer_shell::{Anchor, KeyboardInteractivity};
use gpui::{div, prelude::*, px, size, AsyncApp, Context, MouseButton, Pixels, RenderImage, Size, Window, WindowBackgroundAppearance, WindowHandle, WindowKind, WindowOptions};
use image::RgbaImage;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Which one is on the screen: a new capture's replaces the one before.
static NOW: AtomicU32 = AtomicU32::new(0);
/// The one that is on the screen, or comes up now. 0: none.
static SHOWN: AtomicU32 = AtomicU32::new(0);
/// Until the screen is drawn without it.
const GONE: Duration = Duration::from_millis(100);

/// Show a capture's preview. `on_click` runs when it's clicked.
pub fn show(img: RgbaImage, on_click: Box<dyn Fn() + Send>) {
    show_until(img, Default::default(), on_click)
}

fn show_until(img: RgbaImage, next: Next, on_click: Box<dyn Fn() + Send>) {
    if crate::gamecap::filled_monitor().is_some() {
        return crate::applog::line("Toast not shown: a fullscreen program is in front.");
    }
    if would_be_filmed() {
        return crate::applog::line("Toast not shown: it would be in the recording.");
    }
    if !over::can() {
        return super::native::show_picture(img, on_click);
    }
    // (No screen shows it larger. The rest isn't kept as long as it's shown.)
    const LARGEST: (u32, u32) = (1600, 900);
    let img = if img.width() > LARGEST.0 || img.height() > LARGEST.1 { crate::shrink::thumbnail(img, LARGEST.0, LARGEST.1) } else { img };
    let this = NOW.fetch_add(1, Ordering::SeqCst) + 1;
    later(move |cx| {
        cx.spawn(async move |cx| {
            if has_its_turn(this, cx).await {
                if let Err(e) = run(this, img, next, on_click, cx).await {
                    crate::applog::line(&format!("Error: the preview couldn't be shown: {e:#}"));
                }
            }
            let _ = SHOWN.compare_exchange(this, 0, Ordering::SeqCst, Ordering::SeqCst);
        })
        .detach();
    });
}

/// Whether a recording has the place where a preview can come up: no desktop here keeps it out.
fn would_be_filmed() -> bool {
    let Some(filmed) = super::recording::filmed() else { return false };
    // (The largest preview fits in here also at 200 %, above a panel.)
    let corner = |r: Rect| Rect { x: r.x + r.w - r.w / 3, y: r.y + r.h / 2, w: r.w / 3, h: r.h - r.h / 2 };
    super::capture::Plane::now().is_some_and(|plane| {
        let filmed = plane.parts(filmed);
        plane.screens().any(|(_, r)| filmed.iter().any(|(_, part)| corner(r).intersect(part).is_some()))
    })
}

/// Waits while the screen is read. False: a newer one takes its place, or it would be in a recording.
async fn has_its_turn(this: u32, cx: &mut AsyncApp) -> bool {
    while NOW.load(Ordering::SeqCst) == this {
        if comes_up(this) {
            // (Also one that began while this one waited.)
            if crate::faults::background(cx.background_executor(), crate::faults::Code::Background, would_be_filmed).await.unwrap_or(false) {
                crate::applog::line("Toast not shown: it would be in the recording.");
                return false;
            }
            if SHOWN.load(Ordering::SeqCst) == this {
                return true;
            }
        }
        cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    false
}

/// Marks it as the one on the screen, but not while the screen is read: it would be in the picture. (Marked before the
/// second look, as `make_way` looks for the mark once the reading has begun.)
fn comes_up(this: u32) -> bool {
    let read = || super::capture::ASKING.load(Ordering::SeqCst) > 0 || super::scrollui::runs();
    if read() {
        return false;
    }
    let before = SHOWN.swap(this, Ordering::SeqCst);
    let free = !read();
    if !free {
        let _ = SHOWN.compare_exchange(this, before, Ordering::SeqCst, Ordering::SeqCst);
    }
    free
}

/// Before the screen is read: no desktop here keeps the preview out of the picture.
pub fn make_way() {
    if SHOWN.swap(0, Ordering::SeqCst) != 0 {
        std::thread::sleep(GONE);
    }
}

/// Says that a recording is being saved, and opens it once its file is sent here.
pub fn recording(gif: bool) -> std::sync::mpsc::Sender<std::path::PathBuf> {
    if over::can() {
        return preview::recording(gif, crate::tasks::open_path, show_until);
    }
    // (A message can't wait for the file.)
    let (tell, told) = std::sync::mpsc::channel::<std::path::PathBuf>();
    std::thread::spawn(move || {
        if let Ok(path) = told.recv() {
            super::native::announce(if gif { "GIF saved" } else { "Video saved" }, &path.to_string_lossy());
        }
    });
    tell
}

struct Toast {
    img: RgbaImage,
    next: Next,
    on_click: Box<dyn Fn() + Send>,
    /// Its picture for a screen of this scale.
    drawn: Option<(f32, Size<Pixels>, Arc<RenderImage>)>,
    since: Instant,
    /// The pointer is on it: it stays.
    held: bool,
}

async fn run(this: u32, img: RgbaImage, next: Next, on_click: Box<dyn Fn() + Send>, cx: &mut AsyncApp) -> gpui::Result<()> {
    let made = move |_: &mut Window, cx: &mut gpui::App| cx.new(|_| Toast { img, next, on_click, drawn: None, since: Instant::now(), held: false });
    let toast = if over::on_x11() {
        let pointed = over::last_pointed();
        // (The size comes with the first picture.)
        let toast = over::open("Sharecrab capture", Spot::At(pointed.map_or_else(sharecrab_linux::windows::pointer, Ok)?), TakesKeys::Never, |_| size(px(8.0), px(8.0)), cx, made).await?;
        let wanted = toast.update(cx, |toast, window, _| toast.size(over::pixels(window)))?;
        over::put(toast.into(), pointed, move |_| wanted, cx, |screen, size, k| {
            let free = sharecrab_linux::windows::free(&screen.place);
            let (right, bottom) = (free.x + free.width as i32, free.y + free.height as i32);
            (right as f32 - (f32::from(size.width) + MARGIN) * k, bottom as f32 - (f32::from(size.height) + MARGIN) * k)
        })
        .await?;
        toast
    } else {
        layered(made, cx).await?
    };
    crate::applog::line("Toast shown.");
    // Without anybody who mixes the windows, there is no fading.
    let fades = super::composited();
    loop {
        cx.background_executor().timer(Duration::from_millis(40)).await;
        let over = [&NOW, &SHOWN].iter().any(|now| now.load(Ordering::SeqCst) != this);
        let gone = toast.update(cx, |toast, window, cx| {
            // (The X server of a Wayland desktop keeps the pointer's last place when it goes to another window.)
            if toast.held && window.is_window_hovered() {
                toast.since = Instant::now();
            }
            let next = toast.next.lock().ok().and_then(|mut next| next.take());
            let left = if matches!(next, Some(Then::Goes)) { 0.0 } else { opacity(toast.since.elapsed()) };
            if let Some(Then::Shows(img)) = next {
                toast.img = img;
                toast.size(over::pixels(window));
                cx.notify();
            }
            if over || left == 0.0 {
                window.remove_window();
            } else if left < 1.0 && fades {
                cx.notify();
            }
            over || left == 0.0
        });
        // (Or it was closed.)
        if gone.unwrap_or(true) {
            return Ok(());
        }
    }
}

/// On Wayland the desktop puts it into the corner, beside its own panels.
async fn layered(made: impl FnOnce(&mut Window, &mut gpui::App) -> gpui::Entity<Toast> + 'static, cx: &mut AsyncApp) -> gpui::Result<WindowHandle<Toast>> {
    let mut options = for_desktop(WindowOptions { titlebar: None, kind: WindowKind::PopUp, window_background: WindowBackgroundAppearance::Transparent, is_resizable: false, is_minimizable: false, ..Default::default() });
    if let WindowKind::LayerShell(layer) = &mut options.kind {
        layer.anchor = Anchor::BOTTOM | Anchor::RIGHT;
        layer.exclusive_zone = Some(px(0.0));
        layer.margin = Some((px(0.0), px(MARGIN), px(MARGIN), px(0.0)));
        layer.keyboard_interactivity = KeyboardInteractivity::None;
    }
    let toast = cx.open_window(options, made).await?;
    // The scale is known once it's on a screen. (A second at most.)
    for _ in 0..100 {
        if toast.update(cx, |_, window, cx| window.display(cx).is_some())? {
            break;
        }
        cx.background_executor().timer(Duration::from_millis(10)).await;
    }
    toast.update(cx, |toast, window, cx| {
        let size = toast.size(over::pixels(window));
        window.resize(size);
        sharecrab_picker::feel_pointer(window);
        cx.notify();
    })?;
    Ok(toast)
}

impl Toast {
    /// Makes the picture for a screen of this scale, and tells its size.
    fn size(&mut self, k: f32) -> Size<Pixels> {
        let ((w, h), bgra) = card(&self.img, k);
        let wanted = size(px(w as f32 / k), px(h as f32 / k));
        if let Ok(frame) = gpui::ImageFrame::from_bgra(w, h, bgra, Duration::ZERO) {
            self.drawn = Some((k, wanted, Arc::new(RenderImage::from_frames([frame]))));
        }
        wanted
    }
}

impl Render for Toast {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picture = self.drawn.as_ref().map(|(_, size, picture)| gpui::img(picture.clone()).w(size.width).h(size.height));
        div()
            .id("toast")
            .size_full()
            .cursor_pointer()
            .opacity(opacity(self.since.elapsed()))
            .on_hover(cx.listener(|toast, on: &bool, _, cx| {
                toast.held = *on;
                toast.since = Instant::now();
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|toast, _, window, _| {
                (toast.on_click)();
                window.remove_window();
            }))
            .on_mouse_up(MouseButton::Right, |_, window, _| window.remove_window())
            .children(picture)
    }
}

/// The preview of a capture that is saved slowly isn't in the next picture, and comes up after it.
#[test]
fn a_late_preview_waits_for_the_picture() {
    let is_on = |one: u32| SHOWN.load(Ordering::SeqCst) == one;
    let (before, late) = (u32::MAX - 1, u32::MAX);
    assert!(comes_up(before) && is_on(before));
    super::capture::reading(|| assert!(is_on(0) && !comes_up(late) && is_on(0)));
    // It comes up too when the reading breaks off.
    let broke = std::panic::catch_unwind(|| super::capture::reading(|| std::panic::resume_unwind(Box::new(()))));
    assert!(broke.is_err() && comes_up(late) && is_on(late));
    make_way();
    assert!(is_on(0));
}
