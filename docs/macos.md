# Relay · Apple Silicon

압축을 푼 Relay 폴더에서 원하는 앱을 연다. 앱별 리소스와 서명은 번들 안에 들어 있다. 동봉한 `engine`은 같은 폴더의 `Night Relay.app`에 있는 실행 파일을 사용한다. 로컬 개발용 임시 서명이며 Developer ID 공증을 거치지 않았다.

| 실행 파일 | 첫 동작 |
|---|---|
| `sdk/LAN Rooms.app` | K로 방을 열고 다른 기기에서 D/F로 방을 선택한 뒤 Return으로 입장한다. J로 메시지를 보내고 Esc로 나간다. |
| `sdk/Observatory.app` | D/K로 시점을 돌린다. F/J로 속도, W로 조명, Space로 일시정지, Tab으로 HUD를 제어한다. |
| `sdk/Alpine.app` | D/K로 회전하고 F/J로 축소·확대한다. W로 안티앨리어싱을 전환한다. Space로 물결을 멈추고 Enter로 초기화한다. |
| `sdk/UI Gallery.app` | 창 너비에 따라 버튼이 재배치된다. 마우스 클릭, 방향키와 Enter 또는 패드의 방향과 A로 풍경을 바꾼다. |
| `sdk/Lantern Trail.app` | 두 레벨에서 불씨를 모으고 이정표에서 진행을 저장한다. |
| `sdk/Prism Vault.app` | 금고 안의 프리즘을 정렬해 출구를 연다. |
| `Night Relay.app` | Return을 두 번 누른 뒤 D/F/J/K로 4레인 곡을 연주한다. Tab은 3D 무대 전환이다. |
| `stage/Night Relay.app` | 3D와 공간 음향으로 시작한다. W로 왼쪽 음원 앞의 벽을 올린다. |
| `lean/Night Relay.app` | 2D 전용 리듬 게임이다. |
| `orrery/Orrery.app` | Blender에서 가져온 천체 모형이 등장하는 리듬 게임이다. |
| `sdk/Signal Run.app` | 네 레인에서 표식을 받는 독립 Rust 게임이다. |
| `sdk/Latency Probe.app` | 입력과 소리 사이의 지연을 외부에서 측정할 때 쓰는 도구다. |

## 한 컴퓨터에서 확인하기

터미널에서 이 파일이 있는 폴더로 이동해 실행한다. 첫 명령은 루프백에서 게임 방을 열고 두 클라이언트의 참가, 메시지와 종료를 확인한다. 두 번째는 실제 오디오 출력 없이 한 곡을 재생한다.

```sh
./engine net demo --json
./engine test --headless --json
```

## 같은 LAN에서 방 열기

한 기기에서 첫 번째 명령을 유지한다. 다른 기기에서 LAN Rooms를 열거나 아래 두 명령을 실행한다. 로컬 네트워크 권한이 필요할 수 있다. 방 정보와 메시지는 평문으로 전달되므로 신뢰하는 개발용 LAN에서 사용한다.

```sh
./engine net host --name "연습실" --metadata "echo"
```

```sh
./engine net discover --json
./engine net join --name "연습실" --message "준비 완료" --json
```

## 그래픽과 성능 검사

```sh
./engine profile --offscreen --render 3d --audio spatial --capture-frame 50 --ram-dump --out report
open report/report.html
./engine dump inspect report/frame.ram --json
./engine dump pixel report/frame.ram 320 180 --json
```

GLB, glTF, OBJ와 MTL을 `./engine model 파일.glb --play`로 열 수 있다. HDR 환경 이미지가 있으면 `--environment 파일.hdr`를 붙인다. 새 프로젝트 생성, SDK 소스 테스트와 빌드는 별도 `relay-source.zip`의 `./engine`을 사용한다.

독립 SDK 게임의 버전 지정, 설치와 롤백은 [로컬 배포](release.md)를 참고한다.

Lantern Trail, Prism Vault, Night Relay 0.3.0에서 [내부 렌더링 해상도](release.md#게임-내-렌더링-해상도)를 설정하고 재시작 후 같은 값을 불러올 수 있다.
