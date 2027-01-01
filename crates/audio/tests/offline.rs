use audio::{Bus, Mixer, Profile, Spatial, CLIP_CAPACITY, MUSIC_CAPACITY, VOICE_CAPACITY};

#[test]
fn schedules_exact_frames_and_reports_playback_time() {
    let mut mixer = Mixer::new(Profile::Rhythm);
    let clip = mixer.add_clip(vec![0.5, 0.25, 0.25, 0.5]).unwrap();
    let (mut control, mut renderer) = mixer.split();
    assert!(control.playback().is_none());
    assert!(control.schedule(clip, 7, Bus::Effects, 1.0, 0.0));

    let mut first = [1.0; 8];
    let mut second = [1.0; 13];
    renderer.mix(&mut first, 1_000_000_000);
    renderer.mix(&mut second, 1_000_083_334);

    assert_eq!(first, [0.0; 8]);
    assert_eq!(
        second,
        [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.25, 0.25, 0.5, 0.0, 0.0, 0.0]
    );
    let anchor = control.playback().unwrap();
    assert_eq!(anchor.sample, 4);
    assert_eq!(anchor.next_sample, 10);
    assert_eq!(anchor.sample_at(anchor.playback_ns - 1), 3);
    assert_eq!(anchor.sample_at(anchor.playback_ns + 125_000), 10);
    assert_eq!(anchor.sample_at(0), 0);
    assert_eq!(control.underrun_frames(), 0);

    assert!(control.schedule(clip, 2, Bus::Effects, 1.0, 0.0));
    renderer.mix(&mut first, 1_001_000_000);
    assert_eq!(&first[..4], &[0.5, 0.25, 0.25, 0.5]);
}

#[test]
fn pause_resume_and_reset_keep_new_stream_frames() {
    let mut mixer = Mixer::new(Profile::Rhythm);
    let clip = mixer.add_clip(vec![1.0; 10]).unwrap();
    let (mut control, mut renderer) = mixer.split();
    assert!(control.schedule(clip, 2, Bus::Effects, 1.0, 0.0));
    assert_eq!(control.write_music(&[0.75; 12]), 6);
    assert!(control.set_paused(true));

    let mut out = [1.0; 8];
    renderer.mix(&mut out, 1_000_000_000);
    assert_eq!(out, [0.0; 8]);
    let paused = control.playback().unwrap();
    assert!(paused.paused);
    assert_eq!(paused.sample_at(2_000_000_000), 0);
    assert_eq!(paused.next_sample, 0);

    assert!(control.reset());
    assert_eq!(control.write_music(&[0.25, 0.5, 0.5, 0.25]), 2);
    assert!(control.finish_music());
    assert_eq!(control.write_music(&[1.0; 2]), 0);
    assert!(control.set_paused(false));
    renderer.mix(&mut out, 2_000_000_000);

    assert_eq!(out, [0.25, 0.5, 0.5, 0.25, 0.0, 0.0, 0.0, 0.0]);
    let restarted = control.playback().unwrap();
    assert!(!restarted.paused);
    assert_eq!(restarted.generation, paused.generation + 1);
    assert_eq!(restarted.sample, 0);
    assert_eq!(restarted.next_sample, 4);
    assert_eq!(control.underrun_frames(), 0);

    assert!(control.set_paused(true));
    renderer.mix(&mut out, 3_000_000_000);
    assert_eq!(control.playback().unwrap().sample_at(3_100_000_000), 4);
    assert!(control.set_paused(false));
    renderer.mix(&mut out, 4_000_000_000);
    assert_eq!(control.playback().unwrap().next_sample, 8);
    assert_eq!(out, [0.0; 8]);
}

