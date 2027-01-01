# 프로젝트와 자동화

루트에서 `./engine`을 사용한다. 프로젝트가 여러 개면 `--project 경로`를 명시한다. 리듬 프로젝트의 `engine.toml`과 독립 Rust 프로젝트의 `Cargo.toml`을 구분한다. 컴파일된 리듬 프로젝트는 `--pak 경로`로 직접 실행할 수 있다.

## 리듬 프로젝트

```toml
version = 1
title = "새벽 질주"
render = "3d"
audio = "spatial"
chart = "assets/chart.json"
volume = 0.75
offset_samples = 0

[assets]
background = "assets/sky.png"
music = "assets/song.wav"
model = "assets/crystal.glb"
environment = "assets/studio.hdr"

[display]
hdr = "auto"
exposure_ev = 0.0

[animation]
repeat = "loop"
speed = 1.0
```

2D 이미지의 WebP는 정지 이미지만 받는다(애니메이션 WebP는 거부). 법선과 A 채널의 물성값이 달라지지 않게 하려면 재질은 무손실 WebP로 저장한다. 투명 픽셀의 RGB까지 보존해야 한다(`cwebp -lossless -exact`).

`[assets]`의 각 항목은 선택 사항이다. 생략하면 샘플의 절차적 배경, 음악, 조형물, 재질을 사용한다. `albedo`와 `normal`을 직접 지정하면 가져온 모델의 재질 아틀라스를 덮어쓴다. 고정 메모리 상한은 `[assets]` 위에 `budget_mib = 512`처럼 적는다. CLI에서도 `--budget-mib`로 실험할 수 있다. 원본 파일은 최대 512MiB이며 모델과 그 참조는 각 128MiB, 합계 512MiB 이하다. 경로는 프로젝트 폴더 안을 가리켜야 한다.

| 파일 | 처리 |
|---|---|
| 배경 PNG·WebP | 한 변 최대 8,192픽셀. RGBA8 변환 후 단계별로 축소한다. Switch 프로필에서는 1280×720 범위에 들어올 때까지 먼저 축소 |
| 재질 PNG·WebP | 색상 RGB와 거칠기 A, 접선 공간 법선 RGB와 금속성 A. 두 장을 모두 줄 때 크기가 같아야 한다. 최대 한 변은 Mac 2,048, Switch 1,024픽셀 |
| WAV | 8~192kHz 모노 또는 스테레오를 48kHz 스테레오 f32로 변환. 채보 전체 길이를 포함해야 하며 최대 30분 |
| glTF·GLB | 여러 메시와 재질, 계층, 스키닝, 셰이프 키와 애니메이션. 정점 색상과 물성 지도를 포함해 [모델 안내](models.md)의 범위를 지원 |
| OBJ·MTL | 정적 메시, 그룹 및 재질 슬롯, 음수 인덱스, 기본색·물성·노멀·발광·마스크, 정점 색상 |
| HDR·EXR·JPEG·PNG·WebP | 반사와 간접광용 파노라마를 거칠기별로 미리 변환. `environment_resolution` 기본 128 |

### 패키지 용량 줄이기

패키지의 텍스처는 기본으로 압축하지 않은 RGBA8이다. 설치 용량을 줄이려면 항목을 골라 무손실 WebP로 저장한다.

```toml
[assets]
background = "assets/sky.png"
webp = ["background"]
```

`background`, `albedo`, `normal`, `aux`(모델의 보조 재질 지도)를 고를 수 있고, 목록에 없는 항목은 raw로 남는다. 밉마다 따로 저장하며 raw보다 작아지지 않는 밉은 raw 그대로 둔다.

압축 방식은 원본을 보고 정한다. 손실 WebP 원본은 원본 크기 밉에 파일 바이트를 그대로 넣고, 축소한 밉은 품질 90의 손실 WebP로 만든다. PNG와 무손실 WebP 원본은 모든 밉을 무손실로 저장한다.

게임 번들의 실행 파일에는 패키지에 WebP 항목이 있을 때만 디코더를 넣는다. 원본 가져오기와 인코더(`webp-tools` feature)는 게임 번들에 넣지 않는다.

게임은 불러올 때 CPU에서 한 번 풀어 메모리에 올린다. 디스크 용량만 줄고 실행 중 메모리는 같으며 로딩 시간은 늘 수 있다. Switch에서는 C 호스트가 devkitPro의 libwebp로 푼다(`scripts/arm64.sh`에 `ENGINE_WEBP=1`, make에 `WEBP=1`. `build --target switch`가 자동으로 넘긴다).

`build --target pak`은 `RELAYPK1` 헤더와 정렬한 디렉터리, 8바이트 경계로 정렬된 데이터가 들어 있는 파일을 쓴다. 디렉터리의 안정적인 이름 ID, 종류, 레벨, 크기, 오프셋과 내용 검사값은 [assets.rs](../crates/engine/src/assets.rs)에서 정의한다. `validate`는 전체 데이터와 예산을 확인한다. 스위치 RomFS와 데스크톱의 `--pak`은 시작할 때 필요한 밉만 읽는다. WAV를 변환할 때 1,024프레임마다 검사값을 기록하고 재생 중인 블록에서 확인한다. FNV 검사값은 파일 손상 탐지용이다.

## 채보와 시간

```json
{
  "version": 1,
  "name": "첫 박자",
  "artist": "Studio",
  "bpm": 120,
  "duration": 192000,
  "notes": [[48000, 0], [72000, 1], [96000, 2], [120000, 3]]
}
```

시간은 스테레오 한 쌍을 한 프레임으로 센 48kHz 샘플 수다. 48,000은 1초, 800은 한 틱이다. 노트는 `[곡 시작 후 샘플, 0~3 레인]` 쌍이며 시간순으로 정렬한다. 같은 레인의 같은 샘플을 중복할 수 없다. 마지막 노트 뒤에 4,800샘플 이상 남긴다. BPM은 30~300, 노트는 1~100,000개다.

