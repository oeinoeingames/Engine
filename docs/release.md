# SDK 게임 로컬 배포

Lantern Trail과 Prism Vault는 macOS 앱 또는 Windows x64 ZIP으로 배포할 수 있다. 각 릴리스는 ZIP과 같은 디렉터리의 `manifest.json`으로 구성된다. Python 3.9 이상이 필요하다. 빌드 환경은 [macOS](macos.md)와 [Windows](windows.md)를 참고한다.

## 빌드와 확인

엔진 소스 루트에서 아래 명령을 실행한다. Windows에서 `python3` 대신 `python`을 쓰고 `--target windows`를 지정한다. `--engine`에 이미 빌드한 SDK CLI를 지정하면 CLI 재빌드를 생략한다.

```sh
python3 scripts/release.py build --project examples/lantern-trail --target macos --version 0.1.0
python3 scripts/release.py build --project examples/prism-vault --target macos --version 0.1.0
```

기본 출력은 `dist/roadmap/releases/<게임>/<버전>/<플랫폼>/`이다. macOS 플랫폼 값은 `macos-arm64` 또는 `macos-x64`이며 Windows는 `windows-x64`다. 릴리스 버전은 점으로 구분한 정수 세 개로 지정한다. 같은 게임·버전·플랫폼 경로의 배포본은 덮어쓸 수 없다. macOS 앱 정보에도 지정한 릴리스 버전을 기록하고 패키지를 임시 서명한다.

```sh
python3 scripts/release.py verify dist/roadmap/releases/lantern-trail/0.1.0/macos-arm64/manifest.json
```

매니페스트에는 게임 ID, 버전, 플랫폼, ZIP 이름과 바이트 수, ZIP 및 실행 파일의 SHA-256을 기록한다. 빌드 ID는 게임 ID·버전·플랫폼·ZIP SHA-256을 개행으로 이어 붙인 UTF-8 문자열의 SHA-256이다. 파일의 출처는 매니페스트를 건넨 배포자에게 확인한다. 로컬 전달을 기준으로 하며 macOS Developer ID 공증과 Windows 게시자 서명은 별도 출시 절차다.

## 설치, 업데이트, 롤백

ZIP, 매니페스트, `scripts/release.py`를 대상 컴퓨터에 복사한다. 아래 경로는 배포 파일과 설치 위치에 맞춰 바꾼다.

```sh
python3 release.py install 0.1.0/manifest.json --root ./installed
python3 release.py launch --root ./installed --game lantern-trail
python3 release.py update 0.2.0/manifest.json --root ./installed
python3 release.py launch --root ./installed --game lantern-trail
python3 release.py rollback --root ./installed --game lantern-trail
```

설치 도구는 대상 OS와 아키텍처, ZIP 및 실행 파일 해시를 검사하고 임시 위치에 푼다. macOS에서는 앱의 임시 서명도 검사한다. 검증을 끝낸 빌드는 `installed/<게임>/builds/<빌드 ID>/` 아래에 둔다. 활성 빌드와 직전 빌드는 하나의 상태 파일에 기록한다. 업데이트가 실패하면 기존 활성 빌드로 계속 실행할 수 있다. 롤백은 직전 빌드의 파일을 확인한 뒤 두 빌드의 역할을 바꾼다.

설정과 체크포인트는 게임이 원래 사용하는 저장소에 남는다. 설치 도구는 저장 파일을 변경하지 않는다. 롤백으로 실행 파일을 되돌릴 수 있으나 이전 게임 버전이 이후 저장 스키마를 읽을 수 있는지는 게임별로 검증해야 한다. 두 예제의 릴리스 전 확인에는 외부의 임시 디렉터리를 `RELAY_STORAGE_DIR`에 지정할 수 있다. 일반 사용자는 기존 .app 또는 ZIP을 직접 실행할 수도 있다.

## 로컬 오류 진단

`launch`를 통해 실행한 게임이 실패하면 `installed/<게임>/diagnostics/`에 시각, 플랫폼, 버전, 빌드 ID, 종료 코드와 표준 출력·오류의 마지막 각 32 KiB를 JSON으로 남긴다. 파일은 로컬에만 저장하며 보낼 보고서는 사용자가 직접 선택한다. 게임이 출력한 경로 등은 공유 전에 검토한다.

배포본 리플레이, 화면과 성능 예산은 [검증 기록](verification.md)을 참고한다.

업데이트를 반복 검사하려면 두 게임을 이전 버전과 새 버전으로 빌드해 각각 다른 `--out` 디렉터리에 둔 뒤 아래 명령을 실행한다. 각 디렉터리는 게임별로 현재 플랫폼 매니페스트 한 개를 포함해야 한다. 스크립트는 이전 패키지에서 체크포인트를 만든 뒤 손상된 ZIP 거부, 정상 업데이트, 동일한 저장 복원, 롤백 및 로컬 오류 보고서를 검사한다.

```sh
python3 scripts/verify-release.py --baseline dist/roadmap/previous --updated dist/roadmap/current --out dist/roadmap/release-verification.json
```

로드맵의 0.1.0 → 0.2.0 검사는 같은 최종 게임 소스로 배포 버전만 바꿔 진행했다. 저장 스키마 마이그레이션은 [로드맵 검증](roadmap-verification.md)의 별도 테스트에서 확인한다. macOS arm64 결과는 `dist/roadmap/release-verification.json`에 남긴다.

## 게임 내 렌더링 해상도

Lantern Trail과 Prism Vault의 macOS·Windows 0.3.0 패키지에서 타이틀 또는 일시 정지 메뉴의 **설정 → 렌더링 해상도**를 연다. 키보드의 좌우 방향키 또는 패드의 좌우 방향으로 960×540, 1280×720, 1920×1080, 2560×1440, 3840×2160 중 하나를 고른다. 선택은 플레이 중에도 적용되며 게임을 종료했다가 다시 실행해도 유지된다.

이 항목은 화면을 그리는 내부 버퍼의 픽셀 크기를 정한다. 게임 창의 크기는 창 테두리나 전체 화면 설정으로 조절한다. 창과 내부 버퍼의 화면비가 다르면 16:9 화면을 창에 맞춰 배치하고 남는 영역에 검은 여백을 둔다. 기본값은 1280×720이며, 이전 버전의 저장에서 렌더링 해상도 설정을 처음 읽을 때도 이 기본값을 사용한다. 더 큰 내부 해상도는 GPU 작업과 메모리 사용량을 늘릴 수 있다. 그래픽 장치가 선택한 크기의 버퍼를 만들 수 없으면 렌더링 오류가 발생한다. 개발용 오프스크린 캡처의 해상도는 검증 명령에서 정한다.

Lantern Trail은 Windows와 macOS에서 CPU가 그리는 2D 캔버스를 최대 1920×1080으로 유지한다. 1440p와 2160p에서는 이 캔버스가 선택한 크기의 GPU 렌더 버퍼로 확대된다.

Night Relay의 macOS·Windows 0.3.0에서는 타이틀과 일시 정지 화면에서 K 또는 패드 Y로 설정을 연다. D/K 또는 패드 X/Y로 같은 다섯 프리셋을 고른 뒤 Return 또는 패드 Start로 적용한다. Esc 또는 패드 View로 선택을 취소한다.

이전 2세대 설정을 만든 두 예제로 업데이트를 검사할 때는 `scripts/verify-release.py`에 `--settings-v3-upgrade`를 지정한다.
