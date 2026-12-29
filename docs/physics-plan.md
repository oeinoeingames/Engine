# 물리 엔진 구현 계획

기존 `scene::PhysicsWorld`(정적 AABB와 이동 AABB)를 실제 게임에 쓸 수 있는 물리 엔진으로 확장한다. 외부 물리 라이브러리는 쓰지 않는다. `scene`이 `no_std + alloc`이고 Switch까지 같은 코드로 돌아야 하기 때문이다.

## 결정 사항

1. **월드는 하나다.** `PhysicsWorld`를 확장한다. 카메라(`OrbitCamera`)와 음원 가림(`Listener::trace`)이 새 물체도 그대로 보게 하기 위해서다.
2. **기존 동작을 보존한다.** 축 정렬 박스에 대한 `move_body`, `step`, `step_filtered`, `CharacterController`, `TriggerTracker`, `raycast`의 결과는 바뀌지 않는다. 기존 예제의 리플레이 기대값과 단위 테스트의 기대 수치를 고치지 않는다.
3. **핸들은 세대 번호를 가진다.** 콜라이더 번호 `usize`를 `ColliderId { index, generation }`로 바꾼다(`Copy + Eq + Ord + Hash + Debug`, 정렬은 index 우선, `index()` 제공). 삭제된 핸들은 재사용된 자리를 가리키지 않는다. 사용처인 `prism-vault`, `lantern-trail`, 기존 테스트의 타입만 맞춘다. `BodyId`, `JointId`도 같은 방식이다.
4. **2D도 같은 솔버를 쓴다.** 축 잠금(Z 이동, X·Y 회전)과 두께가 있는 도형으로 처리한다. Y가 아래로 증가하는 2D도 있으므로 위 방향을 상수로 가정하지 않는다.
5. **결정적이다.** 같은 빌드에서 같은 입력은 비트까지 같은 결과를 낸다. 해시 순회, 시계, 전역 난수를 쓰지 않고 접촉 쌍을 ID 순으로 정렬한다. 수학 함수는 `libm`만 쓴다. `PhysicsWorld: Clone`으로 스냅샷과 되감기를 지원한다.
6. **잘못된 입력에 패닉하지 않는다.** NaN·무한대·음수 크기, 삭제된 핸들은 `Option`/`bool`/`Result`로 알린다. NaN이 월드에 들어가지 않게 한다. `unsafe`를 쓰지 않는다.

## 파일 구성

```text
crates/scene/src/physics.rs            모듈 선언, 기존 공개 타입 재수출
crates/scene/src/physics/
  aabb.rs        Aabb와 구간 교차(기존 코드 이동)
  filter.rs      CollisionFilter, ColliderKind
  shape.rs       Shape, 질량 특성, support, AABB
  hull.rs        볼록 껍질 생성과 면·모서리 자료
  mesh.rs        정적 삼각형 메시(BVH), 높이맵
  tree.rs        동적 AABB 트리
  gjk.rs         거리, 도형 캐스트
  contact.rs     쌍별 접촉면 생성
  body.rs        RigidBody, BodyId, 힘과 충격
  world.rs       PhysicsWorld 저장소와 simulate
  solver.rs      접촉·관절 솔버, 섬, 수면
  joint.rs       관절
  query.rs       레이, 도형 캐스트, 겹침, 최근접점
  events.rs      접촉·트리거 이벤트, TriggerTracker
  character.rs   기존 CharacterController와 새 캡슐 컨트롤러
  combat.rs      휘두르기 판정, 중복 타격 방지, 폭발, 탄도
  volume.rs      중력·바람·부력 영역
  chain.rs       밧줄·망토용 버렛 사슬
  debug.rs       디버그 선
  tests/         주제별 테스트
crates/engine/src/physics.rs           레벨 파일 연결, Entity 연결(feature 3d)
examples/physics-lab/                  실행 예제와 리플레이
docs/physics.md                        사용 가이드(한국어)
```