#[test]
fn underrun_is_silent_and_resumes_in_sync_after_late_data() {
    let (mut control, mut renderer) = Mixer::new(Profile::Basic).split();
    assert_eq!(control.write_music(&[0.125, 0.125, 0.25, 0.25]), 2);
    let mut first = [f32::NAN; 8];
    renderer.mix(&mut first, 0);
    assert_eq!(first, [0.125, 0.125, 0.25, 0.25, 0.0, 0.0, 0.0, 0.0]);
    assert_eq!(control.underrun_frames(), 2);

    assert_eq!(
        control.write_music(&[0.375, 0.375, 0.5, 0.5, 0.625, 0.625, 0.75, 0.75]),
        4
    );
    assert!(control.finish_music());
    let mut second = [f32::NAN; 8];
    renderer.mix(&mut second, 83_334);
    assert_eq!(second, [0.625, 0.625, 0.75, 0.75, 0.0, 0.0, 0.0, 0.0]);
    assert_eq!(control.underrun_frames(), 2);
}

#[test]
fn ring_retains_unread_samples_across_wrap_and_reset() {
    let (mut control, mut renderer) = Mixer::new(Profile::Basic).split();
    assert_eq!(
        control.write_music(&vec![0.5; MUSIC_CAPACITY * 2 + 2]),
        MUSIC_CAPACITY
    );
    assert_eq!(control.write_music(&[0.75; 2]), 0);

    let mut first = [0.0; 4];
    renderer.mix(&mut first, 0);
    assert_eq!(first, [0.5; 4]);
    assert_eq!(control.write_music(&[0.75; 6]), 2);

    let mut wrapped = vec![0.0; MUSIC_CAPACITY * 2];
    renderer.mix(&mut wrapped, 41_667);
    assert!(wrapped[..wrapped.len() - 4]
        .iter()
        .all(|sample| *sample == 0.5));
    assert_eq!(&wrapped[wrapped.len() - 4..], &[0.75; 4]);

    assert_eq!(
        control.write_music(&vec![0.5; MUSIC_CAPACITY * 2]),
        MUSIC_CAPACITY
    );
    assert!(control.reset());
    assert_eq!(control.write_music(&[0.25; 2]), 0);
    assert!(control.set_paused(true));
    renderer.mix(&mut first, 170_000_000);
    assert_eq!(control.write_music(&[0.25; 2]), 1);
    assert!(control.finish_music());
    assert!(control.set_paused(false));
    renderer.mix(&mut first, 180_000_000);
    assert_eq!(first, [0.25, 0.25, 0.0, 0.0]);
}

#[test]
fn basic_controls_are_independent_and_output_is_bounded() {
    let mut mixer = Mixer::new(Profile::Basic);
    let clip = mixer.add_clip(vec![1.0; 16]).unwrap();
    let (mut control, mut renderer) = mixer.split();
    assert!(!control.set_spatial(Spatial::default()));
    assert!(!control.schedule(clip, 0, Bus::Spatial, 1.0, 0.0));
    assert!(control.set_bus(Bus::Music, 0.5, -1.0));
    assert!(control.set_bus(Bus::Effects, 1.0, 1.0));
    assert!(control.schedule(clip, 0, Bus::Effects, 2.0, 0.0));
    assert!(control.set_volume(0.5));
    assert_eq!(control.write_music(&[1.0; 16]), 8);
    assert!(control.finish_music());

    let mut out = [0.0; 2];
    renderer.mix(&mut out, 0);
    assert_eq!(out, [0.25, 1.0]);
    assert!(control.set_volume(1.0));
    renderer.mix(&mut out, 20_834);
    assert_eq!(out, [0.5, 1.0]);
    assert!(control.set_muted(true));
    renderer.mix(&mut out, 41_667);
    assert_eq!(out, [0.0; 2]);
    assert_eq!(control.playback().unwrap().next_sample, 3);
    assert!(control.set_muted(false));
    renderer.mix(&mut out, 62_500);
    assert_eq!(out, [0.5, 1.0]);
}

