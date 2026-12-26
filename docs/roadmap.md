# 일반 게임 제작을 위한 엔진 로드맵

기준은 소규모 팀이 Windows와 macOS에 배포하는 싱글플레이 게임이다. 작은 2D 게임과 작은 3D 게임을 각각 타이틀부터 엔딩까지 완성해 공통 기능을 검증한다. Switch 공통 코드의 `core + alloc` 빌드 조건을 유지한다. 아래 단계는 의존성에 따른 순서이며 일정이나 지원 확정 목록은 아니다.

## 제작 단계별 기능과 현재 상태

| 제작 작업 | 현재 활용할 수 있는 기능 | 우선 보강할 기능 |
|---|---|---|
| 레벨 구성과 에셋 교체 | 엔티티·컴포넌트 저장소와 시스템 실행 순서, Canvas 스프라이트·타일·텍스트, GLB·OBJ 변환과 모델 미리보기 | 조합 가능한 장면·레벨 데이터, 재사용 오브젝트(프리팹), 안정적인 에셋 ID와 의존성 검사, 배치·재질 오버라이드를 보존하는 재가져오기 |
| 입력과 게임 규칙 | 60Hz 고정 틱과 리플레이, 키보드·패드·마우스 입력, 상대 마우스 모드와 커서 | 게임 액션 매핑과 메뉴·플레이 입력 전환, 키 재지정, 아날로그 축과 데드존, 패드 재연결 |
| 이동과 상호작용 | 정적 박스 충돌, 이동 AABB와 미끄러짐, 레이캐스트 | 충돌 레이어·마스크, 통과 가능한 트리거와 진입·이탈 이벤트, 카메라·캐릭터 이동 도우미 |
| 화면과 음향 연출 | 2D/3D 렌더링, PBR 조명·그림자·환경 반사, 모델 애니메이션, UI, 오디오 버스와 스트리밍 | 게임 상태와 애니메이션 연결, 재사용 메뉴·HUD, 음악·효과음 볼륨 UI, 예제에 필요한 파티클·투명 재질 |
| 플레이 시작·종료와 복구 | 저장소 API와 예제별 상태 관리 | 타이틀·플레이·일시정지·결과 전환, 설정과 체크포인트 스키마, 버전 업그레이드와 손상 시 복구, 현지화·접근성 |
| 검증과 배포 | 고정 틱 리플레이, 프레임 캡처·프로파일러, Windows MSVC ZIP과 macOS 패키지, Switch NRO, LAN 검색·세션 | 배포본 검증표, 상태와 화면의 회귀 검사, 장시간 실행·메모리 점검, 선택한 출시 채널의 설치·업데이트·서명 절차 |

