use render_check::*;
use scene::*;

const SIZE: [u32; 2] = [320, 180];
const ORANGE: [f32; 3] = [1., 0.5, 0.];

/// Looks along -Z from the origin at a flat wall.
fn wall(distance: f32, color: Vec3, effects: Vec<Effect>) -> Shot {
    let mut builder = SceneBuilder::default();
    let mut view = camera(Vec3::ZERO, Vec3(0., 0., -1.), SIZE);
    view.far = 420.;
    builder.begin(view, sun(Vec3::ZERO, 0), 0.3, Vec3::ZERO);
    let square = ground(1);
    let face = Mat4::translation(Vec3(0., 0., -distance))
        * Mat4::rotation(Vec3::X, std::f32::consts::FRAC_PI_2)
        * Mat4::scale(Vec3::ONE * distance * 4.);
    builder.submit(MeshInstance::new(
        &square,
        face,
        Material::new(color, 0.9, 0., 0.),
    ));
    let mut shot = Shot::new(&builder, SIZE);
    shot.effects = effects;
    shot
}

fn glow(distance: f32, opacity: f32) -> Effect {
    Effect {
        opacity,
        softness: 0.5,
        ..Effect::glow(Vec3(0., 0., -distance), 1., ORANGE, 0.8)
    }
}

fn line(start: Vec3, end: Vec3) -> Effect {
    Effect {
        opacity: 1.,
        softness: 0.5,
        ..Effect::line(start, end, 0.3, ORANGE, 0.8)
    }
}

fn red(image: &Image, x: u32, y: u32) -> f32 {
    linear(f32::from(image.pixel(x, y)[0]) / 255.)
}

/// Pixels that a unit radius covers at five units away.
fn radius() -> f32 {
    SIZE[1] as f32 / 2. / (0.48f32.tan() * 5.)
}

#[test]
fn discs_fade_with_the_square_of_distance() {
    let mut gpu = Gpu::new();
    let base = gpu.render(&wall(100., Vec3::ZERO, vec![]));
    let image = gpu.render(&wall(100., Vec3::ZERO, vec![glow(5., 1.)]));
    image.save("effect-disc");
    for x in (160..220).step_by(3) {
        let reach = (x as f32 + 0.5 - 160.).hypot(0.5) / radius();
        let light = 0.8 * (1. - reach).max(0.).powi(2);
        let expected = light + (1. - light) * red(&base, x, 90);
        assert!((red(&image, x, 90) - expected).abs() < 0.01, "{x}");
    }
}

#[test]
fn nearer_surfaces_hide_effects_gradually() {
    let mut gpu = Gpu::new();
    let mut at = |distance| {
        let plain = gpu.render(&wall(distance, Vec3::ZERO, vec![]));
        let image = gpu.render(&wall(distance, Vec3::ZERO, vec![glow(5., 1.)]));
        red(&image, 160, 90) - red(&plain, 160, 90)
    };
    let (open, half, hidden) = (at(6.), at(4.75), at(4.));
    assert!(open > 0.7);
    assert!((half - open / 2.).abs() < 0.03, "{half} {open}");
    assert!(hidden.abs() < 0.002);
}

#[test]
fn opacity_chooses_between_adding_and_covering() {
    let mut gpu = Gpu::new();
    let color = Vec3(0.4, 0.4, 0.6);
    let plain = gpu.render(&wall(12., color, vec![])).pixel(160, 90);
    let added = gpu
        .render(&wall(12., color, vec![glow(8., 0.)]))
        .pixel(160, 90);
    let covered = gpu
        .render(&wall(12., color, vec![glow(8., 1.)]))
        .pixel(160, 90);
    assert!(added[0] > plain[0] && added[2] == plain[2]);
    assert!(covered[2] < plain[2]);
}

#[test]
fn lines_have_flat_ends_and_survive_the_near_plane() {
    let mut gpu = Gpu::new();
    let base = gpu.render(&wall(100., Vec3::ZERO, vec![]));
    let across = line(Vec3(-1., 0., -5.), Vec3(1., 0., -5.));
    let image = gpu.render(&wall(100., Vec3::ZERO, vec![across]));
    let end = 160 + radius() as u32;
    assert!(red(&image, 160, 90) > 0.6);
    assert!(red(&image, end - 3, 90) > 0.6);
    assert_eq!(image.pixel(end + 3, 90), base.pixel(end + 3, 90));

    let through = line(Vec3(0., -1., -5.), Vec3(0., -1., 3.));
    let image = gpu.render(&wall(100., Vec3::ZERO, vec![through]));
    image.save("effect-line-near");
    assert!(red(&image, 160, 179) > 0.3);
}

#[test]
fn bad_or_unseen_effects_draw_nothing() {
    let mut gpu = Gpu::new();
    let base = gpu.render(&wall(100., Vec3::ZERO, vec![]));
    let mut broken = glow(5., 1.);
    broken.start[0] = f32::NAN;
    let mut dark = glow(5., 1.);
    dark.intensity = 0.;
    let mut small = glow(5., 1.);
    small.radius = 0.;
    let effects = vec![glow(-3., 1.), broken, dark, small];
    let image = gpu.render(&wall(100., Vec3::ZERO, effects));
    assert_eq!(image.different(&base), 0);

    let mut shot = wall(100., Vec3::ZERO, vec![glow(5., 1.)]);
    shot.debug_view = 1;
    let shown = gpu.render(&shot);
    shot.effects.clear();
    assert_eq!(shown.different(&gpu.render(&shot)), 0);
}
