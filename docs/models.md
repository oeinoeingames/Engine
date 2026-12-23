# Blender 모델, 재질과 애니메이션

Blender에서 **glTF 2.0의 GLB**로 내보내면 메시, 재질, 계층, 뼈대와 셰이프 키 애니메이션을 한 파일에 넣을 수 있다. 정적 메시에는 OBJ와 MTL도 쓸 수 있다. 게임 실행 시에는 미리 변환한 바이너리를 읽는다. `.blend` 원본이나 Blender 설치가 필요하지 않다.

## 가져오고 확인하기

```sh
./engine model examples/orrery/assets/orrery.glb --json
./engine model examples/orrery/assets/orrery.obj --capture dist/static.png
./engine model examples/orrery/assets/orrery.glb --environment examples/orrery/assets/studio.hdr --clip Transit --time 0.5 --view reflection --capture dist/reflection.png
./engine model examples/observatory/assets/transit.rmodel --play
./engine run --project examples/observatory
```

첫 명령에서 `model.nodes`, `parts`, `triangles`, `materials`, `atlas`, `skins`, `clips`, `colored_vertices`, `morph_targets`와 `warnings`를 확인한다. `morph_targets`는 메시 파트별 셰이프 키 수를 합한 값이다. CPU 미리보기는 960×720 PNG를 출력한다. Mac에서 `--offscreen`을 추가하면 Metal에서 렌더링한다. `--angle`, `--elevation`은 도 단위이고 `--time`은 초 단위다. 미리보기는 첫 포즈의 변형된 실제 정점을 감싸는 구에 맞춰 카메라를 잡는다.

- **모델 뷰어**에서 D / K로 회전하고 F / J로 이전·다음 클립을 0.24초간 섞는다. Space로 멈추거나 재개하고 Return으로 처음으로 돌아간다.
- **Observatory**에서 D / K는 공전, F / J는 속도, W는 광원, Space는 일시정지, Tab은 HUD, Return은 초기화다. Switch 버튼 대응은 [조작표](../README.md)와 같다.
- **Orrery**는 같은 모델을 실제 리듬 게임에 넣은 예제다. `./engine run --project examples/orrery`로 실행한다.

## Blender 내보내기

1. 기본 장면에 사용할 노드와 카메라 기준 방향을 확인한다. 내보내기에서는 +Y 위쪽을 사용한다. 애니메이션을 처음부터 반복하려면 타임라인을 프레임 0에서 시작한다. 엔진은 원본 키의 시간과 클립 끝 시간을 보존한다.
2. Principled BSDF에서 기본색과 금속성, 거칠기, 접선 공간 노멀, 발광을 연결한다. 절차적 노드와 복잡한 셰이더 그래프는 이미지로 베이크한다. 색과 발광 이미지는 sRGB, 물성·노멀·AO는 선형 데이터로 준비한다. 텍스처가 함께 쓰는 UV 세트와 래핑 방식을 맞추면 아틀라스 변환 오차를 줄일 수 있다.
3. 내보내기에서 UV, 노멀, 재질, 필요한 경우 활성 정점 색상, 스킨, 셰이프 키, 애니메이션을 선택한다. 제약과 드라이버로 만든 움직임은 키로 샘플링한다. 고급 압축 확장을 사용한 파일은 압축을 풀어 내보낸다.
4. OBJ는 `mtllib` 및 `usemtl`과 연결된 MTL, 텍스처 파일을 함께 둔다. 상대 참조는 기본적으로 모델이 있는 디렉터리 안에서만 허용한다. 공용 텍스처를 쓰면 `--root`에 상위 프로젝트 폴더를 지정한다. 네트워크 URL을 읽지 않는다.

