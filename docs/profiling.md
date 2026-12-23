# 프레임 시간, 그래픽과 메모리 진단

![프레임 시간과 CPU·GPU 구간을 표시하는 오프라인 보고서](preview/profiler.png)

## 첫 기록

```sh
./engine profile --project examples/observatory --offscreen --out dist/observatory --warmup 5 --capture-frame 20 --ram-dump --json
open dist/observatory/report.html
```

`report.html`은 화면과 데이터를 모두 담은 오프라인 파일이다. 웹 서버나 외부 서비스가 필요하지 않다. 게임이 실행 중일 때는 수치와 선택한 한 프레임의 버퍼를 모은다. 그래픽 해석, 차트와 파일 생성은 측정이 끝난 뒤 수행한다.

1. **성능**에서 p95, 초과 횟수와 가장 느린 프레임을 확인한다. 범례로 그래프를 켜고 끄고 관심 구간을 확대한다. 프레임을 선택하면 CPU 단계, GPU 패스와 오디오 비용이 바뀐다.
2. **그래픽**에서 선택한 캡처의 재질과 깊이를 확인한다. 픽셀을 클릭해 고정하고 레이어를 전환한다. UI 합성 버튼으로 HUD를 분리한다. 화면을 제출한 시점의 3D 삼각형 번호와 깊이는 UI 아래의 장면 기준이다.
3. **메모리**에서 비교할 시작 프레임을 고정하고 다른 프레임으로 이동한다. 할당·해제와 모델, 정점, 맵, 캐시, 오디오 용량을 비교한다. 전체 프로세스 값에 힙이나 GPU 메모리를 더하면 공유 영역이 중복될 수 있다.
4. **프레임** 표에서 정렬하고 필터를 적용해 특정 행으로 이동한다. 상단 버튼으로 원본 JSON과 CSV를 저장할 수 있다.

그래픽 탭의 장면은 캡처 한 장을 CPU로 다시 그린 640×360 이미지다. 타임라인에서 다른 프레임을 고를 때는 성능 수치만 바뀐다. 해당 프레임의 픽셀을 확인하려면 같은 입력을 `--capture-frame 번호`로 다시 실행한다.

## 실행 모드

```sh
./engine profile --render 3d --audio spatial --ticks 600 --warmup 60 --hz 60 --out dist/stage-analysis
./engine profile --headless --out dist/virtual --ticks 600 --no-inspection
./engine replay examples/night-relay/replays/wall.json --offscreen --render 3d --audio spatial --profile dist/wall
./engine test --device --render 3d --profile dist/live --combined-gpu --no-inspection
./engine run --render 3d --profile dist/play --profile-capacity 6000
```

- `profile`은 Mac에서 기본으로 창과 실제 오디오 출력 없이 Metal을 실행한다. 리듬 프로젝트 기본값은 180틱이다. Rust SDK 프로젝트는 지정된 테스트 입력을 쓴다. SDK에는 `profile`, `test --profile`과 `replay --profile`을 쓸 수 있다. 일반 플레이 모드에서 자체 측정하려면 `host::run_profiled`에 표본 버퍼를 제공한다.
- `--headless`는 가상 시간으로 게임을 진행한다. CPU에서 준비한 장면과 로직을 관찰한다. 실제 디스플레이와 GPU, 물리 오디오 입출력 시간은 얻을 수 없다. `--device`는 리듬 프로젝트의 실제 Mac 화면·오디오 콜백과 무음 자동 입력을 사용한다.
- 프레임 번호는 0부터 시작한다. `--profile-capacity`는 기본 8,192, 최대 100,000이다. 메모리에 보관할 표본 수를 제한하며 게임은 계속 진행한다. `total_frames`와 `samples` 길이를 비교해 잘림을 확인한다.
- `--capture-frame` 기본값은 기록할 수 있는 범위 안에서 30 또는 마지막 프레임이다. `--no-inspection`은 프레임 복사를 생략한다. 이때 `--ram-dump`를 함께 쓸 수 없다. 일반 실행은 덤프를 남기지 않는다.
- `--combined-gpu`는 Metal 패스를 각각 측정하기 위한 명령 버퍼 분리를 끈다. 평소에 가까운 비용을 재려면 `--combined-gpu --no-inspection`을 사용한다. 분할 모드 및 캡처 자체의 비용은 두 실행 모두에서 일관되게 취급한다.
- `--hz 60`은 비교 기준을 16.67ms로 설정한다. 게임의 실행 속도를 강제하지 않는다. `--warmup`으로 초기 프레임을 통계에서 제외해도 원시 데이터와 전체 피크는 보존한다.

