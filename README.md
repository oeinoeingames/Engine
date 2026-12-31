# Relay 게임 엔진 · Phase 3

Rust로 게임 규칙을 작성하고 Zig로 2D 그리기와 오디오 믹싱을 실행한다. macOS는 AppKit·Metal·Core Audio, Windows는 Win32·Vulkan/Direct3D 12·WASAPI, Nintendo Switch 홈브루는 devkitPro·libnx·deko3d·audout, 웹은 WebAssembly·WebGL2·Web Audio를 사용한다. 게임에 전달하는 입력의 단위는 48kHz 샘플이고 일반 게임의 시뮬레이션은 초당 60틱이다.

![Blender에서 만든 모델과 애니메이션을 Metal로 출력한 Observatory](docs/preview/observatory.png)

[LAN에서 방 열기](docs/network.md) · [Blender 모델과 애니메이션](docs/models.md) · [그래픽과 성능 분석](docs/profiling.md) · [게임 데이터 저장](docs/storage.md) · [Rust SDK](docs/sdk.md) · [Mac 앱 사용법](docs/macos.md) · [Windows 사용법](docs/windows.md) · [웹 빌드](docs/web.md)

첫 게임 **Night Relay**에는 직접 만든 도시 배경과 36초 곡, 98개 노트가 들어 있다. 같은 채보를 이미지 전용 화면과 3D 조명 무대에서 플레이할 수 있다. **Signal Run**은 공개 Rust SDK만 사용하는 별도의 게임이다. **Latency Probe**는 버튼 입력에서 소리까지의 지연을 측정할 때 쓰는 도구다.

| 범위 | 구현과 확인 상태 |
|---|---|
| M0 이식 | Rust와 Zig를 묶은 AArch64 정적 라이브러리, libnx 최종 링크, NRO와 RomFS 검사, ARM64 대체 호스트에서 판정·저장 확인 |
| M1 macOS | 앱 실행, 2D 한 곡 완주, 저장·재실행, 실제 출력 시계 기반 자동 입력 기록과 재생 확인 |
| M2 Switch 2D | 실행용·측정용 NRO 구현. 실기 부팅, 60fps, 메모리 피크와 입출력 지연은 실측 대기 |
| M3 3D | Metal·deko3d PBR, 그림자, 환경 반사, 스키닝과 셰이프 키, 벽 가림 음향. CPU·Metal 비교 및 Mac EDR 출력 경로 검사. Switch 화상과 60fps는 실측 대기 |
| M4 Windows | Win32 입력과 WASAPI 오디오, Vulkan·Direct3D 12 그래픽, x64 ZIP 배포 |
| 웹 | wasm과 canvas. HTML 파일 하나 또는 내 페이지에 붙이는 ES 모듈로 출력. Chromium에서 확인, Safari·Firefox는 미확인 |

## 호수와 반응형 UI 예제