| 입력 | 지원 범위 |
|---|---|
| GLB / glTF | 기본 장면, 여러 메시와 재질, 부모·자식 변환, 노드별 인스턴스, 삼각형·스트립·팬, 외부·내장 버퍼와 이미지, 희소 접근자 |
| glTF 재질 | 기본색 × COLOR_0 RGB, 금속성 B, 거칠기 G, 노멀 강도, AO R과 강도, 발광 색·텍스처와 강도, 불투명·알파 마스크, 텍스처 변환 |
| OBJ | 이름과 그룹, 양수·음수 인덱스, 오목 다각형 삼각 분할, 스무딩 그룹, UV, 법선, Blender의 sRGB 정점 색상 |
| MTL | Kd, Ke, Pr, Pm, Ns, d, Tr, 대응 텍스처, norm, bump, map_AO. Ks와 map_Ks 등 근사한 물성은 경고를 확인한다 |
| 애니메이션 | 노드 이동·회전·크기, 관절당 역 바인드 행렬, 정점당 최대 네 관절 영향, 상대 셰이프 키 32개까지, STEP / LINEAR / CUBICSPLINE |

한 노드의 메시 파트들은 동일한 셰이프 키 순서와 초기 가중치를 공유해야 한다. 위치와 노멀 델타를 메시 공간에서 더한 뒤 스키닝하고 월드로 변환한다. 접선은 최종 삼각형과 UV에서 생성한다. LINEAR 회전은 최단 호 구면 보간을 사용한다. CUBICSPLINE은 초 단위 접선을 적용한 뒤 회전을 정규화한다.

**제약**이 있는 부분은 `warnings`를 확인한다. 반투명 BLEND 재질은 마스크로 근사한다. 정점 색상의 알파, 여러 UV 세트나 서로 다른 변환·반복 모드의 동시 사용에는 제한이 있다. 모션 블러, 굴절, Blender 노드 그래프와 전체 렌더 설정을 재현하지 않는다. 가져오기 상한은 삼각형 인덱스 30만 개, 노드 1만 개, 파트 4,096개, 재질 1,024개다. 원본 한 파일은 128MiB, 참조 파일을 합해 512MiB, 변환 후 메시 데이터는 64MiB까지다.

## 프로젝트 설정

[Orrery의 engine.toml](../examples/orrery/engine.toml)에서 가져온 항목이다.

```toml
[assets]
model = "assets/orrery.glb"
environment = "assets/studio.hdr"
environment_resolution = 128
environment_yaw_degrees = 32.0
environment_intensity = 0.85

[animation]
clip = "Transit"
repeat = "loop"
speed = 1.0
start_seconds = 0.0

[display]
hdr = "auto"
exposure_ev = 0.25
view = "lit"
```

`repeat`은 `loop`, `once`, `ping_pong` 중 하나다. 음수 속도는 역재생이며 `speed`는 −128~128, `start_seconds`는 −86,400~86,400이다. 프로젝트에 `albedo`나 `normal`을 명시하면 해당 지도를 모델 전체에 덮어쓴다. Blender에서 만든 여러 재질을 유지하려면 이 두 필드를 생략한다.

픽셀 셰이더는 한 프레임에 기본색·거칠기, 노멀·금속성, 선택적 발광·불투명도 아틀라스를 공유한다. 타일에 여백을 붙이고 Mac에서는 한 변을 최대 2,048, Switch에서는 1,024로 제한한다. AO가 있는 타일은 노멀의 XY를 저장하고 양의 Z를 복원한다. B 채널의 가시도는 간접광에만 곱한다. `--view occlusion`의 밝은 곳은 주변광이 잘 들어오는 곳이다. 알파 마스크는 색상과 그림자 패스 양쪽에 적용한다.

## 반사와 HDR 출력

반사광은 2:1 정거리 원통형 파노라마에서 얻는다. HDR·EXR은 선형값, 일반 PNG·JPEG는 sRGB로 해석한다. 변환 단계에서 GGX 거칠기와 확산광용으로 필터링한 6단계 RGBA16F 아틀라스를 만든다. `environment_resolution`은 기본 높이이며 32~1,024 사이의 2의 거듭제곱이다. 기본 128, Switch 상한 256이다. 방향은 `environment_yaw_degrees`, 세기는 `environment_intensity` 0~256으로 바꾼다. 장면 속 다른 물체가 움직일 때 그 물체의 거울상이 새로 찍히는 방식은 지원하지 않는다.

```sh
./engine model examples/observatory/assets/transit.rmodel --offscreen --hdr on --hdr-headroom 4 --time 0.5 --hdr-capture dist/linear.pfm --capture dist/preview.png --json
./engine run --project examples/orrery --hdr auto --exposure-ev 0.25
```

