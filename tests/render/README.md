# 렌더링 테스트

Windows에 들어가는 wgpu 렌더러(`crates/engine/src/windows_world.rs`, `windows_quads.rs`)를 창 없이 실행해 결과를 확인한다. macOS에서는 Metal, Windows에서는 Direct3D 12나 Vulkan을 쓴다. macOS 게임이 쓰는 Metal 렌더러는 `platform/macos/test.sh`가 따로 확인한다.

```sh
cargo test --manifest-path tests/render/Cargo.toml
cargo run --release --manifest-path tests/render/Cargo.toml   # 최적화별 전후 시간
```

- `RELAY_RENDER_OUTPUT=폴더`를 주면 그린 화면을 PNG로 남긴다.
- `RELAY_GRAPHICS_BACKEND`로 `metal`, `dx12`, `vulkan` 중 하나를 고른다.

| 파일 | 확인하는 것 |
|---|---|
| `tests/world.rs` | 안 보이는 정점을 건너뛰거나 고정 정점을 재사용해도 픽셀이 같은지, 화면 밖 물체의 그림자, 투명 구멍, 크기 변경, CPU 기준 렌더러와의 차이 |
| `tests/quads.rs` | 2D quad의 확대·축소·뒤집기·색조·가산이 CPU rasterizer와 채널당 2 이내인지, atlas가 가득 찬 프레임 |
| `tests/effects.rs` | 후광의 밝기 곡선, 물체 뒤에서 가려짐, 더하기와 덮기, 선, 잘못된 입력 |
