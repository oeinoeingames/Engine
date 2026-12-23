use super::*;

use alloc::vec;

const SIDE: u32 = 32;
const CENTER: usize = (16 * SIDE + 16) as usize;

fn triangle(z: f32, material: EngineVertex) -> [EngineVertex; 3] {
    [[-0.875, -0.875, z], [0.875, -0.875, z], [0.0, 0.875, z]].map(|position| EngineVertex {
        position,
        ..material
    })
}

fn render_center(
    raster: &mut ReferenceRenderer,
    frame: &EngineScene,
    vertices: &[EngineVertex],
    settings: DebugSettings<'_>,
) -> [u8; 4] {
    raster
        .render_debug(frame, vertices, SIDE, SIDE, settings)
        .unwrap()
        .as_chunks::<4>()
        .0[CENTER]
}

#[test]
fn atlas_cutout_applies_to_both_depth_passes_and_uses_linear_aux() {
    let maps = SurfaceMaps::new_with_aux(
        4,
        1,
        vec![255; 16],
        [128, 128, 255, 255].repeat(4),
        vec![
            255, 0, 0, 0, 128, 255, 0, 255, 0, 0, 255, 255, 255, 0, 255, 0,
        ],
    )
    .unwrap();
    let frame = EngineScene {
        vertex_count: 6,
        shadow_size: SIDE,
        ..EngineScene::default()
    };
    let foreground = EngineVertex {
        mapped: 2.0,
        uv: [1.0, 0.5],
        uv_rect: [0.125, 0.5, 0.25, 0.0],
        alpha_cutoff: 0.5,
        emission: [2.0, 0.25, 1.5],
        ..EngineVertex::default()
    };
    let background = EngineVertex {
        emissive: 1.0,
        albedo: [0.0, 0.0, 0.25],
        ..EngineVertex::default()
    };
    let mut vertices = [triangle(0.2, foreground), triangle(0.8, background)].concat();
    let mut raster = ReferenceRenderer::default();
    let settings = DebugSettings {
        maps: Some(&maps),
        exposure_ev: 1.0,
        ..DebugSettings::default()
    };
    let repeat = render_center(&mut raster, &frame, &vertices, settings);
    assert_eq!(raster.triangle_ids()[CENTER], 2);
    assert_eq!(raster.overdraw()[CENTER], 1);
    assert!((raster.depths()[CENTER] - 0.8).abs() < 1e-6);
    assert!((raster.shadow_depths()[CENTER] - 0.8002).abs() < 1e-6);
    assert_eq!(repeat[..2], [0, 0]);

    for vertex in &mut vertices[..3] {
        vertex.mapped = 3.0;
    }
    let clamp = render_center(&mut raster, &frame, &vertices, settings);
    assert_eq!(raster.triangle_ids()[CENTER], 1);
    assert_eq!(raster.overdraw()[CENTER], 2);
    assert!((raster.depths()[CENTER] - 0.2).abs() < 1e-6);
    assert!((raster.shadow_depths()[CENTER] - 0.2002).abs() < 1e-6);
    assert!(clamp[0] > 175 && clamp[1] > 180 && clamp[2] == 0);
    let [red, green, blue] = raster.linear_radiance()[CENTER];
    assert!((red - 4.0 * linear(128)).abs() < 1e-6);
    assert!((green - 0.5).abs() < 1e-6);
    assert_eq!(blue, 0.0);

    let frame = EngineScene {
        shadow_size: 0,
        ..frame
    };
    let zero_exposure = DebugSettings {
        exposure_ev: 0.0,
        ..settings
    };
    let debug = raster
        .render_debug(&frame, &vertices, SIDE, SIDE, zero_exposure)
        .unwrap()
        .to_vec();
    let legacy = raster
        .render_with_maps(&frame, &vertices, SIDE, SIDE, Some(&maps))
        .unwrap();
    assert_eq!(legacy, debug);
    assert!(raster.shadow_depths().is_empty());
    assert!(raster.triangle_ids().is_empty());
    assert!(raster.linear_radiance().is_empty());
    assert!(raster.overdraw().is_empty());
}

