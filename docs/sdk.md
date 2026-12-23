# Rust 게임 SDK

[Signal Run](../examples/signal-run/src/lib.rs)은 플레이어가 이동하며 네 레인의 표식을 받는 예제다. [Night Relay](../crates/game/src/session.rs)는 리듬 판정 때문에 오디오 출력 시계에 맞춰 직접 프레임을 진행하는 예제다. 두 게임이 같은 호스트, 그래픽과 오디오 API를 쓴다.

로비에서 시작할 때는 `./engine new my-lobby --template lan`을 사용한다. [LAN Rooms](../examples/lan-rooms/src/lib.rs)의 서버 검색과 접속, 에코 처리를 독립된 Rust 프로젝트에 복사하고 게임 ID와 테스트 입력을 설정한다. [네트워크 가이드](network.md)에서 호환되는 호스트 실행 방법을 확인할 수 있다.

## 처음 수정할 곳

```sh
./engine new orbit --template rust --render 3d --audio spatial
./engine validate --project orbit
./engine test --project orbit --json
./engine run --project orbit
```

1. `orbit/src/lib.rs`의 `create`에서 월드, 컴포넌트, 믹서와 선택적 캔버스를 만든다. `Runtime::new`의 반환값은 게임 스레드가 쓰는 런타임과 별도 스레드에서 쓸 수 있는 `AudioRenderer`다.
2. `Game::tick`에서 규칙을 바꾼다. `Tick::index`는 1부터 시작하고 `sample`은 해당 틱 끝의 48kHz 위치다. `buttons`에는 누름·유지·해제 상태가 들어 있다. 한 틱 안의 순서와 시각이 필요하면 `events`를 확인한다.
3. `Game::prepare_render`에서 시간 보간값 `alpha`와 읽기 전용 월드를 이용해 3D 정점을 준비한다. `Game::picture`로 장면을 빌려주고 `draw`에서 UI를 그린다. 그림을 그릴 때 게임 규칙이나 판정용 난수를 진행시키지 않는다.
4. `src/main.rs`의 `engine::testing::command`에 전달하는 관찰 함수가 테스트에 공개할 JSON 필드를 정한다. 입력과 검사는 `replays/basic.json`에 둔다.
5. `cargo test --manifest-path orbit/Cargo.toml --lib`로 게임 자체 테스트를 돌린다. Switch 진입점은 `engine::switch_entry!`와 Rust 정적 라이브러리를 사용한다. 템플릿을 옮긴 뒤 엔진의 위치가 바뀌면 Cargo.toml에 있는 두 SDK 경로를 함께 수정한다.

### 시뮬레이션과 월드

`World::spawn`은 인덱스와 세대 번호가 들어 있는 `Entity`를 만든다. `despawn`하면 해당 컴포넌트가 제거된다. 재사용한 슬롯에 예전 핸들로 접근할 수 없다. `insert`, `get`, `get_mut`, `remove`로 타입별 컴포넌트를 다룬다. `each_mut`은 한 타입을 순회하고 `join::<A, B>`는 같은 엔티티의 A를 읽으며 B를 갱신한다. `Schedule::add` 순서가 실행 순서다.

```rust
use engine::world::World;

#[derive(Debug)]
struct Velocity(f32);
#[derive(Debug)]
struct Position(f32);

let mut world = World::default();
let player = world.spawn();
world.insert(player, Velocity(120.0)).unwrap();
world.insert(player, Position(0.0)).unwrap();
world.join::<Velocity, Position>(|_, v, p| p.0 += v.0 / 60.0);
assert_eq!(world.get::<Position>(player).unwrap().0, 2.0);
```

헤드리스 실행에서는 `Runtime::new`의 마지막 인수를 `None`으로 둔다. 3D 전용 게임에서 UI 버퍼 없이 장면만 출력하려면 `set_rendering(true)`를 호출한다. 화면 주기와 다른 시간축이 필요한 게임은 `host::Application`의 `update`와 `picture`를 직접 구현할 수 있다.

## 그래픽

**2D**는 `graphics::Canvas`의 RGBA8 직선 알파 버퍼에 그린다. `paint` 안에서 `DrawList`에 직사각형, `sprite`, `image`, `tiles`, `text`를 쌓는다. `clipped`는 사각 마스크를 중첩할 수 있다. 레이어 안의 그리기 순서는 유지한다. Zig가 배치를 처리하고 호스트가 가까운 픽셀을 선택해 확대한다. `Atlas::animation`은 프레임 번호로 셀을 선택한다.

기본 글꼴은 5×7 영문·숫자·일부 기호, 현대 한글 완성형 11,172자와 호환 자모를 지원한다. 한글은 17×17 비트맵을 조합한다. `text_width`와 `fit_text`는 한글 최소 폭과 혼합 문자열을 반영한다. 여기서 지원하지 않는 문자는 물음표가 된다. 복잡한 문자 조판이나 범용 시스템 글꼴 로딩은 제공하지 않는다.

**3D**는 [scene](../crates/scene/README.md)의 카메라, 메시, 스키닝, 애니메이션, 프러스텀 컬링과 LOD를 쓴다. `SceneBuilder::begin`에 카메라와 방향광을 주고 `set_point_lights`로 반경이 있는 점광원 두 개를 설정할 수 있다. GGX 기반 전방 셰이딩, 반구 환경광, 방향광의 3×3 PCF 그림자, 톤 매핑과 재질 텍스처를 처리한다. UI는 마지막에 합성된다.

