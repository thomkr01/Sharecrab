//! The preview of a capture: a message of the desktop with the picture in it.

pub fn show(img: image::RgbaImage, on_click: Box<dyn Fn() + Send>) {
    super::native::show_picture(img, on_click);
}
