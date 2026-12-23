//! The monitor test: whole-screen colours and patterns. What it shows, in the screen's own pixels, and
//! how it goes on; the window for it is each system's own.

pub type Colour = [u8; 3];
/// Left, top, width and height.
pub type Block = [i32; 4];

/// The test's modes and their steps.
const MODES: [&str; 5] = ["Grey", "Colours", "Gradients", "Patterns", "Motion"];
const MOTION: u32 = 4;
const WHITE: Colour = [255; 3];
const BLACK: Colour = [0; 3];

fn steps(mode: u32) -> u32 {
    match mode {
        0 => 6,
        1 => 8,
        2 => 2,
        3 => 4,
        _ => 2,
    }
}

/// What the test shows now, in words.
fn label(mode: u32, step: u32) -> String {
    let what = match (mode, step) {
        (0, s) => ["Black", "20 % grey", "40 % grey", "60 % grey", "80 % grey", "White"][s as usize % 6].to_string(),
        (1, s) => ["Red", "Green", "Blue", "White", "Black", "Cyan", "Magenta", "Yellow"][s as usize % 8].to_string(),
        (2, 0) => "Grey and colour gradients (look for bands)".into(),
        (2, _) => "Dark gradient (look for steps in the shadows)".into(),
        (3, s) => ["1-pixel checkerboard", "1-pixel lines", "Grid", "Text sharpness"][s as usize % 4].to_string(),
        (_, 0) => "Moving bar (look for blur and trails)".into(),
        _ => "Moving squares".into(),
    };
    format!("{}: {what}", MODES[mode as usize % 5])
}

/// Where the test is.
#[derive(Clone, Copy)]
pub struct Test {
    mode: u32,
    step: u32,
    help: bool,
}

impl Test {
    pub const START: Test = Test { mode: 0, step: 0, help: true };

    /// On to the next step, or back to the one before.
    pub fn go(&mut self, on: bool) {
        (self.mode, self.step) = match (on, self.step) {
            (false, 0) => ((self.mode + 4) % 5, steps((self.mode + 4) % 5) - 1),
            (false, s) => (self.mode, s - 1),
            (true, s) if s + 1 >= steps(self.mode) => ((self.mode + 1) % 5, 0),
            (true, s) => (self.mode, s + 1),
        };
        self.help = false;
    }

    pub fn show_help(&mut self) {
        self.help = !self.help;
    }

    /// Something moves: the picture is another one each time.
    pub fn moves(&self) -> bool {
        self.mode == MOTION
    }

    /// A white and a black pixel in turn over the whole screen, and nothing else but the help.
    pub fn checkers(&self) -> bool {
        (self.mode, self.step) == (3, 0)
    }

    /// The coloured blocks for a screen of this size, one over the other. `tick`: how often 16 ms have
    /// passed.
    pub fn blocks(&self, w: i32, h: i32, tick: i32) -> Vec<(Block, Colour)> {
        let whole = |c| vec![([0, 0, w, h], c)];
        let step = self.step;
        match self.mode {
            0 => whole([(step * 255 / 5) as u8; 3]),
            1 => whole([[255, 0, 0], [0, 255, 0], [0, 0, 255], WHITE, BLACK, [0, 255, 255], [255, 0, 255], [255, 255, 0]][step as usize % 8]),
            2 => {
                // Bands of gradients, one column per pixel.
                let rows: &[[f32; 3]] = if step == 0 { &[[1.0, 1.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] } else { &[[0.15, 0.15, 0.15]] };
                let band = h / rows.len() as i32;
                let column = |i: usize, x: i32| {
                    let t = x as f32 / (w - 1).max(1) as f32 * 255.0;
                    ([x, i as i32 * band, 1, band], rows[i].map(|k| (t * k).round() as u8))
                };
                (0..rows.len()).flat_map(|i| (0..w).map(move |x| column(i, x))).collect()
            }
            3 => {
                let mut all = whole(BLACK);
                match step {
                    0 => {}
                    1 => all.extend((0..h).step_by(2).map(|y| ([0, y, w, 1], WHITE))),
                    2 => {
                        all.extend((0..w).step_by(32).map(|x| ([x, 0, 1, h], [200; 3])));
                        all.extend((0..h).step_by(32).map(|y| ([0, y, w, 1], [200; 3])));
                    }
                    _ => all = whole(WHITE),
                }
                all
            }
            _ => {
                let mut all = whole([40; 3]);
                if step == 0 {
                    all.push(([(tick * 16) % (w + 80) - 80, 0, 80, h], WHITE));
                } else {
                    all.extend((0..6).map(|k| ([(tick * (6 + k * 4)) % (w + 120) - 120, 60 + k * (h - 120) / 6, 120, 120], WHITE)));
                }
                all
            }
        }
    }

    /// Lines of black text: the top of each, its size, and what it says. They begin at `TEXT_LEFT`.
    pub fn lines(&self) -> Vec<(i32, i32, String)> {
        if (self.mode, self.step) != (3, 3) {
            return Vec::new();
        }
        let line = |(i, size): (i32, i32)| (40 + i * 46, size, format!("{size} px  The quick brown fox jumps over the lazy dog 0123456789"));
        (0..).zip([8, 9, 10, 11, 12, 14, 16, 20, 28]).map(line).collect()
    }

    /// The box in the middle that says what is shown, and how to go on.
    pub fn help(&self) -> Option<String> {
        let how = "Click or \u{2192} for the next, right-click or \u{2190} for the one before, H shows this again, Esc closes.";
        self.help.then(|| format!("{}\n\n{how}", label(self.mode, self.step)))
    }
}

pub const TEXT_LEFT: i32 = 40;
/// The help: the size of its box, the space beside and above its text, the text's size, and the colours of both.
pub const HELP: (i32, i32) = (720, 140);
pub const HELP_ROOM: (i32, i32) = (20, 16);
pub const HELP_TEXT: i32 = 20;
pub const HELP_COLOURS: [Colour; 2] = [[30; 3], [240; 3]];

/// The checkerboard's pixels, blue first.
pub fn checkerboard(w: u32, h: u32) -> Vec<u8> {
    let dot = |(x, y): (u32, u32)| if (x + y) % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] };
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(dot).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_have_names() {
        for m in 0..5 {
            for s in 0..steps(m) {
                let l = label(m, s);
                assert!(l.contains(':') && l.len() > 8, "{l}");
            }
        }
        assert_eq!(label(1, 2), "Colours: Blue");
    }

    #[test]
    fn it_goes_round_both_ways() {
        let mut t = Test::START;
        assert!(t.help().is_some());
        let all: u32 = (0..5).map(steps).sum();
        for _ in 0..all {
            t.go(true);
        }
        assert_eq!((t.mode, t.step, t.help), (0, 0, false));
        t.go(false);
        assert_eq!((t.mode, t.step), (4, 1));
        for _ in 1..all {
            t.go(false);
        }
        assert_eq!((t.mode, t.step), (0, 0));
        t.show_help();
        assert!(t.help().unwrap().starts_with("Grey: Black"));
    }

    #[test]
    fn a_gradient_has_a_column_for_each_pixel() {
        let blocks = Test { mode: 2, step: 0, help: false }.blocks(256, 40, 0);
        assert_eq!(blocks.len(), 4 * 256);
        assert_eq!(blocks[7], ([7, 0, 1, 10], [7; 3]));
        assert_eq!(blocks[256 + 9], ([9, 10, 1, 10], [9, 0, 0]));
        assert_eq!(checkerboard(3, 2).chunks(4).map(|p| p[0]).collect::<Vec<_>>(), [255, 0, 255, 0, 255, 0]);
    }
}
