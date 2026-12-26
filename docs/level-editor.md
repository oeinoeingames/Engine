# 로컬 레벨 편집기

엔진 저장소 루트에서 Node.js 22 이상으로 실행한다. 터미널에 표시된 루프백 주소를 브라우저로 연다. 패키지 설치 없이 사용할 수 있다. 검사와 재가져오기에는 엔진 CLI를 빌드할 수 있는 Rust 환경이 필요하다.

```sh
node tools/level-editor/server.mjs examples/lantern-trail
node tools/level-editor/server.mjs examples/prism-vault --port 4320
```

편집기는 지정한 프로젝트 폴더 안에서 `levels/index.json`, `project.levels.json` 순서로 인덱스를 찾는다. 다른 경로를 쓰는 프로젝트는 `--index CONTENT/index.json`을 전달한다. `Validate`와 `Reimport assets`에도 이 경로를 사용한다. CLI 실행 파일이 이미 있으면 절대 경로를 `RELAY_LEVEL_EDITOR_CLI` 환경 변수로 지정할 수 있다.

## 배치와 편집

왼쪽의 장면을 열면 오브젝트와 시작 지점이 표시된다. 트리 또는 미리보기에서 배치 대상을 선택한다. 선택한 오브젝트나 시작 지점을 드래그하면 현재 투영면에서 움직인다. 빈 공간을 드래그해 화면을 이동하고, 휠로 확대하거나 `Fit`으로 전체 배치를 맞춘다. 겹치는 오브젝트는 트리에서 선택한 뒤 방향키로 움직일 수 있다.

- `XY`, `XZ`, `ZY`는 직교 투영이다. 2D 타일 데이터는 XY에 표시되고, 3D 배치는 XZ에서 시작한다. 미리보기는 위치, 부모 관계, 충돌 경계와 시작 지점을 그린다. 모델과 재질은 게임에서 확인한다.
- `Snap`은 타일 장면에서 타일 폭의 절반, 일반 장면에서 0.25 단위에 위치를 맞춘다. Inspector에서는 위치·라디안 회전·스케일을 직접 입력할 수 있다.
- `Object references`와 `Property overrides`에서 인스턴스의 참조와 속성을 변경한다. 상속된 값은 표시되며, 인스턴스를 수정해도 프리팹 파일은 그대로 유지된다. JSON 속성은 `Apply`를 눌러 반영한다.
- `Scene settings`에서 장면 속성과 기존 전환 목록을 편집한다. 오브젝트 ID와 장면 목록을 추가하거나 바꾸는 작업은 소스 JSON에서 한다.
- `Ctrl/⌘ Z`로 실행 취소하고 `Ctrl/⌘ Shift Z`로 다시 실행한다. `Save scene` 또는 `Ctrl/⌘ S`로 현재 장면 JSON을 저장한다. 저장한 뒤에도 현재 장면의 실행 취소 기록을 사용할 수 있다.

## 디스크 변경과 진단

외부 편집기로 장면을 바꾸면 편집기가 변경을 읽는다. 현재 장면에 로컬 수정 사항이 있는 동안 외부 파일이 바뀌면 저장이 중단된다. `Reload from disk`를 선택하면 로컬 수정 사항을 버리고 디스크 파일을 연다.

인덱스가 참조하는 모델 소스, 환경 맵 또는 빌드된 에셋이 바뀌면 `Diagnostics`에 경로가 표시된다. `Validate`는 저장된 파일을 엔진의 `level check`로 검사한다. `Reimport assets`는 `level reimport`를 실행해 변경된 모델 결과물을 갱신한다. 저장 직후에도 CLI 검사가 실행되며 오류의 파일, 필드, 메시지가 표시된다.

게임 렌더러에서 저장한 배치를 확인하려면 저장소 루트에서 해당 예제를 실행한다.

```sh
./engine run --project examples/lantern-trail
./engine run --project examples/prism-vault
```