[Alpine](examples/alpine/src/lib.rs)은 지형과 나무를 생성하고, 수면을 기준으로 대칭인 시점에서 반사를 한 번 계산한다. 산의 조명은 지형 생성 시 고정된다. W 또는 Switch의 ZL로 [안티앨리어싱](docs/sdk.md#안티앨리어싱)을 끄거나 FXAA, 2× MSAA, 4× MSAA로 전환한다. Metal 수면은 픽셀마다 파도 기울기와 프레넬 반사를 계산한다. Switch와 CPU에서는 물 메시 정점에서 계산한 반사 좌표와 가중치를 보간한다. 디버그 화면은 단일 샘플로 유지한다. 물결에 따라 반사색이 바뀌며 D/K로 좌우 회전, F/J로 축소·확대, Space로 일시정지, Enter로 초기화한다.

```sh
./engine run --project examples/alpine
mkdir -p dist
cargo run --release -p alpine -- --capture 3024 1964 dist/lake.png
./engine run --project examples/ui-gallery
```

Mac 캡처는 지정한 픽셀 크기의 Metal 버퍼에 직접 렌더링한다. [UI Gallery](docs/sdk.md#창-크기에-맞춰-ui-배치하기)에서는 마우스, 패드 또는 Switch 터치로 2D 풍경을 편집한다.

## Mac에서 시작하기

Rust stable과 Cargo, Zig 0.17.x, Xcode 명령줄 도구가 필요하다. 이 작업에서는 Apple Silicon, Rust 1.100.1, Zig 0.17.1로 확인했다. `./engine`은 작업 디렉터리를 유지하고 잠긴 Cargo 의존성으로 CLI를 실행한다. 처음에는 컴파일 시간이 소요된다.

```sh
./engine doctor --json
./engine test --headless --seed 42 --json
./engine run
./engine run --render 3d --audio spatial
```

기본 실행은 현재 폴더의 `engine.toml`을 찾고, 없으면 동봉한 Night Relay를 사용한다. 배포용 성능으로 플레이하려면 아래와 같이 앱을 연다.

```sh
./engine build --target macos
open "dist/Night Relay.app"
```

Return을 두 번 누르면 타이틀과 곡 선택을 지나 플레이가 시작된다. 네 레인의 노트가 노란 선에 닿을 때 해당 키를 누른다. 한 곡을 끝내면 최고 점수가 저장된다.

| 기능 | Mac / Windows | Switch |
|---|---|---|
| 레인 1~4 | D · F · J · K | 왼쪽 · 위 · X · A |
| 확인·곡 시작 | Return | + |
| 일시정지·재개 | Space | − |
| 이전 화면 | Esc | B |
| 2D / 3D 전환 | Tab | ZR |
| 왼쪽 스피커 앞 벽 | W | ZL |
| 종료 | ⌘Q / Alt+F4 | L + R |

Mac과 Windows에서는 타이틀이나 일시정지 화면에서 K(패드 Y)를 눌러 **설정**을 연다. D/K(패드 X/Y)로 960×540부터 3840×2160까지 렌더링 해상도를 고르고, Return(패드 Start/Menu)으로 적용한다. Esc(패드 Back/View/Options)는 변경을 취소한다. 기본값은 1280×720이며, 해상도는 다음 실행에 유지된다. 게임 창 크기는 그대로 유지된다.

벽에 따른 소리 차이는 `--audio spatial`에서 들을 수 있다. 렌더 모드와 오디오 프로필은 별도로 선택한다. `--only-2d` 패키지는 3D 전환을 끄고 3D 장면과 공간 음향 코드를 빌드에서 제외한다.

## 웹으로 내보내기

```sh
rustup target add wasm32-unknown-unknown
./engine build --project examples/prism-vault --target web      # dist/prism-vault.html
./engine build --project examples/prism-vault --target web-lib  # dist/prism-vault-web/
```

`web`은 바로 열리는 HTML 파일 하나, `web-lib`은 직접 만든 페이지에 붙이는 `.wasm`과 `relay.js`를 만든다. 사용법과 제약은 [웹 안내](docs/web.md)에 있다.

## Windows에서 시작하기

Windows x64, Rust MSVC, Visual Studio C++ 빌드 도구와 Zig 0.17.x가 필요하다.

```powershell
.\engine.cmd doctor --target windows --json
.\engine.cmd run --graphics-backend dx12
.\engine.cmd run --graphics-backend vulkan
.\engine.cmd build --target windows
```

백엔드를 지정하지 않으면 Direct3D 12를 우선 사용한다. 설치, WASAPI 장치 검사와 패키지 실행 방법은 [Windows 안내](docs/windows.md)에 있다.

## 같은 LAN에서 서버 찾기

```sh
./engine net demo --json
./engine run --project examples/lan-rooms
```

`net demo`는 한 컴퓨터에서 방을 열고 두 클라이언트로 검색, 참가, 메시지, 정원, 퇴장과 만료를 확인한다. 두 번째 명령은 실제 LAN에 공개한 방을 찾는 [LAN Rooms](examples/lan-rooms/src/lib.rs)다. Mac은 K, Switch는 A로 방을 연다. 다른 기기에서 D/F 또는 방향키 왼쪽/위로 선택하고 Return 또는 +로 입장한다.

터미널로 같은 동작을 해볼 수 있다. 호스트에서 다음 명령을 유지한다.

```sh
./engine net host --name "연습실" --metadata "echo" --capacity 4
```

같은 네트워크의 클라이언트에서 실행한다.

```sh
./engine net discover --json
./engine net join --name "연습실" --message "준비 완료" --json
```

새 게임에는 로비와 자동 검사가 포함된 Rust 템플릿을 쓸 수 있다.

```sh
./engine new my-lobby --template lan --json
./engine test --project my-lobby --headless --json
./engine run --project my-lobby
```

이 로비용 테스트 호스트는 `./engine net host --game relay.my-lobby --name "연습실"`로 연다. 게임 ID와 버전이 맞고 스스로 광고하는 방을 표시한다. 주소로 직접 접속하는 전용 서버는 `./engine net server`로 실행한다. Rust의 `engine::net`은 연결과 순서 보장 또는 최신값 메시지를 제공한다. 방 규칙과 게임 상태 동기화는 게임 쪽에서 정한다. 인증·암호화 없이 동작하므로 신뢰하는 개발용 네트워크에서 사용한다. [서버 API와 제약](docs/network.md)에 자세한 사용법이 있다.

## 모델 한 개에서 시작하기

```sh
./engine model examples/orrery/assets/orrery.glb --environment examples/orrery/assets/studio.hdr --play
./engine model examples/orrery/assets/orrery.obj --capture dist/materials.png --json
./engine run --project examples/observatory
./engine run --project examples/orrery
```

[Observatory](examples/observatory/src/lib.rs)는 27,172개 삼각형과 8개 재질이 있는 천체 모형의 애니메이션을 실행한다. D/K는 시점 회전, F/J는 속도, Space는 일시정지, W는 조명이다. [Orrery](examples/orrery/engine.toml)는 같은 모델을 리듬 게임에 쓴다. GLB·glTF와 OBJ·MTL, 파노라마 HDR·EXR·PNG·JPEG를 지원한다. Blender의 복잡한 노드는 이미지로 베이크한다. Mac의 자동 HDR 모드는 디스플레이에 맞춰 EDR을 사용하고 기본 Switch 경로는 SDR이다.

## 성능과 그래픽 검사

```sh
./engine profile --project examples/observatory --offscreen --warmup 5 --capture-frame 20 --ram-dump --out dist/inspect
open dist/inspect/report.html
./engine dump pixel dist/inspect/frame.ram 320 180 --json
./engine dump render dist/inspect/frame.ram --view reflection --capture dist/reflect.png
```

프레임별 CPU, GPU, 오디오 시간과 메모리 변화를 확인할 수 있다. 오프라인 보고서에서 14가지 그래픽 화면과 UI를 비교하고, 클릭한 픽셀에서 깊이와 삼각형을 확인한다. `--ram-dump`는 지정한 프레임에 속하는 엔진 버퍼만 저장한다. [진단 가이드](docs/profiling.md)에 코드 구간별 측정, Metal 추적과 두 실행의 자동 비교가 있다.

## 저장소

```sh
./engine storage --dir dist/test-store put settings/lang 한국어 --json
./engine test --headless --storage-dir dist/test-store --json
./engine storage --dir dist/test-store list --json
```

설정과 점수, 임의 바이트를 [같은 저장소 API](docs/storage.md)에서 다룬다. 여러 키를 한 번에 바꿀 수 있고 두 세대를 교대로 보관한다.

## 새 게임 만들기

```sh
./engine new my-game --template rust --render 2d --audio basic
./engine test --project my-game --headless --json
./engine replay my-game/replays/basic.json --project my-game --offscreen --capture-frame 50 --capture dist/sample.png --json
./engine build --project my-game --target macos --out dist/my-game
```

Rust 템플릿은 독립된 Cargo 프로젝트다. `src/lib.rs`에 규칙을, `src/main.rs`에 데스크톱 실행과 관찰할 상태 필드를, `replays/basic.json`에 입력과 기대값을 둔다. 생성 시점의 SDK 절대 경로가 Cargo.toml에 들어간다.

```sh
./engine new my-song --render 2d --audio rhythm
./engine validate --project my-song --target switch --budget-mib 2048 --json
./engine test --project my-song --record dist/played.json --json
./engine replay dist/played.json --project my-song --wav dist/mix.wav --json
./engine build --project my-song --target macos --only-2d --out dist/my-song
```

리듬 프로젝트는 `engine.toml`과 `assets/chart.json`을 직접 편집한다. 원본 PNG, WAV, GLB·glTF, OBJ·MTL과 환경 이미지를 지정할 수 있다. `./engine schema project --json`으로 프로젝트 형식을 볼 수 있다.

## Switch와 검증

```sh
./engine doctor --target switch --json
./engine build --target switch --out dist
./engine build --target switch --render 3d --audio spatial --out dist/stage
```

Rust nightly가 필요하다. 표준 devkitPro 설치가 있으면 `DEVKITPRO`를 사용한다. Apple Silicon에서는 설치가 없을 때 첫 빌드가 워크스페이스 안에 개발 도구와 Linux 빌드 환경을 내려받는다. 설치 범위와 실기 측정 순서는 [Switch 안내](docs/switch.md)에 있다.

| 명령 | 검사 범위 |
|---|---|
| `scripts/verify.sh` | 포맷, Clippy, Rust·Zig·C·Python 테스트, 경량 구성, Mac Metal 검증, 헤드리스 완주 |
| `python3 scripts/verify-tools.py` | 릴리스 CLI로 모델·애니메이션, LAN, 덤프 복원과 그래픽 검사. `--browser`는 Playwright와 Chromium 사용 |
| `uv run --python 3.13 scripts/verify-schemas.py` | JSON Schema 5개와 동봉한 14개 입력. `--proof`로 CLI 내장본과 Mac·ARM 기록까지 검사 |
| `scripts/package.sh all` | Mac 앱과 Switch NRO 전체 구성, RomFS와 셰이더 검사. Apple Silicon 로컬 빌드에서는 ARM64 테스트도 실행 |
| `python3 scripts/e2e.py` | 패키징한 Mac 앱의 게임 진행, 저장과 재시작, 이미지·음향 비교, 72회 전환 |
| `python3 scripts/e2e.py --device` | 위 검사와 Mac 출력 장치의 무음 자동 입력·재생 검사. 약 75초가 추가된다 |
| `python3 scripts/verify-export.py` | 배포본 4개를 임시 폴더에 풀어 체크섬, 서명, 서버 2개 검색·입장, 모델과 보고서 복원을 검사 |
| `python3 scripts/check_switch.py <SD의-switch-디렉터리>` | Switch에서 실행한 두 측정용 NRO의 JSON 보고서 판정 |

## 문서

- [일반 게임 제작 로드맵](docs/roadmap.md)에서 2D·3D 예제와 제작 단계별 완료 기준을 확인할 수 있다.
- [레벨 편집기](docs/level-editor.md)에서 장면 배치를 편집하고, [릴리스 가이드](docs/release.md)에서 ZIP 빌드와 설치·업데이트·롤백 절차를 확인할 수 있다.
- [SDK와 런타임 구조](docs/sdk.md)에서 새 게임 작성, 리소스 수명, 메모리와 오디오 API를 설명한다.
- [프로젝트·에셋·자동 테스트](docs/projects.md)에 데이터 형식, 재현 명령, 실패 진단을 정리했다.
- [Switch 빌드와 실기 검증](docs/switch.md)에서 개발 도구와 출력 경로, 성능 목표, 실측 방법을 확인할 수 있다.
- [검증 기록](docs/verification.md)에는 이번 빌드의 측정값과 남은 실기 조건이 있다.
- [초기 설계](ARCHITECTURE.md)는 목표와 단계별 완료 기준을 기록한 원문이다.

## 전달용 파일

`scripts/package.sh all`을 마친 뒤 `python3 scripts/export.py`로 소스와 Mac 앱을 묶는다. `scripts/verify-tools.py`와 `scripts/e2e.py --device`의 Mac 검증 자료까지 내보내려면 `python3 scripts/export.py --tools`를 쓴다.

| 파일 | 내용 |
|---|---|
| `dist/relay-source.zip` | SDK·예제·Blender 내보내기 스크립트·검증 코드·문서 |
| `dist/relay-macos.zip` | Apple Silicon 앱 10개와 빌드 없이 쓰는 `./engine`. 로컬 임시 서명 사용, Developer ID 서명과 공증은 미진행 |
| `dist/relay-switch.zip` | SD 디렉터리 구조에 맞춘 devkitPro 홈브루 NRO 13개 |
| `dist/relay-tools.zip` | [프로파일러 예제](docs/tool-sample.md), 실측 시간선, 덤프, 선형 HDR 캡처 |
| `dist/SHA256SUMS` | `cd dist && shasum -a 256 -c SHA256SUMS`로 검증 |

Mac 게임 번들은 내장된 `game.pak`을 사용한다. Night Relay 번들 안의 실행 파일에서 `test`와 `replay`를 실행해 배포 데이터를 검사할 수 있다. `doctor`, Rust 게임 생성과 빌드처럼 소스가 필요한 작업은 SDK의 `./engine`으로 실행한다. 개발용 CLI와 배포용 실행 파일은 별도 디렉터리에서 빌드된다.
