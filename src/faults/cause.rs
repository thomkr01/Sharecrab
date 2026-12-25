//! A technical cause for the log, without anything of the person's.

use std::panic::{Location, PanicHookInfo};

/// Longer causes are cut: the start says what it is.
const LONGEST: usize = 300;

/// The words of an error without names of files, folders and people, addresses, tokens and quoted text.
/// What is left out is a star.
pub fn plain(why: &str) -> String {
    let mut out = String::new();
    let words = without_paths(&without_quotes(&why.replace(['\r', '\n', '\t'], " ")));
    for word in words.split(' ').filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        // (The marks around a word stay.)
        let mark = |c: char| ",;:.()[]{}!?".contains(c);
        let core = word.trim_matches(mark);
        if private(core) {
            let at = word.find(core).unwrap_or(0);
            out += &word[..at];
            out.push('*');
            out += &word[at + core.len()..];
        } else {
            out += word;
        }
    }
    if let Some((end, _)) = out.char_indices().nth(LONGEST) {
        out.truncate(end);
        out.push('\u{2026}');
    }
    out
}

/// An address of the web, of mail or of a computer, a name with an ending, or a token.
fn private(word: &str) -> bool {
    let colons = word.matches(':').count() > 1;
    let computer = colons && word.chars().any(|c| c.is_ascii_digit()) && word.split(']').next().unwrap_or(word).chars().all(|c| c.is_ascii_hexdigit() || c == ':');
    if word.contains("://") || word.contains('@') || computer || colons && !word.contains("::") {
        return true;
    }
    let source = word.split(':').next().is_some_and(|w| w.ends_with(".rs"));
    let parts: Vec<&str> = word.split('.').collect();
    // (A version has three numbers at most.)
    let number = parts.len() < 4 && parts.iter().all(|p| p.chars().next().is_some_and(|c| c.is_ascii_digit()));
    if parts.len() > 1 && !source && !number && parts.iter().any(|p| p.chars().any(char::is_alphanumeric)) {
        return true;
    }
    let (letters, digits) = (word.chars().filter(|c| c.is_alphabetic()).count(), word.chars().filter(|c| c.is_ascii_digit()).count());
    letters + digits > 40 || digits > 3 && letters > 3 && letters + digits > 15
}

/// What stands between quotes can be a name, or text of the person's: `"*"`.
fn without_quotes(text: &str) -> String {
    let (mut out, mut letters, mut before) = (String::new(), text.chars().peekable(), ' ');
    while let Some(c) = letters.next() {
        out.push(c);
        let closes = match c {
            '"' | '`' => c,
            '\u{201C}' => '\u{201D}',
            '\u{AB}' => '\u{BB}',
            // (Not the one in "couldn't".)
            '\'' | '\u{2018}' if !before.is_alphanumeric() => if c == '\'' { '\'' } else { '\u{2019}' },
            _ => {
                before = c;
                continue;
            }
        };
        out.push('*');
        // One that isn't closed goes on to the end.
        while let Some(inside) = letters.next() {
            if inside == '\\' && c == '"' {
                letters.next();
            } else if inside == closes && !(closes == '\'' && letters.peek().is_some_and(|n| n.is_alphanumeric())) {
                out.push(closes);
                break;
            }
        }
        before = closes;
    }
    out
}

/// Each full path becomes a star. Names have spaces, commas and brackets too, so it goes on to the next mark
/// that hardly any has: what follows it can be lost with it.
fn without_paths(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = path_start(rest) {
        out += &rest[..at];
        out.push('*');
        let path = &rest[at..];
        rest = &path[path_end(path)..];
    }
    out + rest
}

/// Where the path at the start of `path` is over. Linux allows the marks in names too: when an ending like
/// ".png" stands before a later one, the name goes up to there.
fn path_end(path: &str) -> usize {
    let mut marks: Vec<usize> = [": ", "\"", "<", ">", "|"].iter().flat_map(|mark| path.match_indices(mark)).map(|(at, _)| at).collect();
    marks.push(path.len());
    marks.sort_unstable();
    let ends_a_name = |at: usize| {
        let ending = path[..at].trim_end().rsplit_once('.').map_or("", |(_, ending)| ending);
        (2..=5).contains(&ending.len()) && ending.starts_with(|c: char| c.is_ascii_alphabetic()) && ending.bytes().all(|b| b.is_ascii_alphanumeric())
    };
    marks.iter().rev().copied().find(|at| ends_a_name(*at)).unwrap_or(marks[0])
}

