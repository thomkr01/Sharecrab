//! Downloads a large file that goes on where it stopped: after a break of the connection, and after a new start of
//! the program.

use crate::os::files;
use crate::savefile::{when_free, SHORT_WAIT};
use std::path::Path;
use std::time::Duration;

/// A download that broke off goes on at once when it brought so much, and otherwise only after these pauses.
const PIECE: u64 = 64 << 10;
const PAUSES: [Duration; 2] = if cfg!(test) { [Duration::from_millis(20); 2] } else { [Duration::from_secs(2), Duration::from_secs(5)] };

/// So much is there already.
pub fn arrived(part: &Path) -> u64 {
    std::fs::metadata(part).map_or(0, |m| m.len())
}

/// Where a file comes from.
pub struct From<'a> {
    /// Its limits must be for each wait, not for all of the download (`cloud::agent`).
    pub agent: &'a ureq::Agent,
    pub url: &'a str,
    /// The name that the server is told.
    pub program: &'a str,
    /// The most bytes that are taken.
    pub most: u64,
}

/// Download what `part` doesn't have yet, however long it takes and however often the connection breaks, as long
/// as something arrives. `shown` gets what is there and the whole size (0: the server doesn't say).
///
/// Whether it's the right file is not known here: a part of another one, or one that got damaged, ends as a file
/// that is wrong. So the caller checks it.
pub fn rest(from: &From, part: &Path, shown: &dyn Fn(u64, u64)) -> Result<(), String> {
    let (mut most, mut pauses) = (arrived(part), PAUSES.iter());
    loop {
        let e = match once(from, part, arrived(part), shown) {
            Ok(()) => return Ok(()),
            Err(Broke::ForGood(e)) => return Err(e),
            Err(Broke::Off(e)) => e,
        };
        // (More than ever: with a server that begins again each time, this comes to an end too.)
        if arrived(part) >= most + PIECE {
            (most, pauses) = (arrived(part), PAUSES.iter());
        } else {
            std::thread::sleep(*pauses.next().ok_or(e)?);
        }
    }
}

enum Broke {
    /// The connection: it's worth another try.
    Off(String),
    ForGood(String),
}

/// Ask for everything after the first `have` bytes, and add it to `part`. A server that doesn't know such a
/// question sends the whole file, and `part` begins again.
fn once(from: &From, part: &Path, have: u64, shown: &dyn Fn(u64, u64)) -> Result<(), Broke> {
    use std::io::{Read, Seek, Write};
    let range = format!("bytes={have}-");
    let headers = [("User-Agent", from.program), ("Range", range.as_str())];
    // (There is nothing after what's here, so what's here is wrong: the check of the whole file finds that out.)
    let mut resp = match crate::cloud::get(from.agent, from.url, &headers[..if have > 0 { 2 } else { 1 }]) {
        Ok(resp) => resp,
        Err(ureq::Error::StatusCode(416)) if have > 0 => return Ok(()),
        Err(ureq::Error::StatusCode(s @ ..500)) => return Err(Broke::ForGood(format!("the server answered {s}"))),
        Err(e) => return Err(Broke::Off(crate::cloud::why(e))),
    };
    let says = |name| resp.headers().get(name).and_then(|v| v.to_str().ok());
    let goes_on = resp.status().as_u16() == 206;
    if goes_on && !says("content-range").is_some_and(|r| r.starts_with(&format!("bytes {have}-"))) {
        let _ = std::fs::remove_file(part);
        return Err(Broke::Off("the server sent another part of the file".into()));
    }
    let mut done = if goes_on { have } else { 0 };
    let total = says("content-length").and_then(|v| v.parse::<u64>().ok()).map_or(0, |rest| done.saturating_add(rest));
    let lost = |e: std::io::Error| Broke::ForGood(e.to_string());
    let too_large = || Broke::ForGood(format!("the file is larger than {} MB", from.most >> 20));
    if total > from.most {
        return Err(too_large());
    }
    crate::savefile::has_room(part.parent().unwrap_or(part), total.saturating_sub(have)).map_err(Broke::ForGood)?;
    // (Not opened for adding: Windows cuts no such file off.)
    let open = || std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(part);
    let mut file = when_free(SHORT_WAIT, files::used_or_refused, open).map_err(lost)?;
    file.set_len(done).and_then(|()| file.seek(std::io::SeekFrom::End(0))).map_err(lost)?;
    shown(done, total);
    let mut reader = resp.body_mut().as_reader();
    let mut buf = vec![0u8; PIECE as usize];
    loop {
        let n = reader.read(&mut buf).map_err(|e| Broke::Off(crate::cloud::why(e)))?;
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > from.most {
            return Err(too_large());
        }
        file.write_all(&buf[..n]).map_err(lost)?;
        shown(done, total);
    }
    if done < total { Err(Broke::Off("the connection ended too early".into())) } else { Ok(()) }
}
