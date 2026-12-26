//! Linux.

pub mod card;
pub mod clipboard;
pub mod files;
pub mod fonts;
pub mod once;
pub mod pc;
pub mod photos;
pub mod ping;
pub mod secrets;
pub mod words;

static LOG: std::sync::OnceLock<fn(&str)> = std::sync::OnceLock::new();

/// Where these modules say what went wrong.
pub fn log_to(line: fn(&str)) {
    let _ = LOG.set(line);
}

fn log(line: &str) {
    if let Some(to) = LOG.get() {
        to(line);
    }
}
