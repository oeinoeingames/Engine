//! Opt-in multiplayer transport. The application owns the tick rate, authority,
//! game serialization and decisions about which remotely received events to accept.
//! Designed for trusted LAN/dev servers. No authentication, encryption or NAT traversal.
mod discovery;
mod socket;
use alloc::{collections::VecDeque, vec::Vec};
use core::{fmt, net::Ipv4Addr};
pub use discovery::{Browser, Discovery, Room, RoomKey, ServerListing, DISCOVERY_PORT};
use socket::Socket;
pub type Address = core::net::SocketAddrV4;
pub const DEFAULT_PORT: u16 = 42460;
pub const MAX_PAYLOAD: usize = 1152;
pub const MAX_PEERS: u16 = 64;
const MAX_PENDING: usize = 32;
const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 65, 88);
const MAX_DATAGRAM: usize = 32 + MAX_PAYLOAD;
const RESEND: u64 = 120;
const KEEPALIVE: u64 = 1000;
const TIMEOUT: u64 = 6000;
const MSG_HELLO: u8 = 1;
const WELCOME: u8 = 2;
const LATEST: u8 = 3;
const RELIABLE: u8 = 4;
const ACK: u8 = 5;
const HEARTBEAT: u8 = 6;
const BYE: u8 = 7;
const FULL: u8 = 8;
const ADVERTISEMENT: u8 = 9;
const ROOM_GONE: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Bind,
    Io,
    Busy,
    Discovery,
    Config,
    NotConnected,
    Payload,
    Clock,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Bind => "cannot bind UDP socket",
            Self::Io => "UDP I/O failed",
            Self::Busy => "send queue is full",
            Self::Discovery => "multicast unavailable on the requested interface",
            Self::Config => "invalid network settings",
            Self::NotConnected => "peer is not connected",
            Self::Payload => "message exceeds 1152 bytes",
            Self::Clock => "network clock must not go backwards",
        })
    }
}
impl core::error::Error for Error {}
type Result<T> = core::result::Result<T, Error>;

/// Game-specific namespace shared by discovery and the transport handshake.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct Protocol {
    game: u64,
    version: u16,
}
impl Protocol {
    pub fn new(game: &str, version: u16) -> Result<Self> {
        if game.is_empty() || game.len() > 128 || game.chars().any(char::is_control) {
            return Err(Error::Config);
        }
        Ok(Self {
            game: crate::assets::id(game),
            version,
        })
    }
    fn packet(self, kind: u8, connection: u64, serial: u32, data: &[u8]) -> Packet {
        let mut bytes = [0; MAX_DATAGRAM];
        bytes[..5].copy_from_slice(b"RLYN\x01");
        bytes[5] = kind;
        bytes[6..8].copy_from_slice(&self.version.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.game.to_le_bytes());
        bytes[16..24].copy_from_slice(&connection.to_le_bytes());
        bytes[24..28].copy_from_slice(&serial.to_le_bytes());
        bytes[28..32].copy_from_slice(&(data.len() as u32).to_le_bytes());
        bytes[32..32 + data.len()].copy_from_slice(data);
        Packet {
            bytes,
            len: 32 + data.len(),
        }
    }
    fn parse(self, bytes: &[u8]) -> Option<Incoming<'_>> {
        if !(32..=MAX_DATAGRAM).contains(&bytes.len())
            || &bytes[..5] != b"RLYN\x01"
            || bytes[6..8] != self.version.to_le_bytes()
            || bytes[8..16] != self.game.to_le_bytes()
            || bytes[28..32] != ((bytes.len() - 32) as u32).to_le_bytes()
        {
            return None;
        }
        let id = u64::from_le_bytes(bytes[16..24].try_into().ok()?);
        if id == 0 {
            return None;
        }
        Some(Incoming {
            kind: bytes[5],
            connection: id,
            serial: u32::from_le_bytes(bytes[24..28].try_into().ok()?),
            body: &bytes[32..],
        })
    }
}
struct Packet {
    bytes: [u8; MAX_DATAGRAM],
    len: usize,
}
impl Packet {
    fn data(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}
struct Incoming<'a> {
    kind: u8,
    connection: u64,
    serial: u32,
    body: &'a [u8],
}

