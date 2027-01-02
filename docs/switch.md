# devkitPro 빌드와 Switch 실기 검증

이 프로젝트의 출력은 libnx 홈브루용 NRO다. 실행할 수 있는 Switch 홈브루 환경을 전제로 한다. 패키지나 실기 테스트 결과를 외부에 전송하지 않는다.

## 도구 준비

공통 빌드에는 Cargo, Rust stable, Zig 0.17.x가 필요하다. Switch에는 Rust nightly와 해당 버전의 `rust-src`도 필요하다. 검증한 조합은 Rust stable 1.100.1, nightly cb1dc3302, devkitA64 GCC 15.2.0, libnx 4.12.0, deko3d 0.5.0, UAM 1.1.0이다.

```sh
./engine doctor --target switch --json
./engine build --target switch --out dist
./engine build --target switch --render 3d --audio spatial --out dist/stage
./engine build --target switch --only-2d --out dist/lean
```

- `DEVKITPRO`가 설정돼 있으면 해당 [devkitPro](https://github.com/devkitPro) 설치의 `switch-dev`, libnx, deko3d, uam 및 NRO 도구를 사용한다. `make`와 `$DEVKITPRO/tools/bin`에 있는 도구가 PATH에 있어야 한다.
- Apple Silicon에서 `DEVKITPRO`를 설정하지 않으면 [로컬 빌드 런처](../platform/switch/build-local.py)가 [공식 ARM64 이미지](https://hub.docker.com/r/devkitpro/devkita64)와 Alpine 부팅 파일, [vfkit](https://github.com/crc-org/vfkit)을 내려받아 검사한다. 워크스페이스를 공유한 일회성 Linux VM에서 컴파일한다. 이 경로에는 Python 3.12 이상과 가상화 지원이 필요하다. 도구 캐시는 이 Mac에서 약 2.8GiB였다.
- 설치된 nightly에 `rust-src`가 없을 때 [로컬 준비 스크립트](../scripts/local-rust-src.py)가 rustup 매니페스트의 해당 파일과 해시를 사용한다. 설치된 컴파일러는 변경하지 않는다. 최초 준비에 네트워크가 필요하다.
- `scripts/arm64.sh`는 `aarch64-unknown-none`에서 `core`와 `alloc`까지 PIC로 빌드한다. C 진입점과 마지막 링크, RomFS, NACP 및 NRO는 devkitPro가 맡는다. Zig 객체는 Rust 정적 라이브러리에 포함된다. `platform/switch/night-relay.elf`와 `.map`, `.lst`에서 링크 결과를 볼 수 있다.
- 빌드 위치가 달라져도 NRO를 비교할 수 있도록 Rust의 오류 위치에는 줄과 열만 넣고 릴리스 Zig 객체에서 디버그 경로를 제거한다. 같은 소스에서도 uam이 서로 다른 바이트를 출력할 수 있어 컴파일러와 셰이더 소스의 SHA-256을 기준으로 `target/dksh`에서 컴파일 결과를 공유한다. 새 환경에서 재빌드한 ZIP과 바이트 단위로 일치한다는 보장은 없다. 링크 맵에는 개발용 로컬 경로가 남을 수 있어 배포 파일에서 제외한다.

## SD 카드용 패키지

```sh
scripts/package.sh switch
python3 scripts/inspect_nro.py dist
```

`dist/relay-switch.zip`에는 실행 경로가 서로 다른 13개 NRO가 있다. 압축을 풀면 나오는 `switch` 디렉터리를 SD 카드의 같은 위치에 합친다. NRO 안에 게임 데이터와 셰이더가 들어 있다. 별도의 `game.pak` 복사는 필요 없다. 각 파일의 해시와 내부 파일 목록, 셰이더별 SHA-256은 `dist/proof/nro.json`에 기록한다. 여러 앱의 같은 이름의 DKSH 파일이 서로 다르면 검사가 실패한다.

| SD 하위 폴더 | 쓰임 |
|---|---|
| NightRelaySmoke | C 진입점, 삼각형·UI와 짧은 테스트 톤. B 또는 300프레임 후 종료 |
| NightRelay2D | 2D로 시작하는 게임, 리듬 오디오 |
| NightRelay3D | 조명 무대로 시작하는 게임, 공간 오디오 |
| NightRelay2DOnly | 3D·공간 DSP를 제외한 경량판 |
| NightRelay2DCheck · NightRelay3DCheck | 자동 완주 및 계측. 사용자 저장을 읽거나 수정하지 않음 |
| SignalRun | Rust SDK 별도 예제 |
| LatencyProbe | A로 테스트 펄스, B로 종료 |
| Orrery3D | Blender 모델, 재질과 파노라마 반사를 적용한 리듬 게임 |
| Observatory | 셰이프 키·관절·정점 색상을 사용하는 Rust 뷰어 |
| Alpine | 왼쪽·A로 회전하고 위·X로 축소·확대한다. ZL로 안티앨리어싱을 전환한다. −로 물결을 멈추고 +로 초기화한다. |
| UIGallery | 방향키나 스틱으로 선택하고 A로 바꾼다. 휴대 모드에서는 화면의 버튼을 터치할 수 있다. |
| LANRooms | UDP 멀티캐스트로 공개한 방을 열고 목록에서 접속하는 예제 |

일반판에서 왼쪽·위·X·A로 노트를 입력한다. +는 확인, −는 일시정지, ZR은 무대 전환, ZL은 가림벽, B는 뒤로 가기, L+R은 종료다. 물리 입력(`physical_input`)을 쓰는 게임에는 L+R 종료가 없고 L·R이 게임에 그대로 전달되며, HOME으로 닫는다. 기본 예제의 최고 점수는 [Storage](storage.md)의 `score` 키에 저장한다. `sdmc:/switch/relay/night-relay.0`과 `.1`이 두 세대이며 다른 제목과 채보는 `relay-<슬롯>` 이름으로 구별한다. 처음 열 때 이전 `.save`가 있으면 이어서 읽는다.

SDK 게임에서 `Game::physical_input()`을 켜면 휴대 모드 또는 첫 번째 컨트롤러의 버튼과 양쪽 스틱을 액션에 바인딩할 수 있다. 버튼 이름은 위치를 뜻하므로 Switch의 B·A·Y·X가 각각 South·East·West·North에 대응한다. ZL과 ZR은 누름 여부를 0과 최댓값으로 전달한다.

## 컨트롤러 입력을 Mac에서 재현하기

일반판에서 선택적으로 켜는 기능이다. 기본 상태와 측정판에서는 입력을 저장하지 않는다.

1. SD 카드의 `switch/night-relay.record` 파일에 숫자 `1`만 적는다. 마지막 줄바꿈은 있어도 된다. 다른 제목이나 채보에는 `switch/relay-<슬롯>.record`를 사용한다.
2. 게임을 시작해 한 곡을 마친 뒤 L+R로 종료한다. 시작 모드에 따라 `switch/night-relay-2d-input.json` 또는 `switch/night-relay-3d-input.json`이 생성된다. 같은 시작 모드의 다음 기록은 기존 파일을 교체하므로 필요한 파일은 따로 보관한다.
3. Mac에서 기록 파일을 같은 빌드의 데이터와 함께 재생한다. 아래 예시는 SD의 파일을 현재 폴더로 가져온 경우다. 기록을 끄려면 `.record` 파일을 제거하거나 내용을 `0`으로 바꾼다.

```sh
./engine replay night-relay-2d-input.json --pak dist/game.pak --headless --json
./engine replay night-relay-3d-input.json --pak dist/stage/game.pak --offscreen --capture dist/replayed.png --json
```

녹화되는 데이터는 게임 동작, 판정에 쓰인 샘플 위치, 채보와 음악 식별값, 보정값과 마지막 점수 검사다. 오디오나 영상은 수집하지 않는다. 실행 한 번에 최대 65,536개의 동작을 기록한다. 한도를 초과하면 게임은 계속 진행하고 불완전한 파일로 기존 기록을 덮어쓰지 않는다.

## LAN 확인

같은 LAN에서 Mac으로 `./engine net host --name "연습실" --metadata "echo"`를 실행하고 Switch에서 LANRooms를 연다. 이름과 인원 표시, +로 입장 후 응답, X로 재요청, B로 퇴장을 확인한다. Mac에서 호스트를 중단하면 마지막 광고 후 약 2초에 목록에서 사라져야 한다. 반대 방향은 Switch에서 A로 방을 열고 Mac에서 `./engine net discover --json`, `./engine net join --name "Switch room" --json`으로 확인한다. 소켓은 네트워크를 사용할 때 초기화한다. [네트워크 안내](network.md)에 포트와 호환 조건이 있다.

## 측정 방법

1. Smoke로 출력과 입력, 종료를 점검한다. 2D와 3D 게임에서 실제 컨트롤러로 한 곡을 완주한다. 중간에 일시정지, 홈 화면 복귀, 절전 복귀, 장면 전환을 반복한다. 음정과 판정 시각, 입력 고착, 같은 곡의 최고 점수 보존을 확인한다.
2. 3D에서 ZL로 벽을 올렸다 내린다. 왼쪽 스피커가 가려질 때 소리가 작아지고 고역이 줄어드는지 확인한다. ZR로 전환할 때 레인과 UI가 유지되어야 한다.
3. 두 Check NRO를 각각 실행해 자동 종료까지 기다린다. 3D 측정판은 곡 중간에 벽을 올린다. `sdmc:/switch/night-relay-2d.json`과 `sdmc:/switch/night-relay-3d.json`을 같은 디렉터리로 가져온다. 실행할 때마다 같은 이름의 보고서를 갱신하므로 다른 조건을 측정하기 전에 보관한다.
4. `python3 scripts/check_switch.py /경로/보고서폴더`로 두 보고서를 함께 확인한다. 이 판정기는 기본 98노트 채보의 식별값을 사용한다. 아래 두 명령으로 측정판만 다시 만들 수도 있다.

```sh
./engine build --target switch --hardware-check --out dist/check-2d
./engine build --target switch --render 3d --audio spatial --hardware-check --out dist/check-3d
```

**성능 기준**은 2D와 3D 모두 60fps다. 프레임 간격의 p95에는 5%, 전체 평균 fps에는 1%의 측정 여유를 둔다. CPU와 GPU p95는 각각 한 프레임 예산 이하여야 한다. p99, 프로세스 사용량, 힙 최고치와 GPU 할당량도 기록한다. 노트 98개 Perfect, 점수 98,000, 음악·장치 버퍼 고갈, 입력 손실과 명령 거부가 모두 0이어야 한다. 3D는 GPU 시간을 보고 720, 540, 450, 360 높이로 조절하며 UI는 1280×720으로 유지한다.

**오디오**는 48kHz 스테레오다. 리듬 프로필은 240프레임, 그 외에는 480프레임을 요청한다. 호스트는 [libnx audout](https://github.com/switchbrew/libnx/blob/master/nx/source/services/audout.c)의 재생 카운터와 제출한 버퍼를 이용해 출력 대기 시간을 추정한다. 보고서의 `mean_queue_ns`, `max_queue_ns`는 대기열 추정치다.

**물리 지연**은 Latency Probe로 별도 측정한다. 같은 스테레오 녹음의 왼쪽에는 버튼 접점에 대응하는 기준 신호, 오른쪽에는 실제 출력 신호를 담는다. A를 1초 간격으로 5회 이상 누른다. Mac용 도구는 K를 사용한다. 녹음은 16·24·32비트 정수 PCM WAV로 저장한다.

```sh
python3 scripts/measure_latency.py recording.wav --threshold 0.04 --max-ms 300 --min-pairs 5
```

검사기는 두 채널의 임계값 도달 시각을 짝지어 샘플 차이, 중앙값, p95와 짝이 없는 신호를 출력한다. 마이크로 녹음하면 공기 중 전달 시간도 포함된다. 연결된 기기가 없는 환경에서는 물리 지연과 컨트롤러·절전 복귀를 판정할 수 없다.

## 프레임 진단과 SD 덤프

Check NRO는 요약 파일과 함께 `night-relay-2d.profile.json` 또는 `night-relay-3d.profile.json`을 쓴다. 최대 4,096프레임을 기록한다. Mac으로 복사해 다음과 같이 분석한다.

```sh
./engine analyze night-relay-3d.profile.json --hz 30 --out dist/switch-report
open dist/switch-report/report.html
```

프레임 버퍼를 보존하려면 측정 전 `sdmc:/switch/night-relay-3d.capture`에 원하는 0 기준 프레임 번호 하나를 10진수로 적는다. 예를 들어 `412`를 적고 NightRelay3DCheck를 실행한다. 자동 종료 후 같은 위치에서 그 실행의 `.profile.json`과 `night-relay-3d.ram`을 함께 가져온다. 2D는 이름의 `3d`를 `2d`로 바꾼다.

```sh
./engine dump inspect night-relay-3d.ram --json
./engine analyze night-relay-3d.profile.json --hz 30 --dump night-relay-3d.ram --out dist/switch-capture
./engine dump render night-relay-3d.ram --view overdraw --capture dist/overdraw.png
```

일반판은 이 표식을 무시한다. 측정판도 지정한 프레임에 도달하고 임시 복사와 인코딩에 쓸 힙이 확보된 경우만 덤프를 만든다. 저장 직전에 같은 번호를 다시 확인한다. 오류 24는 잘못된 표식, 25는 표본 없음·메모리 부족 또는 인코딩 실패, 26은 쓰기 실패다. 이전 덤프가 남아 있을 수 있으므로 함께 받은 프로파일의 지문으로 확인한다. **프레임 성능을 판정할 때는 `.capture` 파일을 제거하고 다시 실행**한다. 복사 비용이 포함된 측정값은 `scripts/check_switch.py`에서 제외한다.

## 빌드 머신에서 확인하는 범위

```sh
scripts/arm64.sh
platform/switch/build-local.py check-arm64 PAK=dist/game.pak STAGE_PAK=dist/stage/game.pak
```

두 패키지를 만든 뒤 Apple Silicon의 Linux 게스트에서 같은 Rust·Zig 정적 라이브러리로 입력, 오디오 샘플과 프레임 패킷, 저장을 검사한다. 이 C 테스트 호스트는 libnx나 GPU를 구동하지 않는다. 측정 경로의 인위적인 값은 실기 판정에 사용하지 않는다.

`scripts/package.sh all`의 ARM64 대체 호스트 검사에서는 가상 시간으로 입력을 재생하고 412번 프레임의 2D·3D 덤프를 만든다. 데스크톱 CLI로 다시 열어 표본 시각, 버퍼 지문과 그래픽 재구성을 확인한다. 실제 Switch의 처리 시간으로 사용할 수 없는 자료는 배포 ZIP에 넣지 않는다.
