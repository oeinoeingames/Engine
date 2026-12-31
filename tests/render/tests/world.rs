use render_check::*;
use scene::*;

const SIZE: [u32; 2] = [320, 200];
const EYE: Vec3 = Vec3(7., 5., 9.);

fn field_shot(eye: Vec3, target: Vec3, mapped: bool) -> Shot {
    let mut builder = SceneBuilder::default();
    builder.begin(
        camera(eye, target, SIZE),
        sun(Vec3::ZERO, 1024),
        0.35,
        Vec3(0.3, 0.45, 0.7),
    );
    field(&mut builder, 60, 14, mapped);
    Shot::new(&builder, SIZE)
}

fn vertices(ranges: &[DrawRange]) -> usize {
    ranges.iter().map(|range| range.count as usize).sum()
}

#[test]
fn skipping_unseen_vertices_keeps_every_pixel() {
    let mut gpu = Gpu::new();
    let views = [
        ("wide", EYE, Vec3::ZERO),
        ("close", Vec3(1.5, 1., 1.5), Vec3(6., 0.8, 3.)),
        ("above", Vec3(0.1, 14., 0.), Vec3::ZERO),
        ("inside", Vec3(0., 0.8, 0.), Vec3(-4., 0.6, 1.)),
        ("away", Vec3(12., 2., 0.), Vec3(30., 1., 0.)),
    ];
    for (name, eye, target) in views {
        let mut shot = field_shot(eye, target, true);
        shot.maps = Some(maps(false));
        let culled = gpu.render(&shot);
        let (view, shadow) = (vertices(gpu.plan().view()), vertices(gpu.plan().shadow()));
        shot.cull = false;
        let all = gpu.render(&shot);
        culled.save(&format!("field-{name}"));
        assert_eq!(culled.different(&all), 0, "{name}");
        assert!(view <= shot.vertices.len() && shadow <= shot.vertices.len());
        if name != "above" && name != "wide" {
            assert!(view * 4 < shot.vertices.len() * 3, "{name}: {view}");
        }
    }
}

/// Ground lit from behind the camera, with a ball above and behind the eye.
fn shadow_from_behind(ball: bool, mapped: bool, cutoff: f32) -> Shot {
    let mut builder = SceneBuilder::default();
    let mut light = sun(Vec3::ZERO, 1024);
    light.to_light = Vec3(0., 0.6, 1.);
    builder.begin(
        camera(Vec3(0., 2., 4.), Vec3::ZERO, SIZE),
        light,
        0.2,
        Vec3::ONE,
    );
    field(&mut builder, 0, 8, false);
    if ball {
        let mesh = sphere(24);
        let at = Mat4::translation(Vec3(0., 4.5, 7.)) * Mat4::scale(Vec3::ONE * 1.2);
        let mut item = MeshInstance::new(&mesh, at, Material::default());
        item.mapped = mapped;
        item.alpha_cutoff = cutoff;
        builder.submit(item);
    }
    Shot::new(&builder, SIZE)
}

#[test]
fn objects_behind_the_camera_still_cast_shadows() {
    let mut gpu = Gpu::new();
    let lit = gpu.render(&shadow_from_behind(false, false, 0.));
    let mut shot = shadow_from_behind(true, false, 0.);
    let dark = gpu.render(&shot);
    dark.save("shadow-from-behind");
    assert!(vertices(gpu.plan().view()) < vertices(gpu.plan().shadow()));
    assert!(dark.different(&lit) > 500);
    shot.cull = false;
    assert_eq!(dark.different(&gpu.render(&shot)), 0);
}

#[test]
fn a_view_with_nothing_in_it_is_just_the_background() {
    let mut gpu = Gpu::new();
    let shot = field_shot(Vec3(0., 60., 0.), Vec3(0., 90., 1.), false);
    let image = gpu.render(&shot);
    assert!(gpu.plan().view().is_empty());
    let sky = image.pixel(0, 0);
    let expected = [0.3f32, 0.45, 0.7].map(|c| (c * 255.).round() as u8);
    assert!(sky.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1));
    assert!(image.rgba.chunks(4).all(|pixel| pixel[..3] == sky));
}

