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
2. `Game::tick`에서 규칙을 바꾼다. `Tick::index`는 1부터 시작하고 `sample`은 해당 틱 끝의 48kHz 위치다. `buttons`에는 누름·유지·해제 상태가 들어 있다. 느린 프레임이나 멈춤 뒤에는 한 번에 최대 4틱만 따라잡고 남은 시간은 건너뛴다. 그만큼 `sample`이 실제 시간보다 뒤처지므로 음악에 맞추는 게임은 `audio.playback()`을 읽는다. `Runtime::set_max_catch_up`으로 상한을 바꾸거나 `None`으로 끈다. 한 틱 안의 순서와 시각이 필요하면 `events`를 확인한다.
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

도형은 안티앨리어싱되며 좌표와 굵기에 소수를 쓸 수 있다.

```rust
use engine::graphics::{rgba, DrawList, Flip, Rect, Texture, WHITE};

fn shapes<'a>(d: &mut DrawList<'_, 'a>, art: Texture<'a>, angle: f32) {
    let color = rgba(255, 200, 60, 255);
    d.line((10.0, 10.0), (200.0, 80.5), 3.0, color); // 끝이 둥근 선
    d.polyline(&[(0.0, 0.0), (20.0, 8.0), (30.0, 30.0)], 2.0, color);
    d.circle((64.0, 64.0), 20.0, color);
    d.ring((64.0, 64.0), 30.0, 2.0, color); // 반지름 안쪽으로 굵기 2
    d.round_rect((120.0, 60.0), (80.0, 40.0), 8.0, 0.3, color); // 중심, 크기, 모서리, 각도
    d.round_rect_outline((120.0, 60.0), (80.0, 40.0), 0.0, 0.0, 1.0, color);
    d.triangle([(0.0, 90.0), (40.0, 100.0), (5.0, 130.0)], color);
    d.polygon(&[(50.0, 90.0), (90.0, 95.0), (80.0, 130.0), (55.0, 120.0)], color); // 볼록 다각형
    // pivot (16, 16)은 dest 모서리에서 잰 회전 중심이다.
    let dest = Rect::new(200, 100, 32, 32);
    d.sprite_rotated(art, art.bounds(), dest, angle, (16.0, 16.0), WHITE, Flip::None);
}
```

각도는 라디안이고 화면에서 시계 방향이며 1/65536 바퀴 단위로 반올림한다. 회전 스프라이트는 bilinear로 읽고 축소용 mipmap은 큰 이미지의 Metal 경로에서만 쓴다. 따라서 절반 이하로 줄여 돌리면 계단이 보일 수 있다. 위치의 중심은 반 픽셀 단위다. 반투명 `polyline`은 이음매가 겹쳐 진해진다. 오목 다각형은 지원하지 않는다.

