# Tech Bench

게임에서 쓰는 기법(강체, 관절, 히트박스, 레이·도형 질의, 캐릭터, 전투 판정, 3D 지오메트리, 2D 캔버스)을 규모를 바꿔 재고, 2D·3D 장면을 실제로 그린다.

## 실행

```sh
cargo run --release --locked -p tech-bench -- suite            # 전체, 탭 구분 ms
cargo run --release --locked -p tech-bench -- suite mesh_ray   # 이름 일부로 선택
cargo run --release --locked -p tech-bench -- frame 3d --capture /tmp/3d.png   # 2d, 3d, gallery, vector
cargo run --release --locked -p tech-bench -- play 2d
```

Windows는 Mac에서 `ZIG=$(which zig) cargo build --release -p tech-bench --target x86_64-pc-windows-gnu`로 만들어 복사한다. GPU 장면은 `RELAY_GRAPHICS_BACKEND=dx12`를 준다.

웹은 `./engine build --project examples/tech-bench --target web-lib` 뒤에 `web/bench.html`을 결과 폴더에 복사해 HTTP로 연다. `?mode=0`은 스위트, `1`은 2D, `2`는 3D다. wasm 계산 비용은 `node web/node-wasm.mjs <wasm> <mode>`가 더 안정적이다. 스위트 모드는 두 번 돌며 두 번째 값을 쓴다.

## 측정 (2027-01-02)

- macOS: Apple M4 Pro. 측정 중 Ryujinx가 CPU를 쓰고 있었다.
- Windows: i5-12500, UHD 770, SSH 세션(창 없음).
- wasm: Node 24의 V8. native의 대략 1.2~2배였고 일부 케이스는 4.6배까지 벌어졌다.
- 원본 수치: `results/`. 단위는 tick 또는 호출 묶음당 ms.

장면 (p50, ms)

| 장면 | macOS (Metal) | Windows dx12 / vulkan | wasm (Node) |
|---|---|---|---|
| 2D: 강체 400, 파티클 3000, 타일, 레이 90 | cpu 1.36, gpu 0.51 | 프레임 6.6 / 5.2 | tick 1.8 |
| 3D: 강체 600, 캐릭터 20, 그림자 | cpu 7.15, gpu 2.86 | 프레임 24.2 / 22.0 | tick 3.7, prepare 5.9 |

Windows의 프레임 값은 매 프레임 GPU 완료를 기다리는 창 없는 경로라서 창에서의 값과 다를 수 있다.

## 수정 결과 (2027-01-02)

아래 "찾은 문제"는 수정 전의 기록이다. 수정 후 원본 수치는 `results/*-after.tsv`에 있다. 단위 ms.

| 항목 | macOS 전 → 후 | Windows 전 → 후 |
|---|---|---|
| 지형 가로지르는 메시 레이 100회 | 160.6 → 0.03 | 433 → 0.06 |
| 높이맵 레이 100회 | 339 → 0.64 | 893 → 1.39 |
| `overlap_cone` 100회, 대상 1,000 | 45.8 → 0.65 | 75.4 → 1.27 |
| `sweep_blade` 100회, 대상 1,000 | 25.4 → 1.49 | 37.9 → 2.44 |
| 제한 없는 `closest_point` 10회, 50,000 | 13.6 → 0.011 | 24.8 → 0.022 |
| 탄환 1,000개 `simulate` | 38.2 → 2.6 | 42.8 → 3.5 |
| 50,000개에서 100개 생성·삭제 | 1.44 → 0.093 | 0.87 → 0.14 |
| 잠든 상자 20,000개 | 2.47 → 1.00 | 7.34 → 3.22 |
| 자유 트리거 히트박스 6,000개 | 4.54 → 0.28 | 7.37 → 0.51 |
| 구 5,000개 `submit` | 19.9 → 13.9 | 36.0 → 33.6 |

밀린 tick은 한 번에 4개까지만 따라잡는다(`Runtime::set_max_catch_up`).

### 남은 것

- 3D 인스턴싱은 하지 않았다. 정점을 CPU에서 만들어 매 프레임 올리는 구조는 그대로다. 네 렌더러의 셰이더와 `EngineScene` ABI를 함께 바꿔야 한다.
- `DrawPlan`의 정점 전수 스캔, normal map의 매 프레임 계산도 그대로다.
- 몸에 붙은(solid) 뼈 히트박스는 7.4 / 11.5ms로 같다. 자세를 한꺼번에 바꾸는 API가 필요하다.
- 탄환 1,000개를 닫힌 상자에서 600 tick 돌리면 수정 전에는 약 320개가 벽을 뚫었고 지금은 5~6개가 나간다. 2,000개에서는 더 많이 나간다.

## 찾은 문제 (수정 전)

### 1. 밀린 tick에 상한이 없다 (`engine/src/time.rs` `FixedClock::advance`)

느린 프레임 뒤에 밀린 tick을 전부 실행한다. tick이 16.7ms에 가까우면 프레임 시간이 몇 배로 늘어난다. 브라우저(ego lite) 3D 장면에서 tick이 약 14ms가 되자 프레임당 7.5 tick, 프레임 119~128ms가 됐다. 같은 코드를 모든 플랫폼이 쓴다.

같은 브라우저에서 계산 케이스가 Node의 1배에서 수 배까지 흔들렸다. 원인(코어 배치 등)은 확인하지 못했다.

### 2. 3D 정점을 매 프레임 CPU에서 만든다 (`scene/src/mesh.rs` `SceneBuilder::submit`)

인스턴싱이 없다. 강체 600개 장면이 정점 47만 개, 매 프레임 52.6MB 업로드가 된다. 브라우저에서 `bufferData`만 5.6ms였다.