#[test]
fn kept_vertices_give_the_same_picture_as_a_full_upload() {
    let mut gpu = Gpu::new();
    let still = field_shot(EYE, Vec3::ZERO, false).vertices;
    let ball = |frame: u32, count: u32| {
        let mut builder = SceneBuilder::default();
        let mut shot = field_shot(EYE, Vec3::ZERO, false);
        builder.begin(
            camera(EYE, Vec3::ZERO, SIZE),
            sun(Vec3::ZERO, 1024),
            0.35,
            Vec3::ZERO,
        );
        let mesh = sphere(16);
        for index in 0..count {
            let at = Vec3(index as f32 * 0.3 - 2., 3. + frame as f32 * 0.4, 0.);
            let red = Material::new(Vec3(0.9, 0.1, 0.1), 0.4, 0., 0.);
            builder.submit(MeshInstance::new(&mesh, Mat4::translation(at), red));
        }
        shot.vertices = [&still, builder.vertices()].concat();
        shot.scene.vertex_count = shot.vertices.len() as u32;
        shot
    };
    let fixed = |key| {
        Some(FixedVertices {
            key,
            count: still.len(),
        })
    };
    // The moving part grows past the buffer, shrinks and vanishes.
    for (frame, count) in [1, 1, 3, 40, 2, 0, 1].into_iter().enumerate() {
        let mut shot = ball(frame as u32, count);
        shot.fixed = fixed(1);
        let kept = gpu.render(&shot);
        shot.fixed = None;
        assert_eq!(kept.different(&Gpu::new().render(&shot)), 0, "{frame}");
    }
    // A new key replaces the kept vertices.
    let mut shot = ball(0, 1);
    shot.fixed = fixed(1);
    let before = gpu.render(&shot);
    for vertex in &mut shot.vertices[..still.len()] {
        vertex.albedo = [0.1, 0.2, 0.9];
    }
    shot.fixed = fixed(2);
    let after = gpu.render(&shot);
    after.save("fixed-new-key");
    assert!(after.different(&before) > 5_000);
    shot.fixed = None;
    assert_eq!(after.different(&Gpu::new().render(&shot)), 0);
}

#[test]
fn solid_and_cutout_shaders_agree_on_solid_surfaces() {
    let mut gpu = Gpu::new();
    let mut shot = field_shot(EYE, Vec3::ZERO, true);
    shot.maps = Some(maps(false));
    let solid = gpu.render(&shot);
    // The same surface with an aux map that never cuts anything out.
    let (color, normal, _) = maps(false).into_channels();
    let aux = [0, 0, 0, 255].repeat(color.len() / 4);
    shot.maps = Some(SurfaceMaps::new_with_aux(64, 64, color, normal, aux).unwrap());
    let cutout = gpu.render(&shot);
    solid.save("solid");
    assert_eq!(solid.different(&cutout), 0);
}

#[test]
fn cutouts_open_holes_in_the_surface_and_its_shadow() {
    let mut gpu = Gpu::new();
    let mut shot = field_shot(EYE, Vec3::ZERO, true);
    shot.maps = Some(maps(true));
    let whole = gpu.render(&shot);
    let mut holes = field_shot(EYE, Vec3::ZERO, true);
    holes.maps = Some(maps(true));
    for vertex in holes.vertices.iter_mut().filter(|v| v.position[1] > 0.) {
        vertex.alpha_cutoff = 0.5;
    }
    let open = gpu.render(&holes);
    open.save("cutout");
    assert!(open.different(&whole) > 2_000);

    // The ball itself is out of sight, so only its shadow can change.
    let [closed, pierced] = [0., 0.5].map(|cutoff| {
        let mut shot = shadow_from_behind(true, true, cutoff);
        shot.maps = Some(maps(true));
        shot.debug_view = DebugView::Shadow as u32;
        let image = gpu.render(&shot);
        image.rgba.chunks(4).filter(|p| p[0] < 128).count()
    });
    assert!(
        pierced > 0 && pierced * 20 < closed * 19,
        "{pierced} {closed}"
    );
}

