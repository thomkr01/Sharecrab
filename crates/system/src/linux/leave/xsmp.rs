//! The X Session Management Protocol, which the session managers of KDE and Xfce
//! speak, on Wayland too. It goes over ICE, a small protocol with its own socket.
//! Numbers are in the byte order of the computer.

use std::{
    fs,
    io::{Read, Write},
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixStream},
    },
    path::PathBuf,
};

use anyhow::{Context, Result, bail, ensure};

use super::Leaver;

const COOKIE: &str = "MIT-MAGIC-COOKIE-1";
/// The number that our messages of the session protocol carry. Those of ICE itself have 0.
const OURS: u8 = 1;

/// Messages of ICE.
mod ice {
    pub const BYTE_ORDER: u8 = 1;
    pub const CONNECTION_SETUP: u8 = 2;
    pub const AUTH_REQUIRED: u8 = 3;
    pub const AUTH_REPLY: u8 = 4;
    pub const CONNECTION_REPLY: u8 = 6;
    pub const PROTOCOL_SETUP: u8 = 7;
    pub const PROTOCOL_REPLY: u8 = 8;
    pub const PING: u8 = 9;
    pub const PING_REPLY: u8 = 10;
    pub const WANT_TO_CLOSE: u8 = 11;
    pub const NO_CLOSE: u8 = 12;
}

/// Messages of the session protocol.
mod sm {
    pub const REGISTER_CLIENT: u8 = 1;
    pub const REGISTER_CLIENT_REPLY: u8 = 2;
    pub const SAVE_YOURSELF: u8 = 3;
    pub const INTERACT_REQUEST: u8 = 5;
    pub const INTERACT: u8 = 6;
    pub const INTERACT_DONE: u8 = 7;
    pub const SAVE_YOURSELF_DONE: u8 = 8;
    pub const DIE: u8 = 9;
    pub const SHUTDOWN_CANCELLED: u8 = 10;
    pub const CLOSE_CONNECTION: u8 = 11;
    pub const SET_PROPERTIES: u8 = 12;
}

/// The question that a program may show, of any kind and not only for an error.
const ANY: u8 = 2;
const NORMAL: u8 = 1;
/// The next session does not start this program again by itself.
const NEVER: u8 = 3;

/// Runs as long as there is a session. `found` is called once it is listened to.
pub fn listen(leaver: Leaver, found: impl Fn()) -> Result<()> {
    let addresses = std::env::var("SESSION_MANAGER").context("this desktop names none")?;
    serve(&mut Talk::new(&addresses)?, leaver, found)
}

fn serve(talk: &mut Talk, leaver: Leaver, found: impl Fn()) -> Result<()> {
    // No name from an earlier session.
    talk.send(OURS, sm::REGISTER_CLIENT, [0; 2], &[0; 8])?;
    talk.wait_for(sm::REGISTER_CLIENT_REPLY)?;
    talk.introduce()?;
    found();
    // The program has asked for its question, and there is no answer yet. (Some managers show their own
    // window and never give one.)
    let mut waits = false;
    loop {
        let message = talk.next()?;
        match message.kind {
            sm::SAVE_YOURSELF => {
                let &[_, shutdown, asks, fast, ..] = message.body.as_slice() else {
                    bail!("a message is too short");
                };
                // (It also comes at the start, and for a session that is kept.)
                let may_ask = shutdown != 0 && asks == ANY && fast == 0;
                waits = may_ask && (leaver.asked)().is_some();
                if waits {
                    talk.send(OURS, sm::INTERACT_REQUEST, [NORMAL, 0], &[])?;
                } else {
                    talk.send(OURS, sm::SAVE_YOURSELF_DONE, [1, 0], &[])?;
                }
            }
            kind @ (sm::INTERACT | sm::SHUTDOWN_CANCELLED) if waits => {
                if kind == sm::INTERACT {
                    // The plan is dropped. The program has asked its question.
                    talk.send(OURS, sm::INTERACT_DONE, [1, 0], &[])?;
                }
                talk.send(OURS, sm::SAVE_YOURSELF_DONE, [1, 0], &[])?;
                waits = false;
            }
            sm::DIE => {
                (leaver.ends)();
                talk.send(OURS, sm::CLOSE_CONNECTION, [0; 2], &[0; 8])?;
                return Ok(());
            }
            _ => {}
        }
    }
}

