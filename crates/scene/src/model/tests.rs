use super::*;
use alloc::vec;
fn scene() -> ModelData {
    ModelData {
        nodes: vec![
            Node {
                translation: [1., 0., 0.],
                ..Default::default()
            },
            Node {
                parent: Some(0),
                ..Default::default()
            },
        ],
        parts: vec![Part {
            skin: Some(0),
            node: 0,
            positions: vec![[0.; 3], [1., 0., 0.], [0., 1., 0.]],
            normals: vec![[0., 0., 1.]; 3],
            uv: vec![[0.; 2]; 3],
            indices: vec![0, 1, 2],
            joints: vec![[0; 4]; 3],
            weights: vec![[1., 0., 0., 0.]; 3],
            ..Default::default()
        }],
        skins: vec![Skin {
            name: "arm".into(),
            joints: vec![1],
            inverse_bind: vec![Mat4::translation(-Vec3::X).to_cols_array()],
        }],
        clips: vec![
            Clip {
                name: "move".into(),
                tracks: vec![Track {
                    node: 1,
                    property: Property::Translation,
                    interpolation: Interpolation::Linear,
                    times: vec![0., 2.],
                    values: vec![[0.; 4], [0., 4., 0., 0.]],
                }],
            },
            Clip {
                name: "turn".into(),
                tracks: vec![Track {
                    node: 1,
                    property: Property::Rotation,
                    interpolation: Interpolation::Linear,
                    times: vec![0., 2.],
                    values: vec![[0., 0., 0., 1.], [0., 1., 0., 0.]],
                }],
            },
        ],
    }
}
#[test]
fn reusable_buffers_and_shared_rig() {
    let bytes = scene().encode().unwrap();
    let model = Arc::new(Model::decode(&bytes).unwrap());
    assert_eq!(model.bounds().min, Vec3::ZERO);
    let mut a = model.instantiate();
    let b = model.instantiate();
    let heap = a.resident_bytes();
    a.play("move").unwrap();
    a.update(1.).unwrap();
    assert_eq!(
        a.transforms()[1].transform_point(Vec3::ZERO),
        Vec3(1., 2., 0.)
    );
    assert_eq!(
        a.palette(0).unwrap()[0].transform_point(Vec3::ZERO),
        Vec3(0., 2., 0.)
    );
    assert_eq!(a.posed_bounds().min, Vec3(0., 2., 0.));
    assert_eq!(a.posed_bounds().max, Vec3(1., 3., 0.));
    assert_eq!(
        a.fit_pose(2.).transform_point(Vec3(0.5, 2.5, 0.)),
        Vec3::ZERO
    );
    let fit = a.fit_pose(2.);
    let edge = fit.transform_point(a.posed_bounds().min);
    assert!((edge.length() - 2.).abs() < 0.00001);
    assert_eq!(b.posed_bounds(), model.bounds());
    assert_eq!(b.transforms()[1].transform_point(Vec3::ZERO), Vec3::X);
    a.cross_fade(1, 2.).unwrap();
    a.update(1.).unwrap();
    assert_eq!(a.pose_local()[1].translation, Vec3::Y);
    a.update(0.25).unwrap();
    assert_eq!(a.resident_bytes(), heap);
    a.seek(1.).unwrap();
    let v = a.pose_local()[1]
        .rotation
        .matrix()
        .transform_vector(Vec3::X);
    assert!((v + Vec3::Z).length() < 1e-5);
    a.stop();
    assert_eq!(a.transforms(), b.transforms());
}
#[test]
fn controls_ping_pong_reverse_and_once() {
    let mut a = Model::from_data(scene()).unwrap().into_player();
    assert!(a.play("not found").is_err());
    a.play_index(0).unwrap();
    a.seek(-0.25).unwrap();
    assert_eq!(a.position(), 1.75);
    a.pause();
    a.update(0.2).unwrap();
    assert_eq!(a.position(), 1.75);
    a.set_repeat(Repeat::PingPong);
    a.resume();
    a.seek(2.5).unwrap();
    assert_eq!(a.position(), 1.5);
    a.update(0.5).unwrap();
    assert_eq!(a.position(), 1.);
    a.set_repeat(Repeat::Once);
    a.set_speed(-2.).unwrap();
    a.play_index(0).unwrap();
    a.update(0.5).unwrap();
    assert_eq!(a.position(), 1.);
    a.update(0.6).unwrap();
    assert_eq!(a.position(), 0.);
    assert!(!a.playing());
    assert!(a.update(f32::NAN).is_err());
}
#[test]
fn cubic_tangents_in_seconds_and_step_boundaries() {
    let mut data = scene();
    let track = &mut data.clips[0].tracks[0];
    track.interpolation = Interpolation::CubicSpline;
    track.values = vec![[0.; 4]; 6];
    track.values[2][1] = 4.;
    let mut target = Transform::default();
    track.sample(1., &mut target);
    assert_eq!(target.translation, Vec3::Y);
    track.interpolation = Interpolation::Step;
    track.values = vec![[0.; 4], [4.; 4]];
    track.sample(1.999, &mut target);
    assert_eq!(target.translation, Vec3::ZERO);
    track.sample(2., &mut target);
    assert_eq!(target.translation, Vec3::ONE * 4.);
}
#[test]
fn reject_malformed_counts_indices_and_animation() {
    let mut data = scene();
    let bytes = data.encode().unwrap();
    for n in 0..bytes.len() {
        assert!(Model::decode(&bytes[..n]).is_err());
    }
    let mut bad = bytes;
    bad[8] = 6;
    assert!(Model::decode(&bad).is_err());
    data.nodes[0].parent = Some(1);
    assert!(data.encode().is_err());
    data.nodes[0].parent = None;
    data.parts[0].joints[0][0] = 5;
    assert!(data.encode().is_err());
    data.parts[0].joints[0][0] = 0;
    data.clips[0].tracks[0].times[1] = 0.;
    assert!(data.encode().is_err());
}

