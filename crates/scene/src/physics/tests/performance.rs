//! Timing limits. Built only by `cargo test --release`.

extern crate std;

use std::{println, time::Instant};

use super::dynamics::{cube, floor, run, spawn, STEP};
use super::Random;
use crate::*;

fn measure_boxes(label: &str, columns: usize, rows: usize, layers: usize, gap: f32) -> f64 {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let mut boxes = 0;
    for layer in 0..layers {
        for row in 0..rows {
            for column in 0..columns {
                let id = spawn(
                    &mut world,
                    Vec3(
                        column as f32 * gap,
                        0.5 + layer as f32 * 1.001,
                        row as f32 * gap,
                    ),
                    cube(0.5),
                );
                world.wake(id);
                boxes += 1;
            }
        }
    }
    world.settings.sleep_delay = f32::MAX;
    run(&mut world, 60);
    let ticks = 120;
    let start = Instant::now();
    for _ in 0..ticks {
        world.simulate(STEP);
    }
    let average = start.elapsed().as_secs_f64() * 1000.0 / f64::from(ticks);
    let awake = world.bodies().filter(|(_, b)| !b.is_sleeping()).count();
    assert_eq!((boxes, awake), (500, 500));
    println!("{label}: {average:.3} ms per simulate");
    average
}

#[test]
fn five_hundred_awake_boxes_simulate_within_four_milliseconds() {
    // Resting stacks, then a single dense block where neighbors also touch.
    let stacks = measure_boxes("500 boxes in 100 stacks", 10, 10, 5, 2.0);
    let block = measure_boxes("500 boxes in one block", 10, 10, 5, 1.0);
    assert!(stacks <= 4.0, "{stacks}");
    assert!(block <= 4.0, "{block}");
}

#[test]
fn rays_among_ten_thousand_static_colliders_average_under_twenty_microseconds() {
    let mut world = PhysicsWorld::default();
    for i in 0..10_000 {
        let at = Vec3((i % 100) as f32 * 2.0, 0.0, (i / 100) as f32 * 2.0);
        world.add_collider(Aabb::new(at - Vec3::ONE * 0.5, at + Vec3::ONE * 0.5));
    }
    let mut random = Random::new(9);
    let rays: std::vec::Vec<(Vec3, Vec3)> = (0..20_000)
        .map(|_| {
            let mut point = || {
                Vec3(
                    random.range(0.0, 198.0),
                    random.range(-0.4, 3.0),
                    random.range(0.0, 198.0),
                )
            };
            (point(), point())
        })
        .collect();
    let start = Instant::now();
    let mut hits = 0;
    for &(from, to) in &rays {
        hits += usize::from(world.raycast(from, to).is_some());
    }
    let average = start.elapsed().as_secs_f64() * 1.0e6 / rays.len() as f64;
    println!(
        "ray among 10000 colliders: {average:.3} us, {hits} hits of {}",
        rays.len()
    );
    assert!(average <= 20.0, "{average}");
}
