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

/// One ping: milliseconds, or None without an answer within a second. A name is looked up only until it's found
/// (`known`): without a network that can take many seconds.
fn ping(host: &str, known: &mut Option<Ipv4Addr>) -> Option<f32> {
    *known = known.or_else(|| address(host));
    crate::os::ping::ping((*known)?, DATA, Duration::from_secs(1))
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
            let hosts: Vec<String> = watches.lock().map(|w| w.iter().map(|x| x.host.clone()).collect()).unwrap_or_default();
            let mut known = vec![None; hosts.len()];
            while running.load(Ordering::SeqCst) {
                let started = std::time::Instant::now();
                // All at once, each on its own thread.
                let answers: Vec<Option<f32>> = std::thread::scope(|s| {
                    let jobs: Vec<_> = hosts.iter().zip(&mut known).map(|(h, known)| s.spawn(move || ping(h, known))).collect();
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
        let mut known = None;
        let me = super::ping("127.0.0.1", &mut known);
        assert!(me.is_some_and(|ms| ms < 50.0), "{me:?}");
        // (No name is looked up again.)
        assert!(known.is_some() && super::ping("no-such-host.invalid", &mut known).is_some());
        assert_eq!(super::ping("no-such-host.invalid", &mut None), None);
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
