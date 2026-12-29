# Scene

The `scene` crate prepares world-space triangles for the shared native host ABI. It uses `core`, `alloc` and `libm`. Positions use a right-handed coordinate system with +Y up. Clip space uses +Y at the top and depth 0–1. Material albedo is linear RGB. The software reference emits top-left, tightly packed RGBA8 sRGB.

## Performance stage

`Stage::frame` takes elapsed seconds, fractional beat phase, aspect ratio and the baffle state. The crystalline rotor, equalizer panels, runway lights and directional key light respond to the song. The rotor samples a two-joint animation clip. `Stage::audio_geometry` returns world-space emitter, listener and listener-right vectors and tests the emitter-to-listener segment against the raised baffle. The baffle uses the same bounds for the ray test and its solid render geometry.

```rust
use scene::{ReferenceRenderer, Stage};

let mut stage = Stage::new();
let frame = stage.frame(1.0, 0.25, 16.0 / 9.0, true);
let audio = Stage::audio_geometry(true);
assert!(audio.occluded);

let mut renderer = ReferenceRenderer::default();
let rgba = renderer.render_with_maps(
    &frame, stage.vertices(), 320, 180, Some(stage.surface_maps()),
).unwrap();
assert_eq!(rgba.len(), 320 * 180 * 4);
```

For native presentation, consume the frame's raw vertex pointer before rebuilding or dropping the stage. For imported geometry, pass triangle indices and positions to `Mesh::from_indexed` with optional normals and UVs, then use `Stage::set_feature_mesh` to replace the crystal. The stage centers the imported bounds and scales them uniformly.

## Scene building

- Supply a camera and directional light to `SceneBuilder::begin`, then submit mesh instances with model transforms and materials. The builder emits flattened triangles using inverse-transpose normal transforms. Select LOD meshes by minimum distance and supply conservative animated bounds to enable frustum culling on skinned instances. Objects within the light frustum can cast shadows outside the camera frustum.
- `NormalMap` supports optional vertex-level normal sampling before skinning. For per-pixel materials pass `SurfaceMaps` alongside the mesh. The first RGBA8 texture stores sRGB albedo and roughness, the second linear tangent-space normals and metallic weight. The scene builder supplies UV coordinates, tangents and handedness. The Metal, deko3d and CPU paths share bilinear sampling with repeat addressing.
- Set two optional finite-radius lights with `SceneBuilder::set_point_lights`. The directional light casts shadows. The built-in stage chooses a 256, 512 or 1024 texel shadow edge according to its quality level.
- Store parent-first joints in a `Rig`, sample a clip into a matrix palette, and provide skin weights and the palette with a mesh instance.
- `PhysicsWorld` simulates rigid bodies and joints, answers ray, shape-cast and overlap queries, and drives capsule characters, projectiles, force volumes and verlet chains. The older finite-segment raycast and swept axis-aligned body remain. Pass a fixed step to `simulate`. See the [physics guide](../../docs/physics.md) (Korean).
- `ReferenceRenderer` clips triangles in homogeneous coordinates and uses perspective-correct material interpolation, depth testing, GGX shading and comparison-filtered directional shadows. Use its output for rendering checks. Native implementations may differ in raster coverage and floating-point rounding.

## Verification

Run `cargo test -p scene` for raycasts, thin-wall swept collisions, animation, skinning, tangent-space normal maps, culling, LOD, shadow casting and raster output. Run `cargo clippy -p scene --all-targets -- -D warnings` for lint checks. The library also builds for `aarch64-unknown-none` when supplied with the workspace's freestanding Rust sysroot.

Vertex counts depend on the selected LOD, camera frustum, animation time, baffle and custom meshes. Read `EngineScene::vertex_count` at the frame being profiled. `Stage::resident_bytes` estimates owned CPU storage. The GPU and the reference rasterizer maintain separate allocations.

## Imported scenes and inspection

The [model guide](../../docs/models.md) covers the GLB, glTF and OBJ/MTL conversion CLI. `engine::model_asset::ModelAsset` decodes the prepared scene. Instances share an immutable model and own their pose, clip time, crossfade and morph weights. Apply relative shape keys in mesh space before the skin palette. Use `Animator::posed_bounds` and `fit_pose` to frame animated geometry. The [Observatory game](../../examples/observatory/src/lib.rs) uses the same asset on desktop and Switch.

An atlas carries albedo and roughness, tangent-space normals and metallic, plus an optional emissive and opacity texture. UV rectangles can repeat or clamp inside a tile. With packed occlusion, the shader reads visibility from the normal texture's blue channel and reconstructs positive Z from XY. Visibility only scales the ambient contribution. Alpha-masked fragments are discarded in both camera and directional shadow passes. A six-level RGBA16F panorama supplies prefiltered reflections and diffuse irradiance.

Use `ReferenceRenderer::render_debug` for one view, `inspect` and `layer` for all 14, or `probe` to inspect one pixel. The probe reports world-space position and normal, unwrapped UV, linear albedo, emission and reflection, roughness, metallic, ambient and light visibility, exposed radiance, depth, overdraw, triangle ID and final RGBA. Background pixels have a zero triangle ID and no surface. The lit CPU pass precedes UI composition. See [profiling](../../docs/profiling.md) for the CLI and offline report.
