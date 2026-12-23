use super::*;
fn local() -> Address {
    Address::new(Ipv4Addr::LOCALHOST, 0)
}
fn protocol() -> Protocol {
    Protocol::new("net-test", 7).unwrap()
}
fn pair() -> (Session, Session, u32) {
    let mut server = Session::host(local(), protocol(), 1).unwrap();
    let mut client = Session::connect(server.local_addr().unwrap(), protocol(), 4, 0).unwrap();
    let mut events = Vec::new();
    for t in 0..100 {
        client.poll(t, &mut events).unwrap();
        server.poll(t, &mut events).unwrap();
        if client.connected().next().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(events.len(), 2);
    let id = client.connected().next().unwrap();
    assert_eq!(server.connected().next(), Some(id));
    (server, client, id)
}
#[test]
fn ordered_retry_dedup_and_expiration() {
    let (mut server, mut client, id) = pair();
    let mut events = Vec::new();
    client.send(id, Channel::Ordered, b"first").unwrap();
    client.send(id, Channel::Ordered, b"second").unwrap();
    client.poll(100, &mut events).unwrap();
    // Force a resend by delaying the receiver. Duplicate events must not leak.
    client.poll(300, &mut events).unwrap();
    assert_eq!(client.stats().retries, 1);
    for t in 300..500 {
        server.poll(t, &mut events).unwrap();
        client.poll(t, &mut events).unwrap();
        if client.queued(id) == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(
        events,
        [
            Event::Message {
                peer: id,
                channel: Channel::Ordered,
                data: b"first".to_vec()
            },
            Event::Message {
                peer: id,
                channel: Channel::Ordered,
                data: b"second".to_vec()
            }
        ]
    );
    assert_eq!(client.queued(id), 0);
    server.poll(7000, &mut events).unwrap();
    assert_eq!(
        events.last(),
        Some(&Event::Disconnected {
            peer: id,
            reason: Disconnect::Timeout
        })
    );
    assert_eq!(server.poll(1, &mut events), Err(Error::Clock));
}
#[test]
fn backpressure_capacity_and_disconnect() {
    let (mut server, mut client, id) = pair();
    assert_eq!(
        client.send(id, Channel::Ordered, &[0; MAX_PAYLOAD + 1]),
        Err(Error::Payload)
    );
    for _ in 0..MAX_PENDING {
        client.send(id, Channel::Ordered, b"x").unwrap();
    }
    assert_eq!(
        client.broadcast(Channel::Ordered, b"blocked"),
        Err(Error::Busy)
    );
    let mut extra = Session::connect(server.local_addr().unwrap(), protocol(), 100, 100).unwrap();
    let mut events = Vec::new();
    for t in 100..200 {
        extra.poll(t, &mut events).unwrap();
        server.poll(t, &mut events).unwrap();
        if !events.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(matches!(
        events.last(),
        Some(Event::Disconnected {
            reason: Disconnect::ServerFull,
            ..
        })
    ));
    server.disconnect(id).unwrap();
    for t in 200..300 {
        client.poll(t, &mut events).unwrap();
        if client.connected().next().is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(
        events.last(),
        Some(&Event::Disconnected {
            reason: Disconnect::Remote,
            peer: id
        })
    );
}
#[test]
fn stale_updates_unknown_peer_and_invalid_headers() {
    let (mut server, client, id) = pair();
    let host = server.local_addr().unwrap();
    let mut events = Vec::new();
    for seq in [3, 1, 3, 2] {
        let packet = protocol().packet(LATEST, 4, seq, b"frame");
        client.socket.send(host, packet.data()).unwrap();
    }
    let packet = protocol().packet(LATEST, 5, 9, b"stale");
    client.socket.send(host, packet.data()).unwrap();
    for n in 0..packet.len {
        assert!(protocol().parse(&packet.data()[..n]).is_none());
    }
    for t in 100..200 {
        server.poll(t, &mut events).unwrap();
        if server.stats().ignored >= 4 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(
        events,
        [Event::Message {
            peer: id,
            channel: Channel::Latest,
            data: b"frame".to_vec()
        }]
    );
    assert!(server.stats().ignored >= 4);
    assert!(newer(1, u32::MAX));
}
#[test]
fn multicast_discovery_refresh_filter_capacity_and_expire() {
    let mut server = Session::host(local(), protocol(), 1).unwrap();
    let port = std::net::UdpSocket::bind(local())
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = Discovery {
        port,
        ..Discovery::local()
    };
    let mut lobby = Browser::listen(protocol(), config).unwrap();
    let mut other = Browser::listen(Protocol::new("net-test", 6).unwrap(), config).unwrap();
    let mut room = Room::new(77, "연습실").unwrap();
    room.set_metadata(b"ready").unwrap();
    server.advertise(config, room).unwrap();
    let mut events = Vec::new();
    for t in 0..100 {
        server.poll(t, &mut events).unwrap();
        if !lobby.poll(t).unwrap().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let first = lobby.poll(100).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].address, server.local_addr().unwrap());
    assert_eq!(first[0].room.name(), "연습실");
    assert_eq!(first[0].room.metadata(), b"ready");
    assert!(other.poll(100).unwrap().is_empty());
    let key = first[0].key();
    let mut client = Session::join(key, protocol(), 444, 100).unwrap();
    client.poll(100, &mut events).unwrap();
    for t in 101..201 {
        server.poll(t, &mut events).unwrap();
        if server.connected().count() == 1 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(server.connected().count(), 1);
    server.room_mut().unwrap().set_name("Playing").unwrap();
    server.poll(501, &mut events).unwrap();
    for t in 501..600 {
        if lobby
            .poll(t)
            .unwrap()
            .first()
            .is_some_and(|s| !s.joinable())
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let rooms = lobby.poll(601).unwrap();
    assert_eq!(rooms.len(), 1);
    assert!(!rooms[0].joinable());
    assert_eq!(rooms[0].room.name(), "Playing");
    assert_eq!(lobby.get(key).unwrap().room.name(), "Playing");
    let p = protocol().packet(ADVERTISEMENT, 1, 0, &[0, 0, 1, 0, 85]);
    lobby.ingest(local(), p.data());
    assert_eq!(lobby.poll(603).unwrap().len(), 1);
    server.stop_advertising();
    assert!(lobby.poll(2700).unwrap().is_empty());
    assert!(lobby.get(key).is_none());
    // An address can be reused for another room between the last beacon and confirmation.
    server
        .advertise(config, Room::new(78, "Another").unwrap())
        .unwrap();
    let mut stale = Session::join(key, protocol(), 445, 2701).unwrap();
    let mut stale_events = Vec::new();
    for t in 2701..2801 {
        stale.poll(t, &mut stale_events).unwrap();
        server.poll(t, &mut events).unwrap();
        if !stale_events.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(matches!(
        stale_events.as_slice(),
        [Event::Disconnected {
            reason: Disconnect::RoomUnavailable,
            ..
        }]
    ));
    assert_eq!(server.connected().count(), 1);
}

#[test]
fn a_temporarily_busy_socket_neither_loses_events_nor_advances_the_resend_clock() {
    let (mut host, mut client, peer) = pair();
    let mut events = Vec::new();
    let stall = || socket::STALL.with(|s| s.set(true));
    client.send(peer, Channel::Ordered, b"cue").unwrap();
    stall();
    client.poll(101, &mut events).unwrap();
    assert_eq!(client.stats().backpressure, 1);
    assert_eq!(client.peers[0].queue[0].sent, None);
    client.poll(102, &mut events).unwrap();
    assert_eq!(client.peers[0].queue[0].sent, Some(102));
    // A delayed ACK must allow retransmission without a second game event.
    stall();
    for t in 103..201 {
        host.poll(t, &mut events).unwrap();
        if !events.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(host.stats().backpressure, 1);
    for t in 223..323 {
        client.poll(t, &mut events).unwrap();
        host.poll(t, &mut events).unwrap();
        if client.queued(peer) == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(client.stats().retries, 1);
    assert_eq!(client.queued(peer), 0);
    assert_eq!(events.len(), 1);
    let config = Discovery::local();
    host.advertise(config, Room::new(1, "test").unwrap())
        .unwrap();
    stall();
    host.poll(325, &mut events).unwrap();
    assert_eq!(host.stats().backpressure, 2);
    host.poll(326, &mut events).unwrap();
    assert_eq!(host.connected().count(), 1);
}