| 작업 | macOS | Windows |
|---|---|---|
| 192삼각형 구 5,000개 submit | 19.9 | 36.0 |
| 같은 구 1,000개에 normal map | 25.5 | 39.1 |
| `DrawPlan` 61만 정점 | 0.82 | 2.74 |

### 3. `sweep_blade`, `overlap_cone`이 후보마다 월드 전체를 뒤진다 (`physics/combat.rs`)

이미 아는 콜라이더 하나를 보려고 `closest_point`를 넓은 반경으로 부르고 predicate로 걸러낸다.

| 100회, 대상 1,000 | 현재 | 실험 수정 |
|---|---|---|
| `overlap_cone` | 45.8 | 0.69 |
| `sweep_blade` | 25.4 | 1.53 |

실험: 해당 콜라이더에 `closest_on`을 직접 호출했다. 결과 개수가 같고 `cargo test -p scene` 100개가 통과했다.

### 4. 메시·높이맵 레이가 선분의 AABB 안 삼각형을 전부 검사한다 (`physics/query/ray.rs`)

지형을 가로지르는 시선 검사가 지형 전체 검사가 된다.

| 레이 100개, 약 20만 삼각형 | 현재 | 실험 수정 |
|---|---|---|
| `Mesh` | 160.6 | 0.13 |
| `HeightField` | 339.4 | 0.47 |

실험: 선분을 2m 조각으로 나눠 가까운 쪽부터 보고 맞으면 멈췄다. 정식 수정은 BVH와 높이맵 격자를 선분으로 순회하는 것이다.

### 5. 빠른 물체가 많으면 접촉 후보가 폭증한다 (`physics/pipeline.rs` `find_contacts`)

접촉 여유에 `reach`(이동 거리)를 방향 없이 더한다. 20m 상자 안의 탄환 1,000개에서 manifold 44,467개 중 실제로 닿은 것은 39개였다. `simulate`가 38ms(p95 120ms)다. 100개는 0.17ms다.

### 6. 콜라이더 삭제가 O(n) (`physics/world.rs` `remove_collider`)

`order.retain`이 전체를 훑는다. 정적 콜라이더 50,000개에서 100개 생성·삭제가 1.44ms이고 그 줄을 빼면 0.097ms다. 그 줄만 빼면 슬롯 재사용 때 중복이 생기므로 순서 저장 방식을 바꿔야 한다.

### 7. 잠든 물체도 매 tick 비용이 든다

잠든 상자 20,000개가 macOS 2.5ms, Windows 7.3ms다. `sample`에서 접촉 복사(`memmove`, `clone`)와 정렬이 상위였다.

### 그 밖

| 항목 | macOS / Windows (ms) |
|---|---|
| 거리 제한 없는 `closest_point` 10회, 콜라이더 50,000 | 13.6 / 24.8 |
| 몸에 붙은 뼈 히트박스 6,000개 자세 갱신 (일괄 API 없음) | 7.4 / 11.5 |
| 한곳에 몰린 `separate_agents` 2,000 | 24.9 / 36.9 |
| CPU 래스터 확대 스프라이트 48px 10,000개 (32px 원본 크기는 4.3) | 74.8 / 196.7 |

확대 스프라이트는 CPU 래스터를 쓰는 경우에만 해당한다.

## 문제가 없었던 것

GPU 명령 목록 2D(50,000 스프라이트 0.45ms), 타일맵 컬링, 정적 콜라이더만 있는 월드, 깨어 있는 상자 500개(0.76 / 1.25ms), 캡슐 캐릭터 100개(0.59 / 1.13ms).

## 추가한 도형과 스프라이트 회전 (2027-01-02)

`suite shapes`로 잰다. CPU는 1280×720 캔버스에 직접 그리는 비용, 목록은 GPU 호스트에 넘길 명령을 만드는 비용이다. 단위 ms.

| 1만 개 | macOS | Windows |
|---|---|---|
| CPU 선 40px, 굵기 3 | 11.4 | 24.0 |
| CPU 원 r16 | 17.5 | 34.9 |
| CPU 삼각형 32px | 21.7 | 42.1 |
| CPU 회전 스프라이트 32px (투명 있음 / 불투명) | 51.1 / 40.5 | 96.4 / 82.3 |
| 목록: 선 | 0.49 | 0.95 |
| 목록: 회전 스프라이트 | 0.39 | 0.67 |

`vector` 장면(선 2,000, 원 1,000, 삼각형 500, 회전 스프라이트 2,000)의 p50은 Windows dx12 3.1, vulkan 2.8, CPU 20.2이고 macOS Metal GPU 0.23이다. 웹은 WebGL2 3.9, CPU 132였다.

CPU 최적화 전후(macOS, 1만 개): 회전 스프라이트 75 → 51, 원 21 → 17.5, 선 13 → 11.4. 고리 r40 1,000개는 8.8 → 5.2. 삼각형은 줄지 않았다. Windows는 x86 기본 타깃에서 라이브러리 호출이던 반올림을 없애 선 42 → 24가 됐다.

`gallery` 화면 비교: Windows CPU를 기준으로 dx12·vulkan 최대 2, WebGL2 최대 1, wasm CPU 0. macOS Metal은 각도 0인 2배 확대 스프라이트만 다르다(기존 동작: Metal은 bilinear, 다른 쪽은 nearest). Switch는 셰이더 컴파일만 확인했고 실행하지 않았다.

## 엔진에 없어서 재지 못한 것

파티클 시스템, 길찾기. 2D 장면의 파티클과 레이 표시는 게임 코드로 흉내 낸 것이다. 오디오 믹싱, Switch, Safari·Firefox는 재지 않았다.
