//! Windows network probes that need no admin rights: ICMP ping and tunnel adapter counters.
use std::net::Ipv4Addr;
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, ICMP_ECHO_REPLY, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
    MIB_IF_TABLE2,
};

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
