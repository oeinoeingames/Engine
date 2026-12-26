# 로드맵 예제 검증

[로드맵 완료 기준](roadmap.md)에 맞춰 Lantern Trail과 Prism Vault의 진행 상태, 저장 복구, 화면 및 성능을 검증한다. 자동 검증 결과는 새 출력 디렉터리에 남고 각 게임의 작업 폴더, 저장 디렉터리, 압축 해제 경로는 운영 데이터에서 분리한 임시 경로를 사용한다.

## 실행

개발 빌드의 헤드리스 검사와 데이터 변경 검사는 다음과 같이 실행한다.

```sh
python3 scripts/verify-roadmap.py --out dist/roadmap/source
```

배포본에서는 플랫폼별 게임 ZIP이 한 개씩 들어 있는 디렉터리를 `--archives`로 선택한다. 같은 게임의 이전 릴리스를 별도 디렉터리에 모아 `--previous-archives`로 주면 구버전 실행 파일이 저장하고 새 실행 파일이 복원한다. 실제 설치, 활성 버전 전환 및 롤백은 별도 릴리스 검증에서 기록한다. `--game lantern-trail` 또는 `--game prism-vault`로 게임 하나를 선택할 수 있다.

```sh
python3 scripts/verify-roadmap.py --archives "$RELEASE_ZIPS" \
  --previous-archives "$OLDER_ZIPS" --out dist/roadmap/macos/upgrade
```

macOS Metal의 PNG 비교와 네이티브 캡처에는 Pillow가 필요하다. `--native-window`는 Quartz 창을 조회하고, `--native-replay`는 일반 창에서 전체 플레이와 저장·재시작 리플레이를 실행한다. 창 검사에는 Xcode Command Line Tools와 macOS 그래픽 세션이 필요하다.

```sh
python3 -m venv /tmp/relay-roadmap-venv
/tmp/relay-roadmap-venv/bin/pip install Pillow
/tmp/relay-roadmap-venv/bin/python scripts/verify-roadmap.py \
  --archives "$RELEASE_ZIPS" --metal --native-window --native-replay \
  --out dist/roadmap/macos/package
```

## 자동 검사

- 두 게임의 전체 리플레이를 별도 저장 공간에서 두 번 실행한다. 각 기록의 모든 체크와 최종 상태가 일치해야 한다. Lantern Trail은 두 레벨, 불씨 네 개, Tidal Garden에서의 결과 화면이 기준이다. Prism Vault는 수신기 세 개가 정렬되고 문이 열린 결과 화면이 기준이다.
- 체크포인트를 저장하는 리플레이와 이어 하는 리플레이는 서로 다른 게임 프로세스에서 실행한다. 손상된 체크포인트를 주면 타이틀에서 이어 하기 없이 시작할 수 있어야 한다.
- 버전 1 설정에서 음악·효과음·언어를 읽는다. 게임 메뉴로 두 볼륨과 글자 크기를 바꾸고 해당 릴리스의 설정 버전으로 저장됐는지 확인한다. 프로세스를 재시작해 설정을 다시 읽는다. 가장 최근 저장 뱅크만 훼손하고 직전 뱅크에서 같은 설정을 복원한다.
- 개발 빌드에서 Lantern Trail은 임시 데이터에 세 번째 레벨을 추가하고 두 번째 레벨의 문과 연결한다. Prism Vault는 임시 콘텐츠의 장면 인덱스에 복제한 방을 추가하고 시작 장면으로 교체한다. 두 경우 모두 바이너리를 한 번만 빌드하고 데이터에 따라 바뀐 장면 ID를 확인한다.
- macOS에서는 타이틀, 플레이, 결과 시점의 실제 Metal 오프스크린 프레임을 1280×720 PNG로 남긴다. 160×90 RGB 평균 축소 이미지에서 채널 표준편차 중 하나가 12 이상이어야 한다. 기준 이미지와 채널당 평균 절대 오차는 8 이하여야 하고, 어느 채널이든 32를 초과하는 오차가 있는 픽셀은 10% 이하여야 한다. 기준은 해당 장면이 화면에 보이고 HUD와 주요 메뉴를 읽을 수 있는지를 원본 크기에서도 확인한 뒤 갱신한다.
- 반복 플레이는 하나의 프로세스에서 결과→타이틀→새 게임을 반복한다. Metal 패스 분리와 프레임 검사 복사는 끄고, 렌더 해상도 1280×720과 120프레임 워밍업 뒤에 성능을 판정한다. 기록된 모든 프레임의 최고 프로세스 물리 점유량과 워밍업 직후 및 끝의 각각 120프레임 중앙값 차이를 기록한다. CPU와 GPU를 따로 측정한다.

