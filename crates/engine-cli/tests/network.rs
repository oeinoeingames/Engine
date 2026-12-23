//! Independent processes exercise only loopback. The CLI is also useful as a
//! test peer for GUI clients while a game has no lobby or dedicated server yet.
use serde_json::Value;
use std::{
    io::{BufRead, BufReader},
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    process::{Child, Command, Stdio},
};
fn command(port: &str, game: &str, protocol: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_engine"));
    cmd.args([
        "--json",
        "net",
        "--local",
        "--discovery-port",
        port,
        "--game",
        game,
        "--protocol",
        protocol,
    ]);
    cmd
}
fn listen(command: &mut Command) -> (Child, String) {
    let mut host = command
        .args(["--port", "0", "--duration-ms", "3500"])
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(host.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let addr: SocketAddrV4 = line
        .strip_prefix("Listening on ")
        .expect(&line)
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(addr.ip().is_loopback() && addr.port() > 0);
    (host, addr.to_string())
}
fn read(child: Child) -> Value {
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "stdout {} stderr {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let data: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(data["passed"], true, "{data}");
    data
}
fn run(command: &mut Command) -> Child {
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}
#[test]
fn discover_join_and_direct_connect_from_separate_processes() {
    let port = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    let cmd = || command(&port, "sdk-test", "3");
    let (host, public) = listen(cmd().args([
        "host",
        "--capacity",
        "3",
        "--name",
        "합주실",
        "--metadata",
        "level=7",
    ]));
    let (server, direct) = listen(cmd().arg("server"));
    let browse = ["discover", "--timeout-ms", "1150"];
    let rooms = run(cmd().args(browse));
    let other_game = run(command(&port, "other-game", "3").args(browse));
    let other_version = run(command(&port, "sdk-test", "4").args(browse));
    let echoed = read(run(cmd().args([
        "join",
        "--name",
        "합주실",
        "--message",
        "테스트",
    ])));
    assert_eq!(echoed["address"], public);
    assert_eq!(echoed["echo"], "테스트");
    let response = read(run(cmd().args(["join", &direct, "--message", "direct"])));
    assert_eq!(response["address"], direct);
    assert_eq!(response["echo"], "direct");
    let rooms = read(rooms);
    assert_eq!(rooms["rooms"].as_array().unwrap().len(), 1);
    let listing = &rooms["rooms"][0];
    assert_eq!(listing["name"], "합주실");
    assert_eq!(listing["metadata"], "level=7");
    assert_eq!(listing["address"], public);
    assert_eq!(listing["capacity"], 3);
    assert_eq!(listing["joinable"], true);
    for other in [other_game, other_version] {
        assert!(read(other)["rooms"].as_array().unwrap().is_empty());
    }
    for (child, advertised) in [(host, true), (server, false)] {
        let server = read(child);
        assert_eq!(server["announced"], advertised);
        assert_eq!(server["connections"], 1);
        assert_eq!(server["messages"], 1);
    }
}