파일당 600줄 안팎을 넘기지 않는다. 수학 보강(`Quat` 곱·켤레·벡터 회전·적분, `Mat3`)은 `math.rs`에 둔다.

## 1단계: 도형, 광역 검사, 질의

- `Shape`: `Sphere`, `Capsule`(로컬 Y축, 반지름, 반높이), `Box`, `Hull`, `Mesh`, `HeightField`. 무거운 자료는 `Arc`로 공유한다. 원기둥은 16각 기둥 껍질 생성 함수로 제공한다. `Mesh`와 `HeightField`는 정적·키네마틱 전용이고, 동적 바디에 붙이면 오류다.
- `Pose { position, rotation }`: 합성, 역변환, 보간.
- `ColliderDesc`: 도형, 로컬 포즈, 밀도, 마찰, 반발, 필터, `Solid`/`Trigger`, `user_data: u64`, 한 방향 통과 면(`one_way: Option<Vec3>`). `insert_collider(desc, Option<BodyId>)`, `remove_collider`, 변경 함수를 제공한다. 기존 `add_collider(Aabb)`와 `add_filtered_collider`는 이를 감싼다.
- 기존 API에는 두께가 0인 축을 가진 AABB와 매우 큰 AABB가 들어온다. 이 콜라이더들이 계속 동작해야 한다. 회전 없는 AABB 콜라이더는 원래 `min/max`를 그대로 보관해 기존 경로의 수치를 보존한다.
- 동적 AABB 트리: 여유 폭, 삽입·삭제·이동·재균형. 레이, AABB, 쌍 탐색을 제공한다. 결과는 ID 순으로 정렬한다. 기존 전체 순회와 같은 결과인지 무작위 비교 테스트를 둔다.
- GJK 거리(구와 캡슐은 점·선분에 반지름을 더한 도형으로 처리)와 보수적 전진 방식의 도형 캐스트. 반복 상한을 둔다.
- 질의: `raycast`(가장 가까운 것, 전체, 조건 콜백, 특정 바디 제외, 트리거 포함 여부), `cast_shape`, `cast_shape_all`, `overlap_shape`, `closest_point`, `contains_point`. 결과에 `ColliderId`, `BodyId`, 거리, 위치, 법선이 있다. 법선은 맞은 표면에서 질의한 쪽을 향한다.
- 기존 `move_body`는 회전 없는 박스에는 기존 산식을, 다른 도형에는 도형 캐스트를 쓴다.

## 2단계: 강체

- `BodyKind::{Static, Kinematic, Dynamic}`. `BodyDesc`에 포즈, 선·각속도, 감쇠, 중력 배율, 축 잠금 6개, 수면 허용, `bullet`, `user_data`. 질량과 관성 텐서는 콜라이더 밀도에서 합산하고 직접 지정할 수도 있다.
- `apply_force`, `apply_force_at`, `apply_impulse`, `apply_impulse_at`, `apply_torque`, `apply_angular_impulse`, `set_velocity`, 순간이동, `move_kinematic(다음 포즈)`(속도를 역산해 위에 있는 물체를 나른다). 힘은 한 번의 `simulate` 뒤 지운다.
- 접촉면: 구·캡슐끼리는 해석적으로, 다면체끼리는 SAT(면 법선 + 모서리 외적)와 면 자르기로 최대 4점을 만든다. 구·캡슐 대 다면체는 GJK, 깊이 겹치면 면 SAT를 쓴다. 메시와 높이맵은 BVH로 후보 삼각형을 찾아 삼각형마다 처리하고, 내부 모서리에 걸리지 않도록 법선을 보정한다. 접촉점에 특징 ID를 주고 다음 틱에 충격량을 이어받는다.
- 솔버: 소프트 접촉을 쓰는 부분 스텝 방식(기본 4회). 부분 스텝마다 속도 적분 → 웜 스타트 → 편향 포함 풀이 → 위치 적분 → 편향 없는 이완, 마지막에 반발을 적용한다. 쿨롱 마찰은 접선 두 축을 합친 크기로 제한한다. 마찰은 기하 평균, 반발은 큰 값을 쓴다.
- 접촉·관절로 이은 섬 단위 수면. 충격, 이동, 접촉한 물체의 삭제나 이동으로 깨어난다.
- 빠른 물체: 한 틱의 이동이 자신의 최소 반경에 비해 크면 정적·키네마틱 물체에 캐스트해 뚫림을 막는다. `bullet`은 동적 물체도 검사한다. 멈춘 뒤에도 다음 틱에 정상 접촉이 생겨야 한다.
- 이벤트: `contact_events()`(시작·지속·종료, 두 콜라이더, 위치, 법선, 충격량), `trigger_events()`(진입·체류·이탈). 콜라이더를 삭제하면 종료 이벤트가 나온다. 순서는 결정적이다. 타격음 등에 쓸 최대 충격량을 담는다.
- `simulate(seconds)`. `interpolated_pose(id, alpha)`로 직전 틱과 보간한다. 순간이동은 보간하지 않는다.
- `clone()`한 월드와 원본이 이후 같은 결과를 내야 한다. 비교용 `state_hash()`를 제공한다.

