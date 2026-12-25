//! What the network monitor asks of Linux.

use std::net::{Ipv4Addr, UdpSocket};
use std::os::fd::{FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

const ECHO: u8 = 8;
const ECHO_ANSWER: u8 = 0;

/// A socket that only pings. Linux gives it to a program without rights where the system allows that
/// (`net.ipv4.ping_group_range`), which most distributions do.
fn socket() -> std::io::Result<UdpSocket> {
    // SAFETY: only numbers go in, and the new socket belongs to nobody else.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::IPPROTO_ICMP) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: as above.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) }.into())
}

/// Whether this program may ping here.
pub fn can() -> bool {
    socket().is_ok()
}

/// The router this PC sends things through, when there is one.
pub fn router() -> Option<String> {
    first_router(&std::fs::read_to_string("/proc/net/route").ok()?).map(|r| r.to_string())
}

/// The router with the lowest cost, of the routes that lead everywhere.
fn first_router(routes: &str) -> Option<Ipv4Addr> {
    let everywhere = routes.lines().skip(1).filter_map(|line| {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let [_, "00000000", router, _, _, _, cost, "00000000", ..] = parts[..] else { return None };
        // Written as the number that the four bytes are in memory.
        let router = Ipv4Addr::from(u32::from_str_radix(router, 16).ok()?.to_ne_bytes());
        (!router.is_unspecified()).then_some((cost.parse::<u32>().ok()?, router))
    });
    everywhere.min().map(|(_, router)| router)
}

/// One ping: milliseconds, or None without an answer within `wait`.
pub fn ping(to: Ipv4Addr, carries: &[u8], wait: Duration) -> Option<f32> {
    let socket = socket().ok()?;
    socket.connect((to, 0)).ok()?;
    // Linux fills in the check sum and a number of its own, and gives this socket only the answers to it.
    let mut question = vec![ECHO, 0, 0, 0, 0, 0, 0, 1];
    question.extend_from_slice(carries);
    let start = Instant::now();
    socket.send(&question).ok()?;
    let mut answer = [0u8; 64];
    loop {
        let left = wait.checked_sub(start.elapsed()).filter(|l| !l.is_zero())?;
        socket.set_read_timeout(Some(left)).ok()?;
        if socket.recv(&mut answer).ok()? > 0 && answer[0] == ECHO_ANSWER {
            return Some(start.elapsed().as_secs_f32() * 1000.0);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_the_router() {
        let head = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n";
        let far = "wlan0\t00000000\tFE01A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n";
        let near = "eth0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n";
        let home = "eth0\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";
        assert_eq!(super::first_router(&format!("{head}{far}{home}{near}")), Some([192, 168, 1, 1].into()));
        assert_eq!(super::first_router(&format!("{head}{home}")), None);
    }
}
