# 물리

`engine::scene`의 `PhysicsWorld` 하나가 레이 검사, 강체, 관절, 캐릭터와 전투 판정을 맡는다. 3D를 기본으로 하며 2D 게임은 축을 잠가 같은 계산을 쓴다. `core + alloc`과 `libm`만 사용하므로 모든 대상에서 빌드된다. 전체 예제는 `examples/physics-lab`에 있다.

## 기본 흐름

고정 틱마다 `simulate`를 한 번 호출한다. 강체는 `BodyDesc`로 만들고 콜라이더를 붙인다. 콜라이더의 밀도에서 질량과 관성이 계산된다.

```rust
use engine::scene::*;

let mut world = PhysicsWorld::default();
world.add_collider(Aabb::new(Vec3(-10.0, -1.0, -10.0), Vec3(10.0, 0.0, 10.0)));

let body = world.add_body(BodyDesc::dynamic(Vec3(0.0, 3.0, 0.0))).unwrap();
let shape = ColliderDesc::new(Shape::cuboid(Vec3(0.5, 0.5, 0.5))).material(0.6, 0.1);
world.insert_collider(shape, Some(body)).unwrap();

for _ in 0..120 {
    world.simulate(1.0 / 60.0);
}
assert!((world.body(body).unwrap().position().1 - 0.5).abs() < 0.02);
```

- `BodyKind::Static`은 움직이지 않는다. `Kinematic`은 지정한 속도나 `move_kinematic`의 목표를 따르며 힘과 접촉의 영향을 받지 않는다. `Dynamic`은 중력, 힘, 접촉, 관절의 영향을 받는다.
- `apply_force`와 `apply_torque`는 다음 `simulate` 한 번에만 작용한다. `apply_impulse`는 속도를 바로 바꾼다. `teleport`는 보간 없이 위치를 옮긴다.
- 화면은 `interpolated_pose(id, alpha)`로 직전 틱과 현재 틱 사이를 그린다.
- 핸들은 세대를 가진다. 삭제한 물체의 핸들은 `None`이나 `false`를 반환한다. 유한하지 않은 값과 음수 크기는 거부한다.

## 도형과 필터

`Shape`는 `Sphere`, `Capsule`(로컬 Y축), `Box`, `Hull`(정점 64개까지), `Mesh`, `HeightField`다. 원기둥은 16각 볼록 껍질이다. `Mesh`와 `HeightField`는 정적·키네마틱에만 쓰며 앞면 한쪽만 막는다. 삼각형 사이의 내부 모서리는 걸리지 않게 법선을 보정한다.

`ColliderDesc`에는 로컬 위치·회전, 밀도, 마찰, 반발, `CollisionFilter`, 트리거 여부, `user_data`, 한쪽 통과 방향(`one_way`)을 지정한다. 두 필터는 서로의 `layer`가 상대의 `mask`에 포함될 때 만난다. 접촉 마찰은 두 값의 기하평균, 반발은 큰 값이다. 구, 캡슐, 원기둥에는 구름 저항(`rolling_resistance`, 기본 0.02)이 작용한다. 두 콜라이더 값의 기하평균이며 그보다 완만한 경사에서는 공이 멈춰 있는다. 캡슐과 원기둥은 긴 축 둘레의 구름에만 작용한다. 어느 한쪽이 0이면 꺼진다. 면이 4mm 미만으로 겹치는 상자끼리, 즉 모서리나 꼭짓점만 닿은 상자끼리는 접촉을 만들지 않는다.

## 질의

```rust
use engine::scene::*;

let mut world = PhysicsWorld::default();
let id = world
    .insert_collider(ColliderDesc::new(Shape::sphere(1.0)).at(Vec3(0.0, 0.0, -5.0)), None)
    .unwrap();
let filter = QueryFilter::default();

let ray = world.raycast_with(Vec3::ZERO, Vec3(0.0, 0.0, -10.0), &filter).unwrap();
assert_eq!(ray.collider, Some(id));
assert!((ray.distance - 4.0).abs() < 1.0e-3);

let swept = world.cast_shape(&Shape::sphere(0.5), Pose::IDENTITY, Vec3(0.0, 0.0, -10.0), &filter);
assert!(swept.is_some());
assert!(world.contains_point(Vec3(0.0, 0.0, -5.0), &filter).contains(&id));
assert!(world.closest_point(Vec3::ZERO, 10.0, &filter).is_some());
```