오차가 1,440샘플 이하이면 Perfect 1,000점, 4,800샘플 이하이면 Good 500점이다. `offset_samples`는 판정 시 입력 위치에 더하며 ±24,000 안에서 지정한다. 예를 들어 10ms 늦게 들어오는 입력을 앞당기려면 −480을 준다. 새 기록은 이 보정값, 채보·음악 식별값과 엔진 버전을 보관한다. 리플레이에서 명시한 CLI 보정값이 기록보다 우선한다.

```sh
./engine autoplay --project my-song --seed 42 --out my-song/replays/new.json
./engine replay my-song/replays/new.json --project my-song --headless --json
./engine run --project my-song --record dist/human.json
./engine replay dist/human.json --project my-song --json
```

Mac에서 플레이하면 `~/Library/Application Support/Relay/<이름>/`의 [공통 저장소](storage.md)에서 `score` 키를 읽고 쓴다. 테스트·리플레이는 기본적으로 사용자 점수를 건드리지 않는다. 저장과 재시작을 검사할 때 양쪽에 같은 `--storage-dir 경로`를 준다. 이전 JSON 형식의 테스트 파일은 `--save 경로`를 쓴다.

## AI가 검사를 작성하는 순서

```sh
./engine schema project --json
./engine schema chart --json
./engine schema replay --json
./engine schema sdk-replay --json
./engine schema profile --json
./engine validate --target switch --budget-mib 2048 --json
./engine test --headless --seed 42 --ticks 3600 --json
```

`--json`을 붙이면 표준 출력으로 결과 객체 한 개를 받는다. 종료 코드 0은 요청 범위의 성공, 1은 실행·검증 실패, 2는 CLI 인자 오류다. 전체 통과를 요구할 때는 `passed`와 `complete`가 모두 참인지 확인한다. `--ticks`로 시나리오보다 짧게 실행한 결과에는 `validation_scope = "prefix"`와 `complete = false`가 붙는다. `--capture-frame`은 첫 프레임을 0으로 세며 캡처 후에도 전체 스크립트를 검증한다.

리듬 리플레이는 [perfect.json](../examples/night-relay/replays/perfect.json)처럼 가상 시간의 `sample`마다 동작을 전달하고 같은 시각의 입력을 모두 처리한 뒤 상태를 확인한다. `song_sample`은 타이틀·곡 선택·일시정지 시간을 제외한다. 시작과 종료 화면, 점수, 콤보, 벽 상태처럼 필요한 필드만 지정한다. 실패한 첫 시점의 `failure.tick`, `failure.sample`, `field`, `expected`, `actual`을 확인한다.

```sh
./engine replay examples/night-relay/replays/perfect.json --offscreen --capture-frame 412 --capture dist/play.png --storage-dir dist/test-store --json
./engine replay examples/night-relay/replays/restart.json --offscreen --storage-dir dist/test-store --json
./engine replay examples/night-relay/replays/wall.json --render 3d --audio spatial --wav dist/wall.wav --json
./engine replay examples/night-relay/replays/transitions.json --offscreen --audio spatial --json
```

헤드리스 실행은 창이나 출력 장치를 열지 않는다. 리듬 프로젝트에서 `--capture`만 주면 CPU로 지정한 프레임을 그린다. `--offscreen`은 Mac에서 Metal을 사용한다. `--hide-ui`는 3D 무대만 관찰할 때 유용하다. `--wav`는 가상 시계의 스테레오 f32 PCM을 저장한다. `test --device`는 실제 Mac 출력 장치와 화면 콜백을 사용하며 무음으로 자동 입력을 기록한다.

### 독립 Rust 프로젝트

[기본 SDK 기록](../examples/signal-run/replays/basic.json)은 `duration` 대신 `ticks`를 사용한다. 이벤트의 `sample`은 원래의 입력 시각이며 `down = false`는 키를 놓는 동작이다. 검사는 `tick`에 실행한다. `expect`의 키는 게임 관찰 함수가 공개한 필드다. 부동소수점 상태에는 `tolerance`로 절대 오차를 지정할 수 있다. `suspend` 이후의 가상 틱과 게임 틱은 다를 수 있어 둘 다 보고한다.

```sh
./engine test --project examples/signal-run --record dist/sdk-input.json --json
./engine replay dist/sdk-input.json --project examples/signal-run --offscreen --capture-frame 50 --capture dist/sdk.png --json
```

게임은 Cargo 메타데이터 `package.metadata.relay.test_trace`에 기본 입력 파일을 지정하고, `--engine-test`로 호출되면 `engine::testing::command`에 생성 함수와 상태 관찰 함수를 넘긴다. CLI가 표준 입력으로 JSON 요청을 보내므로 게임은 표준 출력에 결과 객체만 기록하고 진단은 표준 오류로 보낸다. 이 경로에서 `--record`는 적용한 테스트 입력을 저장한다. 실시간 사람의 입력 기록, WAV 출력과 저장 파일 옵션은 리듬 프로젝트가 제공한다.


프로파일링을 요청한 SDK 검사에서는 `tools` 옵션이 활성화된다. `engine::testing::command`가 선택한 그림을 전송할 때 표준 출력에 `RLYPIC01`, little-endian u64 길이, 초기화된 프레임 데이터 순서로 접두부를 기록한다. CLI가 이 접두부를 분리하므로 외부에서 `./engine ... --json`을 쓸 때는 항상 결과 객체만 읽으면 된다. `--ram-dump`를 지정해야 바이너리가 디스크에 남는다. [프로파일링 안내](profiling.md)를 참고한다.
