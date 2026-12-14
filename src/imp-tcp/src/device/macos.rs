//! Darwin utun control socket. The interface lifetime follows the descriptor.
use super::Link;
use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::net::Ipv4Addr;
use std::os::fd::FromRawFd;
use std::process::Command;

const DEFAULT_HOST: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
const INET: [u8; 4] = (libc::AF_INET as u32).to_be_bytes();

fn unit(name: &str) -> io::Result<u32> {
    if name == "utun" {
        return Ok(0); // kernel picks the first free unit
    }
    name.strip_prefix("utun")
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .filter(|n| n.len() == 1 || !n.starts_with('0'))
        .and_then(|n| n.parse::<u32>().ok())
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "use utun or utunN on macOS"))
}

pub(super) fn validate(name: &str, source: Ipv4Addr, host: Option<Ipv4Addr>) -> io::Result<()> {
    unit(name)?;
    let host = host.unwrap_or(DEFAULT_HOST);
    if host == source
        || [host, source]
            .iter()
            .any(|ip| ip.is_loopback() || ip.octets()[0] == 0 || ip.octets()[0] >= 224)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "utun requires distinct unicast host and stack addresses outside loopback",
        ));
    }
    Ok(())
}

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

fn create(requested: u32) -> io::Result<(File, String)> {
    let mut info = libc::ctl_info {
        ctl_id: 0,
        ctl_name: [0; libc::MAX_KCTL_NAME],
    };
    for (dst, &byte) in info.ctl_name.iter_mut().zip(b"com.apple.net.utun_control") {
        *dst = byte as libc::c_char;
    }
    let mut name = [0u8; libc::IFNAMSIZ];
    let mut len = name.len() as libc::socklen_t;
    // SAFETY: File takes sole ownership immediately after socket succeeds.
    // Each syscall borrows a live buffer of the indicated size for the duration
    // of the call. sockaddr_ctl has Darwin's AF_SYSTEM control socket layout.
    let file = unsafe {
        let fd = check(libc::socket(
            libc::AF_SYSTEM,
            libc::SOCK_DGRAM,
            libc::SYSPROTO_CONTROL,
        ))?;
        let file = File::from_raw_fd(fd);
        check(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC))?;
        check(libc::ioctl(fd, libc::CTLIOCGINFO, &mut info))?;
        let addr = libc::sockaddr_ctl {
            sc_len: size_of::<libc::sockaddr_ctl>() as u8,
            sc_family: libc::AF_SYSTEM as u8,
            ss_sysaddr: libc::AF_SYS_CONTROL as u16,
            sc_id: info.ctl_id,
            sc_unit: requested,
            sc_reserved: [0; 5],
        };
        check(libc::connect(
            fd,
            (&raw const addr).cast(),
            addr.sc_len.into(),
        ))?;
        check(libc::getsockopt(
            fd,
            libc::SYSPROTO_CONTROL,
            libc::UTUN_OPT_IFNAME,
            name.as_mut_ptr().cast(),
            &mut len,
        ))?;
        let flags = check(libc::fcntl(fd, libc::F_GETFL))?;
        check(libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK))?;
        file
    };
    let name = CStr::from_bytes_until_nul(&name)
        .ok()
        .and_then(|s| s.to_str().ok())
        .filter(|s| unit(s).is_ok_and(|n| n != 0 && (requested == 0 || n == requested)))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unexpected utun name"))?;
    Ok((file, name.to_owned()))
}