`raycast_all`과 `cast_shape_all`은 가까운 순서로 전부 반환하고 `overlap_shape`는 겹친 콜라이더를 반환한다. `QueryFilter`로 트리거 포함, 물체 제외, 조건 함수를 지정한다. 법선은 맞은 표면에서 질의 쪽을 향한다.

## 접촉, 트리거, 수면

`simulate` 뒤 `contact_events()`는 시작·유지·종료를, `trigger_events()`는 진입·유지·이탈을 ID 순서로 알려준다. 접촉 사건에는 위치, 법선, 충격량 합과 최대값이 있다. 콜라이더를 삭제하면 다음 사건 목록에 종료가 들어온다. 겹친 섬이 잠깐 멈춰 있으면 수면에 들어가며 충격, 속도 지정, 닿은 물체의 이동이나 삭제로 깨어난다.

빠른 물체는 정적·키네마틱 표면을 가로질러 지나가지 않는다. 동적 물체를 상대로도 검사하려면 `BodyDesc::bullet`을 켠다.

## 관절과 래그돌

`JointDesc`는 `fixed`, `ball`(원뿔·비틀림 제한), `hinge`, `slider`, `distance`를 제공한다. 기준점은 월드 좌표다. 세계에 고정하려면 `BodyDesc::fixed` 물체를 상대로 둔다. `limit`, `cone`, `motor`, `spring`, `breaking`, `colliding`으로 조건을 더한다. 끊어진 관절은 `joint_events()`에 나온다. 코드의 이름은 `PhysicsJoint`다(`Joint`는 애니메이션 관절).

```rust
use engine::scene::*;

let mut world = PhysicsWorld::default();
let frame = world.add_body(BodyDesc::fixed(Vec3::ZERO)).unwrap();
let door = world.add_body(BodyDesc::dynamic(Vec3(1.0, 0.0, 0.0))).unwrap();
let panel = ColliderDesc::new(Shape::cuboid(Vec3(1.0, 1.0, 0.05)));
world.insert_collider(panel, Some(door)).unwrap();
let hinge = world
    .add_joint(JointDesc::hinge(frame, door, Vec3::ZERO, Vec3::Y).limit(-1.5, 1.5).motor(1.0, 50.0))
    .unwrap();
for _ in 0..60 {
    world.simulate(1.0 / 60.0);
}
assert!(world.joint_value(hinge).unwrap().abs() > 0.5);
```

`Ragdoll::build`는 부모, 캡슐 자세, 관절 기준점, 제한 각을 담은 `BoneDesc` 목록으로 물체와 관절을 만들고 `poses`로 뼈별 월드 자세를 돌려준다.

## 캐릭터

`CapsuleController`는 강체가 아닌 키네마틱 캡슐이다. `simulate` 다음에 `step`을 호출해야 움직이는 발판을 지연 없이 따라간다.

```rust
use engine::scene::*;

let mut world = PhysicsWorld::default();
world.add_collider(Aabb::new(Vec3(-10.0, -1.0, -10.0), Vec3(10.0, 0.0, 10.0)));
let mut hero = CapsuleController::new(CharacterConfig::default(), Vec3(0.0, 0.92, 0.0));
for _ in 0..30 {
    world.simulate(1.0 / 60.0);
    let input = CharacterInput { direction: Vec3::X, ..CharacterInput::default() };
    hero.step(&mut world, input, 1.0 / 60.0);
}
assert!(hero.state().grounded && hero.position().0 > 2.0);
```

