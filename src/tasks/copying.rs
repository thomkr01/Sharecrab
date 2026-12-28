//! Pictures on the clipboard: what was copied last stays there, also when a picture takes long to make.

use super::*;

pub fn copy_image(img: &RgbaImage) -> Result<(), String> {
    copy_image_with(img, None)
}

/// Put a picture on the clipboard in the two forms apps read fastest: a "PNG" (the very bytes
/// that were saved, when given, so nothing is encoded twice) and a classic 24-bit CF_DIB, which
/// every Windows program understands and Windows turns into its other picture formats on request.
/// The PNG is first, for programs that take the first form they know: only that one has the
/// see-through corners of a window.
pub fn copy_image_with(img: &RgbaImage, saved_png: Option<&[u8]>) -> Result<(), String> {
    copy_image_after(img, saved_png, texts()).map(|_| ())
}

/// How many texts were copied so far.
pub fn texts() -> u64 {
    crate::working::TEXTS.load(std::sync::atomic::Ordering::SeqCst)
}

/// The same for a picture that was asked for when `before` texts were copied. False: one was copied since, and stays.
pub fn copy_image_after(img: &RgbaImage, saved_png: Option<&[u8]>, before: u64) -> Result<bool, String> {
    let png_owned;
    let png: &[u8] = match saved_png {
        Some(p) => p,
        None => {
            png_owned = clipboard_png(img)?;
            &png_owned
        }
    };
    #[cfg(windows)]
    let dib = dib24(img);
    // (Making them takes the most time.)
    if texts() != before {
        return Ok(false);
    }
    #[cfg(windows)]
    win_clipboard::set(&[(win_clipboard::Format::Png, png), (win_clipboard::Format::Dib, &dib)])?;
    // (There a program asks for a PNG.)
    #[cfg(not(windows))]
    crate::sys::clipboard::picture(png)?;
    Ok(true)
}

/// Put a picture on the clipboard on another thread, after all that is copied before it: what was copied last
/// stays. Sharecrab waits for it before it ends. The answer has how it went (false: a text was
/// copied since, and stays), or nothing when it broke off.
pub fn copy_in_turn(picture: impl FnOnce() -> Result<RgbaImage, String> + Send + 'static) -> impl FnOnce() -> Option<Result<bool, String>> + Send + 'static {
    let (tell, copied) = std::sync::mpsc::channel();
    let before = texts();
    after_saves_as(Code::CopyPicture, move || {
        let done = picture().and_then(|p| copy_image_after(&p, None, before));
        let _ = tell.send(done);
    });
    move || copied.recv().ok()
}
