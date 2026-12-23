//! What the glass looks like, on every system the same.

#[cfg(target_os = "linux")]
use crate::sys::glass::sample_over;
use super::{Glass, Look, Pane};

#[cfg(windows)]
fn sample_over(behind: &image::RgbaImage) -> windows::core::Result<super::Sample> {
    super::Sample::new(behind)
}

#[test]
fn a_pane_softens_and_tones_what_is_behind_it() {
    // Half black, half white.
    let behind = image::RgbaImage::from_fn(400, 200, |x, _| image::Rgba(if x < 200 { [0, 0, 0, 255] } else { [255; 4] }));
    let mut sample = sample_over(&behind).unwrap();
    let mut at = |blur, cover| {
        let pane = Pane { tint: [1.0, 0.0, 0.0], cover, brightness: 0.5, saturation: 1.0, edge: 1.0, ..Default::default() };
        sample.picture(&Look { blur, panes: vec![pane], ..Default::default() }, (400, 200)).unwrap()
    };
    let near = |a: &image::Rgba<u8>, b: [i32; 3]| (0..3).all(|i| (a[i] as i32 - b[i]).abs() <= 2);
    let clear = at(1.0, 0.0);
    assert!(near(clear.get_pixel(60, 100), [0; 3]) && near(clear.get_pixel(340, 100), [128; 3]));
    // More blur: a wider way from black to white.
    let way = |p: &image::RgbaImage| (0..400).filter(|x| (6..122).contains(&p.get_pixel(*x, 100)[0])).count();
    let ways = [0.0, 1.0, 2.0, 3.0, 4.0].map(|b| way(&at(b, 0.0)));
    assert!(ways.windows(2).all(|w| w[0] < w[1]), "{ways:?}");
    assert!(near(at(1.0, 0.5).get_pixel(60, 100), [128, 0, 0]) && near(at(3.0, 1.0).get_pixel(200, 100), [255, 0, 0]));
    // A window that goes on beyond the screen: its picture up to the edge, then only the tint.
    let pane = Pane { tint: [0.0, 0.0, 1.0], cover: 0.2, brightness: 0.5, saturation: 1.0, edge: 1.0, ..Default::default() };
    let mut to = |w| sample.picture(&Look { blur: 3.0, panes: vec![pane], ..Default::default() }, (w, 200)).unwrap();
    let (ends, goes_on) = (to(400), to(700));
    assert!(near(ends.get_pixel(395, 100), [102, 102, 153]) && near(goes_on.get_pixel(300, 100), [102, 102, 153]));
    assert!(near(goes_on.get_pixel(600, 100), [0, 0, 255]) && near(goes_on.get_pixel(690, 5), [0, 0, 255]));
    // The brightness of the tint, but the colour behind: as the sums for readable text have it.
    for (c, tint) in [([255u8, 90, 30], [0.1, 0.17, 0.17]), ([20, 30, 200], [0.95, 0.97, 1.0]), ([255, 255, 255], [0.1, 0.17, 0.17]), ([10, 200, 90], [0.5, 0.1, 0.1])] {
        let mut sample = sample_over(&image::RgbaImage::from_pixel(900, 600, image::Rgba([c[0], c[1], c[2], 255]))).unwrap();
        for even in [0.0, 0.6, 1.0] {
            let pane = Pane { tint, cover: 0.2, brightness: 0.8, saturation: 1.5, edge: 1.0, even, ..Default::default() };
            let is = sample.picture(&Look { blur: 1.0, panes: vec![pane], ..Default::default() }, (200, 100)).unwrap();
            let wanted = pane.over(c.map(|v| v as f32 / 255.0)).map(|v| (v * 255.0).round() as i32);
            assert!(near(is.get_pixel(100, 50), wanted), "{c:?} {even}: {:?}, not {wanted:?}", is.get_pixel(100, 50));
        }
        // The ready-made glasses too, on both of their panes.
        for (id, _, g) in super::READY {
            for dark in [true, false] {
                let mut look = super::dress(&Glass { grain: 0, ..g }, &crate::icons::palette(dark, 0), 214.0, 1.0).look;
                let is = sample.picture(&look, (900, 600)).unwrap();
                for (pane, at) in look.panes.drain(..).zip([(560, 300), (110, 300)]) {
                    let wanted = pane.over(c.map(|v| v as f32 / 255.0)).map(|v| (v * 255.0).round() as i32);
                    assert!(near(is.get_pixel(at.0, at.1), wanted), "{id} {dark} {c:?}: {:?}, not {wanted:?}", is.get_pixel(at.0, at.1));
                }
            }
        }
        // The grain is fine and stays small.
        let pane = Pane { tint, cover: 0.2, brightness: 0.8, saturation: 1.0, edge: 1.0, grain: 0.05, ..Default::default() };
        let is = sample.picture(&Look { blur: 1.0, panes: vec![pane], ..Default::default() }, (200, 100)).unwrap();
        let reds = || is.pixels().map(|p| p[0]);
        let far = reds().max().unwrap() - reds().min().unwrap();
        assert!((5..=14).contains(&far), "{far}");
    }
}