#[test]
fn shape_keys_precede_skinning_and_share_the_timeline_with_transform_tracks() {
    let mut data = scene();
    let part = &mut data.parts[0];
    part.colors = vec![[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    part.targets = (0..5).map(|_| MorphTarget::default()).collect();
    part.targets[4] = MorphTarget {
        weight: 0.25,
        positions: vec![[0., 0., 2.]; 3],
        normals: vec![[0., 1., 0.]; 3],
    };
    data.clips[0].tracks.push(Track {
        node: 0,
        property: Property::Weights,
        interpolation: Interpolation::Linear,
        times: vec![0., 2.],
        values: vec![[0.; 4], [0.; 4], [0.; 4], [1., 0., 0., 0.]],
    });
    let model = Arc::new(Model::decode(&data.encode().unwrap()).unwrap());
    let mut a = model.instantiate();
    let b = model.instantiate();
    let memory = a.resident_bytes();
    assert_eq!(a.morph_weights(0), &[0., 0., 0., 0., 0.25]);
    assert_eq!(a.posed_bounds().min, Vec3(0., 0., 0.5));
    assert_eq!(a.posed_bounds(), model.bounds());
    a.play("move").unwrap();
    a.update(1.).unwrap();
    assert_eq!(a.morph_weights(0)[4], 0.5);
    assert_eq!(b.morph_weights(0)[4], 0.25);
    assert_eq!(a.posed_bounds().min, Vec3(0., 2., 1.));
    let mut renderer = crate::SceneBuilder::default();
    a.submit(&mut renderer, Mat4::scale(Vec3(-1., 1., 1.)));
    let v = renderer.vertices();
    assert_eq!(v.len(), 3);
    assert_eq!(v[0].position, [0., 2., 1.]);
    assert!(v[0].normal[1] > 0.44 && v[0].normal[2] > 0.89);
    assert_eq!(v[0].albedo, [1., 0., 0.]);
    assert_eq!(v[1].albedo, [0., 0., 1.]);
    assert_eq!(v[2].albedo, [0., 1., 0.]);
    a.cross_fade(1, 2.).unwrap();
    a.update(1.).unwrap();
    assert_eq!(a.morph_weights(0)[4], 0.375);
    assert!(a.set_morph_weights(1, &[]).is_err());
    assert!(a.set_morph_weights(0, &[0.]).is_err());
    assert!(a.set_morph_weights(0, &[f32::NAN; 5]).is_err());
    a.set_morph_weights(0, &[1.; 5]).unwrap();
    a.pause();
    a.update(0.3).unwrap();
    assert_eq!(a.morph_weights(0), &[1.; 5]);
    a.stop();
    assert_eq!(a.morph_weights(0)[4], 0.25);
    assert_eq!(a.resident_bytes(), memory);

    let track = &mut data.clips[0].tracks[1];
    track.interpolation = Interpolation::CubicSpline;
    track.values = vec![[0.; 4]; 12];
    track.values[5][0] = 4.; // outgoing derivative of the fifth shape
    let mut player = Model::from_data(data).unwrap().into_player();
    player.play("move").unwrap();
    player.seek(1.).unwrap();
    assert_eq!(player.morph_weights(0), &[0., 0., 0., 0., 1.]);
}

#[test]
fn reject_invalid_shape_key_deltas_channels_and_vertex_colors() {
    let mut data = scene();
    data.parts[0].colors = vec![[1., 0., 0.]];
    assert!(data.validate().is_err());
    data.parts[0].colors = vec![[1., 0., f32::NAN]; 3];
    assert!(data.validate().is_err());
    data.parts[0].colors.clear();
    data.parts[0].targets.push(MorphTarget {
        positions: vec![[0.; 3]],
        ..Default::default()
    });
    assert!(data.validate().is_err());
    data.parts[0].targets[0].positions.clear();
    data.clips[0].tracks[0].property = Property::Weights;
    assert!(data.validate().is_err()); // track points at the other node
    data.clips[0].tracks[0].node = 0;
    assert!(data.validate().is_ok());
    data.parts[0].targets[0].weight = f32::INFINITY;
    assert!(data.validate().is_err());
}

#[test]
fn previously_cooked_model_layout_still_loads() {
    let data = scene();
    let p = &data.parts[0];
    let old = (
        &p.name,
        p.node,
        p.skin,
        &p.material,
        &p.positions,
        &p.normals,
        &p.uv,
        &p.indices,
        &p.joints,
        &p.weights,
    );
    let mut bytes = LEGACY_MAGIC.to_vec();
    bytes.extend(3u32.to_le_bytes());
    bytes.extend(
        postcard::to_allocvec(&(&data.nodes, vec![old], &data.skins, &data.clips)).unwrap(),
    );
    let model = Model::decode(&bytes).unwrap();
    assert_eq!(model.clips().len(), 2);
    assert!(model.rest_weights(0).is_empty());
    assert!(model.parts().next().unwrap().3.colors().is_empty());
}