#[test]
fn debug_properties_and_exposed_radiance_match_shader_channels() {
    let mut data = vec![0; 64 * 64 * 4];
    for pair in data.as_chunks_mut::<4>().0 {
        *pair = [0x3c00, 0x4000, 0x4400, 0x3c00];
    }
    let environment = Environment::new(64, 32, data, 2.0, 0.0).unwrap();
    let vertices = triangle(
        0.25,
        EngineVertex {
            albedo: [0.2, 0.4, 0.6],
            normal: [0.0, 0.0, 1.0],
            roughness: 0.5,
            metallic: 1.0,
            uv: [-0.75, 1.5],
            ..EngineVertex::default()
        },
    );
    let frame = EngineScene {
        vertex_count: 3,
        ambient: 0.5,
        eye: [0.0, 0.0, 4.0],
        ..EngineScene::default()
    };
    let mut raster = ReferenceRenderer::default();
    let default = DebugSettings {
        environment: Some(&environment),
        exposure_ev: 2.0,
        ..DebugSettings::default()
    };
    render_center(&mut raster, &frame, &vertices, default);
    let rgb = raster.linear_radiance()[CENTER];
    let expected = Vec3(0.56, 2.24, 6.72);
    assert!((Vec3::from(rgb) - expected).length() < 1e-5);

    let srgb_bytes = |rgb: [f32; 3]| rgb.map(|v| byte(srgb(v)));
    let reflection = tone_map(expected * 0.5).to_array();
    for (view, expected) in [
        (DebugView::Albedo, [0.2, 0.4, 0.6]),
        (DebugView::Normal, [0.5, 0.5, 1.0]),
        (DebugView::Roughness, [0.5; 3]),
        (DebugView::Metallic, [1.0; 3]),
        (DebugView::Uv, [0.25, 0.5, 0.0]),
        (DebugView::Depth, [0.25; 3]),
        (DebugView::Shadow, [1.0; 3]),
        (DebugView::Reflection, reflection),
        (DebugView::Emission, [0.0; 3]),
        (DebugView::Occlusion, [1.0; 3]),
    ] {
        let rgb = render_center(
            &mut raster,
            &frame,
            &vertices,
            DebugSettings { view, ..default },
        );
        assert_eq!(rgb[..3], srgb_bytes(expected), "{view:?}");
        assert!(raster.linear_radiance().is_empty());
    }
}

#[test]
fn diagnostics_track_original_triangles_and_hide_clip_fan_edges() {
    let vertices = [
        [[2.0, -0.5, 0.25], [3.0, -0.5, 0.25], [2.0, 0.5, 0.25]],
        [[-2.0, -2.0, 0.3], [2.0, -2.0, 0.3], [0.0, 2.0, 0.3]],
        [[-2.0, -2.0, 0.6], [2.0, -2.0, 0.6], [0.0, 2.0, 0.6]],
    ]
    .concat()
    .into_iter()
    .map(|position| EngineVertex {
        position,
        ..EngineVertex::default()
    })
    .collect::<Vec<_>>();
    let frame = EngineScene {
        vertex_count: vertices.len() as u32,
        ..EngineScene::default()
    };
    let mut raster = ReferenceRenderer::default();
    let settings = DebugSettings {
        view: DebugView::Overdraw,
        ..DebugSettings::default()
    };
    let rgb = render_center(&mut raster, &frame, &vertices, settings);
    assert_eq!(rgb[..3], overdraw_color(2));
    assert_eq!(raster.triangle_ids()[CENTER], 2);
    assert!(raster
        .overdraw()
        .iter()
        .all(|&count| count == 0 || count == 2));
    assert!(raster.triangle_ids().iter().all(|&id| id == 0 || id == 2));

    let rgb = render_center(
        &mut raster,
        &frame,
        &vertices,
        DebugSettings {
            view: DebugView::TriangleId,
            ..settings
        },
    );
    assert_eq!(rgb[..3], id_color(2));
    let wireframe = raster
        .render_debug(
            &frame,
            &vertices,
            SIDE,
            SIDE,
            DebugSettings {
                view: DebugView::Wireframe,
                ..settings
            },
        )
        .unwrap()
        .as_chunks::<4>()
        .0;
    assert_eq!(wireframe[CENTER], [17, 26, 34, 255]);
    assert!(wireframe.contains(&[117, 230, 247, 255]));
}

