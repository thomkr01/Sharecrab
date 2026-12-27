//! The low part of what Sharecrab asks of the system: files, the clock, fonts, the clipboard. It uses
//! no other module of the program, so every module can use it. What has to know more is in `sys`,
//! which also passes most of these modules on.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use self::linux::*;

pub mod locks;

/// How the reason begins when a graphics card is gone.
pub const CARD_STOPPED: &str = "The graphics card stopped";

/// Why a file that should go is still there: what the person is told, and the cause for the log.
pub struct Kept {
    pub says: String,
    pub why: String,
}

impl Kept {
    /// The files that couldn't be deleted, each with its cause. Fine when there are none.
    pub fn those(stay: &[(&std::path::Path, std::io::Error)]) -> Result<(), Kept> {
        let Some((first, why)) = stay.first() else { return Ok(()) };
        let which = match stay.len() {
            1 => first.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            n => format!("{n} files"),
        };
        let says = if stay.iter().all(|(_, e)| files::used(e)) { format!("Another program uses {which}.") } else { format!("Couldn't delete {which}: {why}") };
        Err(Kept { says, why: why.to_string() })
    }
}

/// A moment on the person's clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stamp {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
}

impl Stamp {
    pub fn text(&self) -> String {
        // (Digit by digit, as `format!` takes five times as long and the history has thousands of these.)
        let mut text = String::with_capacity(19);
        for (n, after) in [(self.year / 100, ""), (self.year % 100, "-"), (self.month, "-"), (self.day, " "), (self.hour, ":"), (self.minute, ":"), (self.second, "")] {
            text.extend([n / 10 % 10, n % 10].map(|digit| (b'0' + digit as u8) as char));
            text += after;
        }
        text
    }
}

/// One channel of sound as a .wav file.
#[cfg(any(windows, test))]
pub fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

#[cfg(test)]
mod tests {
    use super::Stamp;

    #[test]
    fn a_moment_in_words() {
        for (year, month, day, hour, minute, second) in [(2026, 12, 3, 4, 5, 6), (1999, 1, 31, 23, 59, 59), (7, 10, 10, 0, 0, 0)] {
            let text = Stamp { year, month, day, hour, minute, second, millis: 0 }.text();
            assert_eq!(text, format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}"));
        }
    }
}
