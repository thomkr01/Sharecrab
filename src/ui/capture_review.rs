use super::{aftercapture, hwnd_of, sheet};
use crate::icons::{pal, set_gradients, set_theme, Fitted, Room};
use crate::style::*;
use crate::tasks::Steps;
use gpui::{div, img, prelude::*, px, size, App, Context, ObjectFit, StyledImage, Window, WindowOptions};
use image::{Frame, RgbaImage};
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};

const MAX: u32 = 1600;
const APPROVED: i32 = 0x51a0_0000;
const MASK: i32 = (1 << 20) - 1;

fn encode(steps: &Steps) -> i32 {
    let mut copy = steps.clone();
    copy.rows()
        .into_iter()
        .enumerate()
        .fold(APPROVED, |mask, (i, (_, v))| mask | (i32::from(*v) << i))
}
/// End with the answer. An exit code has room for it on Windows only.
fn approve(code: i32) -> ! {
    if cfg!(windows) {
        std::process::exit(code);
    }
    println!("{code}");
    std::process::exit(0);
}

fn decode(code: i32) -> Option<Steps> {
    if code & !MASK != APPROVED {
        return None;
    }
    let mut steps = Steps::default();
    for (i, (_, v)) in steps.rows().into_iter().enumerate() {
        *v = code & (1 << i) != 0;
    }
    Some(steps)
}

fn send(
    writer: &mut impl Write,
    original: &RgbaImage,
    steps: &Steps,
    dark: bool,
) -> io::Result<()> {
    let (w, h) = original.dimensions();
    let scaled;
    let preview = if w.max(h) > MAX {
        let fit =
            |x: u32| ((u64::from(x) * u64::from(MAX) / u64::from(w.max(h))) as u32).max(1);
        scaled = crate::shrink::Shrink::default().make(original, (w, h), (fit(w), fit(h)));
        scaled.as_ref().ok_or(io::ErrorKind::InvalidData)?
    } else {
        original
    };
    for n in [
        w,
        h,
        preview.width(),
        preview.height(),
        encode(steps) as u32,
        u32::from(dark),
    ] {
        writer.write_all(&n.to_le_bytes())?;
    }
    writer.write_all(preview.as_raw())
}

fn read(mut reader: impl Read) -> Option<Review> {
    let mut next = || {
        let mut bytes = [0; 4];
        reader.read_exact(&mut bytes).ok()?;
        Some(u32::from_le_bytes(bytes))
    };
    let (w, h, pw, ph) = (next()?, next()?, next()?, next()?);
    if pw == 0 || ph == 0 || pw > w.min(MAX) || ph > h.min(MAX) {
        return None;
    }
    let steps = decode(next()? as i32)?;
    let dark = next()? != 0;
    let mut raw = vec![0; (pw * ph * 4) as usize];
    reader.read_exact(&mut raw).ok()?;
    for p in raw.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    let frame = Frame::new(RgbaImage::from_raw(pw, ph, raw)?);
    Some(Review {
        image: Fitted::new(crate::icons::frames_to_show(vec![frame]), &Room::default()),
        room: Room::default(),
        w,
        h,
        steps,
        dark,
    })
}

pub fn ask(original: &RgbaImage, steps: &Steps, dark: bool) -> io::Result<Option<Steps>> {
    let mut child = Command::new(crate::sys::files::own_program()?)
        .arg("--capture-review")
        .stdin(Stdio::piped())
        .stdout(if cfg!(windows) { Stdio::inherit() } else { Stdio::piped() })
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let result = send(&mut input, original, steps, dark);
    // (Open until there's an answer: the window goes when it ends, as with this program.)
    let _input = result.is_ok().then_some(input);
    let done = child.wait_with_output()?;
    result?;
    let said = std::str::from_utf8(&done.stdout).ok().and_then(|s| s.trim().parse().ok());
    match said.or(done.status.code()) {
        Some(0) => Ok(None),
        Some(code) if decode(code).is_some() => Ok(decode(code)),
        _ => Err(io::Error::other("The GPUI preview could not open.")),
    }
}