#[test]
fn clips_crossing_geometry_and_prefers_nearest_triangle() {
    let near = EngineVertex {
        albedo: [1.0, 0.0, 0.0],
        emissive: 2.0,
        ..EngineVertex::default()
    };
    let far = EngineVertex {
        albedo: [0.0, 0.0, 1.0],
        emissive: 2.0,
        ..EngineVertex::default()
    };
    let vertices = [
        EngineVertex {
            position: [-2.0, -0.9, 0.1],
            ..near
        },
        EngineVertex {
            position: [0.9, -0.9, 0.1],
            ..near
        },
        EngineVertex {
            position: [0.3, 0.9, -0.2],
            ..near
        },
        EngineVertex {
            position: [-2.0, -1.0, 0.8],
            ..far
        },
        EngineVertex {
            position: [2.0, -1.0, 0.8],
            ..far
        },
        EngineVertex {
            position: [0.0, 1.0, 0.8],
            ..far
        },
    ];
    let frame = EngineScene {
        vertex_count: 6,
        ..EngineScene::default()
    };
    let mut renderer = ReferenceRenderer::default();
    let color = renderer.render(&frame, &vertices, 32, 32).unwrap();
    let lower = (25 * 32 + 16) * 4;
    assert!(color[lower] > 150);
    assert_eq!(color[lower + 2], 0);
    let upper = (6 * 32 + 16) * 4;
    assert_eq!(color[upper], 0);
    assert!(color[upper + 2] > 150);
}

