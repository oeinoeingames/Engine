//! A working native LAN server browser. Room listing and the UDP session
//! protocol live in the SDK. Echo behavior and this UI are just demo code.
#![cfg_attr(target_os = "none", no_std)]
extern crate alloc;
use alloc::vec::Vec;
use core::net::Ipv4Addr;
use engine::{
    audio::{AudioControl, AudioRenderer, Mixer, Profile},
    graphics::{fit_text, rgb, Canvas, TextBuffer},
    host::{Action, Flow},
    net::{
        Address, Browser, Channel, Disconnect, Discovery, Error, Event, Protocol, Room,
        ServerListing, Session,
    },
    runtime::{Game, Runtime, Tick},
    world::World,
};
type Result<T> = core::result::Result<T, Error>;

pub const GAME_ID: &str = "relay.example";
pub const PROTOCOL_VERSION: u16 = 1;

fn protocol() -> Protocol {
    Protocol::new(GAME_ID, PROTOCOL_VERSION).unwrap()
}
fn server(discovery: Discovery, id: u64, name: &str) -> Result<Session> {
    // Bind an ephemeral game port, announced from that same socket.
    let mut host = Session::host(Address::new(discovery.interface, 0), protocol(), 8)?;
    let mut room = Room::new(id, name)?;
    room.set_metadata(b"ECHO")?;
    host.advertise(discovery, room)?;
    Ok(host)
}
fn echo(session: &mut Session, events: &mut Vec<Event>, now: u64) -> Result<()> {
    session.poll(now, events)?;
    for e in events.drain(..) {
        if let Event::Message {
            peer,
            channel,
            data,
        } = e
        {
            match session.send(peer, channel, &data) {
                Ok(()) | Err(Error::NotConnected | Error::Busy) => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

pub struct Lobby {
    discovery: Discovery,
    browser: Option<Browser>,
    session: Option<Session>,
    #[cfg(not(target_os = "none"))]
    fixture: Option<Session>,
    events: Vec<Event>,
    selected: usize,
    pub replies: u32,
    status: &'static str,
    endpoint: Option<Address>,
    retry: u64,
    tick: u64,
}
impl Lobby {
    pub fn entries(&self) -> &[ServerListing] {
        self.browser.as_ref().map_or(&[], Browser::rooms)
    }
    pub fn hosting(&self) -> bool {
        self.session.as_ref().is_some_and(Session::is_host)
    }
    pub fn peers(&self) -> usize {
        self.session.as_ref().map_or(0, |s| s.connected().count())
    }
    fn browse(&mut self) -> Result<()> {
        self.session = None;
        self.endpoint = None;
        self.selected = 0;
        self.status = "LISTENING";
        self.browser = Some(Browser::listen(protocol(), self.discovery)?);
        Ok(())
    }
    fn start(&mut self, now: u64, input: engine::runtime::Buttons, expired: bool) -> Result<()> {
        let n = self.entries().len();
        self.selected = self.selected.min(n.saturating_sub(1));
        if input.pressed(Action::Lane0) && n > 0 {
            self.selected = (self.selected + n - 1) % n;
        }
        if input.pressed(Action::Lane1) && n > 0 {
            self.selected = (self.selected + 1) % n;
        }
        if input.pressed(Action::Lane3) {
            let name = if cfg!(target_os = "none") {
                "Switch room"
            } else {
                "Mac room"
            };
            let host = server(self.discovery, now.max(1), name)?;
            self.endpoint = Some(host.local_addr()?);
            self.browser = None;
            self.session = Some(host);
            self.status = "HOSTING";
        } else if input.pressed(Action::Confirm) {
            if expired {
                self.status = "ROOM CLOSED";
                return Ok(());
            }
            if let Some(room) = self.entries().get(self.selected) {
                if !room.joinable() {
                    self.status = "ROOM FULL";
                    return Ok(());
                }
                let key = room.key();
                self.retry = self.retry.wrapping_add(1).max(1);
                self.session = Some(Session::join(key, protocol(), self.retry, now)?);
                self.browser = None;
                self.endpoint = Some(key.address);
                self.replies = 0;
                self.status = "CONNECTING";
            }
        } else if input.pressed(Action::Lane2) {
            self.browse()?;
        }
        Ok(())
    }
    fn step(&mut self, t: Tick<'_>) -> Result<()> {
        let now = t.sample / 48;
        self.tick = t.index;
        self.events.clear();
        #[cfg(not(target_os = "none"))]
        if let Some(fixture) = &mut self.fixture {
            echo(fixture, &mut self.events, now)?;
        }
        if t.buttons.pressed(Action::Back) {
            if let Some(session) = &mut self.session {
                while let Some(peer) = {
                    let mut peers = session.connected();
                    peers.next()
                } {
                    let _ = session.disconnect(peer);
                }
            }
            return self.browse();
        }
        let Some(s) = &mut self.session else {
            let mut expired = false;
            if let Some(b) = &mut self.browser {
                // Keep selection attached to a room even when earlier rows expire.
                let selected = b.rooms().get(self.selected).map(ServerListing::key);
                let rooms = b.poll(now)?;
                if let Some(key) = selected {
                    if let Some(index) = rooms.iter().position(|s| s.key() == key) {
                        self.selected = index;
                    } else {
                        expired = true;
                    }
                }
            }
            return self.start(now, t.buttons, expired);
        };
        if s.is_host() {
            return echo(s, &mut self.events, now);
        }
        s.poll(now, &mut self.events)?;
        for event in self.events.drain(..) {
            match event {
                Event::Connected { peer, .. } => {
                    self.status = "CONNECTED";
                    s.send(peer, Channel::Ordered, b"relay")?;
                }
                Event::Message { data, .. } if data == b"relay" => self.replies += 1,
                Event::Disconnected { reason, .. } => {
                    self.status = match reason {
                        Disconnect::RoomUnavailable => "ROOM CLOSED",
                        Disconnect::ServerFull => "ROOM FULL",
                        Disconnect::Timeout => "TIMED OUT",
                        Disconnect::Remote => "DISCONNECTED",
                    }
                }
                _ => {}
            }
        }
        if t.buttons.pressed(Action::Lane2) {
            s.broadcast(Channel::Ordered, b"relay")?;
        }
        Ok(())
    }
}
impl Game for Lobby {
    fn tick(&mut self, _: &mut World, t: Tick<'_>, _: &mut AudioControl) -> Flow {
        if t.buttons.pressed(Action::Back) && self.session.is_none() && self.browser.is_some() {
            return Flow::Stop;
        }
        if let Err(e) = self.step(t) {
            if e != Error::Busy {
                self.browser = None;
                self.session = None;
                self.endpoint = None;
                self.status = "NETWORK UNAVAILABLE";
            }
        }
        Flow::Present
    }
    fn draw(&self, _: &World, _: f32, canvas: &mut Canvas) {
        use core::fmt::Write;
        let (paper, dim, teal, peach) =
            (rgb(0xe2f8ff), rgb(0x8ca9c8), rgb(0x52ebc5), rgb(0xffbc79));
        let console = cfg!(target_os = "none");
        canvas.clear(rgb(0x0a101d));
        canvas.paint(|d| {
            let mut line = TextBuffer::<160>::default();
            for (k, h) in [5, 11, 17, 24].into_iter().enumerate() {
                d.fill(
                    26 + k as i32 * 6,
                    49 - h,
                    4,
                    h,
                    if k <= ((self.tick / 15) % 4) as usize {
                        teal
                    } else {
                        rgb(0x38506d)
                    },
                );
            }
            d.text(62, 28, 3, "LAN ROOMS", paper);
            let _ = write!(line, "RELAY    /    UDP  {PROTOCOL_VERSION:02}");
            d.text(460, 25, 1, &line, dim);
            line.clear();
            d.text(
                460,
                43,
                1,
                self.status,
                if self.browser.is_some() || self.session.is_some() {
                    teal
                } else {
                    peach
                },
            );
            d.fill(26, 65, 588, 1, rgb(0x24354b));
            if let Some(session) = &self.session {
                let host = session.is_host();
                d.fill(26, 86, 588, 184, rgb(0x142238));
                d.fill(26, 86, 5, 184, teal);
                d.text(
                    50,
                    111,
                    2,
                    if host { "YOUR ROOM" } else { "REMOTE ROOM" },
                    paper,
                );
                if let Some(endpoint) = self.endpoint {
                    if endpoint.ip() == &Ipv4Addr::UNSPECIFIED {
                        let _ = write!(line, "UDP PORT   {}", endpoint.port());
                    } else {
                        let _ = write!(line, "{endpoint}");
                    }
                    d.text(50, 144, 2, &line, teal);
                }
                line.clear();
                let _ = write!(
                    line,
                    "PEERS   {}    /    ECHO REPLIES   {}",
                    self.peers(),
                    self.replies
                );
                d.text(50, 194, 1, &line, paper);
                let stats = session.stats();
                line.clear();
                let _ = write!(
                    line,
                    "TX   {} B       RX   {} B       RETRIES   {}",
                    stats.bytes_sent, stats.bytes_received, stats.retries
                );
                d.text(50, 220, 1, &line, dim);
                d.text(
                    26,
                    298,
                    1,
                    if host {
                        "ANNOUNCING ON YOUR LOCAL NETWORK"
                    } else if console {
                        "X   SEND PING"
                    } else {
                        "J   SEND PING"
                    },
                    teal,
                );
            } else {
                d.text(27, 81, 1, "DISCOVERED", dim);
                d.text(307, 81, 1, "ADDRESS", dim);
                d.text(535, 81, 1, "SEATS", dim);
                let rooms = self.entries();
                if rooms.is_empty() {
                    d.fill(26, 103, 588, 147, rgb(0x101d30));
                    d.text(49, 146, 2, "NO ROOMS YET", paper);
                    d.text(49, 179, 1, "OPEN A ROOM ON A DEVICE ON THE SAME LAN", dim);
                    d.text(49, 202, 1, "OR START   ./engine net host", teal);
                }
                let offset = self.selected.saturating_sub(3);
                for (i, room) in rooms.iter().enumerate().skip(offset).take(4) {
                    let y = 100 + (i - offset) as i32 * 43;
                    let selected = i == self.selected;
                    d.fill(
                        26,
                        y,
                        588,
                        39,
                        rgb(if selected { 0x19383f } else { 0x142136 }),
                    );
                    if selected {
                        d.fill(26, y, 4, 39, teal);
                    }
                    d.text(
                        43,
                        y + 13,
                        2,
                        fit_text(room.room.name(), 2, 246),
                        if selected { teal } else { paper },
                    );
                    line.clear();
                    let _ = write!(line, "{}", room.address);
                    d.text(307, y + 16, 1, &line, dim);
                    line.clear();
                    let _ = write!(line, "{} / {}", room.connected, room.capacity);
                    d.text(
                        535,
                        y + 16,
                        1,
                        &line,
                        if room.joinable() { teal } else { peach },
                    );
                }
                // Metadata is opaque to the engine. This demo only previews safe single-line UTF-8.
                if let Some(room) = rooms.get(self.selected) {
                    if let Ok(label) = core::str::from_utf8(room.room.metadata()) {
                        if !label.is_empty() && !label.chars().any(char::is_control) {
                            d.text(27, 276, 1, "INFO", dim);
                            d.text(65, 276, 1, fit_text(label, 1, 540), paper);
                        }
                    }
                }
                d.text(
                    26,
                    298,
                    1,
                    if console {
                        "LEFT / UP   SELECT       +   JOIN        A   HOST        X   REFRESH"
                    } else {
                        "D / F   SELECT       RETURN   JOIN        K   HOST        J   REFRESH"
                    },
                    teal,
                );
            }
            d.fill(26, 318, 588, 1, rgb(0x24354b));
            d.text(26, 334, 1, "TRUSTED LOCAL NETWORKS ONLY", dim);
            d.text(
                488,
                334,
                1,
                if console {
                    "B   LEAVE / EXIT"
                } else {
                    "ESC   LEAVE / EXIT"
                },
                paper,
            );
        });
    }
}
pub fn create(headless: bool, local_test: bool) -> (Runtime<Lobby>, AudioRenderer) {
    let mut discovery = if local_test {
        Discovery::local()
    } else {
        Discovery::default()
    };
    #[cfg(not(target_os = "none"))]
    if local_test {
        let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        discovery.port = socket.local_addr().unwrap().port();
    }
    let mut lobby = Lobby {
        discovery,
        browser: None,
        session: None,
        events: Vec::with_capacity(16),
        selected: 0,
        replies: 0,
        status: "LISTENING",
        endpoint: None,
        retry: 0,
        tick: 0,
        #[cfg(not(target_os = "none"))]
        fixture: None,
    };
    if lobby.browse().is_err() {
        lobby.status = "NETWORK UNAVAILABLE";
    }
    #[cfg(not(target_os = "none"))]
    if local_test {
        // The test path never advertises on the physical LAN.
        if let Ok(mut fixture) = server(discovery, 42, "연습실 01") {
            for _ in 0..100 {
                let _ = echo(&mut fixture, &mut lobby.events, 0);
                if lobby
                    .browser
                    .as_mut()
                    .is_some_and(|b| b.poll(0).is_ok_and(|v| !v.is_empty()))
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            lobby.fixture = Some(fixture);
        }
    }
    let profile = if cfg!(feature = "spatial") {
        Profile::Spatial
    } else if cfg!(feature = "rhythm") {
        Profile::Rhythm
    } else {
        Profile::Basic
    };
    Runtime::new(
        lobby,
        World::default(),
        Mixer::new(profile),
        (!headless).then(|| Canvas::scaled(640, 360, 2).unwrap()),
    )
}
#[cfg(any(
    target_os = "macos",
    windows,
    target_family = "wasm",
    target_os = "none"
))]
pub fn run() -> core::result::Result<(), i32> {
    let (mut app, mut audio) = create(false, false);
    engine::host::run(
        &mut app,
        &mut audio,
        engine::host::Options {
            title: c"LAN Rooms",
            ..Default::default()
        },
    )?;
    Ok(())
}
engine::switch_entry!(run);