벽 미끄러짐, 최대 경사, 계단 오르기, 내리막 접지, 점프(코요테 시간, 선입력, 가변 높이), 공중 조작, 발판 따라가기, 동적 물체 밀기, 앉기와 머리 위 확인, 한쪽 통과 발판과 내려오기(`drop_down`), 넉백(`knockback`)을 처리한다. `state()`는 접지, 지면 법선과 콜라이더, 벽, 천장, 착지 속도를 알려준다. `CharacterConfig::up`으로 위 방향을 바꾸고(Y가 아래로 커지는 2D는 `-Vec3::Y`) `locked_axis`로 한 축을 고정한다.

위에서 내려다보는 게임의 겹침 해소에는 `separate_agents`를 쓴다. 목록 순서와 무관하게 같은 결과를 내며 완전히 같은 위치의 대상도 `id`에 따라 갈라진다.

## 전투

- `sweep_blade`: 직전과 현재의 칼날 선분 사이를 검사한다. 회전이 크면 나눠 검사한다.
- `overlap_cone`: 원뿔 범위의 대상을 가까운 순서로 반환한다.
- `HitTracker`: 한 공격에서 대상당 한 번, 또는 지정한 간격마다 한 번만 맞게 한다.
- `explode`: 거리 감쇠와 벽 가림에 따른 노출 비율을 계산하고 동적 물체에 충격량을 준다.
- `launch_velocity`, `predict_path`: 목표에 닿는 발사 속도와 예상 궤적을 구한다.
- `Projectile`: 관통, 튕김, 유도를 가진 투사체다. 틱마다 `step`이 맞은 대상을 순서대로 돌려준다.

```rust
use engine::scene::*;

let mut world = PhysicsWorld::default();
world.add_collider(Aabb::new(Vec3(5.0, -5.0, -5.0), Vec3(5.1, 5.0, 5.0)));
let mut arrow = Projectile::new(Vec3::ZERO, Vec3(600.0, 0.0, 0.0));
let hits = arrow.step(&world, 1.0 / 60.0);
assert_eq!(hits[0].outcome, ProjectileOutcome::Stopped);
```

## 영역, 사슬, 디버그 선

트리거 콜라이더에 `set_force_volume`으로 `ForceVolume`을 붙이면 `simulate`가 안의 동적 물체에 적용한다. 종류는 방향 중력, 점 중력, 바람, 부력과 저항이다. 부력의 `density`보다 가벼운 물체는 뜬다.

```rust
use engine::scene::*;

let mut world = PhysicsWorld::default();
let pool = world
    .insert_collider(ColliderDesc::new(Shape::cuboid(Vec3(3.0, 1.0, 3.0))).trigger(), None)
    .unwrap();
let water = ForceVolume::Buoyancy { density: 1.0, linear_drag: 2.0, angular_drag: 2.0 };
assert!(world.set_force_volume(pool, Some(water)));
```

`Chain`은 밧줄과 망토용 Verlet 사슬이다. 점 고정, 길이 제약, 감쇠, 바람을 가지며 월드와 추가 캡슐에 부딪히지만 강체를 밀지는 않는다.

`debug_lines(options, |from, to, color| ...)`는 도형, 접촉점과 법선, 관절, AABB를 선분으로 넘긴다. 색으로 정적·키네마틱·동적·수면·트리거를 구분한다.

## 레벨에서 만들기

