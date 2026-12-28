//! A GIF file with its end sign, also when the program that made it left that out.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Result, Seek, SeekFrom};
use std::path::Path;

/// The file, and once after its last byte the sign that ends a GIF. Without it the last picture comes with an error.
pub struct Ends {
    file: BufReader<File>,
    /// It was given.
    over: bool,
}

const SIGN: &[u8] = b";";

impl Ends {
    pub fn open(path: &Path) -> Result<Ends> {
        Ok(Ends { file: BufReader::new(File::open(path)?), over: false })
    }
}

impl BufRead for Ends {
    fn fill_buf(&mut self) -> Result<&[u8]> {
        let more = self.file.fill_buf()?;
        Ok(if more.is_empty() && !self.over { SIGN } else { more })
    }

    fn consume(&mut self, n: usize) {
        if n > 0 && self.file.buffer().is_empty() {
            self.over = true;
        } else {
            self.file.consume(n);
        }
    }
}

impl Read for Ends {
    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        let n = self.fill_buf()?.read(into)?;
        self.consume(n);
        Ok(n)
    }
}

impl Seek for Ends {
    fn seek(&mut self, to: SeekFrom) -> Result<u64> {
        self.over = false;
        self.file.seek(to)
    }
}

/// One without its sign has all its pictures, one that was cut off in a picture only those before it.
#[test]
fn a_gif_without_its_end_sign_is_whole() {
    use image::AnimationDecoder;
    let mut whole = Vec::new();
    let mut made = gif::Encoder::new(&mut whole, 8, 8, &[0, 0, 0, 255, 255, 255]).unwrap();
    for colour in 0..2 {
        made.write_frame(&gif::Frame { width: 8, height: 8, delay: 10, buffer: vec![colour; 64].into(), ..Default::default() }).unwrap();
    }
    drop(made);
    assert_eq!(whole.last(), Some(&SIGN[0]));
    let file = std::env::temp_dir().join(format!("sharecrab-no-end-{:x}.gif", crate::naming::random_u64()));
    let pictures = |bytes: &[u8]| {
        std::fs::write(&file, bytes).unwrap();
        super::gif(&file).unwrap().into_frames().map_while(|f| f.ok()).count()
    };
    assert_eq!(pictures(&whole), 2);
    assert_eq!(pictures(&whole[..whole.len() - 1]), 2);
    assert_eq!(pictures(&whole[..whole.len() - 4]), 1);
    std::fs::remove_file(&file).unwrap();
}
