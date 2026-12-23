//! Passive LAN discovery. A host sends a small TTL=1 room beacon from its
//! actual game socket. Receivers use the UDP source address, never a redirect
//! supplied by the payload. No router, internet directory or port scan is used.
use super::{
    Address, Error, Protocol, Result, Socket, ADVERTISEMENT, GROUP, MAX_DATAGRAM, MAX_PEERS,
};
use alloc::{string::String, vec::Vec};
use core::net::Ipv4Addr;
pub const DISCOVERY_PORT: u16 = 42461;
const BEACON_MS: u64 = 500;
const EXPIRE_MS: u64 = 2000;
const MAX_ROOMS: usize = 128;

#[derive(Debug, Clone, Copy)]
pub struct Discovery {
    /// Choose a local IPv4 interface on a multi-homed machine. Leave unspecified
    /// for the default route or select 127.0.0.1 for a completely local demo.
    pub interface: Ipv4Addr,
    pub port: u16,
}
impl Default for Discovery {
    fn default() -> Self {
        Self {
            interface: Ipv4Addr::UNSPECIFIED,
            port: DISCOVERY_PORT,
        }
    }
}
impl Discovery {
    pub fn local() -> Self {
        Self {
            interface: Ipv4Addr::LOCALHOST,
            ..Self::default()
        }
    }
    fn validate(self) -> Result<()> {
        if self.interface.is_broadcast() || self.interface.is_multicast() || self.port == 0 {
            return Err(Error::Config);
        }
        Ok(())
    }
}

