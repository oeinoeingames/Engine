//! A tiny protocol-independent echo application built only on the public SDK.
use anyhow::{bail, ensure, Context, Result};
use clap::{Args, Subcommand};
use engine::net::{
    Address, Browser, Channel, Discovery, Event, Protocol, Room, ServerListing, Session,
    DEFAULT_PORT, DISCOVERY_PORT,
};
use serde_json::{json, Value};
use std::{
    net::Ipv4Addr,
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Args)]
pub(crate) struct Arguments {
    /// Discovery and handshakes are isolated by game and protocol version.
    #[arg(long, global = true, default_value = "relay.example")]
    game: String,
    #[arg(long, global = true, default_value_t = 1)]
    protocol: u16,
    /// Keep all traffic on this computer.
    #[arg(long, global = true, conflicts_with = "interface")]
    local: bool,
    /// Local IPv4 interface for announcements and discovery.
    #[arg(long, global = true)]
    interface: Option<Ipv4Addr>,
    #[arg(long,global=true,default_value_t=DISCOVERY_PORT)]
    discovery_port: u16,
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Self-test with a loopback room, its browser and two clients.
    Demo,
    /// Listen and publish a LAN room. Press Ctrl-C to stop.
    Host {
        #[arg(long, default_value = "Relay")]
        name: String,
        #[arg(long, default_value = "")]
        metadata: String,
        #[command(flatten)]
        host: Listen,
    },
    /// Start a standalone echo server without LAN announcements.
    Server(Listen),
    /// List compatible rooms that are announcing themselves on this LAN.
    Discover {
        #[arg(long, default_value_t = 1200)]
        timeout_ms: u64,
    },
    /// Echo a message through a server. Omit the address to use LAN discovery.
    Join {
        /// IPv4:port, for example 127.0.0.1:42460
        address: Option<Address>,
        #[arg(long, conflicts_with = "address")]
        name: Option<String>,
        #[arg(long, default_value = "hello")]
        message: String,
        #[arg(long, default_value_t = 3000)]
        timeout_ms: u64,
    },
}
#[derive(Args)]
struct Listen {
    #[arg(long,default_value_t=DEFAULT_PORT)]
    port: u16,
    #[arg(long, default_value_t = 8)]
    capacity: u16,
    /// Stop after N milliseconds (default runs until interrupted).
    #[arg(long)]
    duration_ms: Option<u64>,
}
fn elapsed(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}
fn yield_tick() {
    sleep(Duration::from_millis(2))
}
fn id() -> u64 {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    ((time.as_nanos() as u64) ^ u64::from(std::process::id()).rotate_left(32)).max(1)
}
fn summary(s: &ServerListing) -> Value {
    json!({"id":s.room.id().to_string(),"name":s.room.name(),"address":s.address.to_string(),
        "metadata":String::from_utf8_lossy(s.room.metadata()),"connected":s.connected,
        "capacity":s.capacity,"joinable":s.joinable(),"seen_ms":s.seen_ms})
}
fn discover(
    proto: Protocol,
    config: Discovery,
    timeout: u64,
    first: Option<&str>,
) -> Result<Vec<ServerListing>> {
    let mut browser = Browser::listen(proto, config)?;
    let start = Instant::now();
    loop {
        let now = elapsed(start);
        let listings = browser.poll(now)?;
        if let Some(name) = first {
            if let Some(room) = listings
                .iter()
                .find(|x| x.joinable() && (name.is_empty() || x.room.name() == name))
            {
                return Ok(vec![room.clone()]);
            }
        }
        if now >= timeout {
            ensure!(
                first.is_none(),
                "no matching open room found. Check the LAN interface or join by address"
            );
            return Ok(listings.to_vec());
        }
        yield_tick();
    }
}
struct Echo {
    session: Session,
    events: Vec<Event>,
    connections: usize,
    messages: usize,
}
impl Echo {
    fn new(proto: Protocol, ip: Ipv4Addr, port: u16, capacity: u16) -> Result<Self> {
        Ok(Self {
            session: Session::host(Address::new(ip, port), proto, capacity)?,
            events: vec![],
            connections: 0,
            messages: 0,
        })
    }
    fn poll(&mut self, now: u64) -> Result<()> {
        self.session.poll(now, &mut self.events)?;
        for event in self.events.drain(..) {
            match event {
                Event::Connected { .. } => self.connections += 1,
                Event::Message {
                    peer,
                    channel,
                    data,
                } => {
                    // A client can disconnect during the same poll as a message.
                    match self.session.send(peer, channel, &data) {
                        Ok(()) => self.messages += 1,
                        Err(engine::net::Error::NotConnected | engine::net::Error::Busy) => (),
                        Err(e) => return Err(e.into()),
                    }
                }
                _ => (),
            }
        }
        Ok(())
    }
}
struct Client {
    session: Session,
    events: Vec<Event>,
    message: String,
    ordered: bool,
    latest: bool,
    sent_ms: Option<u64>,
    echo_ms: Option<u64>,
    both: bool,
}
impl Client {
    fn new(session: Session, message: String, both: bool) -> Result<Self> {
        ensure!(
            message.len() <= engine::net::MAX_PAYLOAD,
            "message too long"
        );
        Ok(Self {
            session,
            events: vec![],
            message,
            ordered: false,
            latest: false,
            both,
            sent_ms: None,
            echo_ms: None,
        })
    }
    fn poll(&mut self, now: u64) -> Result<bool> {
        self.session.poll(now, &mut self.events)?;
        for event in self.events.drain(..) {
            match event {
                Event::Connected { peer, .. } => {
                    self.sent_ms = Some(now);
                    self.session
                        .send(peer, Channel::Ordered, self.message.as_bytes())?;
                    if self.both {
                        self.session.send(peer, Channel::Latest, b"state")?;
                    }
                }
                Event::Disconnected { reason, .. } => bail!("disconnected ({reason:?})"),
                Event::Message {
                    data,
                    channel: Channel::Ordered,
                    ..
                } if data == self.message.as_bytes() => {
                    self.ordered = true;
                    self.echo_ms = Some(now - self.sent_ms.context("unexpected echo")?);
                }
                Event::Message {
                    data,
                    channel: Channel::Latest,
                    ..
                } if data == b"state" => self.latest = true,
                _ => (),
            }
        }
        Ok(self.ordered && (!self.both || self.latest))
    }
    fn close(&mut self) -> Result<()> {
        let peer = self
            .session
            .connected()
            .next()
            .context("expected connected peer")?;
        self.session.disconnect(peer)?;
        Ok(())
    }
}
fn demo(proto: Protocol, port: u16) -> Result<Value> {
    let config = Discovery {
        port,
        ..Discovery::local()
    };
    let mut browser = Browser::listen(proto, config)?;
    let mut host = Echo::new(proto, Ipv4Addr::LOCALHOST, 0, 2)?;
    let room_id = id();
    let mut room = Room::new(room_id, "Studio")?;
    room.set_metadata(b"demo")?;
    host.session.advertise(config, room)?;
    let start = Instant::now();
    let mut clients = Vec::new();
    loop {
        let t = elapsed(start);
        ensure!(t < 5000, "LAN demo timed out");
        host.poll(t)?;
        if let Some(listing) = browser.poll(t)?.iter().find(|s| s.room.id() == room_id) {
            ensure!(
                listing.address == host.session.local_addr()?,
                "unexpected advertised address"
            );
            if clients.is_empty() {
                for i in 1..=2 {
                    clients.push(Client::new(
                        Session::join(listing.key(), proto, id(), t)?,
                        format!("player-{i}"),
                        true,
                    )?);
                }
            }
            let mut done = !listing.joinable() && listing.connected == 2;
            for client in &mut clients {
                done &= client.poll(t)?;
            }
            if done {
                for client in &mut clients {
                    client.close()?;
                }
                let discovered = summary(listing);
                while host.session.connected().next().is_some() && elapsed(start) < 5500 {
                    yield_tick();
                    host.poll(elapsed(start))?;
                }
                ensure!(
                    host.session.connected().next().is_none(),
                    "disconnect timed out"
                );
                host.session.stop_advertising();
                let expired = !browser
                    .poll(t + 3000)?
                    .iter()
                    .any(|s| s.room.id() == room_id);
                ensure!(expired, "old room did not expire");
                return Ok(json!({"passed":true,"mode":"loopback","room":discovered,
                    "clients":host.connections,"ordered_echoes":2,"latest_echoes":2,
                    "messages":host.messages,"expired":expired,"disconnected":true,
                    "elapsed_ms":elapsed(start)}));
            }
        }
        yield_tick()
    }
}
pub(crate) fn run(args: Arguments) -> Result<Value> {
    let proto = Protocol::new(&args.game, args.protocol)?;
    let ip = if args.local {
        Ipv4Addr::LOCALHOST
    } else {
        args.interface.unwrap_or(Ipv4Addr::UNSPECIFIED)
    };
    let config = Discovery {
        port: args.discovery_port,
        interface: ip,
    };
    let (listen, announcement) = match args.action {
        Action::Demo => return demo(proto, config.port),
        Action::Host {
            host,
            name,
            metadata,
        } => {
            let mut room = Room::new(id(), &name)?;
            room.set_metadata(metadata.as_bytes())?;
            (host, Some(room))
        }
        Action::Server(listen) => (listen, None),
        Action::Discover { timeout_ms } => {
            let rooms = discover(proto, config, timeout_ms, None)?;
            return Ok(
                json!({"passed":true,"rooms":rooms.iter().map(summary).collect::<Vec<_>>() }),
            );
        }
        Action::Join {
            address,
            name,
            timeout_ms,
            message,
        } => {
            let start = Instant::now();
            let room = if address.is_none() {
                Some(
                    discover(
                        proto,
                        config,
                        timeout_ms,
                        Some(name.as_deref().unwrap_or("")),
                    )?[0]
                        .key(),
                )
            } else {
                None
            };
            let endpoint = address
                .or_else(|| room.map(|room| room.address))
                .context("missing address")?;
            ensure!(
                !args.local || endpoint.ip().is_loopback(),
                "--local requires a loopback address"
            );
            let session = match room {
                Some(room) => Session::join(room, proto, id(), elapsed(start))?,
                None => Session::connect(endpoint, proto, id(), elapsed(start))?,
            };
            let mut client = Client::new(session, message, false)?;
            loop {
                let now = elapsed(start);
                ensure!(now < timeout_ms, "join timed out waiting for echo");
                if client.poll(now)? {
                    client.close()?;
                    return Ok(
                        json!({"passed":true,"address":endpoint.to_string(),"echo":client.message,
                        "echo_ms":client.echo_ms,"elapsed_ms":now,"retries":client.session.stats().retries}),
                    );
                }
                yield_tick()
            }
        }
    };
    let mut server = Echo::new(proto, ip, listen.port, listen.capacity)?;
    let address = server.session.local_addr()?;
    let advertised = announcement.is_some();
    if let Some(room) = announcement {
        server.session.advertise(config, room)?;
    }
    eprintln!("Listening on {address} (LAN discovery {advertised})");
    let start = Instant::now();
    loop {
        let now = elapsed(start);
        server.poll(now)?;
        if listen.duration_ms.is_some_and(|limit| now >= limit) {
            break;
        }
        yield_tick();
    }
    Ok(
        json!({"passed":true,"address":address.to_string(),"announced":advertised,
        "connections":server.connections,"messages":server.messages,"elapsed_ms":elapsed(start)}),
    )
}