fn check_addresses(host: Ipv4Addr, source: Ipv4Addr) -> io::Result<()> {
    let mut list = std::ptr::null_mut();
    // SAFETY: getifaddrs returns a linked list valid until freeifaddrs.
    // Only AF_INET addresses with a complete sockaddr_in are dereferenced.
    unsafe {
        check(libc::getifaddrs(&mut list))?;
        let mut cursor = list;
        let mut conflict = None;
        'interfaces: while let Some(item) = cursor.as_ref() {
            let peer =
                (item.ifa_flags & libc::IFF_POINTOPOINT as u32 != 0).then_some(item.ifa_dstaddr);
            for addr in [Some(item.ifa_addr), peer].into_iter().flatten() {
                if addr.is_null()
                    || (*addr).sa_family != libc::AF_INET as u8
                    || usize::from((*addr).sa_len) < size_of::<libc::sockaddr_in>()
                {
                    continue;
                }
                let ip = Ipv4Addr::from(
                    (*addr.cast::<libc::sockaddr_in>())
                        .sin_addr
                        .s_addr
                        .to_ne_bytes(),
                );
                if ip == source || ip == host {
                    conflict = Some(ip);
                    break 'interfaces;
                }
            }
            cursor = item.ifa_next;
        }
        libc::freeifaddrs(list);
        if let Some(ip) = conflict {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("{ip} already belongs to a local interface"),
            ));
        }
    }
    Ok(())
}

pub fn open(
    name: &str,
    source: Ipv4Addr,
    host: Option<Ipv4Addr>,
    mtu: u16,
) -> io::Result<(Link, String)> {
    let host = host.unwrap_or(DEFAULT_HOST);
    check_addresses(host, source)?;
    let (file, actual) = create(unit(name)?)?;
    // Only configure the new interface returned by the kernel. A /32 peer
    // route sends replies for the stack address back through this socket.
    let result = Command::new("/sbin/ifconfig")
        .env_clear()
        .args([
            actual.as_str(),
            "inet",
            &host.to_string(),
            &source.to_string(),
            "netmask",
            "255.255.255.255",
            "mtu",
            &mtu.to_string(),
            "up",
        ])
        .output()?;
    if !result.status.success() {
        return Err(io::Error::other(format!(
            "configuring {actual} failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        )));
    }
    Ok((Link::new(file, mtu.into(), &INET), actual))
}

#[cfg(test)]
mod tests {
    use super::*;
    use smoltcp::phy::{Device, RxToken, TxToken};
    use smoltcp::time::Instant;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixDatagram;

    #[test]
    fn utun_framing_keeps_family_outside_mtu() {
        let (file, peer) = UnixDatagram::pair().unwrap();
        file.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        let mut link = Link::new(OwnedFd::from(file).into(), 1500, &INET);
        assert_eq!(link.capabilities().max_transmission_unit, 1500);
        link.remaining = 3;
        peer.send(&[0, 0]).unwrap();
        peer.send(&[0, 0, 0, 30, 0x60]).unwrap();
        peer.send(&[0, 0, 0, 2, 0x45]).unwrap();
        assert!(link.receive(Instant::ZERO).is_none());
        assert!(link.receive(Instant::ZERO).is_none());
        let (rx, tx) = link.receive(Instant::ZERO).unwrap();
        rx.consume(|packet| assert_eq!(packet, &[0x45]));
        tx.consume(1500, |packet| packet.fill(0x45));
        let mut frame = [0; 1505];
        assert_eq!(peer.recv(&mut frame).unwrap(), 1504);
        assert_eq!(&frame[..4], &[0, 0, 0, 2]);
        assert_eq!(&frame[4..1504], &[0x45; 1500]);
    }

    #[test]
    fn names_and_point_to_point_addresses() {
        assert_eq!(unit("utun").unwrap(), 0);
        assert_eq!(unit("utun0").unwrap(), 1);
        assert_eq!(unit("utun12").unwrap(), 13);
        for name in ["en0", "utun-1", "utun01", "utun+1", "utun4294967295"] {
            assert!(unit(name).is_err());
        }
        assert!(validate("utun", DEFAULT_HOST, None).is_err());
        assert!(validate("utun", Ipv4Addr::LOCALHOST, None).is_err());
        assert!(validate("utun", Ipv4Addr::new(192, 0, 2, 2), None).is_ok());
    }
}