## 기준 사양과 예산

Apple M4 Pro 16코어 GPU, 24 GiB 메모리, macOS 27.2, arm64 릴리스, 1280×720 SDR Metal 기준이다. 60Hz에서 렌더와 시뮬레이션 외의 비용을 위한 여유를 두도록 CPU와 GPU p95를 각각 12ms 이하로 설정했다. 예산과 실측은 이 해상도와 빌드 구성을 기준으로 해석한다.

| 게임 | 반복 완주 횟수 | CPU p95 | GPU p95 | 최고 물리 점유량 | 정상 구간 중앙값 증가 |
|---|---:|---:|---:|---:|---:|
| Lantern Trail | 12 | ≤ 12 ms | ≤ 12 ms | ≤ 384 MiB | ≤ 32 MiB |
| Prism Vault | 12 | ≤ 12 ms | ≤ 12 ms | ≤ 512 MiB | ≤ 48 MiB |

샘플 부족, 해상도 불일치, GPU 타이밍 수집률 95% 미만은 검사 실패로 처리한다. 기본 반복 검사는 약 100초의 게임 시간에 해당한다. 더 오래 관찰하려면 `--soak-cycles 60`으로 약 8분의 게임 시간을 재생한다. 대화형 창, 장시간 유휴 상태, 실제 장치 제거와 재연결은 별도로 기록한다.

## macOS 배포본 실측

0.2.0 arm64 ZIP의 게임 두 개를 소스 트리 밖의 임시 폴더에서 실행했다. 0.1.0 실행 파일에서 만든 체크포인트와 설정을 0.2.0에서 복원했다. 타이틀, 플레이, 결과 화면 여섯 장의 축소 비교 오차는 모두 0이었다. 아래 실측은 각 게임을 60번 반복한 결과다.

| 게임 | 프레임 수 | 게임 시간 | 경과 시간 | CPU p95 | GPU p95 | 최고 물리 점유량 | 중앙값 증가 |
|---|---:|---:|---:|---:|---:|---:|---:|
| Lantern Trail | 31,481 | 524.7 s | 48.9 s | 2.84 ms | 2.26 ms | 141.7 MiB | 7.9 MiB |
| Prism Vault | 30,221 | 503.7 s | 31.4 s | 1.54 ms | 1.16 ms | 215.8 MiB | 6.7 MiB |

두 실행에서 워밍업 이후 GPU 타이밍 수집률은 100%였다. 각 ZIP의 SHA-256, 리플레이 JSON, PNG, 원시 프로파일과 요약은 `dist/roadmap/macos/lantern-trail-release`와 `dist/roadmap/macos/prism-vault-release`에 기록했다.

## 실제 창과 장치

macOS `platform/macos/test-device.sh`는 실제 Metal 드로어블과 CoreAudio 장치를 켠 채 앱 내부에만 입력 이벤트를 게시한다. 키 눌림과 놓임, 포커스 복귀, 크기 변경과 포인터 경로를 검증한다. `--native-window`는 설치 ZIP의 앱을 일반 모드로 시작하고 실제 창의 프로세스와 크기를 조회한다. `--native-replay`의 성능 수치는 Retina 창의 픽셀 해상도에서 얻은 별도 기록이다. 이 모드는 게임 액션을 재생해 게임 상태, GPU 프레임, 오디오 믹싱, 입력 드롭과 언더런을 확인한다. 물리 키보드·패드 조작, 전체 화면 왕복, 활성 앱 변경, 장치 제거와 재연결은 별도의 실기 항목이다.

