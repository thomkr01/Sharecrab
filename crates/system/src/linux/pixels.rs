//! Turns the memory that a desktop fills with a screen into a picture.

use image::RgbaImage;

/// How a pixel lies in memory: a number, low byte first, with three colours in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub bytes: usize,
    /// How many bits a colour has, 8 or 10.
    bits: u32,
    red: u32,
    green: u32,
    blue: u32,
}

impl Order {
    /// Blue comes first in memory. The names of Wayland and PipeWire for this
    /// are the opposite of each other.
    pub const BLUE_FIRST: Self = Self::new(4, 8, [16, 8, 0]);
    pub const RED_FIRST: Self = Self::new(4, 8, [0, 8, 16]);
    pub const BLUE_FIRST_10_BITS: Self = Self::new(4, 10, [20, 10, 0]);
    pub const RED_FIRST_10_BITS: Self = Self::new(4, 10, [0, 10, 20]);
    pub const BLUE_FIRST_NARROW: Self = Self::new(3, 8, [16, 8, 0]);
    pub const RED_FIRST_NARROW: Self = Self::new(3, 8, [0, 8, 16]);

    const fn new(bytes: usize, bits: u32, [red, green, blue]: [u32; 3]) -> Self {
        Self {
            bytes,
            bits,
            red,
            green,
            blue,
        }
    }
}

/// `stride` is the number of bytes from one row to the next. `None` if the
/// memory is too small for the picture.
pub fn picture(
    memory: &[u8],
    stride: usize,
    (width, height): (u32, u32),
    order: Order,
) -> Option<RgbaImage> {
    let row = width as usize * order.bytes;
    if row == 0 || stride < row {
        return None;
    }
    let last = stride.checked_mul((height as usize).saturating_sub(1))?;
    if height > 0 && memory.len() < last.checked_add(row)? {
        return None;
    }
    let mut picture = RgbaImage::new(width, height);
    let across = width as usize * 4;
    sharecrab_cores::rows(&mut picture, across, |first, part| {
        let lines = memory.chunks(stride).skip(first);
        for (into, line) in part.chunks_exact_mut(across).zip(lines) {
            red_first(&line[..row], order, into);
        }
    });
    Some(picture)
}

/// One row, with red first and nothing see-through.
fn red_first(line: &[u8], order: Order, into: &mut [u8]) {
    // Each branch is a loop of its own, because one for all is slow.
    match order {
        Order::BLUE_FIRST => sharecrab_cores::copy_swapped(line, into),
        Order::RED_FIRST => {
            let into = into.as_chunks_mut().0;
            for (into, &[r, g, b, _]) in into.iter_mut().zip(line.as_chunks().0) {
                *into = [r, g, b, 255];
            }
        }
        _ => {
            let into = into.as_chunks_mut().0;
            for (into, pixel) in into.iter_mut().zip(line.chunks_exact(order.bytes)) {
                let mut number = [0; 4];
                number[..order.bytes].copy_from_slice(pixel);
                let number = u32::from_le_bytes(number);
                let most = (1 << order.bits) - 1;
                let colour = |at| (((number >> at & most) * 255 + most / 2) / most) as u8;
                *into = [
                    colour(order.red),
                    colour(order.green),
                    colour(order.blue),
                    255,
                ];
            }
        }
    }
}

/// One row, with blue first, as video wants it. The fourth byte means nothing.
pub fn blue_first(line: &[u8], order: Order, into: &mut [u8]) {
    match order {
        Order::BLUE_FIRST => into.copy_from_slice(line),
        Order::RED_FIRST => {
            let into = into.as_chunks_mut().0;
            for (into, &[r, g, b, x]) in into.iter_mut().zip(line.as_chunks().0) {
                *into = [b, g, r, x];
            }
        }
        _ => {
            red_first(line, order, into);
            for pixel in into.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
    }
}

/// Desktops keep the colours of see-through pixels darkened. This brings them back.
pub fn whole(picture: &mut RgbaImage) {
    for pixel in picture
        .pixels_mut()
        .filter(|pixel| (1..255).contains(&pixel[3]))
    {
        let alpha = u32::from(pixel[3]);
        for colour in &mut pixel.0[..3] {
            *colour = ((u32::from(*colour) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn rows_with_a_gap_at_the_end_become_a_picture() {
        let memory = [1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0];
        let read = |memory: &[u8], stride, order| picture(memory, stride, (1, 2), order);
        let image = read(&memory, 8, Order::BLUE_FIRST).unwrap();
        assert_eq!(image.as_raw(), &[3, 2, 1, 255, 6, 5, 4, 255]);
        let image = read(&memory, 8, Order::RED_FIRST_NARROW).unwrap();
        assert_eq!(image.as_raw(), &[1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(read(&memory[..10], 8, Order::BLUE_FIRST).is_none());
        assert!(read(&memory[..4], 8, Order::BLUE_FIRST).is_none());
        assert!(read(&memory, 0, Order::BLUE_FIRST).is_none());
    }

    /// One large enough for several cores, with a gap after each row.
    #[test]
    fn every_row_of_a_large_picture_is_in_its_place() {
        let (width, height, stride) = (301, 499, 301 * 4 + 20);
        let number = |i: usize| (i * 31 % 251) as u8;
        let memory: Vec<u8> = (0..stride * height).map(number).collect();
        let image = picture(&memory, stride, (width as u32, height as u32), Order::BLUE_FIRST);
        for (x, y, pixel) in image.unwrap().enumerate_pixels() {
            let at = y as usize * stride + x as usize * 4;
            assert_eq!(pixel.0, [number(at + 2), number(at + 1), number(at), 255], "{x} {y}");
        }
    }

    #[test]
    fn ten_bits_become_eight() {
        let pixel = (1023u32 << 20 | 512 << 10).to_le_bytes();
        let image = picture(&pixel, 4, (1, 1), Order::BLUE_FIRST_10_BITS).unwrap();
        assert_eq!(image.as_raw(), &[255, 128, 0, 255]);
        let image = picture(&pixel, 4, (1, 1), Order::RED_FIRST_10_BITS).unwrap();
        assert_eq!(image.as_raw(), &[0, 128, 255, 255]);
    }

    #[test]
    fn colours_come_back() {
        let mut picture = RgbaImage::from_pixel(1, 1, Rgba([64, 128, 0, 128]));
        whole(&mut picture);
        assert_eq!(picture.get_pixel(0, 0).0, [128, 255, 0, 128]);
    }
}