/// `C:\`, `C:/`, `\\`, or a slash that begins a word.
fn path_start(text: &str) -> Option<usize> {
    let b = text.as_bytes();
    let slash = |i: usize| matches!(b.get(i), Some(b'\\' | b'/'));
    (0..b.len()).find(|&i| {
        let begins = i == 0 || !b[i - 1].is_ascii_alphanumeric() && !matches!(b[i - 1], b':' | b'/' | b'.');
        let drive = b[i].is_ascii_alphabetic() && b.get(i + 1) == Some(&b':') && slash(i + 2);
        begins && (drive || slash(i) && b.get(i + 1).is_some_and(|c| *c != b' '))
    })
}

/// A place in the code, from the folder of its crate on: the rest of the path names the computer it was
/// built on.
pub fn place(at: &Location) -> String {
    let file = at.file().replace('\\', "/");
    let parts: Vec<&str> = file.split('/').collect();
    let from = parts.iter().rposition(|p| *p == "src").map_or(parts.len() - 1, |i| i.saturating_sub(1));
    format!("{}:{}", parts[from..].join("/"), at.line())
}

/// Why a thread broke off, and where.
pub fn of(info: &PanicHookInfo) -> (String, String) {
    let said = info.payload();
    let why = said.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| said.downcast_ref::<String>().cloned());
    (plain(&why.unwrap_or_default()), info.location().map(place).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_of_the_persons_stays() {
        for (why, kept) in [
            ("Access is denied. (os error 5)", "Access is denied. (os error 5)"),
            (r"C:\Users\me\My shots\My bank v1.2 (3).png: Access is denied.", "*: Access is denied."),
            (r"open D:\a b\c d: The system cannot find the file", "open *: The system cannot find the file"),
            ("couldn't read /home/me/My shots/x y.png, sorry", "couldn't read *"),
            ("/home/me/Payslip: Anna Berg.png: Format error", "*: Format error"),
            ("/home/me/a <b> \u{e9}.png: Format error", "*: Format error"),
            (r"\\nas\shots\x: no", "*: no"),
            ("https://files.catbox.moe/abc.png: status 403", "*: status 403"),
            ("io: failed to lookup address information for files.catbox.moe: Name or service not known", "io: failed to lookup address information for *: Name or service not known"),
            ("connect 192.168.1.20:443 refused", "connect * refused"),
            ("connect to [2001:db8::1]:443", "connect to [*"),
            ("invalid type: string \"my \\\"secret\\\" word\", expected u32 at line 1 column 7", "invalid type: string \"*\", expected u32 at line 1 column 7"),
            ("byte index 3 is not a char boundary; it is inside '\u{e9}' (bytes 2..4) of `my caf\u{e9}`", "byte index 3 is not a char boundary; it is inside '*' (bytes *) of `*`"),
            ("called `Result::unwrap()` on an `Err` value: Os { code: 2, kind: NotFound, message: \"No such file\" }", "called `*` on an `*` value: Os { code: 2, kind: NotFound, message: \"*\" }"),
            ("token ghp_16C7e42F292c6912E7710c838347Ae178B4a rejected", "token * rejected"),
            ("mail me@example.com", "mail *"),
            ("holiday.png is broken", "* is broken"),
            ("index out of bounds: the len is 3 but the index is 7", "index out of bounds: the len is 3 but the index is 7"),
            ("version 0.5.0 needs 1.5 GB", "version 0.5.0 needs 1.5 GB"),
            ("it couldn't and it can't", "it couldn't and it can't"),
            ("line\r\nbreak", "line break"),
            ("an open \"quote", "an open \"*"),
        ] {
            assert_eq!(plain(why), kept, "{why}");
        }
        assert_eq!(plain(&"word ".repeat(500)).chars().count(), LONGEST + 1);
    }

    #[test]
    fn a_place_names_no_computer() {
        let here = place(Location::caller());
        assert!(here.starts_with("src/faults/cause.rs:"), "{here}");
    }
}
