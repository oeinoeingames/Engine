# Windows

Windows 10 또는 11 x64에서 Rust MSVC 도구체인, Visual Studio의 C++ 데스크톱 개발 도구 및 Windows SDK, Zig 0.17.x가 필요하다. Zig를 PATH에 추가하거나 PowerShell에서 `$env:ZIG`에 실행 파일 경로를 지정한다. [Rust Windows 개발 환경](https://learn.microsoft.com/en-us/windows/dev-environment/rust/setup)

아래 명령은 `engine.cmd`와 `Cargo.toml`이 있는 엔진 루트에서 실행한다.

```powershell
.\engine.cmd doctor --target windows --json
.\engine.cmd test --headless --json
.\engine.cmd run
```

`engine.cmd`의 경로를 지정해서 다른 폴더에서 실행하면 현재 폴더에 있는 `engine.toml`을 읽는다. 프로젝트를 직접 지정하려면 `--project <폴더>`를 사용한다.

게임 창에서 **F11** 또는 **Alt+Enter**를 누르면 현재 모니터를 채우는 테두리 없는 전체 화면으로 전환한다. 같은 단축키를 다시 누르면 이전 창 위치와 크기, 최대화 상태를 복원한다. Windows 호스트가 두 단축키를 처리하며 Enter 단독 입력은 게임에서 사용할 수 있다.

## 그래픽 백엔드

기본값인 `auto`는 Direct3D 12를 먼저 시도하고 초기화가 실패하면 Vulkan을 시도한다. 아래처럼 백엔드를 지정하면 해당 백엔드만 초기화하고 실패 시 오류를 반환한다. Vulkan을 사용하려면 Vulkan을 지원하는 GPU 드라이버가 설치되어 있어야 한다.

```powershell
.\engine.cmd run --render 3d --graphics-backend dx12
.\engine.cmd run --render 3d --graphics-backend vulkan
```

같은 값을 환경 변수 `RELAY_GRAPHICS_BACKEND`에 지정해도 된다.
창 모드에서는 선택한 API가 2D 합성, 3D 깊이 검사와 재질 렌더링, 그림자를 처리한다. `--offscreen` 캡처는 CPU 렌더러를 사용한다. 백엔드를 지정하면(`--graphics-backend` 또는 `RELAY_GRAPHICS_BACKEND`) `--offscreen`도 창 없이 그 GPU로 그린다. Windows 창은 SDR로 출력하며 AA 전환과 수면의 실시간 반사는 지원 범위에 포함되지 않는다.

Direct3D 12와 Vulkan의 `gpu_ns`는 GPU 타임스탬프로 그림자, 3D 렌더링, 2D 합성과 스왑체인 복사를 묶어서 측정한다. 업로드와 화면 표시 대기 시간은 측정 구간 밖에 있다. 프레임을 기다리지 않고 타임스탬프를 읽으므로 종료 시 아직 완료되지 않은 프레임이나 GPU 타임스탬프를 지원하지 않는 장치의 값은 0이다. GPU 백분위수는 측정값으로 계산하며, 프로필의 `metrics.gpu_ns.nonzero`에 사용된 프레임 수가 표시된다.

`Game::cursor()`에서 커서 모양을 지정할 수 있다. [Rust SDK의 커서 API](sdk.md)와 [UI Gallery 예제](../examples/ui-gallery/src/lib.rs)에 사용 예가 있다.

창 호스트는 Win32 메시지와 고해상도 타이머를 함께 기다리면서 60 Hz 프레임 주기를 유지한다. 고해상도 타이머를 열 수 없는 환경에서는 메시지 대기의 시간 제한을 사용한다. [Win32 대기 타이머](https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-createwaitabletimerexw)

## WASAPI 장치 검증

일반 실행은 WASAPI 공유 모드로 오디오를 출력한다. 기본 출력 장치가 없는 경우 48 kHz 믹서와 게임 시계를 유지하며 무음으로 실행한다. 출력 장치의 믹스 형식이 48 kHz 스테레오 float이면 `IAudioClient3`로 드라이버의 최소 엔진 주기를 쓰고, 아니면 기본 주기(보통 10 ms)를 쓴다. 두 경우 모두 큐는 두 주기만 채우며, 큐가 비면 반 주기씩 늘린다. `test --device`는 동작하는 기본 WASAPI 출력 장치가 필요하며, 장치가 없으면 오류로 종료한다.

아래 명령은 Night Relay 한 곡을 두 그래픽 백엔드에서 각각 재생한다. 게임 오디오 볼륨을 0으로 두고, 믹서 콜백으로 채운 PCM 프레임을 실제 WASAPI 출력 장치에 큐잉한다. 장치 타임스탬프가 유효하면 이를 사용하고, 그렇지 않으면 QPC 현재 시각과 큐에 남은 프레임 수를 사용해 재생 시각을 추정한다. 자동 입력은 이 시각에 맞춰 주입한다. Windows 콘솔 세션에서 기본 출력 장치를 활성화한 다음 실행한다.

```powershell
.\engine.cmd test --device --graphics-backend dx12 --record dist\windows\live-dx12.json --json
.\engine.cmd replay dist\windows\live-dx12.json --headless --json

.\engine.cmd test --device --graphics-backend vulkan --record dist\windows\live-vulkan.json --json
.\engine.cmd replay dist\windows\live-vulkan.json --headless --json
```

장치 검사에서 `passed`와 `complete`가 참이고 `metrics.backend`와 `metrics.audio_backend`가 각각 지정한 그래픽 API와 `wasapi`인지 확인한다. `metrics.audio_frames`는 양수여야 하고 `metrics.device_underruns`, `music_underrun_frames`, `metrics.input_drops`는 모두 0이어야 한다. 헤드리스 리플레이에서 최종 점수, 판정 집계, 곡 위치가 일치하는지 확인한다. 이 절차는 장치 스트림의 PCM 제출과 리듬 판정의 재현성을 검증한다. 스피커의 음향 출력, 물리 입력부터 음향 출력까지의 지연과 실제 마우스 움직임은 별도 실측이 필요하다.

두 백엔드와 리플레이를 연속으로 자동 검사하려면 릴리스 실행 파일을 빌드해 다음 스크립트를 실행한다.

```powershell
cargo build --release --locked -p engine-cli
.\platform\windows\test-device.ps1 -OutputDirectory dist\windows
```

`-EnginePath`로 압축을 푼 리듬 게임 실행 파일을 지정할 수 있다. 스크립트는 `-ProjectPath`로 지정한 소스, 실행 파일 옆의 `game.pak`, 동봉된 Night Relay 소스 순으로 찾는다. 실행마다 고유한 디렉터리에 JSON 결과, 오류 로그, 입력 기록과 분리된 저장소를 남긴다.

## 모니터와 스피커 없이 검사

내장 GPU만 있으면 된다. SSH 세션에서도 실행된다.

```powershell
# 창 없이 GPU 렌더링과 캡처
.\engine.cmd test --offscreen --graphics-backend dx12 --capture-frame 120 --capture dist\gpu.png --json
# 장치 검사. 스피커 대신 48 kHz 무음 믹서를 쓴다.
$env:RELAY_AUDIO = 'silent'
.\engine.cmd test --device --json
# 영상 디코더만 검사
.\test_video.exe <영상.mp4> 1280 720
```

`RELAY_AUDIO=silent`는 출력 장치를 열지 않고 결과의 `metrics.audio_backend`를 `silent`로 남긴다. SSH나 서비스처럼 데스크톱이 없는 세션의 `test --device`는 자동으로 창 surface 없이 GPU에 그린다. 두 경우 모두 화면 출력과 WASAPI 전달은 검사하지 않는다. `test_video.exe`는 `platform/windows/test_video.c`를 `platform/video/video.c`, `source_mf.c`와 `ENGINE_VIDEO`로 컴파일하고 `mfplat mfreadwrite mfuuid d3d11 ole32 uuid`를 링크해 만든다.

## 게임 패키징

```powershell
.\engine.cmd build --target windows --out dist\windows --json
.\engine.cmd build --project examples\signal-run --target windows --out dist\windows --json
```

`game-<이름>-windows-x64.zip`의 압축을 풀고 `engine.exe`를 실행한다. 리듬 게임 ZIP은 실행 파일 옆에 `game.pak`을 포함한다. Rust SDK 게임은 실행 파일에 자체 자산을 포함할 수 있다. 배포본도 `RELAY_GRAPHICS_BACKEND`로 백엔드를 선택할 수 있다.

독립 SDK 게임의 버전 지정, 설치와 롤백은 [로컬 배포](release.md)를 참고한다.

Lantern Trail, Prism Vault, Night Relay 0.3.0의 [내부 렌더링 해상도](release.md#게임-내-렌더링-해상도) 설정은 Direct3D 12와 Vulkan에서 사용할 수 있다.
