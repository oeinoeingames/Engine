//! Times each optimization on this machine's GPU. Run with `--release`.
use render_check::*;
use scene::*;
use std::time::{Duration, Instant};

const SIZE: [u32; 2] = [1920, 1080];

/// Median time of a frame from submission until the GPU finishes.
fn time(gpu: &mut Gpu, shot: &Shot) -> f64 {
    let target = gpu.target(shot.size);
    for _ in 0..3 {
        gpu.draw(shot, &target);
        gpu.wait();
    }
    let (start, mut times) = (Instant::now(), vec![]);
    while times.len() < 5 || (times.len() < 200 && start.elapsed() < Duration::from_secs(2)) {
        let frame = Instant::now();
        gpu.draw(shot, &target);
        gpu.wait();
        times.push(frame.elapsed().as_secs_f64() * 1e3);
    }
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

fn main() {
    let mut gpu = Gpu::new();
    println!("{}, {}x{}", gpu.name, SIZE[0], SIZE[1]);
    if gpu.software {
        println!("software renderer: these times do not describe a real GPU");
    }
    println!("{:<34}{:>10}{:>10}", "", "before ms", "after ms");
    let row = |name: &str, before: f64, after: f64| {
        println!("{name:<34}{before:>10.2}{after:>10.2}");
    };

    for (count, detail) in [(100, 24), (400, 36)] {
        let mut builder = SceneBuilder::default();
        let begin = |builder: &mut SceneBuilder| {
            builder.begin(
                camera(Vec3(4., 2., 4.), Vec3(-6., 0.5, -6.), SIZE),
                sun(Vec3::ZERO, 2048),
                0.35,
                Vec3(0.3, 0.45, 0.7),
            );
        };
        begin(&mut builder);
        field(&mut builder, count, detail, true);
        let mut shot = Shot::new(&builder, SIZE);
        println!("{} triangles", shot.vertices.len() / 3);

        shot.maps = Some(maps(false));
        shot.cull = false;
        let plain = time(&mut gpu, &shot);
        shot.cull = true;
        row("  skip unseen vertices", plain, time(&mut gpu, &shot));
        shot.fixed = Some(FixedVertices {
            key: u64::from(count),
            count: shot.vertices.len(),
        });
        row("  and keep fixed vertices", plain, time(&mut gpu, &shot));

        let solid = time(&mut gpu, &shot);
        let (color, normal, _) = maps(false).into_channels();
        let aux = [0, 0, 0, 255].repeat(color.len() / 4);
        shot.maps = Some(SurfaceMaps::new_with_aux(64, 64, color, normal, aux).unwrap());
        row("  shader without discard", time(&mut gpu, &shot), solid);
    }
}
