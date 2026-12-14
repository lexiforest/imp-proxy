//! Opt-in local measurement on a dedicated, temporary point-to-point link.
use crate::device;
use smoltcp::wire::{IpProtocol, Ipv4Packet, TcpPacket};
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::time::Duration;

#[test]
#[ignore = "requires root to create an isolated macOS utun"]
fn local_syn() {
    let mut links = Vec::new();
    for (mtu, last) in [(1500, 6), (1280, 10)] {
        let host = Ipv4Addr::new(192, 0, 2, last - 1);
        let peer = Ipv4Addr::new(192, 0, 2, last);
        let (mut link, name) = device::open("utun", peer, Some(host), mtu).unwrap();
        for (port, wait) in [(443, 1550), (80, 500), (443, 500)] {
            // The peer is the read end of our utun. No application data is sent.
            let remote = SocketAddrV4::new(peer, port);
            let result = TcpStream::connect_timeout(&remote.into(), Duration::from_millis(wait));
            assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
            let mut count = 0;
            let mut buf = [0; 2048];
            loop {
                let n = match link.file.read(&mut buf) {
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) => panic!("{e}"),
                };
                let Some(packet) = buf[..n].strip_prefix(&[0, 0, 0, 2]) else {
                    continue;
                };
                let ip = Ipv4Packet::new_checked(packet).unwrap();
                if ip.next_header() != IpProtocol::Tcp
                    || ip.src_addr() != host
                    || ip.dst_addr() != peer
                {
                    continue;
                }
                let tcp = TcpPacket::new_checked(ip.payload()).unwrap();
                if tcp.dst_port() != port || !tcp.syn() || tcp.ack() {
                    continue;
                }
                crate::tests::check_macos_syn(packet, mtu, count > 0);
                count += 1;
                println!(
                    "{name} mtu={mtu} port={port} ttl={} dscp={} df={} id={} flags={:02x} window={} options={:02x?}",
                    ip.hop_limit(),
                    ip.dscp(),
                    ip.dont_frag(),
                    ip.ident(),
                    ip.payload()[13],
                    tcp.window_len(),
                    tcp.options()
                );
            }
            assert_eq!(count, if wait > 1000 { 2 } else { 1 }, "SYNs on {name}");
        }
        links.push(link);
    }
}