/// Arbitrary, opaque discovery metadata, e.g. map, language or ruleset.
/// Treat advertised fields as public, untrusted and transient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    id: u64,
    name: String,
    metadata: Vec<u8>,
}
impl Room {
    pub fn new(id: u64, name: &str) -> Result<Self> {
        let mut room = Self {
            id,
            name: String::new(),
            metadata: Vec::new(),
        };
        room.set_name(name)?;
        Ok(room)
    }
    pub fn set_name(&mut self, name: &str) -> Result<()> {
        if self.id == 0
            || name.trim().is_empty()
            || name.len() > 96
            || name.chars().any(char::is_control)
        {
            return Err(Error::Config);
        }
        self.name = name.into();
        Ok(())
    }
    pub fn set_metadata(&mut self, data: &[u8]) -> Result<()> {
        if data.len() > 256 {
            return Err(Error::Payload);
        }
        self.metadata = data.into();
        Ok(())
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn metadata(&self) -> &[u8] {
        &self.metadata
    }
    pub fn id(&self) -> u64 {
        self.id
    }
    fn encode(&self, online: u16, limit: u16) -> Vec<u8> {
        let mut payload = Vec::with_capacity(self.name.len() + self.metadata.len() + 5);
        payload.extend(online.to_le_bytes());
        payload.extend(limit.to_le_bytes());
        payload.push(self.name.len() as u8);
        payload.extend(self.name.as_bytes());
        payload.extend(&self.metadata);
        payload
    }
}
pub(super) struct Advertisement {
    config: Discovery,
    last: Option<u64>,
    pub(super) room: Room,
}
impl Advertisement {
    pub(super) fn new(socket: &Socket, config: Discovery, room: Room) -> Result<Self> {
        config.validate()?;
        let bound = socket.local()?;
        if bound.port() == config.port
            || (!bound.ip().is_unspecified()
                && !config.interface.is_unspecified()
                && bound.ip() != &config.interface)
        {
            return Err(Error::Config);
        }
        let iface = if config.interface.is_unspecified() {
            *bound.ip()
        } else {
            config.interface
        };
        socket.set_interface(iface)?;
        Ok(Self {
            config,
            last: None,
            room,
        })
    }
    pub(super) fn announce(
        &mut self,
        socket: &Socket,
        protocol: Protocol,
        now: u64,
        online: u16,
        limit: u16,
    ) -> Result<()> {
        if self.last.is_some_and(|t| now.saturating_sub(t) < BEACON_MS) {
            return Ok(());
        }
        let body = self.room.encode(online, limit);
        socket.send(
            Address::new(GROUP, self.config.port),
            protocol
                .packet(ADVERTISEMENT, self.room.id, 0, &body)
                .data(),
        )?;
        self.last = Some(now);
        Ok(())
    }
}
/// Identity of one advertised room on one host. A name or list position
/// can change between drawing the server browser and confirming selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoomKey {
    pub address: Address,
    pub id: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerListing {
    pub room: Room,
    pub address: Address,
    pub connected: u16,
    pub capacity: u16,
    pub seen_ms: u64,
}
impl ServerListing {
    pub fn key(&self) -> RoomKey {
        RoomKey {
            address: self.address,
            id: self.room.id(),
        }
    }
    pub fn joinable(&self) -> bool {
        self.connected < self.capacity
    }
}
pub struct Browser {
    socket: Socket,
    protocol: Protocol,
    local_only: bool,
    now: u64,
    servers: Vec<ServerListing>,
}
impl Browser {
    /// Last live set. Poll before displaying a new lobby frame.
    pub fn rooms(&self) -> &[ServerListing] {
        &self.servers
    }
    /// Look up a previously selected room after the latest poll.
    pub fn get(&self, key: RoomKey) -> Option<&ServerListing> {
        self.servers.iter().find(|s| s.key() == key)
    }
    pub fn listen(protocol: Protocol, config: Discovery) -> Result<Self> {
        config.validate()?;
        let socket = Socket::bind(
            Address::new(Ipv4Addr::UNSPECIFIED, config.port),
            Some(config.interface),
        )?;
        Ok(Self {
            socket,
            protocol,
            local_only: config.interface.is_loopback(),
            now: 0,
            servers: Vec::new(),
        })
    }
    /// Call from the lobby tick. Repeated beacons refresh occupancy and name.
    pub fn poll(&mut self, now_ms: u64) -> Result<&[ServerListing]> {
        if now_ms < self.now {
            return Err(Error::Clock);
        }
        self.now = now_ms;
        self.servers
            .retain(|s| now_ms.saturating_sub(s.seen_ms) < EXPIRE_MS);
        let mut buffer = [0u8; MAX_DATAGRAM + 1];
        for _ in 0..128 {
            let Some((addr, n)) = self.socket.recv(&mut buffer)? else {
                break;
            };
            self.ingest(addr, &buffer[..n]);
        }
        Ok(&self.servers)
    }
    pub(super) fn ingest(&mut self, addr: Address, data: &[u8]) {
        if !super::valid_endpoint(addr) || (self.local_only && !addr.ip().is_loopback()) {
            return;
        }
        let Some(packet) = self.protocol.parse(data) else {
            return;
        };
        if packet.kind != ADVERTISEMENT || packet.serial != 0 || packet.body.len() < 5 {
            return;
        }
        let body = packet.body;
        let connected = u16::from_le_bytes([body[0], body[1]]);
        let capacity = u16::from_le_bytes([body[2], body[3]]);
        if capacity == 0 || capacity > MAX_PEERS || connected > capacity {
            return;
        }
        let end = 5 + body[4] as usize;
        let Some(name) = body.get(5..end).and_then(|b| core::str::from_utf8(b).ok()) else {
            return;
        };
        let Ok(mut room) = Room::new(packet.connection, name) else {
            return;
        };
        if room.set_metadata(&body[end..]).is_err() {
            return;
        }
        let listing = ServerListing {
            room,
            address: addr,
            connected,
            capacity,
            seen_ms: self.now,
        };
        if let Some(existing) = self.servers.iter_mut().find(|s| s.address == addr) {
            *existing = listing;
        } else if self.servers.len() < MAX_ROOMS {
            self.servers.push(listing);
        }
    }
}