#[test]
fn single_pass_inspection_matches_every_individual_buffer() {
    let mut inspector = ReferenceRenderer::default();
    let mut single = ReferenceRenderer::default();
    let mut vertices = triangle(
        0.4,
        EngineVertex {
            normal: [0., 0., 1.],
            albedo: [0.1, 0.4, 0.8],
            metallic: 0.4,
            roughness: 0.7,
            ..Default::default()
        },
    )
    .to_vec();
    vertices.extend(triangle(0.7, Default::default()));
    let scene = EngineScene {
        vertex_count: 6,
        shadow_size: SIDE,
        clear_rgb: [0.3, 0.2, 0.1],
        ..Default::default()
    };
    inspector
        .inspect(&scene, &vertices, SIDE, SIDE, Default::default())
        .unwrap();
    use DebugView::*;
    for view in [
        Lit, Albedo, Normal, Roughness, Metallic, Uv, Depth, Shadow, Reflection, Emission,
        Occlusion, Wireframe, Overdraw, TriangleId,
    ] {
        let expected = single
            .render_debug(
                &scene,
                &vertices,
                SIDE,
                SIDE,
                DebugSettings {
                    view,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            inspector.layer(view).unwrap() == expected,
            "different pixels for {view:?}"
        );
    }
}

#[test]
fn packed_occlusion_affects_only_ambient_and_preserves_xy_normal() {
    let maps = SurfaceMaps::new(
        2,
        1,
        vec![255; 8],
        vec![192, 128, 64, 255, 192, 128, 255, 255],
    )
    .unwrap();
    let mut raster = ReferenceRenderer::default();
    let frame = EngineScene {
        vertex_count: 3,
        eye: [0., 0., 3.],
        ambient: 0.8,
        to_light: [0., 0., 1.],
        light_color: [1., 1., 1.],
        intensity: 1.0,
        ..EngineScene::default()
    };
    let mut sample = |mapped: f32, ambient: f32, view| {
        let vertices = triangle(
            0.25,
            EngineVertex {
                normal: [0., 0., 1.],
                roughness: 0.7,
                albedo: [1.; 3],
                tangent: [1., 0., 0.],
                handedness: 1.,
                emission: [2., 0., 0.],
                uv: [1.0, 0.5],
                uv_rect: [0.25, 0.5, 0.5, 0.],
                mapped,
                occlusion: 0.5,
                ..EngineVertex::default()
            },
        );
        let center = render_center(
            &mut raster,
            &EngineScene { ambient, ..frame },
            &vertices,
            DebugSettings {
                maps: Some(&maps),
                view,
                ..DebugSettings::default()
            },
        );
        (
            center,
            raster
                .linear_radiance()
                .get(CENTER)
                .copied()
                .map(Vec3::from),
        )
    };
    let (ao, _) = sample(4., frame.ambient, DebugView::Occlusion);
    assert_eq!(ao[..3], [byte(srgb(32. / 255.)); 3]);
    let (clamped, _) = sample(5., frame.ambient, DebugView::Occlusion);
    assert_eq!(clamped[..3], [byte(srgb(0.5)); 3]);
    let normal = sample(4., frame.ambient, DebugView::Normal).0;
    assert!(normal[2] > 238 && normal[0] > 215);
    assert_eq!(normal, sample(5., frame.ambient, DebugView::Normal).0);
    let direct = sample(5., 0., DebugView::Lit).1.unwrap();
    assert!(direct.0 > 2. && direct.1 > 0.);
    assert_eq!(direct, sample(4., 0., DebugView::Lit).1.unwrap());
    let lit = sample(5., frame.ambient, DebugView::Lit).1.unwrap() - direct;
    let occluded = sample(4., frame.ambient, DebugView::Lit).1.unwrap() - direct;
    assert!(lit.length() > 0.);
    assert!((occluded - lit * (64. / 255.)).length() < 1e-5);
}

#[test]
fn probe_reports_visible_fragment_and_preserves_unwrapped_uvs() {
    let mut raster = ReferenceRenderer::default();
    let settings = DebugSettings {
        view: DebugView::Wireframe,
        exposure_ev: 1.0,
        ..Default::default()
    };
    let back = EngineVertex {
        emission: [4., 0., 0.],
        ..Default::default()
    };
    let front = EngineVertex {
        uv: [-1.25, 3.5],
        normal: [0., 0., 1.],
        occlusion: 0.375,
        roughness: 0.1,
        metallic: 0.35,
        emission: [0., 2., 0.],
        ..Default::default()
    };
    let frame = EngineScene {
        vertex_count: 6,
        ..Default::default()
    };
    let size = [SIDE, SIDE];
    let mut vertices = [triangle(0.75, back), triangle(0.25, front)].concat();
    for expected in [2, 1] {
        let hit = raster
            .probe(&frame, &vertices, size, [16, 16], settings)
            .unwrap();
        assert_eq!((hit.triangle, hit.overdraw), (expected, 2));
        let s = hit.surface.unwrap();
        assert_eq!(s.uv, front.uv);
        assert_eq!(s.normal, front.normal);
        assert_eq!(s.ambient_visibility, 0.625);
        assert_eq!(s.light_visibility, 1.);
        assert_eq!(s.emission, front.emission);
        assert!((s.position[2] - 0.25).abs() < 1e-6);
        assert!((s.roughness - front.roughness).abs() < 1e-6);
        assert!((s.metallic - front.metallic).abs() < 1e-6);
        assert_eq!(hit.linear, [0., 4., 0.]);
        vertices.rotate_left(3);
    }
    let bg = raster
        .probe(&frame, &vertices, size, [0, 0], settings)
        .unwrap();
    assert_eq!((bg.triangle, bg.overdraw, bg.surface), (0, 0, None));
    assert_eq!(
        raster.probe(&frame, &vertices, size, [SIDE, 0], settings),
        Err(RasterError::InvalidDimensions)
    );
}
