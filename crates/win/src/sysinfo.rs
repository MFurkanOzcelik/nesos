//! Readings for the system monitor (main.js `sys:stats` / `sys:top`), each a plain Win32 call
//! that returns at once. The UI calls them from its own timers, which run only while the page or
//! the tile is on screen, so nothing here keeps a thread or a buffer alive in between.
//!
//! Electron ran `netstat -e` every second and a PowerShell `Get-Process | Group-Object` every
//! 3 s; WMI performance counters were avoided on purpose too (they load the WMI provider host and
//! cost several MB). Instead: `GetSystemTimes`, `GlobalMemoryStatusEx`, `GetDiskFreeSpaceExW`,
//! `GetIfTable2` and one `NtQuerySystemInformation` snapshot of the process list.

use std::ffi::c_void;

use adacik_core::sysmon::{CpuTimes, Drive, NetBytes, Proc};
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows_sys::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows_sys::Win32::System::Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetSystemTimes};

use crate::system::ntdll_proc;

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

/// Processor time of all processors since boot.
pub fn cpu_times() -> CpuTimes {
    let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut idle, mut kernel, mut user) = (z, z, z);
    // SAFETY: three out-pointers to live locals.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return CpuTimes::default();
    }
    CpuTimes { idle: ft(idle), total: ft(kernel) + ft(user) }
}

/// Logical processors in every group (`os.cpus().length`).
pub fn logical_cpus() -> u32 {
    // SAFETY: plain query.
    unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS as u16) }.max(1)
}

/// Seconds since boot (`os.uptime()`).
pub fn uptime_s() -> u64 {
    // SAFETY: plain query.
    (unsafe { GetTickCount64() }) / 1000
}

/// Physical memory in use and in total (`os.totalmem() - os.freemem()`, where "free" is what
/// Windows calls available).
pub fn memory() -> (u64, u64) {
    // SAFETY: the struct is plain data; dwLength must be set before the call.
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m) == 0 {
            return (0, 0);
        }
        (m.ullTotalPhys.saturating_sub(m.ullAvailPhys), m.ullTotalPhys)
    }
}

/// The built-in drives with their size and free space (for this user, like `statfs` `bavail`), the
/// system's first. Only fixed ones: asking an empty card reader or a lost network share can take
/// seconds.
pub fn drives() -> Vec<Drive> {
    const DRIVE_FIXED: u32 = 3;
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    // SAFETY: plain query.
    let there = unsafe { GetLogicalDrives() };
    let mut out: Vec<Drive> = (0..26u8)
        .filter(|i| there >> i & 1 == 1)
        .filter_map(|i| {
            let name = format!("{}:", (b'A' + i) as char);
            let root: Vec<u16> = format!("{name}\\").encode_utf16().chain(Some(0)).collect();
            let (mut free, mut total, mut all_free) = (0u64, 0u64, 0u64);
            // SAFETY: NUL-terminated path, three out-pointers to live locals.
            let ok = unsafe {
                GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED
                    && GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, &mut all_free) != 0
            };
            (ok && total > 0).then_some(Drive { name, total, free })
        })
        .collect();
    out.sort_by_key(|d| !d.name.eq_ignore_ascii_case(&system));
    out
}

/// Bytes received and sent since boot on the hardware network adapters (`netstat -e`'s totals).
/// Filter and virtual interfaces carry the same traffic again (or none of the wire's), so only
/// hardware interfaces that are not filters are counted.
pub fn net_bytes(at_ms: u64) -> Option<NetBytes> {
    let mut t: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: GetIfTable2 allocates the table and hands it to us; it is freed below with
    // FreeMibTable. Rows are read only within NumEntries.
    unsafe {
        if GetIfTable2(&mut t) != 0 || t.is_null() {
            return None;
        }
        let n = (*t).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*t).Table.as_ptr(), n);
        let (mut rx, mut tx) = (0u64, 0u64);
        for r in rows {
            // InterfaceAndOperStatusFlags: bit 0 HardwareInterface, bit 1 FilterInterface.
            let f = r.InterfaceAndOperStatusFlags._bitfield;
            if f & 1 != 0 && f & 2 == 0 {
                rx = rx.wrapping_add(r.InOctets);
                tx = tx.wrapping_add(r.OutOctets);
            }
        }
        FreeMibTable(t as *const c_void);
        Some(NetBytes { rx, tx, at_ms })
    }
}

