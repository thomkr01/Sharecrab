//! One running Sharecrab for each person. A second start hands its arguments
//! to the running one, so that a key bound to a command works, as on Sway.

use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions, TryLockError},
    io::{Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};

/// How long a start waits for the running program.
const PATIENCE: Duration = Duration::from_secs(5);
const HEARD: &[u8] = b"ok";

/// The running program. Another start reaches it until this is dropped.
pub struct Running {
    socket: PathBuf,
    ended: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// The system takes the lock back when the program ends, however it ends.
    _lock: File,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::SeqCst);
        // Wakes the thread, which waits for a start. Without its socket it
        // cannot be woken, and is left to end with the program.
        if UnixStream::connect(&self.socket).is_ok() {
            let _ = self.thread.take().map(JoinHandle::join);
        }
        let _ = fs::remove_file(&self.socket);
    }
}

/// `name` keeps programs apart, such as a test build and the installed one.
/// The first start gets `Some`, and `heard` gets the arguments of each later
/// start. A later start gets `None` after the first one has its arguments.
pub fn claim(
    name: &str,
    arguments: &[OsString],
    heard: impl Fn(Vec<OsString>) + Send + 'static,
) -> Result<Option<Running>> {
    let socket = folder()?.join(format!("{name}.sock"));
    let lock = lock_file(name)?;
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::Error(error)) => return Err(error.into()),
            Err(TryLockError::WouldBlock) => {
                // The running one can be just starting or just ending.
                match hand_over(&socket, arguments) {
                    Ok(()) => return Ok(None),
                    Err(error) if start.elapsed() > PATIENCE => {
                        return Err(error).context("Sharecrab runs but does not answer");
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        }
    }
    // Left over from a program that did not end by itself.
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    let ended = Arc::new(AtomicBool::new(false));
    let until = ended.clone();
    // What a start asks for can take long, for example a picture that waits
    // for the person. The next start must still get its answer.
    let (queue, queued) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("commands".into())
        .spawn(move || queued.into_iter().for_each(heard))?;
    let thread = std::thread::Builder::new()
        .name("instance".into())
        .spawn(move || {
            for stream in listener.incoming() {
                if until.load(Ordering::SeqCst) {
                    break;
                }
                match stream.map_err(Into::into).and_then(take) {
                    Ok(arguments) => drop(queue.send(arguments)),
                    Err(error) => log::warn!("a second start was not understood: {error:#}"),
                }
            }
        })?;
    Ok(Some(Running {
        socket,
        ended,
        thread: Some(thread),
        _lock: lock,
    }))
}

/// Keeps the program with this name from starting until the file is dropped.
/// `None`: it runs already.
pub fn keep_out(name: &str) -> Result<Option<File>> {
    let lock = lock_file(name)?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

/// Whether a program keeps this name out. (Asking leaves no file behind.)
pub fn is_kept_out(name: &str) -> bool {
    let lock = lock_path(name).and_then(|path| Ok(File::open(path)?));
    lock.is_ok_and(|lock| matches!(lock.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

/// Deletes the file of a name that no program asks for again.
pub fn forget(name: &str) {
    if let Ok(path) = lock_path(name) {
        let _ = fs::remove_file(path);
    }
}

fn lock_path(name: &str) -> Result<PathBuf> {
    Ok(folder()?.join(format!("{name}.lock")))
}

/// Only this person can enter the folder for running programs.
fn folder() -> Result<PathBuf> {
    let folder = match dirs::runtime_dir() {
        Some(folder) => folder,
        None => super::folders::list()?.state,
    };
    fs::create_dir_all(&folder)?;
    Ok(folder)
}

fn lock_file(name: &str) -> Result<File> {
    Ok(OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path(name)?)?)
}

/// Each argument ends with a zero byte, which no argument can hold.
fn hand_over(socket: &PathBuf, arguments: &[OsString]) -> Result<()> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    for argument in arguments {
        stream.write_all(argument.as_bytes())?;
        stream.write_all(&[0])?;
    }
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer)?;
    if answer != HEARD {
        bail!("no answer");
    }
    Ok(())
}

fn take(mut stream: UnixStream) -> Result<Vec<OsString>> {
    stream.set_read_timeout(Some(PATIENCE))?;
    let mut bytes = Vec::new();
    (&mut stream).take(1 << 16).read_to_end(&mut bytes)?;
    stream.write_all(HEARD)?;
    let mut parts: Vec<_> = bytes.split(|byte| *byte == 0).collect();
    // Behind the last zero byte there is nothing.
    parts.pop();
    Ok(parts
        .into_iter()
        .map(|part| OsString::from_vec(part.to_vec()))
        .collect())
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, sync::mpsc, time::Duration};

    use super::claim;

    #[test]
    fn a_second_start_hands_over_its_arguments_and_the_next_one_is_first_again() {
        let name = format!("sharecrab-test-{}", std::process::id());
        let (tell, told) = mpsc::channel();
        let first = claim(&name, &[], move |arguments| tell.send(arguments).unwrap()).unwrap();
        assert!(first.is_some());
        let arguments: Vec<OsString> = vec!["--capture".into(), "".into(), "a b".into()];
        assert!(claim(&name, &arguments, |_| {}).unwrap().is_none());
        assert_eq!(
            told.recv_timeout(Duration::from_secs(5)).unwrap(),
            arguments
        );
        drop(first);
        assert!(claim(&name, &[], |_| {}).unwrap().is_some());
    }
}