#[cfg(feature = "spatial")]
#[test]
fn spatial_update_smooths_pan_and_distance_on_its_own_bus() {
    let mut mixer = Mixer::new(Profile::Spatial);
    let clip = mixer.add_clip(vec![0.25; 8192 * 2]).unwrap();
    let (mut control, mut renderer) = mixer.split();
    assert!(control.schedule(clip, 0, Bus::Spatial, 1.0, 0.0));
    assert_eq!(control.write_music(&vec![0.125; 8192 * 2]), 8192);
    assert!(control.finish_music());

    let mut out = vec![0.0; 4096 * 2];
    renderer.mix(&mut out, 0);
    assert_eq!(out[0], 0.375);
    assert_eq!(out[1], 0.375);
    assert!(control.set_spatial(Spatial {
        distance: 1.0,
        pan: 1.0,
        occlusion: 0.0,
    }));
    renderer.mix(&mut out, 85_333_334);
    assert!((out[0] - 0.375).abs() < 0.002);
    assert!((out[1] - 0.375).abs() < 0.002);
    assert!((out[out.len() - 2] - 0.125).abs() < 0.001);
    assert!((out[out.len() - 1] - 0.25).abs() < 0.001);
}

#[cfg(feature = "spatial")]
#[test]
fn occlusion_attenuates_and_filters_a_sustained_spatial_voice() {
    let mut mixer = Mixer::new(Profile::Spatial);
    let clip = mixer
        .add_clip(
            [0.5, 0.5, -0.5, -0.5]
                .into_iter()
                .cycle()
                .take(8192 * 2)
                .collect(),
        )
        .unwrap();
    let (mut control, mut renderer) = mixer.split();
    assert!(control.schedule(clip, 0, Bus::Spatial, 1.0, 0.0));

    let mut out = vec![0.0; 4096 * 2];
    renderer.mix(&mut out, 0);
    assert_eq!(&out[..4], &[0.5, 0.5, -0.5, -0.5]);
    assert!(control.set_spatial(Spatial {
        occlusion: 1.0,
        ..Spatial::default()
    }));
    renderer.mix(&mut out, 85_333_334);
    assert!((out[0] - 0.5).abs() < 0.01);
    assert!(out[out.len() - 32..]
        .iter()
        .all(|sample| sample.abs() < 0.002));
}

#[test]
fn a_full_command_queue_reports_backpressure_and_extra_voices_replace_old_ones() {
    let mut mixer = Mixer::new(Profile::Rhythm);
    let quiet = mixer.add_clip(vec![0.001; 64]).unwrap();
    let loud = mixer.add_clip(vec![0.5; 64]).unwrap();
    let (mut control, mut renderer) = mixer.split();
    assert!(control.schedule(loud, 0, Bus::Effects, 1.0, 0.0));
    for _ in 0..VOICE_CAPACITY {
        assert!(control.schedule(quiet, 0, Bus::Effects, 1.0, 0.0));
    }
    for _ in VOICE_CAPACITY + 1..1024 {
        assert!(control.set_volume(1.0));
    }
    assert!(!control.set_volume(1.0));
    let mut out = [0.0; 4];
    renderer.mix(&mut out, 0);
    // The loud voice was scheduled first, so the last one took its place.
    let expected = 0.001 * VOICE_CAPACITY as f32;
    assert!(out.iter().all(|v| (v - expected).abs() < 1e-4), "{out:?}");
    assert!(control.set_volume(1.0));
}

#[test]
fn clips_loaded_while_running_play_at_once_and_are_released_together() {
    let mut mixer = Mixer::new(Profile::Rhythm);
    let fixed = mixer.add_clip(vec![0.25; 64]).unwrap();
    let (mut control, mut renderer) = mixer.split();
    let mut out = [0.0; 4];
    renderer.mix(&mut out, 0);

    let empty = control.resident_bytes();
    let key = control.load_clip(vec![0.5; 64]).unwrap();
    assert!(control.load_clip(vec![0.5; 3]).is_none());
    assert!(control.schedule(key, 0, Bus::Effects, 1.0, 0.0));
    renderer.mix(&mut out, 0);
    assert_eq!(out, [0.5; 4]);

    assert!(control.set_paused(true));
    renderer.mix(&mut out, 0);
    assert_eq!(out, [0.0; 4]);
    assert!(control.set_paused(false));
    renderer.mix(&mut out, 0);
    assert_eq!(out, [0.5; 4], "a paused voice resumes where it was");

    assert!(control.schedule(fixed, 0, Bus::Effects, 1.0, 0.0));
    assert!(control.unload_clips());
    assert!(!control.schedule(key, 0, Bus::Effects, 1.0, 0.0));
    assert!(
        control.resident_bytes() >= empty + 64 * 4,
        "held until consumed"
    );
    renderer.mix(&mut out, 0);
    assert_eq!(out, [0.25; 4], "only the static clip is left");

    let next = control.load_clip(vec![0.125; 64]).unwrap();
    assert_ne!(next, key);
    assert!(control.reset());
    assert!(control.schedule(next, 0, Bus::Effects, 1.0, 0.0));
    renderer.mix(&mut out, 0);
    assert_eq!(out, [0.125; 4], "reset stops voices and keeps clips");
}