## 3단계: 관절

`Fixed`, `Ball`(원뿔·비틀림 제한), `Hinge`(각도 제한, 모터), `Slider`(거리 제한, 모터), `Distance`(최소·최대 길이, 스프링). 공통으로 연결한 물체끼리의 충돌 여부, 파괴 충격량(파괴 이벤트), 모터 최대 힘을 둔다. 래그돌을 만드는 `Ragdoll` 조립 함수도 제공한다. 뼈 목록(부모, 캡슐, 제한 각)을 받아 바디와 관절을 만들고 뼈별 월드 포즈를 돌려준다.

## 4단계: 게임플레이 기능

- **`CapsuleController`**: 벽 미끄러짐, 최대 경사, 계단 오르기, 내리막 지면 밀착, 중력과 점프, 코요테 시간, 점프 버퍼, 가변 점프 높이, 공중 제어, 움직이는 발판(회전 포함) 따라가기, 동적 물체 밀기, 앉기와 일어서기(머리 위 검사), 한 방향 발판과 아래로 통과, 넉백. 상태는 `grounded`, 지면 법선, 지면 콜라이더, 벽 접촉, 천장 접촉, 착지 순간의 속도로 돌려준다. 위 방향은 설정값이다. 2D 평면에서는 축 하나를 잠근다.
- **위에서 내려다보는 이동**: 많은 적이 서로 겹치지 않게 밀어내는 `separate_agents`(위치, 반경, 무게, 고정 여부). 결과는 나열 순서에 의존하지 않아야 한다. 두 물체가 정확히 같은 위치에 있어도 분리한다.
- **전투**: 직전 틱과 이번 틱의 칼날 선분 사이를 훑는 `sweep_blade`(회전이 크면 세분), 부채꼴 `overlap_cone`, 공격 한 번에 대상당 한 번만 맞히는 `HitTracker`(재타격 간격 지원), 벽 가림을 검사하는 `explode`(거리 감쇠, 대상별 피해 비율과 충격), 탄도 예측 `launch_velocity`와 `predict_path`, 관통·도탄·유도를 지원하는 `Projectile`.
- **영역**: 트리거에 붙이는 `ForceVolume`(방향 중력, 점 중력, 바람, 부력과 저항). `simulate`에서 적용한다.
- **`Chain`**: 고정점, 길이 구속, 감쇠, 바람, 월드 및 구·캡슐 충돌이 있는 버렛 사슬. 망토와 밧줄에 쓴다.
- **디버그 선**: 도형, 접촉점, 법선, 관절, AABB, 수면 상태를 `(시작, 끝, 색)`으로 콜백에 전달한다.

## 5단계: 엔진 연결

