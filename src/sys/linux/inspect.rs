//! What the desktop tells about the clipboard and about windows, for `crate::inspect`. Reading only.

use crate::inspect::Listed;
use sharecrab_linux::{around, clipboard, Seen};

/// The formats on the clipboard with their sizes. Err: why it can't be read now.
pub fn formats() -> Result<Vec<(String, Option<u64>)>, String> {
    let formats = clipboard::formats().map_err(|e| format!("The clipboard couldn't be read: {e:#}."))?;
    Ok(formats.into_iter().map(|f| (f.name, f.size)).collect())
}

/// Everything known about the window in front, each fact with its name.
pub fn front() -> Result<Vec<(&'static str, String)>, String> {
    match around::front() {
        Ok(Some(window)) => Ok(facts(window)),
        Ok(None) => Err("No window is in front.".into()),
        Err(e) => Err(format!("The window couldn't be read: {e:#}.")),
    }
}

fn facts(w: Seen) -> Vec<(&'static str, String)> {
    let process = w.process.map(|p| format!(" (process {p})")).unwrap_or_default();
    let p = w.place;
    let (right, bottom) = (p.x + p.width as i32, p.y + p.height as i32);
    let mut facts = vec![
        ("Title", w.title),
        ("Class", w.kind),
        ("Handle", w.id),
        ("Program", format!("{}{process}", w.program)),
        ("Place", format!("{}, {} to {right}, {bottom} ({} × {})", p.x, p.y, p.width, p.height)),
    ];
    facts.extend(w.inside.map(|(width, height)| ("Inside", format!("{width} × {height}"))));
    if !w.states.is_empty() {
        facts.push(("State", w.states.join(", ")));
    }
    facts.extend(w.owner.map(|(id, title)| ("Owner", format!("{id} {title}"))));
    facts.extend(w.parts.map(|n| ("Inner parts", n.to_string())));
    facts
}

/// The windows on screen, front first.
pub fn windows() -> Vec<Listed> {
    let windows = around::windows().unwrap_or_else(|e| {
        crate::applog::line(&format!("Error: the windows couldn't be listed: {e:#}"));
        Vec::new()
    });
    let listed = |w: Seen| Listed { id: w.id, program: w.program, size: (w.place.width as i32, w.place.height as i32), title: w.title };
    windows.into_iter().map(listed).collect()
}