Mac 창은 `auto`와 `on`에서 화면의 잠재 확장 범위를 확인해 EDR을 사용할 수 있으면 RGBA16Float와 확장 선형 sRGB를 선택한다. 화면 이동과 현재 가용 범위에 따라 하이라이트를 조절한다. `sdr`은 일반 출력을 강제한다. 출력 경로는 [Apple의 EDR 레이어 설정](https://developer.apple.com/documentation/quartzcore/cametallayer/wantsextendeddynamicrangecontent)과 [직접 톤 매핑](https://developer.apple.com/documentation/metal/performing-your-own-tone-mapping)을 따른다. Switch는 SDR 톤 매핑을 사용한다.

오프스크린 Metal에서는 `--hdr on`으로 부동소수점 표면을 만든다. `--hdr-headroom`은 SDR 흰색을 1로 한 가상 출력 범위로 1~64 중에서 지정한다. 기본은 4다. PFM은 출력 단계의 선형 RGB, PNG는 SDR용 미리보기다. PFM에 1보다 큰 값이 있어도 물리 패널의 밝기나 실제 니트 수를 측정한 것은 아니다.

## Rust에 직접 넣기

```sh
./engine model examples/orrery/assets/orrery.glb --environment examples/orrery/assets/studio.hdr --intensity 0.85 --yaw 32 --target switch --out examples/observatory/assets/transit.rmodel --json
```

```rust
use engine::{model_asset::ModelAsset, scene::{Animator, Repeat}};

fn player(asset: &ModelAsset) -> Result<Animator, &'static str> {
    let mut a = asset.model.instantiate();
    a.set_repeat(Repeat::Loop);
    a.play("Transit")?;
    a.seek(0.5)?;
    a.update(1.0 / 60.0)?;
    Ok(a)
}
```

`ModelAsset::decode(include_bytes!("../assets/transit.rmodel"))`으로 한 번 읽고 여러 인스턴스가 같은 모델을 공유한다. 각 인스턴스는 `play`, `pause`, `resume`, `stop`, `seek`, `set_speed`, `cross_fade(index, seconds)`로 제어한다. `morph_weights(node)`로 현재 가중치를 읽고 `set_morph_weights(node, values)`로 이번 포즈만 덮어쓸 수 있다. `fit_pose(radius)`는 현재 포즈의 정점을 순회하므로 카메라를 처음 배치할 때 사용한다. 매 틱 애니메이션을 갱신한 뒤 `submit`으로 정점을 준비하고 `Picture`에 같은 에셋의 `maps`와 `environment`를 빌려준다. [전체 예제](../examples/observatory/src/lib.rs)에 이 흐름이 있다.

### 스프라이트와 수치 애니메이션

```rust
use engine::animation::{Clip, Keyframe, Playback, Playhead};

fn pulse() -> Result<f32, &'static str> {
    let clip = Clip::new([
        Keyframe::new(0.0_f32, 12000),
        Keyframe::new(1.0_f32, 24000).with_cue(7),
    ], Playback::PingPong)?;
    let mut clock = Playhead::default();
    let (before, now) = clock.advance(13000);
    let events: Vec<_> = clip.cues_between(before, now).collect();
    assert_eq!(events, [(12000, 7)]);
    Ok(clip.at(now).smooth())
}
```

`Clip<T>`는 정수 시간축에서 키별 길이와 큐를 관리한다. `cues_between`은 여러 키를 건너뛴 틱에서도 이전 시점 초과, 현재 시점 이하의 이벤트를 순서대로 전달한다. `SpriteClip`은 같은 방식으로 프레임별 아틀라스 셀을 조회한다. `Clip<f32>`는 `linear()`와 `smooth()`를 제공한다.

### 예제 자산 다시 만들기

`blender --background --factory-startup --python-exit-code 1 --python scripts/make-orrery.py`로 원본 모델·재질·조명 이미지를 다시 만든 후 위 변환 명령으로 `transit.rmodel`을 갱신한다. Blender 5.3.1로 확인했다. 별도 폴더에서 검토하려면 스크립트 명령 끝에 `-- dist/exports`를 붙인다. `python3 scripts/verify-tools.py`는 포함된 GLB와 배포용 모델을 다시 변환해 바이트 단위로 대조한다.
