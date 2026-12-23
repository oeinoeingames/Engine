# LAN Rooms

Rust SDK의 서버 검색과 호스트 예제다. Mac에서 K, Switch에서 A로 방을 열면 같은 네트워크에서 실행한 다른 클라이언트에 자동으로 나타난다. D/F 또는 방향키 왼쪽/위로 선택하고 Return 또는 +로 입장한다. J 또는 X로 한 번 더 에코를 요청한다. Esc 또는 B는 로비로 돌아간다.

## 첫 검사

이 디렉터리에서 SDK의 `engine` 경로를 지정해 실행한다.

```sh
engine test --project . --headless --json
engine run --project .
```

첫 명령은 루프백에서 방을 만들고 목록 표시, 입장, 에코, 퇴장과 호스트 전환을 검사한다. 입력과 기대값은 `replays/rooms.json`에 있다. 다음 명령으로 같은 게임의 CLI 테스트 상대를 만들 수 있다.

```sh
engine net host --game "relay.example" --protocol 1 --name "연습실" --metadata "ready"
engine net discover --game "relay.example" --protocol 1 --json
engine net join --game "relay.example" --protocol 1 --name "연습실" --message "테스트" --json
```

첫 명령은 별도 터미널에서 실행한다. 주소로만 접속하는 호스트는 `engine net server --game "relay.example" --protocol 1`로 연다. 신뢰하는 LAN에서 사용한다. 메시지 인증과 암호화는 포함하지 않는다.

## 바꿀 곳

- `src/lib.rs`에서 `GAME_ID`와 `PROTOCOL_VERSION`을 맞춘 게임끼리 방을 검색하고 접속한다. 기존 참가자와 호환되지 않는 메시지 형식을 도입하면 버전도 갱신한다.
- `server`에서 공개할 이름, 정원과 메타데이터를 정한다. `echo`는 호스트가 받은 메시지를 처리한다. 클라이언트 처리는 `Lobby::step`에 있다. 채널은 순서가 중요한 이벤트에 `Ordered`, 최신 위치 등에 `Latest`를 쓴다.
- `Lobby::draw`는 2D 로비다. `stage` 기능을 켜면 입장 후 새 장면에서 `engine::scene`을 사용할 수 있다. `src/main.rs`에서 자동 테스트에 공개할 관찰값을 선택한다.
- `Cargo.toml`의 `package.metadata.relay.network`는 Mac 앱의 로컬 네트워크 사용 안내를 켠다. 게임 로직에서 실제 네트워크 이벤트를 재현하려면 틱별 수신 입력도 별도로 기록한다.
