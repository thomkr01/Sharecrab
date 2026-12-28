//! Network monitor: pings a few places every second and keeps how long each answer took, so
//! drops and slow moments show up.

use crate::locks::Mutex;
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// One place watched: its name, address, and the last answers in ms (None = no answer).
#[derive(Clone)]
pub struct Watch {
    pub name: String,
    pub host: String,
    pub answers: Vec<Option<f32>>,
}

impl Watch {
    pub fn last(&self) -> Option<Option<f32>> {
        self.answers.last().copied()
    }

    /// Average answer time and the share of answers lost.
    pub fn summary(&self) -> (Option<f32>, f32) {
        let got: Vec<f32> = self.answers.iter().flatten().copied().collect();
        let avg = (!got.is_empty()).then(|| got.iter().sum::<f32>() / got.len() as f32);
        let lost = if self.answers.is_empty() { 0.0 } else { 1.0 - got.len() as f32 / self.answers.len() as f32 };
        (avg, lost)
    }
}

#[derive(Default)]
pub struct Monitor {
    pub watches: Arc<Mutex<Vec<Watch>>>,
    running: Arc<AtomicBool>,
}

/// What each ping carries.
const DATA: &[u8; 32] = b"sharecrab-ping-32-bytes-of-data!";

fn address(host: &str) -> Option<Ipv4Addr> {
    (host, 0).to_socket_addrs().ok()?.find_map(|a| match a.ip() {
        IpAddr::V4(v) => Some(v),
        _ => None,
    })
}

/// The address that a name has, and whether it is being looked up.
#[derive(Default)]
struct Known {
    at: Mutex<Option<Ipv4Addr>>,
    looking: AtomicBool,
}

/// One ping: milliseconds, or None without an answer within a second. After one without an answer the name is looked
/// up again, beside the pings: without a network that can take many seconds.
fn ping(host: &Arc<str>, known: &Arc<Known>) -> Option<f32> {
    let had = known.at();
    if had.is_none() {
        look_up(host, known).and_then(|found| found.recv_timeout(Duration::from_secs(1)).ok());
    }
    let took = known.at().and_then(|at| crate::os::ping::ping(at, DATA, Duration::from_secs(1)));
    if took.is_none() && had.is_some() {
        look_up(host, known);
    }
    took
}

/// Looks the name up on a thread of its own, one at a time, and says when that is over. An address stays until there
/// is a new one.
fn look_up(host: &Arc<str>, known: &Arc<Known>) -> Option<std::sync::mpsc::Receiver<()>> {
    if known.looking.swap(true, Ordering::SeqCst) {
        return None;
    }
    let (host, known, (over, found)) = (host.clone(), known.clone(), std::sync::mpsc::channel());
    crate::faults::spawn(crate::faults::Code::Tool, move || {
        if let Some(new) = address(&host) {
            *known.at.lock().unwrap_or_else(|e| e.into_inner()) = Some(new);
        }
        known.looking.store(false, Ordering::SeqCst);
        let _ = over.send(());
    });
    Some(found)
}

impl Known {
    fn at(&self) -> Option<Ipv4Addr> {
        *self.at.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Monitor {
    pub fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Start watching these places (\"name = address\" or just an address, one per line).
    pub fn start(&mut self, list: &str, wake: crate::icons::Wake) {
        self.stop();
        let watches: Vec<Watch> = list
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| {
                let (name, host) = l.split_once('=').map(|(a, b)| (a.trim(), b.trim())).unwrap_or((l, l));
                Watch { name: name.to_string(), host: host.to_string(), answers: Vec::new() }
            })
            .collect();
        // (A list of its own: the one before may still wait for an answer.)
        self.watches = Arc::new(Mutex::new(watches));
        let running = Arc::new(AtomicBool::new(true));
        self.running = running.clone();
        let watches = self.watches.clone();
        std::thread::spawn(move || {
            let places: Vec<(Arc<str>, Arc<Known>)> = watches.lock().map(|w| w.iter().map(|x| (x.host.as_str().into(), Default::default())).collect()).unwrap_or_default();
            while running.load(Ordering::SeqCst) {
                let started = std::time::Instant::now();
                // All at once, each on its own thread.
                let answers: Vec<Option<f32>> = std::thread::scope(|s| {
                    let jobs: Vec<_> = places.iter().map(|(host, known)| s.spawn(move || ping(host, known))).collect();
                    jobs.into_iter().map(|j| j.join().ok().flatten()).collect()
                });
                if let Ok(mut w) = watches.lock() {
                    for (x, a) in w.iter_mut().zip(answers) {
                        x.answers.push(a);
                        if x.answers.len() > 600 {
                            x.answers.remove(0);
                        }
                    }
                }
                wake.wake();
                std::thread::sleep(Duration::from_millis(1000).saturating_sub(started.elapsed()));
            }
        });
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    /// This PC answers itself; an address nobody has doesn't.
    #[test]
    fn pings() {
        // Not every Linux lets a program ping, and then the tool isn't shown.
        if !crate::sys::can_have(crate::sys::Depends::NetworkMonitor) {
            return;
        }
        let known = std::sync::Arc::new(super::Known::default());
        let me = super::ping(&"127.0.0.1".into(), &known);
        assert!(me.is_some_and(|ms| ms < 50.0), "{me:?}");
        // (A name with an answer isn't looked up again.)
        assert!(super::ping(&"no-such-host.invalid".into(), &known).is_some());
        assert_eq!(super::ping(&"no-such-host.invalid".into(), &Default::default()), None);
        // Its address changed: the ping after one without an answer goes to the new one.
        *known.at.lock().unwrap() = Some(std::net::Ipv4Addr::new(192, 0, 2, 1));
        assert_eq!(super::ping(&"127.0.0.1".into(), &known), None);
        while known.looking.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::yield_now();
        }
        assert!(super::ping(&"127.0.0.1".into(), &known).is_some());
        eprintln!("router: {:?}", crate::ping::router());
        let w = super::Watch { name: "x".into(), host: "x".into(), answers: vec![Some(10.0), None, Some(20.0), Some(30.0)] };
        assert_eq!(w.summary(), (Some(20.0), 0.25));
    }

    #[test]
    fn each_start_has_a_list_of_its_own() {
        let mut m = super::Monitor::default();
        let before = m.watches.clone();
        m.start("", crate::icons::Wake::default());
        m.stop();
        assert!(!std::sync::Arc::ptr_eq(&before, &m.watches));
    }
}
