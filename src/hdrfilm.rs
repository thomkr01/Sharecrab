//! The pictures of an HDR film in the screen's colours. A film's numbers stand for light there, and shown as they
//! are they look pale.

use crate::gpu::Tone;
use crate::ownreaders::{Curve, WHITE};
use std::sync::OnceLock;

/// The brightest that most films are made for, in nits. It is the same for all pictures, so that none flickers.
const PEAK: f32 = 1000.0;

/// From the red, green and blue of BT.2020, which HDR films have, to the screen's. (Each row is 1 in all: grey stays
/// grey.)
const TO_SCREEN: [[f32; 3]; 3] = [[1.660_491, -0.587_641, -0.072_85], [-0.124_55, 1.132_9, -0.008_35], [-0.018_151, -0.100_579, 1.118_73]];

/// The colour standard of a film, as H.264 numbers them. An HDR one that doesn't say it (2) has that of BT.2020.
pub fn matrix(said: u8, transfer: Option<u8>) -> u8 {
    if said == 2 && Light::of(transfer).is_some() { 9 } else { said }
}

pub struct Light {
    curve: Curve,
    /// Light for each number, 1 is white.
    light: [f32; 256],
    /// The screen's number for light, by its root: the eye sees dark steps best.
    shown: Vec<u8>,
}

impl Light {
    /// For a film with this curve, as H.264 numbers them (`transfer_characteristics`). None: it isn't HDR.
    pub fn of(transfer: Option<u8>) -> Option<&'static Light> {
        static PQ: OnceLock<Light> = OnceLock::new();
        static HLG: OnceLock<Light> = OnceLock::new();
        match transfer? {
            16 => Some(PQ.get_or_init(|| Light::new(Curve::Pq))),
            18 => Some(HLG.get_or_init(|| Light::new(Curve::Hlg))),
            _ => None,
        }
    }

    fn new(curve: Curve) -> Light {
        let plain = Tone { scale: 1.0, peak: 1.0, knee: 1.0, pad: 0.0 };
        let shown = |root: usize| (plain.apply([(root as f32 / 4095.0).powi(2); 3])[0] * 255.0).round() as u8;
        Light { curve, light: std::array::from_fn(|v| curve.light(v as f32 / 255.0)), shown: (0..4096).map(shown).collect() }
    }

    /// B,G,R,X with the film's numbers gets the screen's. The width is only for the work on several cores.
    pub fn on_screen(&self, px: &mut [u8], w: usize) {
        let tone = Tone::picture(PEAK / WHITE);
        crate::cores::rows(px, w * 4, |_, part| {
            // (Many neighbours are the same.)
            let mut last = ([0; 3], self.pixel(&tone, [0; 3]));
            for p in part.chunks_exact_mut(4) {
                let now = [p[0], p[1], p[2]];
                if now != last.0 {
                    last = (now, self.pixel(&tone, now));
                }
                p[..3].copy_from_slice(&last.1);
            }
        });
    }

    fn pixel(&self, tone: &Tone, [b, g, r]: [u8; 3]) -> [u8; 3] {
        let c = self.curve.shown([r, g, b].map(|v| self.light[v as usize]));
        let c = TO_SCREEN.map(|row| row[0] * c[0] + row[1] * c[1] + row[2] * c[2]);
        let [r, g, b] = tone.light(c).map(|v| self.shown[(v.sqrt() * 4095.0).round() as usize]);
        [b, g, r]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// White is 203 nits, and a film says it with 148 of 255.
    #[test]
    fn white_is_white() {
        let shows = |transfer, v: u8| {
            let mut px = [v, v, v, 255].repeat(6);
            Light::of(Some(transfer)).unwrap().on_screen(&mut px, 3);
            assert!(px.chunks_exact(4).all(|p| p[..3].iter().all(|v| v.abs_diff(px[0]) <= 1) && p[3] == 255), "{px:?}");
            px[0]
        };
        for (transfer, white) in [(16, 148), (18, 191)] {
            assert!((234..=244).contains(&shows(transfer, white)), "{}", shows(transfer, white));
            assert_eq!((shows(transfer, 0), shows(transfer, 255)), (0, 255));
            let all: Vec<_> = (0..=255).map(|v| shows(transfer, v)).collect();
            assert!(all.is_sorted(), "{all:?}");
        }
        for plain in [None, Some(1), Some(2), Some(14)] {
            assert!(Light::of(plain).is_none());
        }
    }
}