한 프레임에 기본색·거칠기, 노멀·금속성, 선택적 발광·불투명도 맵을 포함한 `SurfaceMaps` 한 묶음을 공유한다. 아틀라스는 메시 파트별 재질과 반복·클램프를 지원한다. AO가 있으면 양의 접선 노멀 Z를 XY에서 재구성하고 B에 저장한 주변광 가시도를 간접광에 적용한다. `Environment`로 파노라마 반사광을 더한다. 예제 무대의 그림자 맵 한 변은 품질별 256, 512, 1024픽셀이다.

[Observatory](../examples/observatory/src/lib.rs)는 `ModelAsset`의 인스턴스를 만들어 셰이프 키와 관절을 함께 재생하고 HUD를 그린다. [모델·애니메이션·HDR](models.md)에서 `engine::animation::Clip<T>`, 스프라이트 시퀀스와 3D 애니메이터의 사용법을 확인할 수 있다.

`PhysicsWorld`는 유한 구간 레이와 정적 박스에 대한 이동 AABB 충돌, 미끄러짐을 지원한다. 충돌 검사를 고정 틱에서 실행한다. 음원 가림과 렌더링에 같은 벽의 경계를 사용한 예제는 `Stage::speaker`에 있다.

## 오디오

`Mixer::new(Profile)`에 프로필을 선택하고 `add_clip`으로 미리 디코드한 48kHz 스테레오 f32 효과음을 등록한다. `split` 이후에는 게임 스레드의 `AudioControl`만 명령을 보내고 오디오 스레드의 `AudioRenderer`만 믹싱한다. 콜백에서 파일을 열거나 새 버퍼를 할당하지 않는다.

| 프로필 | 사용 API와 동작 |
|---|---|
| Basic | `write_music`, `schedule`, `set_bus`로 BGM과 효과음의 시점·볼륨·패닝 제어 |
| Spatial | `Listener::trace`로 거리, 방향, 장애물 계산. `set_emitter`로 개별 음원 상태를 보내고 `schedule_at`으로 예약. 가림 변화는 믹서가 부드럽게 보간 |
| Rhythm | 출력 시계와 예약 재생에 집중. 게임 스레드에서 BGM 링을 미리 채우고 공간 효과를 우회 |

음악 링은 8,192프레임이다. 32개 클립, 64개 동시 음성, 명령 256개, 공간 음원 슬롯 16개를 사용한다. 쓰기 및 예약 결과를 검사한다. 한 번에 들어가지 않은 음악은 소비가 진행된 뒤 이어서 보낸다. `playback()`은 출력 예정 시각을 샘플 번호와 연결한다. 일시정지와 장치 교체 시 폐기한 큐의 끝을 재생 위치로 오인하지 않도록 [세션](../crates/game/src/session.rs)과 [음악 공급부](../crates/game/src/music.rs)가 기준점을 재설정한다.

`--only-2d` 리듬 패키지 또는 Rust 템플릿에서 `spatial` 기능을 끈 빌드는 Zig의 공간 DSP를 제외한다. Rust 프로젝트는 Cargo 기능 `stage`, `spatial`, `rhythm`과 `package.metadata.relay.only_2d`를 확인한다. 3D를 켜면 Switch 셰이더도 포함하도록 `only_2d = false`를 둔다.

## 메모리와 수명

- `Budget::adaptive`는 물리 메모리 절반과 8GiB 중 작은 값을 상한으로 정한다. 기기 정보를 알 수 없으면 2,048MiB로 시작한다. 명시한 `budget_mib`는 고정 상한이다. Switch에서는 사용 가능한 힙 크기로 한 번 더 제한한다.
- 기본 안전 여유는 3/16이다. `Cache<T>`는 바이트 단위 LRU이고 필수 항목을 고정할 수 있다. 경고 시 캐시 목표를 절반으로, 심각한 압박에서는 0으로 낮춘다. 여유가 5회 연속 확인될 때만 상한을 단계적으로 늘린다. Night Relay는 1초 간격으로 표본을 읽고 사용하지 않는 배경과 장면을 반환한다.
- `FrameArena`는 프레임마다 초기화할 수 있는 임시 버퍼다. `Jobs::for_each_chunk`는 데스크톱에서 최대 8개의 작업자로 분할하고 프리스탠딩 환경에서는 호출 스레드에서 순서대로 처리한다.
- [호스트 ABI 6](../include/engine_host.h)의 64비트 크기는 EngineVertex 112, EngineScene 272, EngineFrame 376, EngineOptions 88, EngineStats 104, EngineSample 192바이트다. 호스트는 다음 `update` 전에 게임이 빌려준 그림과 정점을 소비하거나 복사한다. `will_present`가 거짓이면 입력과 오디오를 진행하고 표본을 새로 만들지 않는다. 오디오 컨텍스트는 별도로 유지하고 두 콜백을 정지한 뒤 제어를 반환한다.
- 메모리 상한 검사, 추정 작업 집합, 실제 프로세스·GPU 표본은 서로 역할이 다르다. 공유 메모리의 프로세스 값과 GPU 값을 합산해 사용량을 계산하지 않는다. 외부 Rust 게임이 직접 할당한 메모리를 강제로 회수하지는 않는다.

## 게임별 서비스

- [LAN 로비와 전용 서버](network.md)는 `Browser::listen`, `Session::host`, `Session::join`과 `Session::connect`를 조합한다. `examples/lan-rooms`는 호스트, 방 목록과 에코 요청을 구현한다.
- [저장소](storage.md)는 `Storage::open`으로 게임 전용 공간을 열고 키와 바이트를 저장한다. 테스트에는 `memory` 또는 `directory`를 사용한다.
- [성능과 버퍼 검사](profiling.md)는 `Game::zones`, `Game::profile`, `TrackedAllocator`에서 게임이 제공하는 정보를 호스트 표본과 같은 프레임에 결합한다.