- `engine::physics`: `Entity`와 `user_data` 상호 변환, 레벨 `properties.physics`를 읽는 `LevelPhysics::build(&Scene, 메시 콜백) -> Result<_, Vec<Diagnostic>>`. 오브젝트 ID로 `BodyId`와 `ColliderId`를 찾는다. 알 수 없는 필드, 잘못된 값, 동적 메시를 `파일:필드: 메시지`로 알린다. 프리팹의 재귀 병합이 그대로 적용된다.

```json
"physics": {
  "body": "dynamic",
  "shape": {"type": "capsule", "radius": 0.4, "half_height": 0.6},
  "density": 1.0, "friction": 0.6, "restitution": 0.1,
  "layer": 1, "mask": 4294967295,
  "trigger": false, "bullet": false,
  "lock": ["rx", "rz"]
}
```

- 오브젝트의 월드 변환에서 위치와 회전을 얻고 배율은 도형에 적용한다. 도형이 표현할 수 없는 배율(비균등 구 등)과 전단은 오류다.
- `scene::Mesh`와 `ModelData`에서 충돌 메시와 볼록 껍질을 만드는 함수를 둔다.
- 예제 `physics-lab`: 상자 탑, 경사로와 계단, 움직이는 발판, 경첩 문, 래그돌, 폭발, 부력 영역이 있는 방 하나를 캡슐 캐릭터로 돌아다닌다. 디버그 선 표시를 켤 수 있다. 상태를 JSON으로 관찰하고 `replays/`의 입력 기록으로 검사한다.
- 문서: `docs/physics.md`(코드 조각은 `crates/engine/src/lib.rs`의 `guides`에 등록해 컴파일 검사), `docs/sdk.md`의 물리 문단, `docs/levels.md`의 `physics` 속성, `crates/scene/README.md`, `AGENTS.md` 변경 지점 표, `ARCHITECTURE.md` 7절의 "자체 물리 엔진 보류" 문장을 현재 상태에 맞춘다.

## 통과 조건

| 항목 | 기준 |
|---|---|
| 기존 동작 | 모든 기존 테스트와 예제 리플레이가 기대 수치 수정 없이 통과 |
| 낙하 | 자유 낙하 1초 위치 오차 2% 이내, 반발 0.5 공의 첫 반등 높이가 이론값의 ±15% |
| 마찰 | 경사각이 마찰각보다 작으면 정지, 크면 미끄러짐 |
| 쌓기 | 1m 상자 10개 탑이 10초 뒤 수평 이탈 0.05m 이하이고 모두 수면 |
| 관통 | 두께 0.02m 벽에 초속 200m의 반경 0.05m 구를 쏘아도 통과하지 않음 |
| 관성 | 마찰·반발 없는 충돌 전후 운동량 오차 1% 이내, 긴 상자의 관성 텐서가 해석값과 일치 |
| 메시 바닥 | 평평한 격자 메시 위를 미끄러지는 상자와 캡슐이 삼각형 경계에서 튀지 않음 |
| 관절 | 10마디 사슬이 10초 뒤 연결점 오차 0.02m 이하, 경첩 제한 각 초과 2도 이하 |
| 캐릭터 | 0.3m 계단 오름, 0.6m 턱 막힘, 45도 제한에서 40도 오름·50도 못 오름, 발판 위에서 상대 위치 유지, 모서리에서 떨림 없음 |
| 결정성 | 물체 200개 600틱을 두 번 실행한 `state_hash` 일치, 중간 `clone` 뒤 결과 일치 |
| 견고성 | 시드를 고정한 무작위 도형·삭제·충격 시나리오에서 패닉과 NaN 없음 |
| 성능 | 릴리스 빌드, 개발 Mac에서 깨어 있는 상자 500개의 `simulate` 평균 4ms 이하, 정적 콜라이더 10,000개 중 레이 한 번 평균 20µs 이하. 측정값과 조건을 문서에 기록 |
