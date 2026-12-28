//! Where words begin and end in a text field: for a double click, and for Ctrl with an arrow or a delete key.

/// The word that a double click here is in, or beside. With none there it's what stands between the words.
pub fn word_at(t: &str, i: usize) -> (usize, usize) {
    let letter = |c: char| c.is_alphanumeric() || c == '_';
    let (a, b) = (t[..i].trim_end_matches(letter).len(), t.len() - t[i..].trim_start_matches(letter).len());
    if a < b {
        return (a, b);
    }
    let between = |c: char| !letter(c) && c != '\n';
    (t[..i].trim_end_matches(between).len(), t.len() - t[i..].trim_start_matches(between).len())
}

pub fn word_start(t: &str, i: usize) -> usize {
    let mut at = i;
    let mut seen = false;
    for (k, c) in t[..i].char_indices().rev() {
        let w = c.is_alphanumeric() || c == '_';
        if seen && !w {
            break;
        }
        seen |= w;
        at = k;
    }
    at
}

pub fn word_end(t: &str, i: usize) -> usize {
    let mut seen = false;
    for (k, c) in t[i..].char_indices() {
        let w = c.is_alphanumeric() || c == '_';
        if seen && !w {
            return i + k;
        }
        seen |= w;
    }
    t.len()
}