// SYSTEM_PROCESS_INFORMATION up to the process id, as ntdll lays it out (the SDK's winternl.h
// hides most of it in Reserved fields; layout from the WDK / phnt).
#[repr(C)]
struct SpiHead {
    next: u32,
    threads: u32,
    ws_private: i64,
    hard_faults: u32,
    threads_hw: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    name_len: u16,
    name_max: u16,
    name_buf: *const u16,
    base_priority: i32,
    pid: usize,
}

type NtQuerySystemInformation =
    unsafe extern "system" fn(class: u32, info: *mut c_void, len: u32, ret_len: *mut u32) -> i32;

const SYSTEM_PROCESS_INFORMATION: u32 = 5;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;

/// Every running process: name, its own memory, processor time. One snapshot of the kernel's
/// process list (no process is opened); the buffer is freed before returning. The idle process
/// (pid 0) is left out: `Get-Process` reports no processor time for it either, and its idle time
/// would top the list.
pub fn processes() -> Vec<Proc> {
    let Some(f) = ntdll_proc(b"NtQuerySystemInformation\0") else { return Vec::new() };
    // SAFETY: the export has this signature (winternl.h).
    let query: NtQuerySystemInformation = unsafe { std::mem::transmute(f) };
    // Typically 300-700 KB with thread entries; grown to what the kernel asks for plus slack (new
    // processes may start between the two calls).
    let mut len: u32 = 512 * 1024;
    let mut buf: Vec<u64> = Vec::new();
    for _ in 0..4 {
        buf = vec![0u64; (len as usize).div_ceil(8)];
        let mut need = 0u32;
        // SAFETY: the buffer is `len` bytes, 8-byte aligned (u64 elements).
        let st = unsafe { query(SYSTEM_PROCESS_INFORMATION, buf.as_mut_ptr() as *mut c_void, len, &mut need) };
        if st == STATUS_INFO_LENGTH_MISMATCH {
            len = need.max(len) + 64 * 1024;
            continue;
        }
        if st < 0 {
            return Vec::new();
        }
        break;
    }
    let base = buf.as_ptr() as *const u8;
    let total = buf.len() * 8;
    let mut out = Vec::with_capacity(256);
    let mut off = 0usize;
    loop {
        if off + std::mem::size_of::<SpiHead>() > total {
            break;
        }
        // SAFETY: entries are 8-byte aligned inside the buffer (the kernel lays them out so),
        // and the header fits (checked above). The name points into the same buffer.
        let e = unsafe { &*(base.add(off) as *const SpiHead) };
        if e.pid != 0 {
            let name = if e.name_buf.is_null() || e.name_len == 0 {
                String::new()
            } else {
                // SAFETY: name_len bytes of UTF-16 inside the buffer.
                let s = unsafe { std::slice::from_raw_parts(e.name_buf, e.name_len as usize / 2) };
                String::from_utf16_lossy(s)
            };
            // Get-Process's ProcessName has no ".exe"; the kernel's "System", "Registry" and
            // "Memory Compression" have none to begin with.
            let name = match name.len().checked_sub(4) {
                Some(i) if name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".exe") => name[..i].to_string(),
                _ => name,
            };
            out.push(Proc {
                name,
                pid: e.pid as u32,
                mem: e.ws_private.max(0) as u64,
                time: (e.user_time.max(0) + e.kernel_time.max(0)) as u64,
            });
        }
        if e.next == 0 {
            break;
        }
        off += e.next as usize;
    }
    out
}
