//! The viewer as a program of its own, and how it takes the place of another viewer window.

use super::{Viewer, LEAST, SIZE};
use crate::sys::viewplace::take_place;
use gpui::{prelude::*, px, size, App, WindowBounds, WindowOptions};
use std::path::{Path, PathBuf};

/// The window whose place another program's takes fills the screen.
pub const FULL: &str = "full";
/// It is maximised. (Windows tells that by itself.)
pub const LARGE: &str = "large";

/// Left, top, right, bottom of a window.
pub type Place = [i32; 4];

/// Where a window that fills `screen` goes back to: its place from `before`, or if that was
/// on another screen, just as big in the middle of this one.
#[cfg(any(windows, test))]
pub fn back_from_full(screen: Place, before: Place) -> Place {
    let [l, t, r, b] = before;
    let [sl, st, sr, sb] = screen;
    if r <= l || b <= t {
        return screen;
    }
    let (x, y) = (l + (r - l) / 2, t + (b - t) / 2);
    if (sl..sr).contains(&x) && (st..sb).contains(&y) {
        return before;
    }
    let (w, h) = ((r - l).min(sr - sl), (b - t).min(sb - st));
    let (l, t) = (sl + (sr - sl - w) / 2, st + (sb - st - h) / 2);
    [l, t, l + w, t + h]
}

/// In a program of its own, in the place of the viewer window `instead` when there is one.
/// `instead`: the window it takes the place of, and that one's place from before it filled the screen.
/// Then `FULL`, `LARGE` or nothing.
pub(super) fn launch(path: &Path, instead: Option<(isize, Place, &str)>) -> std::io::Result<crate::tasks::Started> {
    let instead = instead.map(|(w, p, fills)| [w.to_string(), p.map(|n| n.to_string()).join(","), fills.into()]);
    crate::sys::files::own_program()
        .and_then(|exe| crate::tasks::Started::new(std::process::Command::new(exe).arg("--view").arg(path).args(instead.into_iter().flatten())))
}

/// The viewer as a program of its own, in the place of the viewer window `instead` if given.
pub fn run(path: PathBuf, instead: Option<isize>, before: &str, fills: String) {
    let mut before = before.split(',').map(|n| n.parse().unwrap_or(0));
    let before: Place = std::array::from_fn(|_| before.next().unwrap_or(0));
    let path = std::path::absolute(&path).unwrap_or(path);
    crate::sys::run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                crate::working::finish_work();
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(crate::sys::window::middle(size(px(SIZE.0), px(SIZE.1)), cx))),
            show: false,
            focus: false,
            window_min_size: Some(size(px(LEAST.0), px(LEAST.1))),
            ..Default::default()
        };
        // (What doesn't work is said in the viewer itself: nobody else shows it.)
        let (to, said) = async_channel::unbounded();
        crate::faults::tell_through(move |told| {
            let says = match told {
                crate::faults::Told::Fault(fault) => fault.says(),
                crate::faults::Told::Says(says) => {
                    crate::applog::line(&format!("Error: {says}"));
                    says
                }
            };
            let _ = to.try_send(says);
        });
        let made = cx.open_window(crate::sys::window::for_desktop(options), move |window, cx| {
            cx.new(|cx| {
                cx.on_app_quit(Viewer::cut_off).detach();
                Viewer::new(path, false, window, cx)
            })
        });
        cx.spawn(async move |cx| {
            let made = made.await;
            let made = match made {
                Ok(made) => made,
                Err(e) => {
                    crate::sys::window::not_opened(&e, cx).await;
                    return cx.update(|cx| cx.quit());
                }
            };
            match (instead, made.update(cx, |_, window, _| crate::sys::window::hwnd_of(window))) {
                (Some(old), Ok(new)) => {
                    if take_place(new, old, before, &fills) {
                        let _ = made.update(cx, |_, window, _| window.toggle_fullscreen());
                    }
                }
                (None, Ok(new)) => crate::sys::window::show_sized(new, SIZE),
                _ => {}
            }
            while let Ok(says) = said.recv().await {
                if made.update(cx, |view, window, cx| view.say(says, true, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window that filled a screen goes back on that screen, wherever the screen is.
    #[test]
    fn goes_back_on_its_own_screen() {
        let (first, right, left) = ([0, 0, 2560, 1600], [2560, 0, 4480, 1080], [-1920, -200, 0, 880]);
        assert_eq!(back_from_full(first, [300, 200, 1500, 1100]), [300, 200, 1500, 1100]);
        assert_eq!(back_from_full(right, [2700, 100, 3900, 1000]), [2700, 100, 3900, 1000]);
        assert_eq!(back_from_full(left, [-1800, -100, -600, 800]), [-1800, -100, -600, 800]);
        // Moved to another screen since: in the middle there, no larger than it.
        assert_eq!(back_from_full(right, [300, 200, 1500, 1100]), [2920, 90, 4120, 990]);
        assert_eq!(back_from_full(left, [2700, 0, 5000, 1500]), left);
        // Not known.
        assert_eq!(back_from_full(right, [0; 4]), right);
    }
}
