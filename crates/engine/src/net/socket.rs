//! Strictly nonblocking IPv4 datagrams. Console FFI exchanges octets, never
//! platform sockaddr layouts. Only discovery sockets enable address sharing.
#[cfg(any(target_os = "none", not(target_family = "wasm")))]
use super::GROUP;
use super::{Address, Error, Result};
use core::net::Ipv4Addr;

#[cfg(all(test, feature = "std"))]
std::thread_local! {pub(super) static STALL: core::cell::Cell<bool> = const {core::cell::Cell::new(false)};}
#[cfg(all(feature = "std", not(target_family = "wasm")))]
pub(crate) struct Socket(std::net::UdpSocket);
#[cfg(all(feature = "std", not(target_family = "wasm")))]
impl Socket {
    pub fn bind(address: Address, listen: Option<Ipv4Addr>) -> Result<Self> {
        use socket2::{Domain, Protocol, Socket, Type};
        let sock =
            Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).map_err(|_| Error::Io)?;
        if listen.is_some() {
            sock.set_reuse_address(true).map_err(|_| Error::Io)?;
            #[cfg(unix)]
            sock.set_reuse_port(true).map_err(|_| Error::Io)?;
        }
        sock.set_nonblocking(true).map_err(|_| Error::Io)?;
        sock.bind(&address.into()).map_err(|_| Error::Bind)?;
        if let Some(interface) = listen {
            sock.join_multicast_v4(&GROUP, &interface)
                .map_err(|_| Error::Discovery)?;
        }
        Ok(Self(sock.into()))
    }
    pub fn set_interface(&self, iface: Ipv4Addr) -> Result<()> {
        let s = socket2::SockRef::from(&self.0);
        s.set_multicast_loop_v4(true)
            .map_err(|_| Error::Discovery)?;
        s.set_multicast_ttl_v4(1).map_err(|_| Error::Discovery)?;
        s.set_multicast_if_v4(&iface).map_err(|_| Error::Discovery)
    }
    pub fn local(&self) -> Result<Address> {
        match self.0.local_addr() {
            Ok(core::net::SocketAddr::V4(addr)) => Ok(addr),
            _ => Err(Error::Io),
        }
    }
    pub fn send(&self, addr: Address, data: &[u8]) -> Result<()> {
        #[cfg(test)]
        if STALL.with(|s| s.replace(false)) {
            return Err(Error::Busy);
        }
        match self.0.send_to(data, addr) {
            Ok(n) if n == data.len() => Ok(()),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                Err(Error::Busy)
            }
            _ => Err(Error::Io),
        }
    }
    pub fn recv(&self, data: &mut [u8]) -> Result<Option<(Address, usize)>> {
        match self.0.recv_from(data) {
            Ok((n, core::net::SocketAddr::V4(addr))) => Ok(Some((addr, n))),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            _ => Err(Error::Io),
        }
    }
}
#[cfg(target_os = "none")]
pub(crate) struct Socket(i32);
// The following functions use a driver held while at least one socket is active.
#[cfg(target_os = "none")]
unsafe extern "C" {
    fn engine_udp_open(ip: *const u8, port: u16, group: *const u8, iface: *const u8) -> i32;
    fn engine_udp_interface(fd: i32, iface: *const u8) -> i32;
    fn engine_udp_close(fd: i32);
    fn engine_udp_local(fd: i32, ip: *mut u8, port: *mut u16) -> i32;
    fn engine_udp_send(fd: i32, ip: *const u8, port: u16, data: *const u8, n: u32) -> i32;
    fn engine_udp_receive(
        fd: i32,
        ip: *mut u8,
        port: *mut u16,
        data: *mut u8,
        capacity: u32,
    ) -> i32;
}
#[cfg(target_os = "none")]
impl Socket {
    pub fn bind(address: Address, listen: Option<Ipv4Addr>) -> Result<Self> {
        let group = GROUP.octets();
        let iface = listen.unwrap_or(Ipv4Addr::UNSPECIFIED).octets();
        let dest = if listen.is_some() {
            group.as_ptr()
        } else {
            core::ptr::null()
        };
        // SAFETY: all four-byte arrays remain live through this call.
        let fd = unsafe {
            engine_udp_open(
                address.ip().octets().as_ptr(),
                address.port(),
                dest,
                iface.as_ptr(),
            )
        };
        if fd < 0 {
            return Err(if fd == -2 {
                Error::Discovery
            } else {
                Error::Bind
            });
        }
        Ok(Self(fd))
    }
    pub fn set_interface(&self, interface: Ipv4Addr) -> Result<()> {
        if unsafe { engine_udp_interface(self.0, interface.octets().as_ptr()) } == 0 {
            Ok(())
        } else {
            Err(Error::Discovery)
        }
    }
    pub fn local(&self) -> Result<Address> {
        let mut ip = [0; 4];
        let mut port = 0;
        if unsafe { engine_udp_local(self.0, ip.as_mut_ptr(), &mut port) } != 0 {
            return Err(Error::Io);
        }
        Ok(Address::new(ip.into(), port))
    }
    pub fn send(&self, addr: Address, data: &[u8]) -> Result<()> {
        // SAFETY: C copies exactly the specified number of bytes synchronously.
        match unsafe {
            engine_udp_send(
                self.0,
                addr.ip().octets().as_ptr(),
                addr.port(),
                data.as_ptr(),
                data.len() as u32,
            )
        } {
            0 => Ok(()),
            -2 => Err(Error::Busy),
            _ => Err(Error::Io),
        }
    }
    pub fn recv(&self, data: &mut [u8]) -> Result<Option<(Address, usize)>> {
        let mut ip = [0; 4];
        let mut port = 0;
        // SAFETY: all output buffers are private and live, with bounded lengths.
        match unsafe {
            engine_udp_receive(
                self.0,
                ip.as_mut_ptr(),
                &mut port,
                data.as_mut_ptr(),
                data.len() as u32,
            )
        } {
            -2 => Ok(None),
            n if n >= 0 && n as usize <= data.len() => {
                Ok(Some((Address::new(ip.into(), port), n as usize)))
            }
            _ => Err(Error::Io),
        }
    }
}
/// Browsers have no datagram sockets, so opening one reports an I/O error.
#[cfg(all(feature = "std", target_family = "wasm"))]
pub(crate) struct Socket(core::convert::Infallible);
#[cfg(all(feature = "std", target_family = "wasm"))]
impl Socket {
    pub fn bind(_: Address, _: Option<Ipv4Addr>) -> Result<Self> {
        Err(Error::Io)
    }
    pub fn set_interface(&self, _: Ipv4Addr) -> Result<()> {
        match self.0 {}
    }
    pub fn local(&self) -> Result<Address> {
        match self.0 {}
    }
    pub fn send(&self, _: Address, _: &[u8]) -> Result<()> {
        match self.0 {}
    }
    pub fn recv(&self, _: &mut [u8]) -> Result<Option<(Address, usize)>> {
        match self.0 {}
    }
}
#[cfg(target_os = "none")]
impl Drop for Socket {
    fn drop(&mut self) {
        unsafe { engine_udp_close(self.0) }
    }
}
