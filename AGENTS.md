# 엔진에서 게임 개발하기

게임 소스를 찾을 때 리듬 게임이면 `engine.toml`, 독립 Rust 게임이면 `Cargo.toml`의 `package.metadata.relay`부터 확인한다. 작업하는 프로젝트 경로를 명시하면 기본 Night Relay를 잘못 검사하는 일을 줄일 수 있다.

## 빠른 피드백

- 형식은 `./engine schema project --json`, `schema chart`, `schema replay`, `schema sdk-replay`, `schema profile`에서 읽는다.
- 예제 입력을 한 개 복사해 변경 전후의 기대값을 지정한다. `--template lan`의 기본 입력은 `replays/rooms.json`이며 생성 결과의 `network.game`을 CLI 상대에게 `--game`으로 준다. 리듬 입력은 48kHz 샘플, Rust SDK 검사 시점은 60Hz 가상 틱이다.
- `./engine test --project <폴더> --headless --json`으로 확인한다. 특정 입력은 `./engine replay <파일> --project <폴더> --json`으로 재현한다.
- 실패 시 `failure.tick`, `field`, `expected`, `actual`을 보고 원인을 좁힌다. 짧게 돌린 `--ticks` 결과의 `complete`가 거짓이면 전체 입력도 한 번 실행한다.
- 화면 검증은 Mac에서 `--offscreen --capture-frame 50 --capture dist/frame.png`를 추가한다. 리듬 프로젝트에서는 별도 실행에 `--wav dist/mix.wav`를 주면 무음 환경에서도 PCM을 확인할 수 있다.

## 변경 지점

| 변경 | 시작 파일 | 확인 |
|---|---|---|
| 게임 규칙·테스트 관찰값 | `examples/signal-run/src/lib.rs`, `src/main.rs` | `./engine test --project examples/signal-run --json` |
| 리듬 판정과 기록 | `crates/game/src/simulation.rs`, `session.rs` | `cargo test -p game` |
| 시계·월드·2D·자산 | `crates/engine/src`, `runtime/core.zig` | `cargo test -p engine --features testing` |
| 3D와 음향 | `crates/scene`, `crates/audio`, `runtime/audio` | `cargo test -p scene -p audio` |
| LAN 검색·호스팅·참가 | `crates/engine/src/net`, `examples/lan-rooms` | `./engine net demo --json`, `cargo test -p engine-cli --test network` |
| 설정·점수·일반 저장 | `crates/engine/src/storage.rs`, `platform/switch/storage.c` | `cargo test -p engine --features std storage` |
| GLB·OBJ·환경·애니메이션 | `crates/engine-cli/src/model_source`, `crates/scene/src/model`, `crates/engine/src/animation.rs`, `examples/observatory` | `cargo test -p scene`, `./engine test --project examples/observatory --headless --json` |
| 프레임 비용·그래픽·덤프 | `crates/engine/src/diagnostics.rs`, `crates/engine-cli/src/profile`, `crates/scene/src/raster.rs` | `cargo build --release -p engine-cli --locked && python3 scripts/verify-tools.py` |
| 물리: 강체·질의·관절·캐릭터·전투 | `crates/scene/src/physics`, [물리](docs/physics.md) | `cargo test -p scene`, 성능은 `cargo test --release -p scene performance -- --nocapture --test-threads=1` |
| 레벨의 물리 속성·예제 | `crates/engine/src/physics`, `examples/physics-lab` | `cargo test -p engine physics`, `./engine test --project examples/physics-lab --headless --json` |
| 플랫폼 경계 | `include/engine_host.h`, `crates/engine/src/host.rs`, `platform` | `scripts/verify.sh`, `scripts/package.sh all` |

게임 규칙과 입력 기록에서 OS 시계를 직접 읽지 않는다. 오디오 콜백에는 파일 읽기, 할당과 대기 작업을 넣지 않는다. 플랫폼 공통 코드는 Switch에서 `core + alloc`만으로 빌드된다. ABI 레이아웃을 바꾸면 Rust와 두 호스트의 크기 검사, 버전과 테스트도 함께 맞춘다.

## 자동 검사에서 구분할 것

- 실제 사용자 데이터와 분리하려면 `--storage-dir`과 `storage --dir`에 같은 임시 디렉터리를 준다. 저장소에는 점수·설정 등 서로 다른 키가 들어갈 수 있다.
- LAN 테스트는 `net demo` 또는 호스트·검색·접속 모두 `--local`을 사용한다. `examples/lan-rooms`의 테스트 모드는 루프백에 별도 방을 연다. 자동화 결과만으로 별도 기기에서 검색에 성공했다고 판정하지 않는다.
- `profile --project examples/observatory --out <새 폴더> --ram-dump --capture-frame 20`과 `dump pixel <폴더>/frame.ram 320 180 --json`으로 재질과 삼각형을 재현할 수 있다. 캡처는 초기화된 엔진 버퍼만 대상으로 한다. 같은 프로필의 `dump_id`와 덤프 지문이 맞는지 검사한다.
- 성능 변경은 같은 입력, 기기, 워밍업, 빌드 옵션으로 `--combined-gpu --no-inspection`을 붙여 측정한다. `./engine compare <전> <후> --json`에서 조건과 CPU·GPU p95, 프로세스 최고치를 함께 본다.
- 샘플 GLB를 바꾼 경우 [모델 가이드](docs/models.md)에 따라 `transit.rmodel`도 다시 만들고 `scripts/verify-tools.py`로 바이트와 실제 픽셀을 확인한다.

패키지 테스트와 물리 장치 테스트가 확인하는 범위는 [검증 기록](docs/verification.md)에 정리했다.