/// The entries of all files for them. The place has changed from the home folder to the one of the session.
fn cookies() -> Vec<u8> {
    let named = std::env::var_os("ICEAUTHORITY").map(PathBuf::from);
    let session = dirs::runtime_dir().map(|dir| dir.join("ICEauthority"));
    let home = dirs::home_dir().map(|dir| dir.join(".ICEauthority"));
    let files = [named, session, home].into_iter().flatten();
    files
        .filter_map(|file| fs::read(file).ok())
        .flatten()
        .collect()
}

struct Message {
    kind: u8,
    /// Two bytes of the head that some kinds use.
    small: [u8; 2],
    body: Vec<u8>,
}

struct Talk {
    socket: UnixStream,
    /// The number that the other side's messages of the session protocol carry.
    theirs: u8,
}

impl Talk {
    fn new(addresses: &str) -> Result<Self> {
        let (address, socket) = addresses
            .split(',')
            .find_map(|address| Some((address, connect(address)?)))
            .context("the session manager does not answer")?;
        let mut talk = Self { socket, theirs: 0 };
        let order = u8::from(cfg!(target_endian = "big"));
        talk.send(0, ice::BYTE_ORDER, [order, 0], &[])?;
        // It is asked to prove nothing, and a key is only offered if there is one. (Session managers
        // write one more, for XSMP, but take this one for both.)
        let key = cookie(&cookies(), address);
        let ways = u8::from(key.is_some());
        let names = |first: &[&'static str]| {
            let way = key.as_ref().map(|_| COOKIE);
            let mut bytes = Vec::new();
            for text in first.iter().copied().chain(way) {
                string(&mut bytes, text);
            }
            bytes.extend(VERSION);
            bytes
        };
        let mut setup = vec![0; 8];
        setup.extend(names(&[VENDOR, RELEASE]));
        talk.send(0, ice::CONNECTION_SETUP, [1, ways], &setup)?;
        talk.agree(ice::CONNECTION_REPLY, key.as_deref())?;
        let mut setup = vec![1, ways, 0, 0, 0, 0, 0, 0];
        setup.extend(names(&["XSMP", VENDOR, RELEASE]));
        talk.send(0, ice::PROTOCOL_SETUP, [OURS, 0], &setup)?;
        let reply = talk.agree(ice::PROTOCOL_REPLY, key.as_deref())?;
        talk.theirs = reply.small[1];
        Ok(talk)
    }

    /// Shows the cookie when it is asked for, until this answer comes.
    fn agree(&mut self, answer: u8, cookie: Option<&[u8]>) -> Result<Message> {
        loop {
            let (group, message) = self.read()?;
            match message.kind {
                kind if group == 0 && kind == answer => return Ok(message),
                ice::BYTE_ORDER if group == 0 => {
                    let same = message.small[0] == u8::from(cfg!(target_endian = "big"));
                    ensure!(same, "the session manager is on another kind of computer");
                }
                ice::AUTH_REQUIRED if group == 0 => {
                    let cookie = cookie.context("there is no key for the session")?;
                    let mut body = u16::try_from(cookie.len())?.to_ne_bytes().to_vec();
                    body.resize(8, 0);
                    body.extend(cookie);
                    self.send(0, ice::AUTH_REPLY, [0; 2], &body)?;
                }
                kind => bail!("the session manager refused, with message {kind}"),
            }
        }
    }

    /// What the session manager wants to know of each program.
    fn introduce(&mut self) -> Result<()> {
        let program = std::env::current_exe()?;
        let program = program
            .to_str()
            .context("the path of the program is not text")?;
        let number = std::process::id().to_string();
        // SAFETY: it only gives a number.
        let person = unsafe { libc::getuid() }.to_string();
        let properties: [(&str, &str, &[u8]); 6] = [
            ("Program", "ARRAY8", program.as_bytes()),
            ("UserID", "ARRAY8", person.as_bytes()),
            ("ProcessID", "ARRAY8", number.as_bytes()),
            ("CloneCommand", "LISTofARRAY8", program.as_bytes()),
            ("RestartCommand", "LISTofARRAY8", program.as_bytes()),
            ("RestartStyleHint", "CARD8", &[NEVER]),
        ];
        let mut body = Vec::new();
        count(&mut body, properties.len());
        for (name, kind, value) in properties {
            array(&mut body, name.as_bytes());
            array(&mut body, kind.as_bytes());
            count(&mut body, 1);
            array(&mut body, value);
        }
        self.send(OURS, sm::SET_PROPERTIES, [0; 2], &body)
    }

