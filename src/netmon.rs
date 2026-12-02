//! Network monitor: pings a few places every second and keeps how long each answer took, so
//! drops and slow moments show up (ShareX's Network monitor).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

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

/// The router this PC sends things through, when there is one.
#[cfg(windows)]
pub fn router() -> Option<String> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetBestRoute, MIB_IPFORWARDROW};
    unsafe {
        let mut row: MIB_IPFORWARDROW = std::mem::zeroed();
        // Any address on the internet: the route there goes through the router.
        if GetBestRoute(u32::from_le_bytes([1, 1, 1, 1]), 0, &mut row) != 0 {
            return None;
        }
        let hop = row.dwForwardNextHop.to_le_bytes();
        (hop != [0, 0, 0, 0]).then(|| format!("{}.{}.{}.{}", hop[0], hop[1], hop[2], hop[3]))
    }
}

/// One ping: milliseconds, or None without an answer within a second.
#[cfg(windows)]
pub fn ping(host: &str) -> Option<f32> {
    use std::net::ToSocketAddrs;
    use windows_sys::Win32::NetworkManagement::IpHelper::{IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY};
    let ip = (host, 0).to_socket_addrs().ok()?.find_map(|a| match a.ip() {
        std::net::IpAddr::V4(v) => Some(v),
        _ => None,
    })?;
    unsafe {
        let h = IcmpCreateFile();
        if h.is_null() || h as isize == -1 {
            return None;
        }
        let data = *b"sharecrab-ping-32-bytes-of-data!";
        let mut reply = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + data.len() + 8];
        let n = IcmpSendEcho(h, u32::from_le_bytes(ip.octets()), data.as_ptr() as _, data.len() as u16, std::ptr::null(), reply.as_mut_ptr() as _, reply.len() as u32, 1000);
        IcmpCloseHandle(h);
        if n == 0 {
            return None;
        }
        let r = &*(reply.as_ptr() as *const ICMP_ECHO_REPLY);
        (r.Status == 0).then_some(r.RoundTripTime as f32)
    }
}

#[cfg(not(windows))]
pub fn ping(_: &str) -> Option<f32> {
    None
}

impl Monitor {
    pub fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Start watching these places (\"name = address\" or just an address, one per line).
    pub fn start(&mut self, list: &str, ctx: eframe::egui::Context) {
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
        *self.watches.lock().unwrap_or_else(|e| e.into_inner()) = watches;
        let running = Arc::new(AtomicBool::new(true));
        self.running = running.clone();
        let watches = self.watches.clone();
        std::thread::spawn(move || {
            while running.load(Ordering::SeqCst) {
                let started = std::time::Instant::now();
                let hosts: Vec<String> = watches.lock().map(|w| w.iter().map(|x| x.host.clone()).collect()).unwrap_or_default();
                // All at once, each on its own thread.
                let answers: Vec<Option<f32>> = std::thread::scope(|s| {
                    let jobs: Vec<_> = hosts.iter().map(|h| s.spawn(move || ping(h))).collect();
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
                ctx.request_repaint();
                std::thread::sleep(std::time::Duration::from_millis(1000).saturating_sub(started.elapsed()));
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

#[cfg(all(test, windows))]
mod tests {
    /// This PC answers itself; an address nobody has doesn't.
    #[test]
    fn pings() {
        let me = super::ping("127.0.0.1");
        assert!(me.is_some_and(|ms| ms < 50.0), "{me:?}");
        assert_eq!(super::ping("no-such-host.invalid"), None);
        eprintln!("router: {:?}", super::router());
        let w = super::Watch { name: "x".into(), host: "x".into(), answers: vec![Some(10.0), None, Some(20.0), Some(30.0)] };
        assert_eq!(w.summary(), (Some(20.0), 0.25));
    }
}