#[test]
fn clip_slots_are_reused_only_after_the_renderer_saw_the_release() {
    let (mut control, mut renderer) = Mixer::new(Profile::Rhythm).split();
    let mut out = [0.0; 2];
    for round in 0..3 {
        for _ in 0..CLIP_CAPACITY {
            assert!(control.load_clip(vec![0.5; 2]).is_some(), "round {round}");
        }
        assert!(control.load_clip(vec![0.5; 2]).is_none());
        assert!(control.unload_clips());
        assert!(
            control.load_clip(vec![0.5; 2]).is_none(),
            "not yet consumed"
        );
        renderer.mix(&mut out, 0);
    }
}

#[test]
fn loading_and_releasing_on_another_thread_stays_in_bounds() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (mut control, mut renderer) = Mixer::new(Profile::Rhythm).split();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut out = [0.0; 128];
            while !done.load(Ordering::Relaxed) {
                renderer.mix(&mut out, 0);
                assert!(out.iter().all(|v| (0.0..=1.0).contains(v)));
            }
        });
        for round in 0..2_000 {
            for _ in 0..8 {
                if let Some(clip) = control.load_clip(vec![0.001; 2 + round % 7 * 200]) {
                    control.schedule(clip, 0, Bus::Effects, 1.0, 0.0);
                }
            }
            control.unload_clips();
        }
        done.store(true, Ordering::Relaxed);
    });
}

#[cfg(feature = "spatial")]
#[test]
fn occluding_one_emitter_does_not_affect_the_other() {
    use audio::Emitter;
    let left = Emitter::new(0).unwrap();
    let right = Emitter::new(15).unwrap();
    assert!(Emitter::new(16).is_none());
    let mut m = Mixer::new(Profile::Spatial);
    let clip = m.add_clip(vec![0.25; 8192 * 2]).unwrap();
    let (mut ctrl, mut render) = m.split();
    assert!(ctrl.set_emitter(
        left,
        Spatial {
            pan: -1.,
            ..Default::default()
        }
    ));
    assert!(ctrl.set_emitter(
        right,
        Spatial {
            pan: 1.,
            distance: 1.,
            occlusion: 0.
        }
    ));
    assert!(ctrl.schedule_at(left, clip, 0, 1.));
    assert!(ctrl.schedule_at(right, clip, 0, 1.));
    let mut block = vec![0.; 8192];
    render.mix(&mut block, 0);
    assert_eq!(&block[8190..], &[0.25, 0.125]);
    assert!(ctrl.set_emitter(
        left,
        Spatial {
            pan: -1.,
            distance: 0.,
            occlusion: 1.
        }
    ));
    render.mix(&mut block, 85_333_333);
    assert!((block[8190] - 0.05).abs() < 1e-5);
    assert!(block
        .as_chunks::<2>()
        .0
        .iter()
        .all(|stereo| stereo[1] == 0.125));
}

#[test]
fn lean_mixer_rejects_named_spatial_sources() {
    let mut m = Mixer::new(Profile::Rhythm);
    let clip = m.add_clip(vec![0.25; 2]).unwrap();
    let (mut ctrl, _) = m.split();
    let source = audio::Emitter::new(5).unwrap();
    assert!(!ctrl.set_emitter(source, Spatial::default()));
    assert!(!ctrl.schedule_at(source, clip, 0, 1.));
}