## 산출물과 지표

| 파일 | 활용 |
|---|---|
| `profile.json` | 실행 조건, 프레임별 호스트 표본 `samples`, 게임 세부 수치 `details`, 이름을 붙인 구간 `markers`. `./engine schema profile --json` 참조 |
| `summary.json` | p50·p95·p99, 평균, 최대, 첫값·끝값, 초과 횟수, 가장 느린 프레임. `max_all`은 워밍업 포함 최대 |
| `frames.csv` | 프레임 순서의 원시 열. 시간은 ns, 메모리는 바이트 |
| `trace.json` | Chrome Trace 또는 Perfetto에서 읽는 타임라인. 개별 시작 시점이 없는 비용은 카운터로 표시 |
| `memory.json` | 처음과 끝의 상세 표본, 용량 통계, 선택적 덤프의 버퍼 목록과 지문 |
| `graphics/` | 레이어별 PNG, UI, 사용한 맵과 진단 데이터. 버퍼가 있는 항목만 생성 |
| `frame.ram` | 명시적으로 요청한 한 프레임의 초기화된 엔진 버퍼 |

`cpu_ns`는 호스트 대기 후 게임 업데이트부터 업로드, 인코딩과 제출에 걸린 시간이다. `wait_ns`는 슬롯이나 화면 대기, `interval_ns`는 프레임 시작 간격이다. GPU는 비동기이므로 CPU와 GPU 시간의 합으로 프레임 시간을 계산하지 않는다. 작업 시간 초과는 `max(cpu_ns, gpu_ns)`와 목표 예산을 비교한다. 화면 간격 초과 횟수는 별도다.

`update_ns` 안에는 시뮬레이션과 입력, 오디오 스트리밍, 자원 관리, 3D 준비, UI, 선택적 버퍼 복사 비용이 들어간다. `substep_ns`는 화면 제출 사이의 추가 업데이트다. `shadow_ns`, `world_ns`, `overlay_ns`는 해당 프레임의 GPU 완료 결과다. `audio_ns`는 구간 안의 믹싱 시간 합계이고 `audio_max_ns`는 가장 오래 걸린 콜백이다. 0은 단계가 없거나 기기에서 측정하지 못한 경우도 포함한다. 오디오 비용으로 버튼에서 스피커까지의 지연을 추정하지 않는다.

### 내 게임의 구간 측정

```rust
use engine::diagnostics::Zones;

fn simulate(zones: &mut Zones, positions: &mut [f32]) {
    zones.measure("AI / movement", || {
        for x in positions {
            *x += 1.0 / 60.0;
        }
    });
}
```

게임에 `Zones::new(0)`을 보관하고 `Game::zones`에서 `Some(&mut self.zones)`를 반환한다. SDK가 측정할 때 표본당 4개를 기준으로 최대 20만 개의 구간을 예약한다. `Game::profile`로 게임에서만 아는 메모리 항목을 채운다. [Observatory 소스](../examples/observatory/src/lib.rs)와 [메인 진입점](../examples/observatory/src/main.rs)에 구간 타이머와 `TrackedAllocator` 사용 예제가 있다. Rust 할당 지표는 이 할당기를 통과한 요청이며 시스템 라이브러리의 전체 메모리와 구별한다.

## 픽셀과 덤프

