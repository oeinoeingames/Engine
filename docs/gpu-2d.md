# GPU 2D 그리기

`Canvas::set_deferred(true)`인 canvas는 픽셀을 칠하지 않고 그리기 명령(`EngineQuad`)을 모아 둔다. host는 이 목록을 `EngineFrame.quads`로 받아 GPU로 그린다(ABI 9). 게임의 `DrawList` 코드는 그대로다.

현재 Switch host만 지원한다. macOS, Windows, web은 CPU rasterizer(`runtime/core.zig`)를 쓴다. Apple Silicon Mac에서 `night-relay`의 그리기 시간은 프레임당 0.8ms였다.

`Runtime`을 쓰는 게임, `lantern-trail`, 리듬게임은 Switch에서 자동으로 GPU를 쓴다.

- 이미지는 `Texture::keyed(key, revision)`으로 이름을 붙이면 `revision`이나 크기가 바뀔 때만 다시 올린다. 이름이 없으면 매 프레임 올린다.
- deferred canvas의 명령은 `clear()`를 부를 때까지 남는다. 다시 그리기 전에는 `clear()`를 부르고, 부르지 않은 프레임에는 이전 화면이 계속 나온다.
- `pixels_mut()`에 쓴 내용은 화면에 나오지 않는다. 이미지로 그려야 한다.
- 그린 이미지는 canvas가 복사해 두므로 `draw` 안의 임시 이미지도 안전하다. 복사를 피하려면 수명을 보장하고 `unsafe Texture::retained()`를 쓴다.
- 프로파일 캡처는 같은 명령을 CPU에서 칠해 저장한다. 직접 픽셀이 필요하면 `Canvas::rasterize()`를 부른다.
- 3D 화면 위에서는 명령을 하나씩 바로 혼합한다. CPU 경로는 2D 층을 먼저 합친 뒤 linear 공간에서 얹으므로 반투명 부분의 색이 조금 다를 수 있다.
- shader는 모든 quad를 한 경로로 그린다. 단색은 atlas의 흰 픽셀을 쓴다. fragment shader에서 분기하던 방식은 Ryujinx에서 단색 사각형이 사라졌다.

## 3D

- 안티얼라이어싱의 기본값은 MSAA 4x이고, Switch만 60fps를 위해 FXAA다(`EngineScene::default`). `set_anti_aliasing`으로 바꾼다. 720p 실기에서 3D GPU 시간은 끔 13.2ms, FXAA 15.1ms, MSAA 2x 16.7ms, 4x 20.6ms였다. FXAA는 59.8fps, 끔은 60.0fps였다. Windows 렌더러는 아직 안티얼라이어싱이 없다.
- Switch도 macOS·Windows처럼 화면과 그림자 범위 밖의 정점 묶음을 건너뛰고, `Picture::fixed` 정점은 다시 올리지 않는다.