struct Review {
    image: Fitted,
    room: Room,
    w: u32,
    h: u32,
    steps: Steps,
    dark: bool,
}
impl Render for Review {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.image.fits(&self.room) {
            let new = Fitted::new(self.image.full.clone(), &self.room);
            let _ = window.drop_image(std::mem::replace(&mut self.image, new).drawn().clone());
        }
        let view = cx.weak_entity();
        let measure = self.room.measure(move |_, cx| {
            let _ = view.update(cx, |_, cx| cx.notify());
        });
        let picture = div()
            .size_full()
            .child(measure)
            .child(img(self.image.drawn().clone()).size_full().object_fit(ObjectFit::Contain));
        let tick = cx.listener(|view, i: &usize, _, cx| {
            *view.steps.rows()[*i].1 ^= true;
            cx.notify();
        });
        let answer = cx.listener(|view, go: &bool, window, _| {
            if *go {
                approve(encode(&view.steps));
            }
            window.remove_window();
        });
        let page = sheet().p(px(SPACE_XXL)).child(aftercapture::view(
            picture.into_any_element(),
            (self.w, self.h),
            &self.steps,
            move |i, w, cx| tick(&i, w, cx),
            move |go, w, cx| answer(&go, w, cx),
        ));
        crate::sys::window::framed(&super::after_capture_title(), crate::titlebar::Bar::Other, page, window)
    }
}

pub fn run() {
    let Some(review) = read(io::stdin().lock()) else {
        std::process::exit(2)
    };
    // The program that asked is gone, and nobody takes the answer.
    let mut pipe = crate::sys::pc::pipe();
    crate::faults::spawn(crate::faults::Code::Background, move || {
        let _ = pipe.read(&mut [0]);
        std::process::exit(0);
    });
    crate::sys::run(move |cx: &mut App| {
        set_theme(review.dark);
        set_gradients(crate::settings::Settings::load().gradients);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let (w, h) = (980., 660.);
        let options = WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(crate::sys::window::middle(size(px(w), px(h)), cx))),
            show: false,
            focus: false,
            window_min_size: Some(size(px(740.), px(430.))),
            ..Default::default()
        };
        let made = cx.open_window(crate::sys::window::for_desktop(options), move |window, cx| {
            crate::sys::window::style_title_bar(hwnd_of(window), pal().dark);
            window.set_window_title(&super::after_capture_title());
            cx.new(|_| review)
        });
        cx.spawn(async move |cx| {
            let Ok(made) = made.await else { std::process::exit(2) };
            if let Ok(hwnd) = made.update(cx, |_, window, _| hwnd_of(window)) {
                crate::sys::window::show_sized(hwnd, (w, h));
            }
        })
        .detach();
    });
}

// Run in the packaged executable, including its Windows GUI subsystem.
#[cfg(windows)]
pub fn check_input() -> i32 {
    let Some(mut view) = read(io::stdin().lock()) else {
        return 2;
    };
    if view.w == 2
        && view.h == 3
        && view.dark
        && view.steps.rows().into_iter().all(|(_, flag)| *flag)
        && view
            .image
            .full
            .as_bytes(0)
            .is_some_and(|data| data[..4] == [30, 20, 10, 255])
    {
        42
    } else {
        3
    }
}

#[cfg(windows)]
fn check_pipe(original: &RgbaImage, steps: &Steps) -> io::Result<bool> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--check-review-input")
        .stdin(Stdio::piped())
        .spawn()?;
    let sent = send(&mut child.stdin.take().unwrap(), original, steps, true);
    let status = child.wait()?;
    sent?;
    Ok(status.code() == Some(42))
}

#[cfg(windows)]
pub fn self_check() -> bool {
    let mut steps = Steps::default();
    for i in 0..20 {
        *steps.rows()[i].1 = true;
        if decode(encode(&steps)) != Some(steps.clone()) {
            return false;
        }
    }
    let mut bytes = Vec::new();
    let original = RgbaImage::from_pixel(2, 3, image::Rgba([10, 20, 30, 255]));
    check_pipe(&original, &steps).unwrap_or(false)
        && send(&mut bytes, &original, &steps, true).is_ok()
        && read(bytes.as_slice()).is_some_and(|view| {
            view.w == 2
                && view.h == 3
                && view.steps == steps
                && view
                    .image
                    .full
                    .as_bytes(0)
                    .is_some_and(|data| data[..4] == [30, 20, 10, 255])
        })
        && read(&bytes[..bytes.len() - 1]).is_none()
        && [0, 1, 2, -1].into_iter().all(|code| decode(code).is_none())
}
