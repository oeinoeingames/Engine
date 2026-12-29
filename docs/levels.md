# 레벨과 프리팹

레벨 인덱스는 시작 장면, 장면과 프리팹 파일 목록, 에셋 ID와 의존성을 정의한다. 인덱스와 장면·프리팹의 현재 형식 버전은 1이다. 저장된 체크포인트나 리플레이가 장면·스폰·오브젝트를 찾을 수 있도록 ID를 유지한다. 파일을 옮길 때는 경로를 바꾸고 ID를 유지할 수 있다.

## 프로젝트 인덱스

다음 인덱스는 두 장면을 등록하고 `court`의 `entry`에서 시작한다.

```json
{
  "version": 1,
  "start": {"scene": "court", "spawn": "entry"},
  "scenes": [
    {"id": "court", "path": "levels/court.json"},
    {"id": "vault", "path": "levels/vault.json"}
  ],
  "prefabs": [{"id": "gate", "path": "prefabs/gate.json"}],
  "assets": [
    {"id": "gate-model", "path": "assets/gate.rmodel", "source": "art/gate.glb"}
  ]
}
```

경로는 인덱스 디렉터리를 기준으로 하며 구분자는 `/`다. 절대 경로와 `.`, `..` 경로 요소는 사용하지 않는다. ID에는 ASCII 영문·숫자, 밑줄, 하이픈, 마침표를 쓸 수 있다. ID는 장면·프리팹·에셋 목록 각각에서 고유해야 한다. 오브젝트 ID와 스폰 ID는 장면마다 각각 고유해야 한다.

`prefabs`, `assets`, 에셋의 `dependencies`와 `source`는 선택 항목이다. `dependencies`는 같은 인덱스에 등록한 에셋 ID의 배열이다. 없는 ID와 순환 의존성은 검증 오류다. `path`는 배포본에서 읽을 변환 결과이고 `source`는 제작용 원본이다.

## 장면 파일

```json
{
  "version": 1,
  "properties": {"title": "Courtyard"},
  "spawns": [{"id": "entry", "position": [0, 0, 0]}],
  "objects": [
    {"id": "frame", "kind": "wall"},
    {
      "id": "exit",
      "parent": "frame",
      "prefab": "gate",
      "position": [4, 0, 8],
      "properties": {"material": {"color": "amber"}}
    }
  ],
  "transitions": [
    {"trigger": "exit", "target": {"scene": "vault", "spawn": "entry"}}
  ]
}
```

오브젝트에서 `id`는 필수다. `parent`는 같은 장면의 오브젝트를 가리킨다. `position`, `rotation`, `scale`은 부모 기준의 XYZ 값이며, 해당 값이 상속되지 않으면 각각 `[0, 0, 0]`, `[0, 0, 0]`, `[1, 1, 1]`이다. 회전 단위는 라디안이다. 배율, X·Y·Z 회전, 이동 순서로 로컬 변환을 적용한 뒤 부모의 월드 변환을 적용한다. 장면을 불러오면 각 오브젝트의 `world_transform`에서 월드 위치와 변환 행렬을 읽을 수 있다. `kind`는 게임이 해석하는 문자열이며 기본값은 `"object"`다. `asset`은 인덱스의 에셋 ID다. `properties`는 게임에서 읽는 JSON 객체로 타일 배치, 충돌 치수, 재질과 같은 데이터를 넣을 수 있다.

`trigger`는 현재 장면의 오브젝트 ID다. 게임에서 트리거 진입이나 상호작용을 처리한 뒤 전환 목적지 장면과 스폰을 읽는다. 새 레벨을 추가하려면 파일을 인덱스에 등록하고 들어오는 전환의 `target`을 연결한다.

## 프리팹 파일과 오버라이드

```json
{
  "version": 1,
  "kind": "gate",
  "asset": "gate-model",
  "scale": [2, 2, 2],
  "properties": {"material": {"color": "gray", "metalness": 0.8}}
}
```

프리팹은 오브젝트의 기본 데이터를 정의한다. 프리팹에 다른 프리팹의 ID를 `extends`로 지정하면 상속할 수 있다. 오브젝트의 `prefab`은 인스턴스에 적용할 프리팹 ID다. 프리팹에는 장면 전용인 `id`와 `parent`가 없다.

인스턴스나 하위 프리팹에 작성한 변환과 스칼라 필드는 상속 값을 덮어쓴다. `properties` 안의 JSON 객체는 키별로 재귀 병합된다. 배열과 스칼라는 해당 값 전체가 교체된다. 위 예시에서 `exit`는 회색 대신 호박색 재질을 쓰며 `metalness` 값과 배율을 상속한다.

