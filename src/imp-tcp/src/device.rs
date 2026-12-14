//! Nonblocking layer-3 packet I/O. Keep at most one outstanding write, since
//! smoltcp's TxToken cannot report EAGAIN after a packet has been produced.
use smoltcp::phy::{self, Device, DeviceCapabilities, Medium};
use smoltcp::time::Instant;
use std::fs::File;
use std::io::{self, Read, Write};

#[cfg(target_os = "linux")]
pub fn open(name: &str) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    if name.is_empty() || name.len() >= libc::IFNAMSIZ || name.contains(['\0', '%', '/']) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let tun = File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open("/dev/net/tun")?;
    // SAFETY: ifreq is a C struct of scalar fields and a union. The name
    // fits with its NUL terminator and the ioctl borrows it synchronously.
    let mut req: libc::ifreq = unsafe { std::mem::zeroed() };
    for (dst, byte) in req.ifr_name.iter_mut().zip(name.bytes()) {
        *dst = byte as libc::c_char;
    }
    req.ifr_ifru.ifru_flags = (libc::IFF_TUN | libc::IFF_NO_PI) as libc::c_short;
    if unsafe { libc::ioctl(tun.as_raw_fd(), libc::TUNSETIFF, &mut req) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(tun)
}

#[cfg(not(target_os = "linux"))]
pub fn open(_: &str) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "TUN requires Linux",
    ))
}

pub struct Link {
    pub file: File,
    mtu: usize,
    input: Vec<u8>,
    output: Vec<u8>,
    pub remaining: usize,
    error: Option<io::Error>,
}

impl Link {
    pub fn new(file: File, mtu: usize) -> Self {
        Self {
            file,
            mtu,
            input: vec![0; 65535],
            output: Vec::with_capacity(mtu),
            remaining: 0,
            error: None,
        }
    }

    pub fn blocked(&self) -> bool {
        !self.output.is_empty()
    }

    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(err) = self.error.take() {
            return Err(err);
        }
        if self.blocked() {
            write_packet(&mut self.file, &mut self.output)?;
        }
        Ok(())
    }
}

fn write_packet(file: &mut File, buf: &mut Vec<u8>) -> io::Result<()> {
    loop {
        match file.write(buf) {
            Ok(n) if n == buf.len() => {
                buf.clear();
                return Ok(());
            }
            Ok(_) => return Err(io::ErrorKind::WriteZero.into()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

pub struct Rx<'a>(&'a [u8]);
pub struct Tx<'a>(&'a mut File, &'a mut Vec<u8>, &'a mut Option<io::Error>);

impl phy::RxToken for Rx<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(self.0)
    }
}
impl phy::TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        self.1.resize(len, 0);
        let value = f(self.1);
        *self.2 = write_packet(self.0, self.1).err();
        value
    }
}

impl Device for Link {
    type RxToken<'a> = Rx<'a>;
    type TxToken<'a> = Tx<'a>;

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ip;
        caps.max_transmission_unit = self.mtu;
        caps
    }

    fn receive(&mut self, _: Instant) -> Option<(Rx<'_>, Tx<'_>)> {
        if self.remaining == 0 || self.blocked() || self.error.is_some() {
            return None;
        }
        let n = match self.file.read(&mut self.input) {
            Ok(0) => {
                self.error = Some(io::ErrorKind::UnexpectedEof.into());
                return None;
            }
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                return None;
            }
            Err(e) => {
                self.error = Some(e);
                return None;
            }
        };
        self.remaining -= 1;
        Some((
            Rx(&self.input[..n]),
            Tx(&mut self.file, &mut self.output, &mut self.error),
        ))
    }

    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        if self.blocked() || self.error.is_some() {
            return None;
        }
        Some(Tx(&mut self.file, &mut self.output, &mut self.error))
    }
}
