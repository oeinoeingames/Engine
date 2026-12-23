# LAN에서 방 열기와 서버 찾기

엔진의 `engine::net`이 같은 LAN에서 게임 방을 자동으로 찾는다. 호스트가 공개한 이름, 현재 인원, 정원, 게임이 정한 정보와 주소를 받아 로비를 그릴 수 있다. 게임 ID와 프로토콜 버전이 일치해야 보인다. 접속 후에는 게임이 정한 바이트 메시지를 주고받는다. 방 설정, 플레이어 권한, 상태 동기화 방식은 게임에서 결정한다.

![LAN Rooms에서 한국어 방을 발견한 화면](preview/lan-rooms.png)

## 새 게임에 로비 넣기

```sh
./engine new my-lobby --template lan --json
./engine test --project my-lobby --headless --json
./engine run --project my-lobby
```

Rust 프로젝트 안에 로비 UI와 호스트·참가 코드, 자동 검사 입력, 사용법을 함께 생성한다. `src/lib.rs`의 `GAME_ID`와 `PROTOCOL_VERSION`이 게임의 접속 범위를 정한다. `new --json`의 `network.game`과 `network.protocol`에서도 두 값을 읽을 수 있다. 예를 들어 `my-lobby`라는 폴더의 게임 ID는 `relay.my-lobby`다. 다음 명령을 별도 터미널에서 실행하면 새 로비에 표시된다.

```sh
./engine net host --game relay.my-lobby --protocol 1 --name "연습실"
```

`server`가 방 이름과 정원, 공개 메타데이터를 정하고 `echo`와 `Lobby::step`이 각각 서버와 클라이언트의 메시지를 처리한다. 게임의 대기실 규칙이나 상태 동기화 코드는 이곳에서 시작할 수 있다. `--render 3d`로 만들면 2D 로비에서 입장한 뒤 사용할 3D SDK와 셰이더도 빌드에 넣는다. 오디오 프로필은 `--audio basic|rhythm|spatial` 중 선택한다.

## 동봉한 예제 바로 해 보기

```sh
./engine net demo --json
./engine run --project examples/lan-rooms
```

첫 명령은 한 컴퓨터의 루프백에서 호스트와 클라이언트 둘을 띄운다. 검색, 입장, 만원 표시, 두 종류의 메시지 왕복, 퇴장과 만료를 검사하고 끝난다. 두 번째는 [LAN Rooms](../examples/lan-rooms/src/lib.rs)의 실제 LAN 로비를 연다. Mac 패키지의 `LAN Rooms.app`과 Switch 패키지의 `switch/LANRooms/LANRooms.nro`에서도 같은 API를 쓴다.

| 동작 | Mac | Switch |
|---|---|---|
| 방 열기 | K | A |
| 목록에서 선택 | D / F | 왼쪽 / 위 |
| 선택한 방 입장 | Return | + |
| 목록 다시 열기 또는 연결 중 에코 요청 | J | X |
| 나가기, 로비에서 종료 | Esc | B |

같은 공유기에 있는 두 기기 중 한 곳에서 방을 열면 다른 쪽 목록에 나타난다. CLI에서도 호스트를 열 수 있다. 아래 두 명령 묶음은 별도 터미널에서 실행한다.

```sh
./engine net host --name "달 관측소" --metadata "2 vs 2" --capacity 4
```

```sh
./engine net discover --json
./engine net join --name "달 관측소" --message "ready" --json
```

`net join`은 기본적으로 첫 번째 입장 가능 방에 접속해 응답을 확인하고 종료한다. 호스트는 Ctrl-C로 종료하거나 시작 시 `--duration-ms 30000`을 사용한다. `--local`을 호스트와 클라이언트 양쪽에 붙이면 같은 컴퓨터 안에서 테스트할 수 있다. 여러 방을 한 기기에서 열 때는 `--port 0`으로 빈 게임 포트를 할당한다. 검색 포트는 모든 방이 공유한다.

### 전용 서버

`net server`는 방을 광고하지 않는다. 주소를 알고 있는 클라이언트가 직접 접속할 수 있다. 다음은 각각 다른 터미널에서 실행하는 로컬 예제다.

```sh
./engine net server --local --port 42460
./engine net join --local 127.0.0.1:42460 --message "ready" --json
```

CLI의 호스트와 서버는 예제 메시지를 그대로 돌려준다. 게임 서버는 창이나 오디오 없이 `Session::host`를 실행하고 수신 이벤트를 게임 로직으로 전달하면 된다.

## Rust에서 연결하기

아래 예제는 한 컴퓨터에서 동작하도록 구성했다. 여러 기기에서 쓰려면 `Discovery::default()`로 바꾸고 서버와 브라우저를 각각의 프로세스에서 실행한다. 실제 클라이언트는 화면에 그렸던 `RoomKey`를 보관했다가 확인 키를 누를 때 `browser.get(key)`로 다시 조회한다.