배포본의 두 게임이 각각 1280×752포인트 Quartz 창을 열었고, 네이티브 플레이 캡처는 2560×1440이었다. 전체 플레이, 체크포인트 저장과 재시작 리플레이에서 언더런과 입력 드롭은 0이었다. 전체 플레이에서 Lantern Trail은 Metal 프레임 1,006개와 오디오 프레임 403,968개를, Prism Vault는 Metal 프레임 967개와 오디오 프레임 387,072개를 기록했다.

`dist/roadmap/macos/host-device.txt`의 macOS 호스트 검사에서는 일반·키패드 모드에 각각 GPU 제출 123·127프레임, CoreAudio 믹싱 49,152·50,688프레임을 관찰했다. 두 모드에서 언더런이 없고 suspend/resume 이벤트를 각각 한 번 받았다. 통제된 오디오 장치 복구 검사는 `dist/roadmap/audio/macos-recovery.txt`에 기록했다.

`platform/macos/test-device.sh --fullscreen`는 앱 내부에서 실제 AppKit 전체 화면을 요청하고 일반 창으로 돌아왔을 때 원래 크기가 복원되는지 확인한다. 이번 잠긴 macOS 콘솔에서 Metal 렌더링과 오디오 콜백은 계속됐으나 AppKit 전체 화면 진입·이탈 알림을 받지 못했다. 이 항목은 화면 잠금이 풀린 세션에서 다시 실행해야 한다. 시도 결과는 `dist/roadmap/macos/host-fullscreen-primary.txt`에 남겼다.

## Windows 배포본 재현 절차

Windows x64 릴리스는 0.2.3이고, 위의 macOS arm64 실측은 0.2.0 기준이다. Windows의 0.1.0 → 0.2.3 설치·업데이트 검사에서는 두 게임 모두 손상된 업데이트를 거부하고, 정상 업데이트 후 체크포인트를 이어 했으며, 이전 실행 파일로 롤백했다. 동일한 검사를 다시 실행하는 명령과 매니페스트 구조는 [릴리스 안내](release.md)에 있다.

배포 ZIP을 푼 뒤 실제 콘솔 세션에서 기본 WASAPI 출력 장치를 켠다. 아래 예시는 엔진 루트와 나란한 `dist/windows-play` 아래에 게임별 ZIP을 풀어 `engine.exe`가 있다고 가정한다. 실행마다 테스트 전용 저장 폴더를 만든다. 각 게임과 백엔드에서 완주 리플레이를 실행하고, 체크포인트와 재개 리플레이는 서로 다른 프로세스에서 같은 저장 폴더로 이어 실행한다.

```powershell
$games = @{ 'lantern-trail' = 'journey'; 'prism-vault' = 'restore-the-vault' }
foreach ($game in $games.Keys) {
    $exe = (Resolve-Path "dist/windows-play/$game/engine.exe").Path
    $replays = (Resolve-Path "examples/$game/replays").Path
    foreach ($backend in @('dx12', 'vulkan')) {
        $env:RELAY_GRAPHICS_BACKEND = $backend
        $env:RELAY_STORAGE_DIR = Join-Path $env:TEMP ("relay-" + [guid]::NewGuid())
        & $exe --play-actions (Join-Path $replays ($games[$game] + '.json')) --background-device
        if ($LASTEXITCODE -ne 0) { throw "$game $backend journey failed" }
        $env:RELAY_STORAGE_DIR = Join-Path $env:TEMP ("relay-" + [guid]::NewGuid())
        foreach ($trace in @('checkpoint.json', 'resume.json')) {
            & $exe --play-actions (Join-Path $replays $trace) --background-device
            if ($LASTEXITCODE -ne 0) { throw "$game $backend $trace failed" }
        }
    }
}
Remove-Item Env:RELAY_GRAPHICS_BACKEND, Env:RELAY_STORAGE_DIR
```

게임별 최종 상태와 선택한 그래픽 백엔드, 양수인 GPU 제출·오디오 프레임 수 및 언더런·입력 드롭을 비교한다. 실제 창의 전체 화면과 크기 전환은 일반 실행에서 확인한다. `F11`과 `Alt+Enter`로 각각 전환하여 모니터 크기로 표시되고 복귀하면 기존 창 크기가 유지되는지 확인한다. 창 전환과 별도로 컨트롤러를 연결·분리하고 키 입력이 끊기거나 고정되지 않는지 살핀다.

