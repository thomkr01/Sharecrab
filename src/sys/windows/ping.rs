//! What the network monitor asks of Windows.

use std::net::Ipv4Addr;
use std::time::Duration;
use windows_sys::Win32::NetworkManagement::IpHelper::{GetBestRoute, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY, MIB_IPFORWARDROW};

/// The router this PC sends things through, when there is one.
pub fn router() -> Option<String> {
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

/// One ping: milliseconds, or None without an answer within `wait`.
pub fn ping(to: Ipv4Addr, wait: Duration) -> Option<f32> {
    unsafe {
        let h = IcmpCreateFile();
        if h.is_null() || h as isize == -1 {
            return None;
        }
        let data = crate::netmon::DATA;
        let mut reply = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + data.len() + 8];
        let n = IcmpSendEcho(h, u32::from_le_bytes(to.octets()), data.as_ptr() as _, data.len() as u16, std::ptr::null(), reply.as_mut_ptr() as _, reply.len() as u32, wait.as_millis() as u32);
        IcmpCloseHandle(h);
        if n == 0 {
            return None;
        }
        let r = &*(reply.as_ptr() as *const ICMP_ECHO_REPLY);
        (r.Status == 0).then_some(r.RoundTripTime as f32)
    }
}