```rust
use engine::net::{Address, Browser, Discovery, Event, Protocol, Room, Session};

fn lobby() -> Result<(), engine::net::Error> {
    let game = Protocol::new("my.studio.orbit", 1)?;
    let lan = Discovery::local();
    let mut browser = Browser::listen(game, lan)?;
    let mut host = Session::host(Address::new(lan.interface, 0), game, 4)?;
    let mut room = Room::new(37, "달 관측소")?;
    room.set_metadata(b"duo")?;
    host.advertise(lan, room)?;

    let mut events = Vec::<Event>::new();
    let mut client = None;
    for tick in 0..180u64 {
        let now = tick * 1000 / 60;
        host.poll(now, &mut events)?;
        for event in events.drain(..) {
            // 서버가 수락한 연결과 게임 메시지를 처리한다.
            let _ = event;
        }
        browser.poll(now)?;
        if client.is_none() {
            if let Some(row) = browser.rooms().iter().find(|s| s.joinable()) {
                client = Some(Session::join(row.key(), game, 101, now)?);
            }
        }
        if let Some(c) = client.as_mut() {
            c.poll(now, &mut events)?;
            for event in events.drain(..) {
                if let Event::Connected { peer, .. } = event {
                    c.send(peer, engine::net::Channel::Ordered, b"ready")?;
                }
            }
        }
        // 실제 게임에서는 다음 틱에 이어서 처리한다.
    }
    Ok(())
}
```

- 방을 새로 열 때마다 0이 아닌 새 방 ID를 준다. `ServerListing::key()`는 서버 주소와 방 ID의 쌍이다. 이름이나 인원, 목록 순서가 바뀌어도 같은 방을 가리킨다. `Session::join`은 입장 과정에서 ID를 다시 확인하고 방이 교체되면 `Disconnect::RoomUnavailable`을 보고한다. 정원이 바뀌면 `ServerFull`을 받을 수 있다.
- 주소가 정해져 있으면 `Session::connect(address, game, attempt, now)`를 쓴다. 매 접속 시도에 새 0이 아닌 `attempt` 값을 사용한다. 두 API 모두 비동기이며 `Event::Connected` 뒤에 메시지를 보낸다.
- `poll`에는 거꾸로 가지 않는 밀리초 값을 준다. SDK 48kHz 시계라면 `tick.sample / 48`이다. 한 번에 최대 128개 패킷을 읽고 이벤트를 벡터 끝에 붙인다. 각 호출 후 `drain(..)`으로 소비한다. 실제 네트워크가 게임에 미친 영향은 틱별 입력으로 별도 기록해야 재현 가능하다.
- `Session::room_mut()`으로 이름과 메타데이터를 변경한다. `stop_advertising()`으로 공개를 중단해도 이미 연결한 상대와 계속 통신한다. 모집을 완전히 마감할 때는 직접 접속한 사람도 서버의 게임 규칙에서 확인한다.
- `connected`, `queued`, `stats`로 상태를 읽는다. `send`는 상대 한 명, `broadcast`는 연결된 전체에 전송한다. `disconnect`로 연결을 끝낸다.

## 기본값과 제약

| 항목 | 값 |
|---|---|
| 호환 조건 | 기본 `--game relay.example --protocol 1`. 게임 이름 1~128 UTF-8 바이트 |
| 검색 | IPv4 UDP 멀티캐스트 `239.255.65.88:42461`, TTL 1. 500ms마다 광고, 마지막 수신 후 2초에 만료, 목록 최대 128개 |
| 게임 주소 | 실제 광고 데이터그램을 보낸 IP와 포트. CLI 게임 포트 기본 42460. 별도 검색 포트는 `--discovery-port` |
| 공개 정보 | 이름 1~96 UTF-8 바이트, 메타데이터 최대 256바이트, 호스트당 연결 최대 64개 |
| `Channel::Latest` | 순서가 뒤집힌 옛 패킷은 무시한다. 위치와 같이 이후 메시지로 대체되는 정보에 적합하다. |
| `Channel::Ordered` | 응답을 받은 뒤 다음 패킷 전송. 120ms마다 재시도. 상대당 최대 32개 대기. 가득 차면 `Error::Busy` |
| 공통 | 메시지당 1,152바이트. 유휴 시 1초마다 연결 확인, 6초간 수신이 없으면 종료 |

검색은 같은 네트워크에 공개된 게임의 광고를 수신한다. 공유기의 무선 단말 격리, 멀티캐스트 차단, VPN 또는 네트워크 권한 설정에 따라 보이지 않을 수 있다. 여러 네트워크를 쓰면 `--interface`에 해당 기기의 로컬 IPv4를 지정하거나 직접 주소로 접속한다. macOS SDK 앱은 [예제 Cargo.toml](../examples/lan-rooms/Cargo.toml)처럼 `[package.metadata.relay]` 아래에 `network = true`를 두면 패키저가 [Apple의 로컬 네트워크 사용 목적](https://developer.apple.com/documentation/bundleresources/information-property-list/nslocalnetworkusagedescription)을 추가한다.

**신뢰하는 개발용 네트워크에서 사용한다.** 방 정보와 메시지는 평문이며 외부 입력이다. 역할과 입력값을 게임 서버가 검사해야 한다. 인증, 암호화, NAT 통과, 인터넷 매치메이킹과 상태 복제 정책은 포함하지 않는다. 방 ID는 선택한 방을 구분하는 용도로만 쓴다.

## 회귀 검사

```sh
cargo test -p engine --features std net::tests
cargo test -p engine-cli --test network
./engine test --project examples/lan-rooms --offscreen --capture-frame 12 --capture dist/rooms.png --json
```

단위 테스트는 재시도, 순서, 대기열, 만원, 방 교체와 만료를 검사한다. CLI 테스트는 별도 서버 프로세스와 통신하고 한국어 방 이름과 버전 구분을 확인한다. SDK 테스트는 루프백에 방을 열어 실제 소켓을 사용한다. 공유기와 Switch를 거치는 확인 절차는 [실기 안내](switch.md)에 있다.