fn environment() -> Environment {
    // Half floats 0.25, 0.5 and 1. The upper half of every level is brighter.
    let (width, height) = (64, 32);
    let mut atlas = vec![0u16; width * height * 8];
    for level in 0..6 {
        let (w, h) = (width >> level, height >> level);
        let top = 2 * height - 2 * h;
        for y in 0..h {
            for x in 0..w {
                let at = ((top + y) * width + x) * 4;
                let sky = y < h / 2;
                let color = if sky {
                    [0x3400, 0x3800, 0x3c00]
                } else {
                    [0x3800, 0x3400, 0x3400]
                };
                atlas[at..at + 3].copy_from_slice(&color);
                atlas[at + 3] = 0x3c00;
            }
        }
    }
    Environment::new(64, 32, atlas, 1.2, 0.5).unwrap()
}

/// The CPU renderer is a separate implementation of the same materials, so
/// both going wrong in the same way is unlikely.
#[test]
fn pictures_match_the_reference_renderer() {
    let mut gpu = Gpu::new();
    let mut reference = ReferenceRenderer::default();
    let (surface, holes, sky) = (maps(false), maps(true), environment());
    let views = [
        DebugView::Lit,
        DebugView::Albedo,
        DebugView::Normal,
        DebugView::Roughness,
        DebugView::Metallic,
        DebugView::Shadow,
        DebugView::Reflection,
        DebugView::Occlusion,
    ];
    for (name, mapped, aux, lit_sky) in [
        ("plain", false, false, false),
        ("mapped", true, false, false),
        ("environment", true, false, true),
        ("holes", true, true, false),
    ] {
        for view in views {
            let mut shot = field_shot(EYE, Vec3::ZERO, mapped);
            shot.scene.points[0] = PointLight {
                position: [2., 2.5, 2.],
                radius: 7.,
                color: [1., 0.4, 0.2],
                intensity: 12.,
            };
            if aux {
                for vertex in shot.vertices.iter_mut().filter(|v| v.position[1] > 0.) {
                    vertex.alpha_cutoff = 0.5;
                }
            }
            let used = if aux { &holes } else { &surface };
            let settings = DebugSettings {
                maps: mapped.then_some(used),
                environment: lit_sky.then_some(&sky),
                view,
                exposure_ev: 0.,
            };
            let expected = reference
                .render_view(&shot.scene, &shot.vertices, SIZE[0], SIZE[1], settings)
                .unwrap()
                .to_vec();
            shot.maps = mapped.then(|| maps(aux));
            shot.environment = lit_sky.then(environment);
            shot.debug_view = view as u32;
            let image = gpu.render(&shot);
            let distance = image.distance(&expected);
            if view == DebugView::Lit {
                image.save(&format!("reference-{name}-gpu"));
                Image {
                    rgba: expected,
                    ..image
                }
                .save(&format!("reference-{name}-cpu"));
            }
            assert!(distance < 0.8, "{name} {view:?}: {distance:.3}");
        }
    }
}

#[test]
fn resizing_leaves_no_trace() {
    let mut gpu = Gpu::new();
    let mut shot = field_shot(EYE, Vec3::ZERO, false);
    shot.effects = vec![Effect::glow(Vec3(0., 1.5, 0.), 2., [1., 0.5, 0.2], 0.8)];
    let first = gpu.render(&shot);
    shot.size = [640, 400];
    gpu.render(&shot);
    shot.size = SIZE;
    shot.scene.shadow_size = 256;
    gpu.render(&shot);
    shot.scene.shadow_size = 1024;
    assert_eq!(gpu.render(&shot).different(&first), 0);
}
