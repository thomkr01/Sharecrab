//! The preview of a capture: a message of the desktop with the picture in it.

pub fn show(img: image::RgbaImage, on_click: Box<dyn Fn() + Send>) {
    super::native::show_picture(img, on_click);
}

/// Says that a recording is saved once its file is sent here; a click opens it. Nothing is said when
/// none comes.
pub fn recording(gif: bool) -> std::sync::mpsc::Sender<std::path::PathBuf> {
    let (tell, told) = std::sync::mpsc::channel::<std::path::PathBuf>();
    std::thread::spawn(move || {
        if let Ok(path) = told.recv() {
            super::native::announce(if gif { "GIF saved" } else { "Video saved" }, &path.to_string_lossy());
        }
    });
    tell
}
