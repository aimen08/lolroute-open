//! Windows network probes that need no admin rights: ICMP ping and tunnel adapter counters.
use std::net::Ipv4Addr;
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, ICMP_ECHO_REPLY, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
    MIB_IF_TABLE2,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{GetBestInterface, IcmpSendEcho2Ex};

/// One ICMP echo. Returns round-trip time in ms, or None when lost / timed out.
pub fn ping(ip: Ipv4Addr, timeout_ms: u32) -> Option<u32> {
    unsafe {
        let handle = IcmpCreateFile();
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let payload = [0x61u8; 32];
        let mut reply = [0u8; 256];
        let count = IcmpSendEcho(
            handle,
            u32::from_ne_bytes(ip.octets()),
            payload.as_ptr() as _,
            payload.len() as u16,
            std::ptr::null(),
            reply.as_mut_ptr() as _,
            reply.len() as u32,
            timeout_ms,
        );
        IcmpCloseHandle(handle);
        if count == 0 {
            return None;
        }
        let echo = std::ptr::read_unaligned(reply.as_ptr() as *const ICMP_ECHO_REPLY);
        (echo.Status == 0).then_some(echo.RoundTripTime)
    }
}

/// The same from one of this PC's addresses, which decides the network adapter.
pub fn ping_from(from: Ipv4Addr, to: Ipv4Addr, timeout_ms: u32) -> Option<u32> {
    let raw = |a: Ipv4Addr| u32::from_ne_bytes(a.octets());
    unsafe {
        let handle = IcmpCreateFile();
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let (payload, mut reply) = ([0x61u8; 32], [0u64; 32]);
        let null = std::ptr::null_mut;
        let count = IcmpSendEcho2Ex(handle, null(), None, null(), raw(from), raw(to), payload.as_ptr() as _, 32, std::ptr::null(), reply.as_mut_ptr() as _, 256, timeout_ms);
        IcmpCloseHandle(handle);
        let echo = std::ptr::read_unaligned(reply.as_ptr() as *const ICMP_ECHO_REPLY);
        (count > 0 && echo.Status == 0).then_some(echo.RoundTripTime)
    }
}

/// The network adapter that leads to this address, unless that is our own tunnel.
pub fn way_out(to: Ipv4Addr) -> Option<u32> {
    unsafe {
        let mut way = 0;
        if GetBestInterface(u32::from_ne_bytes(to.octets()), &mut way) != 0 {
            return None;
        }
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table) != 0 || table.is_null() {
            return None;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        let tunnel = rows.iter().filter(|r| r.InterfaceIndex == way).any(|r| {
            let len = r.Alias.iter().position(|&c| c == 0).unwrap_or(r.Alias.len());
            String::from_utf16_lossy(&r.Alias[..len]).eq_ignore_ascii_case(crate::backend::TUNNEL)
        });
        FreeMibTable(table as _);
        (!tunnel).then_some(way)
    }
}

/// Total bytes (in + out) carried by the network adapter with this name, if it exists and is up.
/// The WireGuard tunnel shows up as an adapter named after the tunnel, so "Some" means connected.
pub fn adapter_bytes(alias: &str) -> Option<u64> {
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table) != 0 || table.is_null() {
            return None;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        let mut found = None;
        for row in rows {
            let len = row.Alias.iter().position(|&c| c == 0).unwrap_or(row.Alias.len());
            let name = String::from_utf16_lossy(&row.Alias[..len]);
            // OperStatus 1 = IfOperStatusUp
            if name.eq_ignore_ascii_case(alias) && row.OperStatus == 1 {
                found = Some(row.InOctets + row.OutOctets);
                break;
            }
        }
        FreeMibTable(table as _);
        found
    }
}
