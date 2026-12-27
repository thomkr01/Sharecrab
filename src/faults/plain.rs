//! Reasons that are no fault: something isn't set up yet, or what was asked for can't be done like that. They are
//! told as they are, without a code, since nothing broke and none of the codes' advice would help.

/// Why no picture comes of the screen, on every system.
pub const LOCKED: &str = "The screen can't be read while the PC is locked.";

/// Said where an online copy isn't found, which is no fault: somebody deleted it there.
pub const MAYBE_GONE: &str = "may be deleted already";

/// Why a replay isn't saved now, though nothing is wrong.
pub const NOT_YET: [&str; 2] = ["The last replay is still being saved.", "Replay has nothing to save yet."];

/// Parts of those texts. (The ones above belong to them too.)
const PLAIN: [&str; 23] = [
    // Not set up yet.
    "app key first",
    "Not signed in to ",
    "set the custom address first",
    "Pushbullet needs your access token",
    "Set the service and model in Settings",
    "Catbox needs the userhash",
    "Imgur needs a Client ID",
    "Imgur needs the Client ID",
    "The custom uploader isn't set up yet",
    "This kind needs ffmpeg",
    "has no text-reading language installed",
    "Windows has no printing set up for",
    // It can't be done with this.
    "the folder is empty",
    "The video ends before that",
    "the pictures have different sizes",
    "the result would be too big",
    "too big for an exact copy",
    "This PC can't make H.265",
    "nothing of the GIF is in that time",
    "no pictures in that part of the video",
    "There is no picture in that part",
    "nothing is left to save",
    "Dropbox takes up to 150 MB",
];

/// The reason as a sentence, when it's no fault.
pub fn plain(why: &str) -> Option<String> {
    PLAIN.iter().chain(&NOT_YET).chain([&MAYBE_GONE]).any(|part| why.contains(part)).then(|| {
        let mut letters = why.trim_end_matches('.').chars();
        let first = letters.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
        format!("{first}{}.", letters.as_str())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_reason_is_told_as_a_sentence() {
        assert_eq!(plain("the folder is empty").unwrap(), "The folder is empty.");
        assert_eq!(plain(NOT_YET[0]).unwrap(), NOT_YET[0]);
        assert_eq!(plain("status 403"), None);
    }

    /// A text that was changed where it's made has to be changed here too.
    #[test]
    fn each_reason_is_still_said() {
        let sources = crate::sys::parity::every_source();
        let lost: Vec<_> = PLAIN.iter().filter(|part| !sources.iter().any(|(name, text)| name != "faults/plain.rs" && text.contains(*part))).collect();
        assert!(lost.is_empty(), "{lost:?}");
    }
}