pub type PeerId = u32;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// Newer samples replace stale packets. Delivery is best-effort.
    Latest,
    /// Small ordered events. Wait for each ACK before releasing the next.
    Ordered,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disconnect {
    Remote,
    Timeout,
    ServerFull,
    RoomUnavailable,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Connected {
        peer: PeerId,
        address: Address,
    },
    Message {
        peer: PeerId,
        channel: Channel,
        data: Vec<u8>,
    },
    Disconnected {
        peer: PeerId,
        reason: Disconnect,
    },
}
#[derive(Default, Copy, Clone, Debug)]
pub struct NetStats {
    pub received: u64,
    pub sent: u64,
    pub ignored: u64,
    pub retries: u64,
    /// Nonblocking writes deferred while the local UDP send queue was full.
    pub backpressure: u64,
    pub bytes_sent: u64,
    pub bytes_received: u64,
}
struct InFlight {
    sequence: u32,
    payload: Vec<u8>,
    sent: Option<u64>,
}
struct Peer {
    id: PeerId,
    addr: Address,
    connection: u64,
    ready: bool,
    last_received: u64,
    last_sent: Option<u64>,
    latest: u32,
    ordered: u32,
    last_latest: u32,
    last_ordered: u32,
    queue: VecDeque<InFlight>,
}
impl Peer {
    fn new(id: PeerId, addr: Address, connection: u64, now: u64, ready: bool) -> Self {
        Self {
            id,
            addr,
            connection,
            ready,
            last_received: now,
            last_sent: None,
            latest: 0,
            ordered: 0,
            last_latest: 0,
            last_ordered: 0,
            queue: VecDeque::new(),
        }
    }
}
fn next(n: u32) -> u32 {
    n.wrapping_add(1).max(1)
}
fn newer(n: u32, previous: u32) -> bool {
    n != 0 && (previous == 0 || (n.wrapping_sub(previous) as i32) > 0)
}
fn send(sock: &Socket, stats: &mut NetStats, addr: Address, packet: Packet) -> Result<()> {
    sock.send(addr, packet.data())?;
    stats.sent += 1;
    stats.bytes_sent += packet.len as u64;
    Ok(())
}