현재 지원 범위와 확인한 기기는 [SDK](sdk.md), [모델 도구](models.md), [Windows](windows.md), [검증 기록](verification.md)에 정리돼 있다. 목록은 레벨 구성, 물리와 상호작용, UI와 오디오, 패키징까지 이어지는 제작 흐름을 기준으로 작성했다. [Unity 2D 제작 흐름](https://docs.unity3d.com/6000.1/Documentation/Manual/2d-game-creation-wokflow.html) · [Godot 2D 기능](https://docs.godotengine.org/en/stable/tutorials/2d/introduction_to_2d.html)

## 구현 순서와 완료 기준

| 단계 | 구현할 기능 | 완료 기준 |
|---|---|---|
| **P0 제작 기반** | 기존 월드 위에 버전이 있는 장면과 프리팹 형식, 에셋 ID·의존성 검사, 게임 액션 ID와 입력 매핑, 버전이 있는 설정과 저장 데이터 | 두 번째 레벨을 게임·엔진 소스 수정 없이 데이터로 추가한다. 잘못된 참조는 파일과 필드가 표시되는 오류로 잡는다. 키 재지정과 볼륨은 재시작 후 유지되고 구버전 설정 예제를 읽는다. 기존 리플레이가 통과한다. |
| **P1 2D 게임 완주** | 스프라이트·타일 레이어, 2D 카메라, 캐릭터 이동, 충돌 레이어·트리거, 타이틀·일시정지·설정·결과 UI와 체크포인트 | 키보드와 패드로 타이틀에서 두 레벨을 완주한다. 트리거로 레벨을 전환하고 중간 저장 후 프로세스를 재시작해 같은 체크포인트와 설정을 복원한다. 리플레이가 같은 진행 상태와 결과를 재현한다. 메뉴를 키보드·패드로 탐색하고 글자 크기를 조절할 수 있다. |
| **P2 3D 게임 완주** | Blender에서 구성한 간단한 방을 모델 파이프라인으로 가져오고, 오브젝트 상호작용·카메라·상태별 애니메이션을 연결한다. 로컬 충돌과 기존 조명·그림자·환경 반사를 사용한다. | 변경한 모델을 다시 가져와도 장면 안의 배치와 재질 설정이 남는다. Windows Direct3D 12와 Vulkan, macOS Metal에서 방 탐색·상호작용·체크포인트 복구·엔딩 진입을 확인한다. 같은 입력으로 게임 상태를 재현한다. |
| **P3 제작 도구와 출시 검증** | 에셋 변경 감지와 오류 안내, 장면 미리보기 및 파일 재가져오기. 편집 부담이 큰 작업부터 장면 트리·속성 편집·이동 도구·실행 취소를 추가한다. 출시 대상에 맞춰 빌드 정보, 패키지, 업데이트와 오류 수집을 연결한다. | 소스 트리 밖의 깨끗한 환경에서 두 예제의 배포본을 실행한다. 업데이트 후 기존 저장과 설정을 열고, 창 크기·전체 화면·포커스·패드 재연결과 오디오 복구를 검사한다. 정해 둔 사양과 해상도에서 성능·메모리 예산을 통과한다. |

장면과 에셋 ID를 먼저 고정해야 편집기와 재가져오기가 같은 데이터를 사용할 수 있다. 입력 매핑이 안정되면 물리 버튼 대신 게임 액션과 축 값을 리플레이에 기록하고 기존 기록의 호환성을 유지한다. 충돌 레이어와 쿼리는 캐릭터 이동과 트리거가 함께 사용한다. 초반 레벨 제작은 Blender, 외부 타일 도구 또는 간단한 텍스트 형식을 활용한다. [Godot 장면과 노드](https://docs.godotengine.org/en/stable/getting_started/step_by_step/nodes_and_scenes.html) · [Godot 가져오기 설정](https://docs.godotengine.org/en/stable/tutorials/assets_pipeline/importing_3d_scenes/import_configuration.html) · [Godot 입력 예제](https://docs.godotengine.org/en/stable/tutorials/inputs/input_examples.html)

설정과 게임 진행 데이터는 버전을 각각 관리한다. 게임플레이 문자열은 문자열 ID와 글꼴 대체 규칙을 두고, UI는 큰 글자, 보이는 포커스, 명확한 대비를 검증한다. 음성이나 중요한 음향 신호가 있는 게임에는 자막이나 시각 신호를 연결한다. [Godot 저장 가이드](https://docs.godotengine.org/en/stable/tutorials/io/saving_games.html) · [Xbox 접근성 가이드](https://learn.microsoft.com/en-us/xbox/accessibility/guidelines)

## 공통 검증 기준

- 헤드리스 리플레이는 틱별 게임 상태와 최종 결과를 비교한다. 백엔드별 화면 검사는 장면의 가시성과 허용 오차를 적용한 이미지 비교로 따로 확인한다.
- 배포본에서 Windows의 두 백엔드와 macOS Metal을 확인한다. 실제 창·입력·오디오 장치 검증은 헤드리스 검사와 분리해 기록한다. Switch는 공통 코드 빌드와 경량 리플레이를 유지하고 실기 결과가 있는 범위를 기록한다.
- 목표 기기와 게임별 프레임 시간·메모리 예산을 먼저 정한다. 고정 장면과 같은 입력으로 CPU·GPU 프레임 시간 p95 및 최고 메모리를 비교한다. 장시간 반복 플레이에서는 메모리 증가와 저장 복구를 확인한다. [프로파일링](profiling.md) · [Unreal 자동화 테스트 분류](https://dev.epicgames.com/documentation/en-us/unreal-engine/automation-test-framework-in-unreal-engine) · [Godot 배포 절차](https://docs.godotengine.org/en/stable/tutorials/export/exporting_projects.html)

## 구현 및 검증 기록

이 표는 작업 중 확인한 소스와 남은 검증을 기록한다. 각 단계의 완료 판정에는 위 표의 완료 기준을 적용한다.

| 단계 | 추가된 소스 | 확인할 항목 |
|---|---|---|
| P0 | [레벨·프리팹 데이터](../crates/engine/src/level.rs), [설정과 체크포인트 저장 API](../crates/engine/src/progress.rs) | 입력 액션과 설정 연결, 구버전 설정, 잘못된 에셋 참조 진단, 기존 리플레이 호환성 |
| P1 | [Lantern Trail](../examples/lantern-trail/Cargo.toml)과 [두 레벨의 등록 목록](../examples/lantern-trail/levels/index.json) | 레벨 전환, 저장 후 재시작, 키보드·패드, 최종 상태 리플레이 |
| P2 | [Prism Vault](../examples/prism-vault/Cargo.toml)과 [3D 방 배치 데이터](../examples/prism-vault/levels/vault.json) | 게임 완주, 모델 재가져오기, 전환과 저장 재현, 백엔드별 실행 |
| P3 | 기존 패키징·프로파일링 경로 재사용 | 편집과 미리보기, 배포본 실행·업데이트, 실제 장치와 목표 기기 성능 |

### 레벨 데이터 수정

Lantern Trail의 `levels/moss-court.json`에는 지면과 장식 타일 행, 프리팹으로 배치하는 오브젝트가 있다. 타일 행을 편집할 때 기존 맵 너비와 타일 기호를 맞춘다. Prism Vault의 `levels/vault.json`에서는 오브젝트의 위치와 방의 충돌 영역을 조정할 수 있다. 에셋이나 프리팹을 참조하는 이름과 레벨 전환 대상은 각각 프로젝트의 `levels/index.json`과 대상 레벨 파일의 ID로 확인한다.

Switch에서 확인된 빌드와 실기 범위는 별도 문서에 기록돼 있다. 위 예제의 지원은 개별 패키지와 기기 결과로 확인한다. [Switch 안내](switch.md) · [검증 기록](verification.md)

## 장르에 따라 추가할 기능

동적 강체·관절은 물리 퍼즐, 내비게이션 메시와 행동 도구는 NPC가 많은 게임, 온라인 동기화·매치메이킹은 인터넷 멀티플레이가 필요한 게임을 기준으로 평가한다. 인벤토리·퀘스트·대화는 실제 게임에서 공통 구조가 드러나면 SDK로 옮긴다. 수면 반사, 화면 공간 반사, HDR, 레이 트레이싱과 범용 에디터는 목표 게임의 장면·제작 요구와 비용이 확인되면 별도 순서를 잡는다. 환경 반사와 그림자는 현재 렌더러로 활용할 수 있다. [Godot 기능 목록](https://docs.godotengine.org/en/stable/about/list_of_features.html)

## 예제 시작하기

엔진 루트에서 다음 명령으로 두 게임을 실행하고 완주 리플레이를 검증한다. PowerShell에서는 `./engine`을 `.\engine.cmd`로 바꾼다.

```sh
./engine run --project examples/lantern-trail
./engine run --project examples/prism-vault
./engine test --project examples/lantern-trail --headless --json
./engine test --project examples/prism-vault --headless --json
```

```sh
./engine level check --project examples/lantern-trail --json
./engine level reimport --project examples/prism-vault --json
node tools/level-editor/server.mjs examples/lantern-trail
```

편집기는 터미널에 나온 주소에서 연다. 장면 트리로 오브젝트를 선택해 배치와 속성을 수정하고 저장한다. 모델과 재질은 게임에서 확인한다. [레벨 데이터 형식](levels.md) · [편집기 안내](level-editor.md)

ZIP은 [릴리스 안내](release.md)의 `scripts/release.py build`로 생성한다. macOS는 `--target macos`, Windows는 `--target windows`를 지정한다. 설치·업데이트·롤백을 검사할 때는 이전 버전과 새 버전을 따로 빌드한다.

## 현재 검증 범위

| 단계 | 확인한 결과 |
|---|---|
| P0 | 레벨 참조 검사와 재가져오기, 두 게임의 외부 데이터 변경, macOS 예제의 설정 버전 이전과 이전 저장 뱅크 복구 |
| P1 | Lantern Trail macOS Metal·Windows DX12·Vulkan 배포본에서 두 레벨, 불씨 네 개, 최종 결과 화면 재현 및 별도 프로세스의 체크포인트 복원 |
| P2 | Prism Vault macOS Metal·Windows DX12·Vulkan 배포본에서 수신기 세 개 정렬과 문 개방, 체크포인트 복원 및 데이터로 복제한 방 연결 |
| P3 | macOS 0.2.0과 Windows x64 0.2.3 설치·업데이트·롤백 검증. 1280×720 Metal 60회 반복 완주에서 CPU·GPU 시간 및 메모리 예산 통과. Windows DX12·Vulkan은 한 번 완주의 시간·메모리 예산 통과 |

Windows의 게임별 패키지, 그래픽 백엔드와 실제 장치 결과는 개별 검증 기록에서 확인한다. 물리 패드 재연결, 잠금이 풀린 macOS 콘솔에서의 전체 화면 진입·복귀, 출시 서명과 공증은 별도 검증 항목이다. Switch용 두 NRO는 `core + alloc` 빌드 및 NRO 구조 검사를 통과했다. 두 게임의 Switch 실기 플레이는 확인이 필요하다. [재현 명령과 성능 기준](roadmap-verification.md) · [기존 실기 결과](verification.md)

두 예제의 macOS·Windows 0.3.0에는 플레이 중 변경할 수 있는 [렌더링 해상도 설정](release.md#게임-내-렌더링-해상도)이 추가됐다. 배포본의 실제 렌더 버퍼 크기와 프로세스 재시작 후의 설정 복원은 [로드맵 검증](roadmap-verification.md)에서 확인한다.