    fn send(&mut self, group: u8, kind: u8, small: [u8; 2], body: &[u8]) -> Result<()> {
        let eights = body.len().div_ceil(8);
        let mut bytes = vec![group, kind, small[0], small[1]];
        bytes.extend(u32::try_from(eights)?.to_ne_bytes());
        bytes.extend(body);
        bytes.resize(8 + eights * 8, 0);
        Ok(self.socket.write_all(&bytes)?)
    }

    fn read(&mut self) -> Result<(u8, Message)> {
        let mut head = [0; 8];
        self.socket.read_exact(&mut head)?;
        let [group, kind, a, b, length @ ..] = head;
        let length = u32::from_ne_bytes(length) as usize;
        ensure!(length < 1 << 16, "a message is too long");
        let mut body = vec![0; length * 8];
        self.socket.read_exact(&mut body)?;
        let small = [a, b];
        Ok((group, Message { kind, small, body }))
    }

    /// The next message of the session protocol.
    fn next(&mut self) -> Result<Message> {
        loop {
            let (group, message) = self.read()?;
            match message.kind {
                _ if group == self.theirs => {
                    ensure!(message.kind != 0, "the session manager found an error");
                    return Ok(message);
                }
                ice::PING => self.send(0, ice::PING_REPLY, [0; 2], &[])?,
                ice::WANT_TO_CLOSE => self.send(0, ice::NO_CLOSE, [0; 2], &[])?,
                kind => log::info!("message {kind} of ICE is not known"),
            }
        }
    }

    fn wait_for(&mut self, kind: u8) -> Result<()> {
        while self.next()?.kind != kind {}
        Ok(())
    }
}

const VENDOR: &str = "Sharecrab";
const RELEASE: &str = "1";
/// 1.0, as two numbers of two bytes.
const VERSION: [u8; 4] = {
    let [a, b] = 1u16.to_ne_bytes();
    [a, b, 0, 0]
};

/// The socket of an address such as `local/name:@/tmp/.ICE-unix/1` or `unix/name:/tmp/.ICE-unix/1`.
fn connect(address: &str) -> Option<UnixStream> {
    let (_, path) = address
        .strip_prefix("local/")
        .or_else(|| address.strip_prefix("unix/"))?
        .split_once(':')?;
    match path.strip_prefix('@') {
        Some(name) => {
            let address = SocketAddr::from_abstract_name(name).ok()?;
            UnixStream::connect_addr(&address).ok()
        }
        None => UnixStream::connect(path).ok(),
    }
}

/// A text in a message of ICE: its length in two bytes, and filled up to four.
fn string(into: &mut Vec<u8>, text: &str) {
    into.extend((text.len() as u16).to_ne_bytes());
    into.extend(text.as_bytes());
    into.resize(into.len().next_multiple_of(4), 0);
}

/// Bytes in the session protocol: their length in four bytes, and filled up to eight.
fn array(into: &mut Vec<u8>, bytes: &[u8]) {
    into.extend((bytes.len() as u32).to_ne_bytes());
    into.extend(bytes);
    into.resize(into.len().next_multiple_of(8), 0);
}

/// How many things a list has.
fn count(into: &mut Vec<u8>, things: usize) {
    into.extend((things as u32).to_ne_bytes());
    into.extend([0; 4]);
}