// Control packets are renewed by the handshake, resend timer or heartbeat.
// Never mark a packet as sent until the OS has accepted its datagram.
fn pump(sock: &Socket, stats: &mut NetStats, addr: Address, packet: Packet) -> Result<bool> {
    match send(sock, stats, addr, packet) {
        Ok(()) => Ok(true),
        Err(Error::Busy) => {
            stats.backpressure += 1;
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// Poll on the game or dedicated server thread. Supply milliseconds since the
/// same arbitrary origin on every call. A poll processes at most 128 packets.
/// Drain events after each poll for bounded application memory.
pub struct Session {
    socket: Socket,
    protocol: Protocol,
    peers: Vec<Peer>,
    capacity: u16,
    server: bool,
    next_id: u32,
    now: u64,
    stats: NetStats,
    advertising: Option<discovery::Advertisement>,
    expected_room: Option<u64>,
}
impl Session {
    pub fn host(bind: Address, protocol: Protocol, capacity: u16) -> Result<Self> {
        if !(1..=MAX_PEERS).contains(&capacity)
            || bind.ip().is_multicast()
            || bind.ip().is_broadcast()
        {
            return Err(Error::Config);
        }
        Ok(Self {
            socket: Socket::bind(bind, None)?,
            protocol,
            server: true,
            capacity,
            peers: Vec::new(),
            next_id: 1,
            now: 0,
            stats: NetStats::default(),
            advertising: None,
            expected_room: None,
        })
    }
    /// Host and dedicated-server modes share the same API. Connecting is
    /// asynchronous. Provide a new nonzero attempt ID for every reconnect.
    pub fn connect(server: Address, protocol: Protocol, attempt: u64, now_ms: u64) -> Result<Self> {
        if !valid_endpoint(server) || attempt == 0 {
            return Err(Error::Config);
        }
        let local = if server.ip().is_loopback() {
            Ipv4Addr::LOCALHOST
        } else {
            Ipv4Addr::UNSPECIFIED
        };
        let mut this = Self::host(Address::new(local, 0), protocol, 1)?;
        this.server = false;
        this.now = now_ms;
        this.peers
            .push(Peer::new(0, server, attempt, now_ms, false));
        Ok(this)
    }
    /// Join the room selected from a Browser, including its advertised ID in
    /// the handshake. A different room reusing the same endpoint is rejected.
    pub fn join(room: RoomKey, protocol: Protocol, attempt: u64, now_ms: u64) -> Result<Self> {
        if room.id == 0 {
            return Err(Error::Config);
        }
        let mut session = Self::connect(room.address, protocol, attempt, now_ms)?;
        session.expected_room = Some(room.id);
        Ok(session)
    }
    pub fn is_host(&self) -> bool {
        self.server
    }
    pub fn local_addr(&self) -> Result<Address> {
        self.socket.local()
    }
    pub fn stats(&self) -> NetStats {
        self.stats
    }
    pub fn connected(&self) -> impl Iterator<Item = PeerId> + '_ {
        self.peers.iter().filter(|p| p.ready).map(|p| p.id)
    }
    pub fn queued(&self, peer: PeerId) -> usize {
        self.peers
            .iter()
            .find(|p| p.id == peer)
            .map_or(0, |p| p.queue.len())
    }
    /// Starts opt-in, local-segment announcements. Call poll regularly.
    pub fn advertise(&mut self, discovery: Discovery, room: Room) -> Result<()> {
        if !self.server {
            return Err(Error::Config);
        }
        self.advertising = Some(discovery::Advertisement::new(
            &self.socket,
            discovery,
            room,
        )?);
        Ok(())
    }
    pub fn stop_advertising(&mut self) {
        self.advertising = None;
    }
    pub fn room_mut(&mut self) -> Option<&mut Room> {
        self.advertising.as_mut().map(|a| &mut a.room)
    }
    pub fn send(&mut self, peer: PeerId, channel: Channel, data: &[u8]) -> Result<()> {
        if data.len() > MAX_PAYLOAD {
            return Err(Error::Payload);
        }
        let p = self
            .peers
            .iter_mut()
            .find(|p| p.id == peer && p.ready)
            .ok_or(Error::NotConnected)?;
        match channel {
            Channel::Latest => {
                p.latest = next(p.latest);
                send(
                    &self.socket,
                    &mut self.stats,
                    p.addr,
                    self.protocol.packet(LATEST, p.connection, p.latest, data),
                )?;
                p.last_sent = Some(self.now);
            }
            Channel::Ordered => {
                if p.queue.len() >= MAX_PENDING {
                    return Err(Error::Busy);
                }
                p.ordered = next(p.ordered);
                p.queue.push_back(InFlight {
                    sequence: p.ordered,
                    payload: data.to_vec(),
                    sent: None,
                });
            }
        }
        Ok(())
    }
    /// Returns the number of peers accepting this message. Ordered broadcasts
    /// check queue capacity first to avoid partial delivery from local backpressure.
    pub fn broadcast(&mut self, channel: Channel, bytes: &[u8]) -> Result<usize> {
        if bytes.len() > MAX_PAYLOAD {
            return Err(Error::Payload);
        }
        if channel == Channel::Ordered
            && self
                .peers
                .iter()
                .any(|p| p.ready && p.queue.len() >= MAX_PENDING)
        {
            return Err(Error::Busy);
        }
        let mut sent = 0;
        for i in 0..self.peers.len() {
            let p = &self.peers[i];
            if p.ready {
                self.send(p.id, channel, bytes)?;
                sent += 1;
            }
        }
        Ok(sent)
    }
    pub fn disconnect(&mut self, peer: PeerId) -> Result<()> {
        let i = self
            .peers
            .iter()
            .position(|p| p.id == peer)
            .ok_or(Error::NotConnected)?;
        let p = self.peers.remove(i);
        send(
            &self.socket,
            &mut self.stats,
            p.addr,
            self.protocol.packet(BYE, p.connection, 0, &[]),
        )
    }
    pub fn poll(&mut self, now_ms: u64, events: &mut Vec<Event>) -> Result<()> {
        if now_ms < self.now {
            return Err(Error::Clock);
        }
        self.now = now_ms;
        let mut buffer = [0u8; MAX_DATAGRAM + 1];
        for _ in 0..128 {
            let Some((addr, n)) = self.socket.recv(&mut buffer)? else {
                break;
            };
            self.stats.received += 1;
            self.stats.bytes_received += n as u64;
            if let Some(packet) = self.protocol.parse(&buffer[..n]) {
                if valid_endpoint(addr) && self.handle(addr, packet, events)? {
                    continue;
                }
            }
            self.stats.ignored += 1;
        }
        self.peers.retain(|p| {
            if now_ms.saturating_sub(p.last_received) >= TIMEOUT {
                events.push(Event::Disconnected {
                    peer: p.id,
                    reason: Disconnect::Timeout,
                });
                false
            } else {
                true
            }
        });
        for p in &mut self.peers {
            if !p.ready {
                if p.last_sent.is_none_or(|t| now_ms - t >= RESEND) {
                    let room = self.expected_room.map(u64::to_le_bytes);
                    if !pump(
                        &self.socket,
                        &mut self.stats,
                        p.addr,
                        self.protocol.packet(
                            MSG_HELLO,
                            p.connection,
                            0,
                            room.as_ref().map_or(&[], |b| b.as_slice()),
                        ),
                    )? {
                        continue;
                    }
                    p.last_sent = Some(now_ms);
                }
                continue;
            }
            if let Some(first) = p.queue.front_mut() {
                if first.sent.is_none_or(|t| now_ms - t >= RESEND) {
                    if !pump(
                        &self.socket,
                        &mut self.stats,
                        p.addr,
                        self.protocol.packet(
                            RELIABLE,
                            p.connection,
                            first.sequence,
                            &first.payload,
                        ),
                    )? {
                        continue;
                    }
                    if first.sent.is_some() {
                        self.stats.retries += 1;
                    }
                    first.sent = Some(now_ms);
                    p.last_sent = Some(now_ms);
                }
            }
            if p.last_sent.is_none_or(|t| now_ms - t >= KEEPALIVE) {
                if !pump(
                    &self.socket,
                    &mut self.stats,
                    p.addr,
                    self.protocol.packet(HEARTBEAT, p.connection, 0, &[]),
                )? {
                    continue;
                }
                p.last_sent = Some(now_ms);
            }
        }
        let count = self.peers.len() as u16;
        if let Some(info) = &mut self.advertising {
            match info.announce(&self.socket, self.protocol, self.now, count, self.capacity) {
                Ok(()) => (),
                Err(Error::Busy) => self.stats.backpressure += 1,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    fn handle(
        &mut self,
        addr: Address,
        incoming: Incoming<'_>,
        events: &mut Vec<Event>,
    ) -> Result<bool> {
        let Incoming {
            kind,
            connection,
            serial,
            body,
        } = incoming;
        if !matches!(kind, MSG_HELLO | LATEST | RELIABLE) && !body.is_empty() {
            return Ok(false);
        }
        if kind == MSG_HELLO && self.server && serial == 0 {
            if !body.is_empty() {
                let Ok(bytes) = body.try_into() else {
                    return Ok(false);
                };
                let id = u64::from_le_bytes(bytes);
                if id == 0 {
                    return Ok(false);
                }
                if !self
                    .advertising
                    .as_ref()
                    .is_some_and(|info| info.room.id() == id)
                {
                    pump(
                        &self.socket,
                        &mut self.stats,
                        addr,
                        self.protocol.packet(ROOM_GONE, connection, 0, &[]),
                    )?;
                    return Ok(true);
                }
            }
            let idx = if let Some(idx) = self.peers.iter().position(|p| p.addr == addr) {
                if self.peers[idx].connection != connection {
                    return Ok(false);
                }
                idx
            } else {
                if self.peers.len() >= self.capacity as usize {
                    pump(
                        &self.socket,
                        &mut self.stats,
                        addr,
                        self.protocol.packet(FULL, connection, 0, &[]),
                    )?;
                    return Ok(true);
                }
                let id = self.next_id;
                self.next_id = next(id);
                self.peers
                    .push(Peer::new(id, addr, connection, self.now, true));
                events.push(Event::Connected {
                    peer: id,
                    address: addr,
                });
                self.peers.len() - 1
            };
            let p = &mut self.peers[idx];
            p.last_received = self.now;
            if pump(
                &self.socket,
                &mut self.stats,
                addr,
                self.protocol.packet(WELCOME, connection, p.id, &[]),
            )? {
                p.last_sent = Some(self.now);
            }
            return Ok(true);
        }
        let Some(i) = self
            .peers
            .iter()
            .position(|p| p.addr == addr && p.connection == connection)
        else {
            return Ok(false);
        };
        let p = &mut self.peers[i];
        match kind {
            WELCOME if !self.server && serial > 0 => {
                if !p.ready {
                    p.ready = true;
                    p.id = serial;
                    events.push(Event::Connected {
                        peer: p.id,
                        address: addr,
                    });
                }
            }
            FULL | ROOM_GONE if !self.server && !p.ready && serial == 0 => {
                events.push(Event::Disconnected {
                    peer: p.id,
                    reason: if kind == FULL {
                        Disconnect::ServerFull
                    } else {
                        Disconnect::RoomUnavailable
                    },
                });
                self.peers.remove(i);
                return Ok(true);
            }
            BYE => {
                events.push(Event::Disconnected {
                    peer: p.id,
                    reason: Disconnect::Remote,
                });
                self.peers.remove(i);
                return Ok(true);
            }
            HEARTBEAT if p.ready => {}
            ACK if p.ready
                && p.queue
                    .front()
                    .is_some_and(|q| q.sequence == serial && q.sent.is_some()) =>
            {
                p.queue.pop_front();
            }
            LATEST if p.ready && newer(serial, p.last_latest) => {
                p.last_latest = serial;
                events.push(Event::Message {
                    peer: p.id,
                    channel: Channel::Latest,
                    data: body.to_vec(),
                });
            }
            RELIABLE if p.ready && serial != 0 => {
                if serial == next(p.last_ordered) {
                    p.last_ordered = serial;
                    events.push(Event::Message {
                        peer: p.id,
                        channel: Channel::Ordered,
                        data: body.to_vec(),
                    });
                } else if serial != p.last_ordered {
                    return Ok(false);
                }
                if pump(
                    &self.socket,
                    &mut self.stats,
                    p.addr,
                    self.protocol.packet(ACK, p.connection, serial, &[]),
                )? {
                    p.last_sent = Some(self.now);
                }
            }
            _ => return Ok(false),
        }
        p.last_received = self.now;
        Ok(true)
    }
}

fn valid_endpoint(addr: Address) -> bool {
    addr.port() != 0
        && !addr.ip().is_unspecified()
        && !addr.ip().is_multicast()
        && !addr.ip().is_broadcast()
}
#[cfg(all(test, feature = "std"))]
mod tests;
