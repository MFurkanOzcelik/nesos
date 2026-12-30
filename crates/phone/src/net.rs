//! The PC's address on the local network and its name (phone.js `lanIp`, `os.hostname()`).

use std::net::Ipv4Addr;

/// phone.js `lanIp`'s rule: a private IPv4 address (10/8, 192.168/16, 172.16/12).
pub fn is_private(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10 || (o[0] == 192 && o[1] == 168) || (o[0] == 172 && (16..=31).contains(&o[1]))
}

/// The first private IPv4 address of an adapter that is up. Adapters with a default gateway go
/// first: Node took the first private address of any adapter, which on PCs with Hyper-V,
/// VirtualBox or VPN adapters can be one the phone cannot reach.
#[cfg(windows)]
pub fn lan_ip() -> Option<Ipv4Addr> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
        GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    // u64 elements keep the buffer aligned for the structures written into it.
    let mut buf: Vec<u64>;
    let mut tries = 0;
    loop {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: the buffer is `size` bytes and suitably aligned; the call fills it.
        let r = unsafe {
            GetAdaptersAddresses(AF_INET as u32, flags, std::ptr::null(), buf.as_mut_ptr().cast(), &mut size)
        };
        if r == 0 {
            break;
        }
        tries += 1;
        if r != ERROR_BUFFER_OVERFLOW || tries > 3 {
            return None;
        }
    }
    let (mut with_gw, mut any) = (None, None);
    // SAFETY: a linked list inside `buf`, valid while `buf` lives.
    unsafe {
        let mut a = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !a.is_null() {
            let ad = &*a;
            if ad.OperStatus == IfOperStatusUp {
                let mut u = ad.FirstUnicastAddress;
                while !u.is_null() {
                    let sa = (*u).Address.lpSockaddr;
                    if !sa.is_null() && (*sa).sa_family == AF_INET {
                        let sin = &*(sa as *const SOCKADDR_IN);
                        let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                        if is_private(ip) {
                            if !ad.FirstGatewayAddress.is_null() && with_gw.is_none() {
                                with_gw = Some(ip);
                            }
                            any.get_or_insert(ip);
                        }
                    }
                    u = (*u).Next;
                }
            }
            a = ad.Next;
        }
    }
    with_gw.or(any)
}

#[cfg(not(windows))]
pub fn lan_ip() -> Option<Ipv4Addr> {
    None
}

/// Calls `f` whenever an IPv4 address of this PC comes, goes or changes, on a thread of Windows'
/// pool. For the life of the program.
#[cfg(windows)]
pub fn on_address_change(f: impl Fn() + Send + Sync + 'static) {
    use std::ffi::c_void;
    use windows_sys::Win32::NetworkManagement::IpHelper::{MIB_UNICASTIPADDRESS_ROW, NotifyUnicastIpAddressChange};
    use windows_sys::Win32::Networking::WinSock::AF_INET;
    type Call = Box<dyn Fn() + Send + Sync>;
    unsafe extern "system" fn changed(ctx: *const c_void, _: *const MIB_UNICASTIPADDRESS_ROW, _: i32) {
        // SAFETY: the box leaked below.
        unsafe { (*(ctx as *const Call))() }
    }
    let ctx = Box::into_raw(Box::new(Box::new(f) as Call));
    let mut h = 0;
    // SAFETY: `ctx` is never freed once registered; without a registration nobody else has it.
    unsafe {
        if NotifyUnicastIpAddressChange(AF_INET, Some(changed), ctx as *const c_void, 0, &mut h) != 0 {
            drop(Box::from_raw(ctx));
        }
    }
}

#[cfg(not(windows))]
pub fn on_address_change(_: impl Fn() + Send + Sync + 'static) {}

/// Makes an `accept` blocked on `l` in another thread return with an error.
#[cfg(windows)]
pub fn cancel_accept(l: &std::net::TcpListener) {
    use std::os::windows::io::AsRawSocket;
    // SAFETY: the socket is open as long as `l`; fails harmlessly when nothing is waiting.
    unsafe { windows_sys::Win32::System::IO::CancelIoEx(l.as_raw_socket() as isize, std::ptr::null()) };
}

#[cfg(not(windows))]
pub fn cancel_accept(l: &std::net::TcpListener) {
    if let Ok(a) = l.local_addr() {
        let _ = std::net::TcpStream::connect(a);
    }
}

/// `os.hostname()`: the computer's name, shown on the phone.
pub fn hostname() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_ranges() {
        assert!(is_private(Ipv4Addr::new(192, 168, 1, 5)));
        assert!(is_private(Ipv4Addr::new(10, 0, 0, 1)));
        assert!(is_private(Ipv4Addr::new(172, 31, 9, 9)));
        assert!(!is_private(Ipv4Addr::new(172, 32, 0, 1)));
        assert!(!is_private(Ipv4Addr::new(8, 8, 8, 8)));
        assert!(!is_private(Ipv4Addr::new(127, 0, 0, 1)));
    }
}