`engine::physics::LevelPhysics::build`는 장면 오브젝트의 `properties.physics`를 읽는다. 형식은 [레벨 문서](levels.md#physics-속성)에 있다. 관절과 영역 효과는 게임 코드에서 추가한다.

```rust
use engine::{level::LevelProject, physics::LevelPhysics, world::World};

let index = br#"{"version":1,"start":{"scene":"a","spawn":"s"},"scenes":[{"id":"a","path":"a.json"}]}"#;
let scene = br#"{"version":1,"spawns":[{"id":"s","position":[0,0,0]}],"objects":[
    {"id":"crate","position":[0,2,0],"properties":{"physics":
        {"body":"dynamic","shape":{"type":"box","half":[0.5,0.5,0.5]}}}}]}"#;
let project = LevelProject::load("index.json", |path| match path {
    "index.json" => Some(index.to_vec()),
    "a.json" => Some(scene.to_vec()),
    _ => None,
})
.unwrap();
let level = project.scene("a").unwrap();

let mut physics = LevelPhysics::build(level, |_| None).unwrap();
let mut world = World::default();
physics.link(&level.spawn_into(&mut world));
assert!(physics.body("crate").is_some());
```

`mesh` 도형과 점이 없는 `hull` 도형은 두 번째 인자의 콜백이 `Geometry`를 돌려줘야 한다. `Geometry::from_mesh`와 `Geometry::from_model`로 렌더 메시와 모델에서 만든다. 모델은 기본 자세를 사용하며 스킨과 모프는 반영하지 않는다. `link`는 `user_data`에 엔티티를 저장하고 `engine::physics::entity`로 되돌린다.

## 2D 사용

`BodyDesc::planar()`는 Z 이동과 X·Y 회전을 잠근다. 콜라이더는 두께를 가진 도형으로 만들고 모두 같은 Z에 둔다. 솔버는 위 방향을 가정하지 않으므로 `world.gravity`를 `+Y`로 두어 화면 좌표를 그대로 쓸 수 있다.

## 결정성

같은 빌드에서 같은 순서로 호출하면 결과가 비트 단위로 같다. `PhysicsWorld`는 `Clone`이며 복사본은 접촉 기억, 사건, 수면 상태, 핸들 재사용 순서까지 이어진다. `state_hash()`로 두 실행을 비교한다. 다른 CPU 아키텍처 사이의 비트 일치는 확인하지 않았다.

## 성능

측정 조건: Apple M4 Pro, macOS 27.2, rustc 1.100.1, release(`lto = "thin"`, `codegen-units = 1`), 단일 스레드, 고정 틱 1/60초, 서브스텝 4. 명령은 `cargo test --release --locked -p scene performance -- --nocapture --test-threads=1`이다.

| 상황 | 평균 |
|---|---|
| 깨어 있는 상자 500개, 5단 탑 100개, `simulate` | 1.2–1.5 ms |
| 깨어 있는 상자 500개, 면이 맞닿은 10×10×5 한 덩어리(접촉 1,400쌍), `simulate` | 3.5–3.9 ms |
| 정적 콜라이더 10,000개 사이의 레이 한 번(2만 번 평균) | 1.2–1.4 µs |

상자와 볼록 껍질 쌍은 서로 1mm, 약 0.1도 미만으로 움직였으면 이전 접촉 모양을 옮겨 쓴다. 많이 움직이는 상자가 빽빽한 장면은 위의 덩어리 수치보다 느릴 수 있다. Switch 실기 성능은 측정하지 않았다.

## 한계

- 굴곡진 지면 위의 큰 더미에서는 30초 뒤에도 구르는 물체나 삼각형 경계에 걸쳐 계속 흔들리는 원기둥이 남아 그 섬이 잠들지 않을 수 있다. 물체 150개(원기둥 30개 포함)를 쓴 시드 20개의 측정에서 30초에 14개, 60초에 17개 장면이 모두 잠들었고, 60초에 남은 3개 장면은 원기둥 하나씩이 흔들렸다.
- 동적 오목 메시는 지원하지 않는다. 볼록 껍질 여러 개를 한 물체에 붙인다.
- 연속 충돌 검사는 빠른 물체의 평행 이동을 검사하며 회전 경로는 검사하지 않는다. 틱 시작에 이미 닿은 표면은 콜라이더 중심의 작은 구(두께의 절반)가 넘지 못하게만 막는다. 회전 중인 긴 물체의 끝은 잠시 겹치거나 아주 얇은 표면 너머로 나갈 수 있고, 제자리 회전만으로 생기는 관통은 다루지 않는다.
- 접촉에서 메시 삼각형은 앞면만 막는다. 뒤에서 들어온 물체는 밀어내지 않는다.
- 캡슐 캐릭터는 강체가 아니라서 동적 물체의 운동량을 받지 않는다. 겹치면 다음 `step`에서 캐릭터가 빠져나온다.
- 사슬과 투사체는 강체에 힘을 주지 않는다.