`DrawList::text`는 엔진에 내장된 [나눔고딕 Bold](https://github.com/google/fonts/tree/main/ofl/nanumgothic)의 윤곽선을 안티앨리어싱해 그린다. 현대 한글 완성형 11,172자와 영문 대소문자를 함께 쓸 수 있다. 글자마다 폭이 다르므로 가운데 정렬에는 `text_width`, 한 줄에 들어갈 문자열을 고를 때는 `fit_text`를 사용한다. `Canvas::scaled(640, 360, 2)`로 만들면 그리기 좌표는 640×360으로 유지하면서 1280×720 버퍼에 글자를 그린다.

글꼴의 [저작권 및 SIL Open Font License 1.1 원문](../crates/engine/fonts/OFL.txt)은 Mac 앱의 `Contents/Resources`, Switch NRO의 RomFS와 SD 카드용 ZIP의 `switch` 폴더에 `NanumGothic-OFL.txt`로 포함된다.

**3D**는 [scene](../crates/scene/README.md)의 카메라, 메시, 스키닝, 애니메이션, 프러스텀 컬링과 LOD를 쓴다. `SceneBuilder::begin`에 카메라와 방향광을 주고 `set_point_lights`로 반경이 있는 점광원 두 개를 설정할 수 있다. GGX 기반 전방 셰이딩, 반구 환경광, 방향광의 3×3 PCF 그림자, 톤 매핑과 재질 텍스처를 처리한다. UI는 마지막에 합성된다.

한 프레임에 기본색·거칠기, 노멀·금속성, 선택적 발광·불투명도 맵을 포함한 `SurfaceMaps` 한 묶음을 공유한다. 아틀라스는 메시 파트별 재질과 반복·클램프를 지원한다. AO가 있으면 양의 접선 노멀 Z를 XY에서 재구성하고 B에 저장한 주변광 가시도를 간접광에 적용한다. `Environment`로 파노라마 반사광을 더한다. 예제 무대의 그림자 맵 한 변은 품질별 256, 512, 1024픽셀이다.

[Observatory](../examples/observatory/src/lib.rs)는 `ModelAsset`의 인스턴스를 만들어 셰이프 키와 관절을 함께 재생하고 HUD를 그린다. [모델·애니메이션·HDR](models.md)에서 `engine::animation::Clip<T>`, 스프라이트 시퀀스와 3D 애니메이터의 사용법을 확인할 수 있다.

`PhysicsWorld`는 강체, 관절, 여러 도형의 질의, 캡슐 캐릭터와 전투 판정을 지원한다. 기존 정적 박스 레이와 이동 AABB도 그대로 쓸 수 있다. 시뮬레이션과 충돌 검사는 고정 틱에서 실행한다. 사용법은 [물리](physics.md)에 있다. 음원 가림과 렌더링에 같은 벽의 경계를 사용한 예제는 `Stage::speaker`에 있다.

## 빛과 후광

`Picture::effects`에 `scene::Effect` 목록을 넣으면 3D 장면과 UI 사이에 부드러운 빛을 그린다. `Effect::glow`는 카메라를 향한 원, `Effect::line`은 선이다. 월드 좌표와 월드 단위 반지름을 쓰고, 앞을 가린 물체 뒤에서는 `softness` 거리에 걸쳐 옅어진다. `opacity`가 0이면 빛을 더하고 1이면 색을 덮는다. 톤 매핑이 끝난 화면에 섞으므로 `color`는 sRGB다.

현재 macOS와 Windows가 그린다. 웹과 Switch는 목록을 무시하므로 `engine::host::EFFECTS`가 거짓이면 게임이 캔버스 등에 직접 그려야 한다. 캔버스에 큰 빛을 칠하는 비용은 창의 픽셀 수에 비례하므로 `EFFECTS`가 참일 때는 이 목록을 쓴다. CPU 검사 화면, 프레임 덤프와 Windows의 오프스크린 캡처에는 효과가 나오지 않는다.

## 정점이 많은 장면

macOS와 Windows는 정점을 384개씩 묶어 카메라와 그림자 범위를 벗어난 묶음을 그리지 않는다. 게임이 따로 할 일은 없지만, 가까이 있는 삼각형을 이어서 넣을수록 더 많이 건너뛴다.

지형처럼 매 프레임 같은 정점은 `Picture::world` 정점 목록의 맨 앞에 모으고 `Picture::fixed`에 개수와 키를 넣는다. 렌더러는 이 부분을 GPU에 남겨 두고 나머지만 업로드한다. 그중 하나라도 바꾸면 키도 바꿔야 한다. 키가 그대로면 이전 모양이 계속 보인다.

```rust,ignore
use engine::host::Picture;
use engine::scene::{EngineScene, EngineVertex, FixedVertices};

fn picture<'a>(scene: &'a EngineScene, vertices: &'a [EngineVertex], terrain: usize) -> Picture<'a> {
    Picture {
        world: Some((scene, vertices)),
        fixed: Some(FixedVertices { key: 1, count: terrain }),
        ..Default::default()
    }
}
```

`SurfaceMaps`에 aux 맵이 없으면 픽셀을 버리지 않는 셰이더를 써서 가려진 픽셀의 조명 계산을 줄인다. 투명한 구멍이 필요한 장면에만 aux 맵을 넣는다.

## 안티앨리어싱

게임의 그래픽 프리셋과 독립적으로 3D 장면의 안티앨리어싱을 바꿀 수 있다. `3d` 기능이 켜진 게임은 시작할 때 `app.world`에서, 실행 중에는 `Game::tick`에 전달된 `world`에서 호출한다. 다음 렌더링부터 적용되고 다시 호출할 때까지 유지된다.

```rust
# #[cfg(feature="3d")] {
use engine::{scene::AntiAliasing, world::World};
# let mut world = World::default();
world.set_anti_aliasing(AntiAliasing::Fxaa);
# assert_eq!(world.anti_aliasing_override(), Some(AntiAliasing::Fxaa));
# }
```

| 모드 | 처리 방식 |
|---|---|
| `Off` | 단일 샘플로 렌더링한다. 후처리를 생략한다. |
| `Fxaa` | 3D 화면의 밝기 차이를 분석해 경계 방향으로 색을 섞는다. 가는 무늬가 부드러워질 수 있다. |
| `Msaa2x` | 픽셀당 두 샘플로 삼각형 경계를 처리한다. |
| `Msaa4x` | 픽셀당 네 샘플을 사용한다. 2×보다 색상과 깊이 버퍼가 더 크다. |

Mac Metal과 Switch deko3d에서 지원한다. Metal은 요청한 샘플 수를 지원하지 않으면 FXAA를 적용한다. 2D 전용 화면, HUD와 글자에는 이 필터를 적용하지 않는다. 디버그 뷰와 CPU 참조 렌더러는 단일 샘플을 유지한다.

`world.anti_aliasing_override()`는 요청한 설정을 돌려준다. `world.clear_anti_aliasing_override()`를 호출하면 장면별 설정을 다시 사용한다. 직접 프레임을 구성하는 코드는 `SceneBuilder::set_anti_aliasing` 또는 `EngineScene::set_anti_aliasing`을 쓴다. 빌더는 `begin` 이후에도 설정을 유지한다. 생성 직후의 기본값은 `Off`다.

[Alpine](../examples/alpine/src/lib.rs)은 4×로 시작한다. Space로 물결을 멈추고 W를 누르면 끄기 → FXAA → 2× → 4× 순서로 전환한다. Switch는 −와 ZL을 사용한다. Mac에서 Alpine 앱을 빌드한 뒤 `python3 scripts/verify-aa.py`를 실행하면 [전환 리플레이](../examples/alpine/replays/aa.json)의 동일 시점별 캡처를 비교할 수 있다.

## 창 크기에 맞춰 UI 배치하기

[UI Gallery](../examples/ui-gallery/src/lib.rs)는 배경 위에 제목을 고정하고, 아래 버튼은 여유 폭에 맞춰 늘리거나 다음 줄로 넘긴다. `./engine run --project examples/ui-gallery`로 연 다음 창 너비를 줄여 본다.

![UI Gallery의 풍경 편집 화면](preview/gallery.png)

```rust
use engine::ui::{Ui, Style};
use engine::host::UiInput;

let mut ui = Ui::new();
let root = ui.root();
ui.set_style(root, Style::row().padding(12).gap(8).wrap());
for (id, label) in [(1, "구름"), (2, "숲"), (3, "물결")] {
    ui.button(root, id, label, Style::default().size(96, 36).grow(1.).font(2));
}
let badge = ui.label(root, "PREVIEW", Style::default().fixed(12, 138, 80, 20));
ui.layout(320, 180);
ui.focus(1);
assert_eq!(ui.input(UiInput::Activate), Some(1));
assert_eq!(ui.bounds(badge).x, 12);
```

1. 게임 생성 시 `Canvas::scaled(640, 360, 2)`를 만들고 같은 배율로 `app.enable_ui(2)`를 호출한다. 네이티브 실행에는 `host::Options { ui: true, ..Default::default() }`를 쓴다. 헤드리스 모드에는 캔버스가 필요 없다.
2. `Game::tick`에서 `t.ui`를 순서대로 순회한다. `UiInput::Resize {width, height}`는 논리 단위다. 크기나 문구, 스타일이 바뀌면 `ui.layout(width.into(), height.into())`을 호출한다. `fixed`는 부모의 왼쪽 위를 기준으로 하며 Flex 공간을 차지하지 않는다. 부모 밖의 영역은 표시와 클릭에서 모두 제외된다.
3. 다른 입력은 `ui.input(event)`에 넘긴다. 반환된 버튼 ID로 게임 상태를 바꾼다. 마우스와 터치는 같은 버튼 안에서 누르고 놓아야 한다. 입력 좌표는 왼쪽 위부터 각 축 0~65535이며 마우스 ID는 0이다. Switch는 최대 10개의 터치를 구분한다. 방향 이동은 현재 배치에서 다음 버튼을 고르고 A로 실행한다. Mac은 방향키와 게임패드를 지원하며 예제는 Enter도 처리한다.
4. `Game::draw`에서 `canvas.paint(|d| ui.draw(d))`를 호출한다. 직접 그리는 장식에는 `ui.bounds(node)`를 쓴다. 이벤트를 직접 재현하는 테스트는 [예제 테스트](../examples/ui-gallery/src/lib.rs)를 참고한다.

## 매핑된 게임 입력 기록

SDK 리플레이의 버전 1은 기존 버튼 이름과 `down` 값을 사용한다. 버전 2는 각 이벤트에 48kHz 시간의 `sample`, 게임에서 지정한 정수 `action` ID, 정규화된 정수 `value`를 사용한다. 범위는 −32767~32767이며, 디지털 버튼을 누르면 32767, 놓으면 0이다. 마우스 상대 이동도 액션으로 매핑해 기록할 수 있다. 메뉴와 플레이의 컨텍스트 전환은 게임 상태가 결정한다.

1. `Game::tick`에서 `mapper.update_tick(t.physical, t.replayed_actions)`로 입력을 갱신한다. `Game::action_changes`는 `mapper.changes()`를 돌려준다.
2. 게임이 시작되기 전에 `app.start_action_recording()`을 호출한다. 실행이 끝나면 `testing::write_action_recording(path, seed, &mut app)`으로 파일을 저장한다. 틱별 관찰값을 추가하려면 `Trace::from_recording`에 `checks`를 전달한다.
3. 같은 초기 설정과 체크포인트로 `./engine replay <파일> --project <폴더> --json`을 실행해 `state`, `checks`, `passed`를 확인한다.

## 난수

`engine::random::Rng`는 시드가 같으면 모든 플랫폼에서 같은 결과를 낸다. `rng.next_u64() % n`은 작은 수가 조금 더 자주 나오므로 쓰지 않는다. `range`, `below`, `pick`, `weighted`, `shuffle`은 남는 값을 버리고 다시 뽑아 이 치우침(modulo bias)을 없앤다.

```rust
use engine::random::Rng;

let mut rng = Rng::new(42);
let dice = rng.range(1..=6);
let angle = rng.range_f32(0.0, 6.28);
let critical = rng.chance(0.15);
let enemy = rng.pick(&["slime", "bat"]);
let loot = rng.weighted(&[70, 25, 5]); // 70%, 25%, 5%
let mut deck = [1, 2, 3, 4];
rng.shuffle(&mut deck);
```

- 게임을 시작할 때 `engine::random::seed()`로 시드를 한 번 만들고, 리플레이에서는 기록된 시드를 쓴다.
- 화면 효과에는 `rng.fork()`로 나눈 난수를 쓴다. 효과를 바꿔도 게임 규칙의 난수가 달라지지 않는다.
- `rng.state()`를 저장하고 `Rng::new(state)`로 불러오면 이어서 뽑는다.
- 빈 범위를 주면 패닉한다. 비밀번호나 토큰처럼 예측되면 안 되는 값에는 쓰지 않는다.

## 숫자 키패드 입력

Windows와 macOS에서 `Game::cursor()`를 구현하면 활성 게임 창의 커서를 선택할 수 있다. `Application`을 직접 구현하는 경우에는 `Application::cursor()`를 사용한다. 기본값은 `Cursor::Arrow`이며 `Hand`, `IBeam`, `Crosshair`, `ResizeHorizontal`, `ResizeVertical`, `Hidden`을 선택할 수 있다. [UI Gallery](../examples/ui-gallery/src/lib.rs)는 `Ui::hovered()`로 버튼 위에 손 모양을 표시한다.

`Game::pointer_captured()`는 실행 중 마우스 고정을 제어한다. `ui`와 `mouse_look`을 켠 창에서 `false`를 반환하면 커서가 풀리고 `UiInput::Pointer` 이벤트를 받는다. 기본값인 `true`를 반환하면 활성 게임 창에서 포인터를 고정하고 `UiInput::Look` 이벤트를 받는다.

`host::Options { keypad: true, ..Default::default() }`로 실행하면 레인 키 대신 `Action::Digit0`~`Digit9`, `Control`, `MoveUp`·`MoveLeft`·`MoveDown`·`MoveRight`(WASD), `TurnLeft`·`TurnRight`(Q/E)를 받는다. F와 `~`(1 왼쪽 키)는 `ToggleWall`이다. `Control`을 누른 동안에도 숫자가 전달된다. 순서가 중요하면 `Tick::events`를 읽고 `Action::digit()`으로 숫자를 꺼낸다. 앱이 비활성화되면 해제 이벤트 없이 `Buttons`가 초기화되므로 `held(Action::Control)`도 확인한다. `ui: true, mouse_look: true`를 함께 주면 창이 활성화된 동안 포인터를 숨겨 고정하고 상대 이동량을 `UiInput::Look`으로 보낸다. 앱을 전환하거나 끝내면 포인터를 돌려준다. Windows와 macOS에서 지원한다. 키패드가 없는 Mac에서는 `,` `kl;` `iop` `890`이 `0` `123` `456` `789`다. [combine-magic-mvp](../../combine-magic-mvp/README.md)와 [sword-mvp](../../sword-mvp/README.md)가 이 입력을 쓴다.

## 마우스와 터치 좌표

`Game::physical_input()`이 `true`인 게임은 `ui` 설정 없이 `Tick::physical`에서 마우스와 터치를 받는다. 메뉴처럼 커서가 필요한 화면에서는 `pointer_captured()`가 `false`를 돌려주어야 한다.

| 이벤트 | 내용 | 전달 조건 |
|---|---|---|
| `PhysicalInput::Pointer { x: i32, y: i32 }` | 커서의 절대 위치 | `pointer_captured() == false`, 값이 바뀔 때 |
| `PhysicalInput::PointerLeft` | 커서가 게임 화면 밖(레터박스 포함) | 위와 같음 |
| `PhysicalInput::Wheel { x: i32, y: i32 }` | 휠·트랙패드 스크롤 | 캡처를 풀었고 커서가 게임 화면 위 |
| `PhysicalInput::Value { control: Control::MouseButton(n), .. }` | `n`은 0 왼쪽, 1 오른쪽, 2 가운데. 값은 `FULL_SCALE` 또는 0 | 캡처 여부와 무관 |
| `PhysicalInput::Touch { id: u8, phase: PointerPhase, x, y }` | 손가락이나 펜 하나 | 캡처 여부와 무관 |

좌표는 `render_resolution()` 기준이며 왼쪽 위가 `(0, 0)`이다. 1920×1080이면 `x`는 0..=1919, `y`는 0..=1079다. 창 크기, 레터박스, Retina·DPI 배율은 호스트가 변환한다. `render_resolution()`이 `None`이면 캔버스의 논리 크기를 쓴다. 캔버스를 다른 크기로 만들었다면 게임에서 비율을 맞춘다.

커서가 가만히 있어도 캡처를 풀거나 화면 크기가 바뀌면 현재 위치를 다시 보낸다. 버튼 이벤트 앞에는 그 클릭의 위치가 온다. 버튼은 레터박스에서 눌러도 전달되므로, `PointerLeft` 상태의 클릭은 게임에서 무시한다.

휠은 한 칸이 `actions::WHEEL_NOTCH`(120)다. `y`가 양수면 아래(목록의 뒤쪽), `x`가 양수면 오른쪽이다. 운영체제의 스크롤 방향 설정을 따른다. 트랙패드는 120보다 작은 값을 여러 번 보내므로 누적해서 쓴다. macOS와 브라우저의 가속 설정에 따라 한 번에 여러 칸이 올 수 있다.

터치의 `id`는 `Down`부터 `Up`이나 `Cancel`까지 같다. 터치는 게임 화면 안에서 시작해야 하며, 밖으로 나가면 좌표를 가장자리에 고정한다. `PhysicalInput::Reset`을 받으면 추가 이벤트 없이 모든 접촉과 커서 상태를 버린다. 터치는 `Pointer`, `MouseButton`, `Wheel`을 만들지 않으므로 터치도 지원할 메뉴는 `Touch`를 따로 처리한다.

| 플랫폼 | 커서·휠 | 터치 |
|---|---|---|
| macOS | 지원 | 터치 화면 없음 |
| Windows | 지원 | 지원. 펜도 터치로 보낸다 |
| 웹 | 지원 | 지원. 펜도 터치로 보낸다 |
| Switch | 없음 | 지원(최대 10개) |

가상 실행(`offscreen`)과 액션 리플레이에는 이 이벤트가 없다. `ActionMapper`는 `Pointer`, `PointerLeft`, `Wheel`, `Touch`를 무시하고 기록하지 않는다. `ui`를 함께 켠 게임은 기존 `UiInput::Pointer`도 계속 받는다.

```rust
use engine::actions::{Control, PhysicalInput, WHEEL_NOTCH};

#[derive(Default)]
struct Menu {
    cursor: Option<(i32, i32)>,
    scrolled: i32,
}

impl Menu {
    fn input(&mut self, input: PhysicalInput) {
        match input {
            PhysicalInput::Pointer { x, y } => self.cursor = Some((x, y)),
            PhysicalInput::PointerLeft | PhysicalInput::Reset => self.cursor = None,
            PhysicalInput::Wheel { y, .. } => self.scrolled += y,
            PhysicalInput::Value { control: Control::MouseButton(0), value, .. } if value != 0 => {
                if let Some((_x, _y)) = self.cursor {
                    // 여기서 항목을 고른다.
                }
            }
            _ => {}
        }
    }

    /// 쌓인 스크롤에서 온전한 칸만 꺼낸다.
    fn steps(&mut self) -> i32 {
        let steps = self.scrolled / WHEEL_NOTCH;
        self.scrolled %= WHEEL_NOTCH;
        steps
    }
}
```

## 오디오

`Mixer::new(Profile)`에 프로필을 선택하고 `add_clip`으로 미리 디코드한 48kHz 스테레오 f32 효과음을 등록한다. `split` 이후에는 게임 스레드의 `AudioControl`만 명령을 보내고 오디오 스레드의 `AudioRenderer`만 믹싱한다. 콜백에서 파일을 열거나 새 버퍼를 할당하지 않는다.

| 프로필 | 사용 API와 동작 |
|---|---|
| Basic | `write_music`, `schedule`, `set_bus`로 BGM과 효과음의 시점·볼륨·패닝 제어 |
| Spatial | `Listener::trace`로 거리, 방향, 장애물 계산. `set_emitter`로 개별 음원 상태를 보내고 `schedule_at`으로 예약. 가림 변화는 믹서가 부드럽게 보간 |
| Rhythm | 출력 시계와 예약 재생에 집중. 게임 스레드에서 BGM 링을 미리 채우고 공간 효과를 우회 |

음악 링은 8,192프레임이다. `split` 전에 등록하는 클립 32개, 실행 중에 올리는 클립 8,192개, 동시 음성 256개, 명령 1,024개, 공간 음원 슬롯 16개를 사용한다. 쓰기 및 예약 결과를 검사한다. 한 번에 들어가지 않은 음악은 소비가 진행된 뒤 이어서 보낸다. `playback()`은 출력 예정 시각을 샘플 번호와 연결한다. 지금 들리는 샘플은 `audio.playback()`의 `sample_at(time.time_ns)`로 구한다. `Playback::sample`은 선행 버퍼와 출력 지연만큼 앞선다. 일시정지와 장치 교체 시 폐기한 큐의 끝을 재생 위치로 오인하지 않도록 [세션](../crates/game/src/session.rs)과 [음악 공급부](../crates/game/src/music.rs)가 기준점을 재설정한다.

### 실행 중에 클립 올리기

곡마다 바뀌는 키음처럼 미리 알 수 없는 소리는 `split` 뒤에 `AudioControl`로 올린다. 오디오 콜백은 할당하거나 잠그지 않는다.

```rust
use engine::audio::{AudioControl, Bus, ClipId};

// 로딩 중에 올린다. pcm은 48 kHz 스테레오 f32다.
fn load(audio: &mut AudioControl, keys: Vec<Vec<f32>>) -> Vec<Option<ClipId>> {
    audio.unload_clips(); // 이전 곡에서 load_clip으로 올린 것 전부
    keys.into_iter().map(|pcm| audio.load_clip(pcm)).collect()
}

fn press(audio: &mut AudioControl, key: ClipId) {
    audio.schedule(key, 0, Bus::Effects, 1.0, 0.0); // 다음 오디오 블록의 첫 프레임부터
}
```

- **바로 재생:** 지난 샘플을 주면 가능한 한 빨리 시작하므로 `sample`에 0을 준다. 정해진 박자에 낼 소리는 그 곡 샘플을 준다.
- **동시 음성:** 울리는 것과 예약해 둔 것을 합쳐 256개다. 넘치면 가장 먼저 예약한, 울리고 있는 음성을 끊는다. 곡 전체를 한꺼번에 예약하지 말고 곧 낼 것만 예약한다.
- **해제:** `unload_clips`는 올린 클립의 음성을 다음 블록에서 멈추고 그 ID를 거부한다. `add_clip`으로 등록한 클립은 남는다. 메모리는 믹서가 해제를 확인한 뒤의 호출에서 반환한다. 해제 직후에 새로 올릴 수 있지만, 확인 전까지는 이전 클립도 8,192개 한도에 포함된다.
- **일시정지:** 음성과 음악이 그 자리에 멈췄다가 이어진다. 그동안 예약한 소리는 재개할 때 시작하므로, 일시정지 화면의 효과음은 `set_paused` 중에 들리지 않는다.
- **`reset`:** 울리는 음성과 예약, 음악을 모두 버린다. 올린 클립은 남는다.
- **웹:** 올린 클립은 AudioWorklet 메모리에도 복사되어 두 벌이 된다. 한 프레임에 많이 올리면 그때 오디오 스레드가 복사하느라 끊길 수 있으므로 로딩 중에 올린다.

`--only-2d` 리듬 패키지 또는 Rust 템플릿에서 `spatial` 기능을 끈 빌드는 Zig의 공간 DSP를 제외한다. Rust 프로젝트는 Cargo 기능 `stage`, `spatial`, `rhythm`과 `package.metadata.relay.only_2d`를 확인한다. 3D를 켜면 Switch 셰이더도 포함하도록 `only_2d = false`를 둔다.

## 메모리와 수명

- `Budget::adaptive`는 물리 메모리 절반과 8GiB 중 작은 값을 상한으로 정한다. 기기 정보를 알 수 없으면 2,048MiB로 시작한다. 명시한 `budget_mib`는 고정 상한이다. Switch에서는 사용 가능한 힙 크기로 한 번 더 제한한다.
- 기본 안전 여유는 3/16이다. `Cache<T>`는 바이트 단위 LRU이고 필수 항목을 고정할 수 있다. 경고 시 캐시 목표를 절반으로, 심각한 압박에서는 0으로 낮춘다. 여유가 5회 연속 확인될 때만 상한을 단계적으로 늘린다. Night Relay는 1초 간격으로 표본을 읽고 사용하지 않는 배경과 장면을 반환한다.
- `FrameArena`는 프레임마다 초기화할 수 있는 임시 버퍼다. `Jobs::for_each_chunk`는 데스크톱에서 최대 8개의 작업자로 분할하고 프리스탠딩 환경에서는 호출 스레드에서 순서대로 처리한다.
- [호스트 ABI 8](../include/engine_host.h)의 64비트 크기는 EngineVertex 112, EngineScene 272, EngineEffect 64, EngineFrame 392, EngineOptions 96, EngineStats 104, EngineSample 192바이트다. 호스트는 다음 `update` 전에 게임이 빌려준 그림과 정점을 소비하거나 복사한다. `will_present`가 거짓이면 입력과 오디오를 진행하고 표본을 새로 만들지 않는다. 오디오 컨텍스트는 별도로 유지하고 두 콜백을 정지한 뒤 제어를 반환한다.
- 메모리 상한 검사, 추정 작업 집합, 실제 프로세스·GPU 표본은 서로 역할이 다르다. 공유 메모리의 프로세스 값과 GPU 값을 합산해 사용량을 계산하지 않는다. 외부 Rust 게임이 직접 할당한 메모리를 강제로 회수하지는 않는다.

## 게임별 서비스

- [LAN 로비와 전용 서버](network.md)는 `Browser::listen`, `Session::host`, `Session::join`과 `Session::connect`를 조합한다. `examples/lan-rooms`는 호스트, 방 목록과 에코 요청을 구현한다.
- [저장소](storage.md)는 `Storage::open`으로 게임 전용 공간을 열고 키와 바이트를 저장한다. 테스트에는 `memory` 또는 `directory`를 사용한다.
- [성능과 버퍼 검사](profiling.md)는 `Game::zones`, `Game::profile`, `TrackedAllocator`에서 게임이 제공하는 정보를 호스트 표본과 같은 프레임에 결합한다.