/// The key for an address, from the file that the session manager wrote it to. Each
/// entry has five parts, with their lengths in two bytes, the high one first.
fn cookie(file: &[u8], address: &str) -> Option<Vec<u8>> {
    let mut rest = file;
    let mut part = || {
        let (length, after) = rest.split_first_chunk::<2>()?;
        let (part, after) = after.split_at_checked(u16::from_be_bytes(*length).into())?;
        rest = after;
        Some(part)
    };
    loop {
        let [found, _, place, way, key] = [part()?, part()?, part()?, part()?, part()?];
        let ours = found == b"ICE" && place == address.as_bytes();
        if ours && way == COOKIE.as_bytes() {
            return Some(key.to_vec());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_of_the_right_address_is_found() {
        let mut file = Vec::new();
        let entries = [
            ["XSMP", "", "unix/pc:/tmp/1", COOKIE, "one"],
            ["ICE", "", "unix/pc:/tmp/1", COOKIE, "two"],
            ["ICE", "", "local/pc:@/tmp/1", COOKIE, "three"],
        ];
        for part in entries.iter().flatten() {
            file.extend((part.len() as u16).to_be_bytes());
            file.extend(part.as_bytes());
        }
        assert_eq!(cookie(&file, "local/pc:@/tmp/1").unwrap(), b"three");
        assert_eq!(cookie(&file, "unix/pc:/tmp/1").unwrap(), b"two");
        assert_eq!(cookie(&file, "unix/pc:/tmp/2"), None);
        // A file that was cut off.
        assert_eq!(cookie(&file[..file.len() - 1], "local/pc:@/tmp/1"), None);
    }

    #[test]
    fn a_session_manager_hears_no_and_then_the_end() {
        use std::os::unix::net::UnixListener;
        let place = std::env::temp_dir().join(format!("sharecrab-xsmp-{}", std::process::id()));
        let _ = fs::remove_file(&place);
        let door = UnixListener::bind(&place).unwrap();
        let manager = std::thread::spawn(move || {
            let mut talk = Talk {
                socket: door.accept().unwrap().0,
                theirs: OURS,
            };
            let says = |talk: &mut Talk, kind| assert_eq!(talk.read().unwrap().1.kind, kind);
            says(&mut talk, ice::BYTE_ORDER);
            says(&mut talk, ice::CONNECTION_SETUP);
            talk.send(
                0,
                ice::BYTE_ORDER,
                [u8::from(cfg!(target_endian = "big")), 0],
                &[],
            )
            .unwrap();
            talk.send(0, ice::CONNECTION_REPLY, [0; 2], &[]).unwrap();
            says(&mut talk, ice::PROTOCOL_SETUP);
            talk.send(0, ice::PROTOCOL_REPLY, [0, 7], &[]).unwrap();
            says(&mut talk, sm::REGISTER_CLIENT);
            talk.send(7, sm::REGISTER_CLIENT_REPLY, [0; 2], &[])
                .unwrap();
            says(&mut talk, sm::SET_PROPERTIES);
            talk.send(0, ice::PING, [0; 2], &[]).unwrap();
            says(&mut talk, ice::PING_REPLY);
            talk.send(7, sm::SAVE_YOURSELF, [0; 2], &[2, 1, ANY, 0, 0, 0, 0, 0])
                .unwrap();
            says(&mut talk, sm::INTERACT_REQUEST);
            talk.send(7, sm::INTERACT, [0; 2], &[]).unwrap();
            let done = talk.read().unwrap().1;
            assert_eq!((done.kind, done.small[0]), (sm::INTERACT_DONE, 1));
            says(&mut talk, sm::SAVE_YOURSELF_DONE);
            // Asked again, and ended without an answer.
            talk.send(7, sm::SAVE_YOURSELF, [0; 2], &[2, 1, ANY, 0, 0, 0, 0, 0])
                .unwrap();
            says(&mut talk, sm::INTERACT_REQUEST);
            talk.send(7, sm::DIE, [0; 2], &[]).unwrap();
            says(&mut talk, sm::CLOSE_CONNECTION);
        });
        let mut talk = Talk::new(&format!("tcp/pc:1,unix/pc:{}", place.display())).unwrap();
        fs::remove_file(&place).unwrap();
        let leaver = Leaver {
            asked: || Some("not saved".into()),
            ends: || {},
        };
        serve(&mut talk, leaver, || {}).unwrap();
        manager.join().unwrap();
    }
}