## physics 속성

`properties.physics`가 있는 오브젝트는 `engine::physics::LevelPhysics::build`에서 물체와 콜라이더가 된다. 사용법은 [물리](physics.md)에 있다.

```json
"physics": {
  "body": "dynamic",
  "shape": {"type": "capsule", "radius": 0.4, "half_height": 0.6},
  "density": 1.0, "friction": 0.6, "restitution": 0.1, "rolling_resistance": 0.02,
  "layer": 1, "mask": 4294967295,
  "trigger": false, "bullet": false,
  "lock": ["rx", "rz"]
}
```

`shape`만 필수다. `body`는 `static`(기본), `dynamic`, `kinematic`이다. 기본값은 밀도 1, 마찰 0.5, 반발 0, 구름 저항 0.02, `layer` 1, `mask` 전체다. `lock`은 `x`, `y`, `z`, `rx`, `ry`, `rz`의 배열이다.

| `type` | 필드 | 허용하는 배율 |
|---|---|---|
| `sphere` | `radius` | 세 축이 같아야 한다 |
| `capsule` | `radius`, `half_height` | 세 축이 같아야 한다 |
| `cylinder` | `radius`, `half_height` | X와 Z가 같아야 한다 |
| `box` | `half` [x, y, z] | 자유 |
| `hull` | `points`(생략하면 메시 콜백) | 자유 |
| `mesh` | 없음(메시 콜백) | 자유, 동적 물체 불가 |
| `heightfield` | `columns`, `rows`, `spacing` [x, z], `heights` | 뒤집기 불가, 동적 물체 불가 |

위치와 회전은 오브젝트의 월드 변환에서 얻고 배율은 도형에 적용한다. 전단이 생긴 변환, 알 수 없는 필드, 범위를 벗어난 값은 `파일:objects[번호].properties.physics.필드: 메시지` 형식의 진단이 되며 모든 문제를 한 번에 보고한다. 프리팹의 `physics`는 다른 `properties`처럼 키별로 재귀 병합된다.

## 로딩, 검사, 재가져오기

게임은 `engine::level::LevelProject::load`에 인덱스의 상대 경로와 바이트 읽기 함수를 전달한다. 패키지와 개발용 파일 트리에서 같은 경로를 사용한다. `scene(id)`는 프리팹이 해석된 장면을 반환한다. `Scene::spawn_into`는 각 오브젝트를 기존 `World`에 별도 엔티티로 추가하고 오브젝트 ID에서 엔티티 핸들로 연결하는 맵을 반환한다. 게임은 이 맵을 사용해 충돌, 렌더링과 상호작용 컴포넌트를 추가할 수 있다.

```sh
./engine level check --project examples/lantern-trail --json
./engine level reimport --project examples/prism-vault --json
./engine level watch --project examples/prism-vault --json --reimport
```

프로젝트에 여러 인덱스가 있다면 `--index`로 프로젝트 기준 상대 경로를 지정한다. `watch --once`는 한 번 검사한다. 지속 감시는 JSON 모드에서 변경마다 JSON 한 줄과 `changed` 목록을 출력한다. 검사와 재가져오기 결과의 상태는 `current`, `stale`, `error`, `reimported`로 표시한다. 진단의 `file`, `field`, `message`에서 잘못된 참조와 경로를 확인한다.

모델 원본은 필요한 데이터를 포함한 GLB 또는 이미 변환한 `.rmodel`로 제공한다. GLB 에셋에는 `"environment": {"path": "art/room.hdr", "intensity": 1.0, "yaw": 0.0}`을 추가할 수 있다. HDR 경로도 인덱스 디렉터리 기준이며 변경 감시에 포함된다. 강도의 기본값은 1.0이며 0 이상이어야 한다. 수직 축 회전 `yaw`의 단위는 도이며 기본값은 0이다.

재가져오기는 원본 내용을 검사하고 변환 결과의 바이트가 바뀌면 에셋 파일을 교체한다. 환경 원본을 지정하면 변환 결과 파일을 삭제한 뒤에도 같은 HDR 조명을 재생성할 수 있다. 기존 인덱스에서 환경 원본이 생략된 경우에는 기존 변환 결과의 환경 데이터를 이어 쓴다. 배치와 재질 오버라이드는 계속 장면과 프리팹에 저장된다.