```sh
./engine dump inspect dist/observatory/frame.ram --json
./engine dump pixel dist/observatory/frame.ram 320 180 --json
./engine dump render dist/observatory/frame.ram --view normal --hide-ui --capture dist/normal.png
./engine profile --project examples/observatory --offscreen --out dist/later --capture-frame 80 --ram-dump
./engine dump diff dist/observatory/frame.ram dist/later/frame.ram --json
./engine analyze dist/observatory --dump dist/observatory/frame.ram --out dist/rebuilt
```

`dump diff`는 같은 이름의 영역을 비교해 바뀐 바이트와 4KiB 페이지 수를 보여 준다. `analyze`는 프레임 번호와 샘플 위치, 기록에 포함된 덤프 지문을 확인한다. 반복 실행 시 기존 출력 폴더에 남은 파일을 자동으로 지우지 않으므로 구분한 폴더를 권장한다. `previous_dump_present`가 참이면 이번 실행에서 새로 쓰지 않은 덤프가 있다.

| 범위 | `--view` |
|---|---|
| Metal, deko3d, CPU 공통 | `lit`, `albedo`, `normal`, `roughness`, `metallic`, `uv`, `depth`, `shadow`, `reflection`, `emission`, `occlusion` |
| CPU 검사 | `wireframe`, `overdraw`, `triangle-id` |

`shadow`는 직접광이 도달하는 정도이고 `occlusion`은 주변광 가시도다. 브라우저가 표시하는 재질과 법선은 8비트 시각화 결과에서 복원한 근삿값이다. `dump pixel`은 3D 장면을 다시 계산해 해당 픽셀을 덮은 삼각형의 정점과 `surface`를 출력한다. `surface`에는 월드 좌표, 텍스처 적용 후 노멀·색상·거칠기·금속성, 반복 처리 전 UV, 주변광과 방향광의 가시도, 선형 RGB 반사와 발광이 들어 있다. 배경이면 `null`이다. `linear`는 노출을 적용한 뒤 톤 매핑하기 전의 값이며 UI를 제외한다. 기본 좌표계는 왼쪽 위 기준 640×360이다. `dump render`와 같은 `--width`와 `--exposure-ev`를 지정해 비교할 수 있다. 2D 전용 덤프는 원래 해상도의 RGBA8을 반환한다.

실제 Metal의 렌더 타깃과 명령 버퍼를 분석하려면 빈 경로로 다음 명령을 실행하고 Xcode에서 연다.

```sh
MTL_CAPTURE_ENABLED=1 ./engine model examples/observatory/assets/transit.rmodel --offscreen --time 0.5 --metal-trace dist/transit.gputrace --json
```

`.ram` 데이터는 `RELAYPK1` 컨테이너에 들어간다. 프레임 메타데이터, RGBA8 UI, 정점당 112바이트인 28개 little-endian f32, 기본색·노멀·발광 및 불투명도 맵, RGBA16F 반사 환경 중 해당하는 항목만 보존한다. 네이티브 포인터, 할당기의 빈 영역, 임의 프로세스 메모리를 복사하지 않는다. 캡처와 HTML에는 게임 화면과 텍스처가 그대로 들어갈 수 있다. [Switch 안내](switch.md)에 측정용 NRO에서 특정 프레임을 내보내는 방법이 있다.

## 성능 회귀 검사

```sh
./engine profile --project examples/observatory --out dist/before --offscreen --warmup 15 --no-inspection --combined-gpu
./engine profile --project examples/observatory --out dist/after --offscreen --warmup 15 --no-inspection --combined-gpu
./engine compare dist/before dist/after --max-regression 10 --max-growth-mib 8 --json
```

기록된 작업과 입력, 빌드 구성, 실행 방식, 해상도, 표시 설정, 표본 수와 워밍업이 일치해야 통과 여부를 판정한다. 예제의 기준은 CPU와 GPU p95가 10% 초과 증가하거나 프로세스 전체 피크가 8MiB 초과 증가하면 실패다. 가상 시간에서는 GPU 기준을 적용하지 않는다. 필요한 측정값이 없으면 판정이 실패한다. `--allow-mismatch`로 조건이 다른 자료를 나란히 보려면 합격 기준을 생략한다. 열과 전원 상태를 맞추고 여러 번 측정해 일시적인 변동을 구분한다.
