//! The room on the drive for a recorded GIF, and what is left when there is none.

use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

/// The room to keep for a GIF of a recording that took so many bytes in its temporary file. (Measured with noise,
/// films and text: 0.10 to 0.45 of them. Some smooth moving colours need more: that GIF is cut where the drive is full.)
pub fn needs(stored: u64) -> u64 {
    stored / 2
}

/// A file that takes so many more bytes.
pub struct Room {
    pub file: std::fs::File,
    pub left: u64,
}

impl Write for Room {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.left < bytes.len() as u64 {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        let n = self.file.write(bytes)?;
        self.left -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Ends a GIF after the last picture that is whole in it.
pub fn end_at(gif: &Path, bytes: u64) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new().write(true).open(gif)?;
    file.set_len(bytes)?;
    file.seek(SeekFrom::End(0))?;
    file.write_all(b";")
}
