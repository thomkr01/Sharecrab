//! The licence texts that lie beside the installed program. (On Linux the package brings them as files.)

use std::io::{self, Read};
use std::path::Path;

/// Packed by build.rs.
macro_rules! packed {
    ($($name:literal),*) => {
        [$(($name, include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".z")).as_slice())),*]
    };
}

const TEXTS: [(&str, &[u8]); 3] = packed!["LICENSE", "CREDITS.md", "TRADEMARKS.md"];

/// Writes them into `folder`, also over the ones of another version.
pub fn write(folder: &Path) -> io::Result<()> {
    for (name, packed) in TEXTS {
        let mut text = Vec::new();
        flate2::read::ZlibDecoder::new(packed).read_to_end(&mut text)?;
        crate::savefile::write_whole(&folder.join(name), &text)?;
    }
    Ok(())
}

/// Takes them away again. Other files in `folder` stay.
pub fn remove(folder: &Path) -> io::Result<()> {
    let gone = TEXTS.map(|(name, _)| match sharecrab_swap::insist(|| std::fs::remove_file(folder.join(name))) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    });
    gone.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_licence_texts_come_and_go() {
        let folder = std::env::temp_dir().join(format!("sharecrab-texts-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mine.txt"), "mine").unwrap();
        // Longer than the new one: nothing of it may stay behind the end.
        std::fs::write(folder.join("TRADEMARKS.md"), "old ".repeat(10_000)).unwrap();
        write(&folder).unwrap();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        for name in ["LICENSE", "CREDITS.md", "TRADEMARKS.md"] {
            assert!(std::fs::read(folder.join(name)).unwrap() == std::fs::read(repo.join(name)).unwrap(), "{name}");
        }
        remove(&folder).unwrap();
        // Also when they are gone already.
        remove(&folder).unwrap();
        let left: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["mine.txt"]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
