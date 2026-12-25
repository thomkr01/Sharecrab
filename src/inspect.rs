//! Looking at what's on the clipboard, and at windows (the window inspector). Reading only. The
//! system tells what there is (`crate::sys::inspect`); here it becomes the text that is shown.

use crate::sys::inspect as system;
use crate::tasks::from_clipboard;
use std::fmt::Write as _;

/// A window in the list of all.
pub struct Listed {
    pub id: String,
    pub program: String,
    pub size: (i32, i32),
    pub title: String,
}

/// The clipboard's formats with their sizes, its text, the files on it, and its picture if any.
pub fn clipboard() -> (String, Option<image::RgbaImage>) {
    let formats = match system::formats() {
        Ok(formats) => formats,
        Err(says) => return (says, None),
    };
    let mut out = String::new();
    let _ = writeln!(out, "Formats on the clipboard ({}):", formats.len());
    for (name, size) in &formats {
        let _ = writeln!(out, "  {name:<34} {}", size.map(crate::plaintext::human_size).unwrap_or_default());
    }
    if let Some(t) = from_clipboard(|mut c| c.get_text().ok()) {
        let shown: String = t.chars().take(20_000).collect();
        let (letters, lines) = (t.chars().count(), t.lines().count());
        let _ = write!(out, "\nText ({letters} character{}, {lines} line{}):\n{shown}", crate::plaintext::s_of(letters), crate::plaintext::s_of(lines));
        if shown.len() < t.len() {
            out.push_str("\n… (cut)");
        }
        out.push('\n');
    }
    if let Some(files) = from_clipboard(|mut c| c.get().file_list().ok()) {
        let _ = writeln!(out, "\nFiles ({}):", files.len());
        for f in files {
            let _ = writeln!(out, "  {}", f.display());
        }
    }
    let img = from_clipboard(|mut c| c.get_image().ok()).and_then(|i| image::RgbaImage::from_raw(i.width as u32, i.height as u32, i.bytes.into_owned()));
    if let Some(i) = &img {
        let _ = writeln!(out, "\nPicture: {} × {} pixels.", i.width(), i.height());
    }
    (out, img)
}

/// Everything known about the window in front.
pub fn front() -> String {
    match system::front() {
        Ok(facts) => report(&facts),
        Err(says) => says,
    }
}

/// Each fact on a line of its own, after its name.
fn report(facts: &[(&str, String)]) -> String {
    facts.iter().map(|(name, fact)| format!("{:<12} {fact}\n", format!("{name}:"))).collect()
}

/// The windows on screen, front first: title and program.
pub fn windows() -> String {
    let mut o = String::from("Windows on screen, front first:\n\n");
    for w in system::windows() {
        let program: String = w.program.chars().take(22).collect();
        let _ = writeln!(o, "{:<10} {program:<22} {:>5} × {:<5} {}", w.id, w.size.0, w.size.1, w.title);
    }
    o
}

#[cfg(test)]
mod tests {
    #[test]
    fn facts_stand_below_each_other() {
        let facts = [("Title", "A page".to_string()), ("Inner parts", "3".into())];
        assert_eq!(super::report(&facts), "Title:       A page\nInner parts: 3\n");
    }

    #[test]
    #[cfg(windows)]
    fn reports() {
        let list = super::windows();
        assert!(list.lines().count() > 3, "{list}");
        let me = super::front();
        assert!(me.contains("Class:") || me.contains("gone"));
        let (text, _) = super::clipboard();
        assert!(text.contains("clipboard"));
    }
}