### Windows 0.2.3 실측

Windows 10 x64 콘솔 세션의 Intel UHD Graphics 770에서 최종 ZIP을 풀어 검사했다. 아래 수치는 두 백엔드에서 각각 한 번 완주한 결과다. 네 실행의 WASAPI 언더런과 입력 드롭은 모두 0이었다. 저장 후 별도 프로세스에서 체크포인트를 재개했다. DX12와 Vulkan에서 비교한 1280×720 결과 화면은 평균 RGB 절대 오차가 Lantern Trail 0, Prism Vault 0.0008 이하였다.

| 게임 | 백엔드 | GPU 프레임 | WASAPI 프레임 | CPU p95 | GPU p95 | 최고 메모리 |
|---|---|---:|---:|---:|---:|---:|
| Lantern Trail | Direct3D 12 | 506 | 404,160 | 6.21 ms | 0.50 ms | 372.09 MiB |
| Lantern Trail | Vulkan | 505 | 404,160 | 7.37 ms | 0.37 ms | 299.49 MiB |
| Prism Vault | Direct3D 12 | 472 | 377,280 | 3.78 ms | 8.68 ms | 385.14 MiB |
| Prism Vault | Vulkan | 482 | 385,920 | 3.41 ms | 8.76 ms | 311.43 MiB |

한 번 완주의 CPU·GPU p95는 모두 12ms 이내였고 게임별 메모리 예산을 넘지 않았다. 장시간 반복에 따른 메모리 증가량은 위 macOS Metal 측정으로 확인했다. 실제 Win32 창 전환 검사에서 각 조합의 F11·Alt+Enter 왕복을 확인했다. Lantern Trail DX12의 첫 F11 시도는 실패했고 재시작 후 통과했다. XInput이 연결된 패드를 감지하지 않아 물리 패드 재연결은 확인하지 못했다. 콘솔 원본과 배포 해시는 `dist/roadmap/windows/final-console`과 `dist/roadmap/windows/windows-rollup.json`에서 확인할 수 있다.

## 내부 렌더링 해상도

0.3.0에서 `--resolution`은 두 게임의 타이틀 설정에서 720p → 1080p → 1440p → 2160p → 540p → 720p 순으로 이동한 결과를 Metal 프레임 샘플로 확인한다. 일시정지 메뉴에서 1440p를 저장한 뒤 새 프로세스를 실행하고 같은 값을 복원하는지 확인한다. 기존 버전 2 설정에서 다른 환경설정을 유지하면서 버전 3으로 저장한다.

프리셋을 순환하는 동안 Quartz 창 크기를 여러 번 조회하고 각 실행에서 가장 자주 나타난 크기를 비교한다. 앱을 열고 닫는 애니메이션의 중간 크기도 원시 관측에 남긴다. 네이티브 PNG에서 1280×720, 2560×1440, 3840×2160을 확인한다. 같은 1440p 저장을 읽는 오프스크린 진단 PNG는 진단 기본값인 1280×720이다. 검사에는 앱의 액션 재생을 사용한다.

```sh
/tmp/relay-roadmap-venv/bin/python scripts/verify-roadmap.py \
  --archives "$RELEASE_ZIPS" --previous-archives "$OLDER_ZIPS" \
  --resolution --native-replay --out dist/roadmap/resolution/macos/package
```

Apple M4 Pro에서 두 게임 모두 프리셋을 바꾸는 동안 안정된 Quartz 창 크기가 1280×752포인트였다. 1440p를 저장하고 재시작한 실행은 첫 프레임부터 2560×1440으로 렌더링했다. 0.3.0 ZIP의 별도 오프스크린 검사에서는 0.2.0 체크포인트와 설정을 이어 읽었고, 기존 참조 화면 여섯 장 및 12회 반복 예산을 통과했다. 출력은 `dist/roadmap/resolution/macos/package`와 `dist/roadmap/resolution/macos/package-offscreen`에 남겼다.
