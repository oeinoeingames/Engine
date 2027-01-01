# GPU 2D 그리기

`Canvas::set_deferred(true)`인 canvas는 픽셀을 칠하지 않고 그리기 명령(`EngineQuad`)을 모아 둔다. host는 이 목록을 `EngineFrame.quads`로 받아 GPU로 그린다(ABI 9). 게임의 `DrawList` 코드는 그대로다.

| host | 2D를 그리는 곳 |
|---|---|
| Switch (deko3d) | GPU, `platform/switch/quads.c` |
| macOS (Metal) | GPU, `platform/macos/quads.m` |
| web | WebGL2를 쓸 수 있으면 GPU(`platform/web/renderer.js`), 아니면 CPU |
| Windows | CPU rasterizer(`runtime/core.zig`) |

`Runtime`을 쓰는 게임, `lantern-trail`, 리듬게임은 GPU를 지원하는 host에서 자동으로 GPU를 쓴다. 직접 canvas를 만드는 게임은 `engine::host::gpu_quads()`를 `set_deferred`에 넘긴다.

- 이미지는 `Texture::keyed(key, revision)`으로 이름을 붙이면 `revision`이나 크기가 바뀔 때만 다시 올린다.
- 이름이 없으면 canvas가 지난 프레임의 사본과 바이트를 비교해, 바뀐 때만 새 revision을 매긴다. 다시 올리지 않지만 비교 비용은 남는다(wasm에서 54MB에 약 1.3ms, Apple M4 Pro).
- 바뀌지 않는 `&'static` 픽셀은 `Texture::fixed`로 만든다. 복사도 비교도 하지 않고 한 번만 올린다.
- deferred canvas의 명령은 `clear()`를 부를 때까지 남는다. 다시 그리기 전에는 `clear()`를 부르고, 부르지 않은 프레임에는 이전 화면이 계속 나온다.
- `pixels_mut()`에 쓴 내용은 화면에 나오지 않는다. 이미지로 그려야 한다.
- 그린 이미지는 canvas가 복사해 두므로 `draw` 안의 임시 이미지도 안전하다. 복사를 피하려면 수명을 보장하고 `unsafe Texture::retained()`를 쓴다.
- 프로파일 캡처는 같은 명령을 CPU에서 칠해 저장한다. 직접 픽셀이 필요하면 `Canvas::rasterize()`를 부른다.
- 3D 화면 위에서는 명령을 하나씩 바로 혼합한다. CPU 경로는 2D 층을 먼저 합친 뒤 linear 공간에서 얹으므로 반투명 부분의 색이 조금 다를 수 있다.
- web shader는 `core.zig`의 샘플링(nearest, bilinear, box, 불투명 확대)을 정수 texel 읽기로 그대로 계산한다. CPU 결과와의 차이는 blend 반올림의 채널당 1과, box 축소에서 tap이 texel 경계에 정확히 걸리는 드문 픽셀뿐이다. macOS shader는 bilinear와 mipmap을 쓰므로 축소한 이미지가 CPU 결과와 다르다.
- web에서 `start({gpuQuads: false})`를 주면 CPU 경로를 쓴다. WebGL2가 없으면 2D canvas에 CPU 결과를 보여 준다(3D 게임은 실행할 수 없다).
- Switch shader는 모든 quad를 한 경로로 그린다. 단색은 atlas의 흰 픽셀을 쓴다. fragment shader에서 분기하던 방식은 Ryujinx에서 단색 사각형이 사라졌다.

## 3D

- 안티얼라이어싱의 기본값은 MSAA 4x이고, Switch만 60fps를 위해 FXAA다(`EngineScene::default`). `set_anti_aliasing`으로 바꾼다. 720p 실기에서 3D GPU 시간은 끔 13.2ms, FXAA 15.1ms, MSAA 2x 16.7ms, 4x 20.6ms였다. FXAA는 59.8fps, 끔은 60.0fps였다. Windows 렌더러는 아직 안티얼라이어싱이 없다.
- Switch도 macOS·Windows처럼 화면과 그림자 범위 밖의 정점 묶음을 건너뛰고, `Picture::fixed` 정점은 다시 올리지 않는다.
