use super::{
    add, identity_node, triangle_normal, unit, Clip, Node, Part, Pending, Skin, SourceFiles, Track,
    MAX_INDICES, MAX_NODES,
};
use ::gltf::{
    accessor::{DataType as Ty, Dimensions as Dim},
    animation::{util::ReadOutputs, Interpolation, Property},
    mesh::{Mode, Semantic},
    Document, Gltf,
};
use anyhow::{ensure, Context, Result};
use std::{collections::HashSet, path::Path};

mod material;
mod validation;
use validation::{buffers, expect_accessor};

const MAX_ANIMATION_VALUES: usize = 600_000;

pub(super) fn read(files: &mut SourceFiles<'_>, path: &Path, bytes: &[u8]) -> Result<Pending> {
    let mut source = Gltf::from_slice(bytes).context("invalid glTF/GLB")?;
    let document = &source.document;
    let buffers = buffers(document, source.blob.take(), files, path)?;
    let nodes: Vec<_> = document.nodes().collect();
    ensure!(
        nodes.len() <= MAX_NODES,
        "too many glTF nodes (limit {MAX_NODES})"
    );
    let mut pending = Pending::default();
    for extension in document.extensions_used() {
        if !matches!(
            extension,
            "KHR_materials_emissive_strength" | "KHR_texture_transform"
        ) {
            pending
                .model
                .warnings
                .push(format!("unsupported glTF extension {extension}"));
        }
    }

    let hierarchy = Hierarchy::new(document, &nodes)?;
    let mut remap = vec![None; nodes.len()];
    for &old in &hierarchy.order {
        if !hierarchy.included[old] {
            continue;
        }
        remap[old] = Some(pending.model.nodes.len());
        let parent = hierarchy.parents[old].and_then(|id| remap[id]);
        pending.model.nodes.push(convert_node(&nodes[old], parent)?);
    }

    let mut materials = material::Materials::new(path, &buffers, files);
    let mut skin_map = vec![None; document.skins().count()];
    let mut total_indices = 0;
    let mut total_vertices = 0;
    if nodes.is_empty() {
        pending
            .model
            .warnings
            .push("glTF contains meshes without nodes, using identity nodes".into());
        for mesh in document.meshes() {
            ensure!(
                pending.model.nodes.len() < MAX_NODES,
                "too many node-less glTF meshes"
            );
            let index = pending.model.nodes.len();
            pending.model.nodes.push(identity_node(
                mesh.name()
                    .map_or_else(|| format!("Mesh {}", mesh.index()), str::to_owned),
            ));
            let target = MeshTarget {
                node: index,
                skin: None,
                weights: mesh.weights(),
            };
            import_mesh(
                mesh,
                &mut materials,
                &mut pending,
                &buffers,
                target,
                &mut total_indices,
                &mut total_vertices,
            )?;
        }
    } else {
        for &old in &hierarchy.order {
            if !hierarchy.selected[old] {
                continue;
            }
            let node = &nodes[old];
            if let Some(mesh) = node.mesh() {
                let skin = if let Some(skin) = node.skin() {
                    let old = skin.index();
                    if skin_map[old].is_none() {
                        skin_map[old] = Some(pending.model.skins.len());
                        pending
                            .model
                            .skins
                            .push(import_skin(skin, &remap, &buffers)?);
                    }
                    skin_map[old]
                } else {
                    None
                };
                let target = MeshTarget {
                    node: remap[old].unwrap(),
                    skin,
                    weights: node.weights().or_else(|| mesh.weights()),
                };
                import_mesh(
                    mesh,
                    &mut materials,
                    &mut pending,
                    &buffers,
                    target,
                    &mut total_indices,
                    &mut total_vertices,
                )?;
            }
        }
    }

    import_animations(document, &remap, &buffers, &mut pending)?;
    Ok(pending)
}

struct Hierarchy {
    parents: Vec<Option<usize>>,
    order: Vec<usize>,
    selected: Vec<bool>,
    included: Vec<bool>,
}

impl Hierarchy {
    fn new(doc: &Document, nodes: &[::gltf::Node<'_>]) -> Result<Self> {
        let mut parents = vec![None; nodes.len()];
        for node in nodes {
            for child in node.children() {
                ensure!(
                    parents[child.index()].replace(node.index()).is_none(),
                    "glTF node has more than one parent"
                );
            }
        }
        let mut roots: Vec<_> = (0..nodes.len()).filter(|&i| parents[i].is_none()).collect();
        let selected_roots: Vec<_> = doc
            .default_scene()
            .or_else(|| doc.scenes().next())
            .map(|scene| scene.nodes().map(|node| node.index()).collect())
            .unwrap_or_else(|| roots.clone());
        let mut selected = vec![false; nodes.len()];
        let mut queue = selected_roots;
        while let Some(node) = queue.pop() {
            ensure!(parents[node] != Some(node), "cyclic glTF nodes");
            if !std::mem::replace(&mut selected[node], true) {
                queue.extend(nodes[node].children().map(|child| child.index()));
            }
        }
        roots.reverse();
        let mut order = Vec::with_capacity(nodes.len());
        while let Some(node) = roots.pop() {
            order.push(node);
            let mut children: Vec<_> = nodes[node].children().map(|child| child.index()).collect();
            children.reverse();
            roots.extend(children);
        }
        ensure!(order.len() == nodes.len(), "cyclic glTF nodes");

        let mut included = selected.clone();
        let add_ancestors = |included: &mut [bool], mut current: Option<usize>| {
            while let Some(node) = current {
                if std::mem::replace(&mut included[node], true) {
                    break;
                }
                current = parents[node];
            }
        };
        for node in nodes.iter().filter(|node| selected[node.index()]) {
            add_ancestors(&mut included, parents[node.index()]);
            if node.mesh().is_some() {
                if let Some(skin) = node.skin() {
                    for joint in skin.joints().chain(skin.skeleton()) {
                        add_ancestors(&mut included, Some(joint.index()));
                    }
                }
            }
        }
        Ok(Self {
            parents,
            order,
            selected,
            included,
        })
    }
}

fn convert_node(source: &::gltf::Node<'_>, parent: Option<usize>) -> Result<Node> {
    use ::gltf::scene::Transform;
    let transform = source.transform();
    let original = match transform {
        Transform::Matrix { matrix } => Some(matrix),
        Transform::Decomposed { .. } => None,
    };
    let (translation, mut rotation, scale) = transform.decomposed();
    ensure!(
        translation
            .into_iter()
            .chain(rotation)
            .chain(scale)
            .all(f32::is_finite),
        "nonfinite glTF node transform"
    );
    let length = rotation.iter().map(|v| v * v).sum::<f32>().sqrt();
    ensure!(
        length.is_finite() && length > 0.,
        "invalid glTF node rotation"
    );
    rotation = rotation.map(|v| v / length);
    if let Some(matrix) = original {
        let rebuilt = Transform::Decomposed {
            translation,
            rotation,
            scale,
        }
        .matrix();
        ensure!(
            matrix
                .into_iter()
                .flatten()
                .zip(rebuilt.into_iter().flatten())
                .all(|(a, b)| a.is_finite() && (a - b).abs() <= 1e-4 * a.abs().max(1.)),
            "glTF node {} matrix contains unsupported shear or perspective",
            source.index()
        );
    }
    Ok(Node {
        name: source
            .name()
            .map_or_else(|| format!("Node {}", source.index()), str::to_owned),
        parent,
        translation,
        rotation,
        scale,
    })
}

fn import_skin(
    skin: ::gltf::Skin<'_>,
    remap: &[Option<usize>],
    buffers: &[Vec<u8>],
) -> Result<Skin> {
    let joints: Vec<_> = skin
        .joints()
        .map(|node| remap[node.index()].context("skin joint missing from scene"))
        .collect::<Result<_>>()?;
    ensure!(
        !joints.is_empty() && joints.len() <= MAX_NODES,
        "invalid skin joint count"
    );
    let mut distinct = HashSet::new();
    ensure!(
        joints.iter().all(|joint| distinct.insert(joint)),
        "duplicate glTF skin joint"
    );
    let inverse_bind = if let Some(matrices) = skin.inverse_bind_matrices() {
        expect_accessor(&matrices, buffers, Dim::Mat4, &[Ty::F32])?;
        ensure!(
            matrices.count() == joints.len(),
            "inverse bind matrix count differs from joints"
        );
        skin.reader(|b| Some(&buffers[b.index()]))
            .read_inverse_bind_matrices()
            .context("missing inverse bind matrices")?
            .map(|m| std::array::from_fn(|i| m[i / 4][i % 4]))
            .collect::<Vec<_>>()
    } else {
        let identity = std::array::from_fn(|i| if i % 5 == 0 { 1. } else { 0. });
        vec![identity; joints.len()]
    };
    ensure!(
        inverse_bind.len() == joints.len() && inverse_bind.iter().flatten().all(|x| x.is_finite()),
        "invalid inverse bind matrices"
    );
    Ok(Skin {
        name: skin
            .name()
            .map_or_else(|| format!("Skin {}", skin.index()), str::to_owned),
        joints,
        inverse_bind,
    })
}

#[derive(Clone, Copy)]
struct MeshTarget<'a> {
    node: usize,
    skin: Option<usize>,
    weights: Option<&'a [f32]>,
}

#[allow(clippy::too_many_arguments)]
fn import_mesh(
    mesh: ::gltf::Mesh<'_>,
    materials: &mut material::Materials<'_, '_>,
    pending: &mut Pending,
    buffers: &[Vec<u8>],
    target: MeshTarget<'_>,
    total_indices: &mut usize,
    total_vertices: &mut usize,
) -> Result<()> {
    for primitive in mesh.primitives() {
        let name = format!("{}/{}", mesh.name().unwrap_or("Mesh"), primitive.index());
        if !matches!(
            primitive.mode(),
            Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
        ) {
            pending.model.warnings.push(format!(
                "{name}: unsupported glTF {:?} primitive ignored",
                primitive.mode()
            ));
            continue;
        }
        let id = materials.surface(primitive.material(), pending)?;
        let uv_set = pending.surfaces[id].uv_set();
        let mut part = geometry(&primitive, buffers, uv_set, pending, &name, target)?;
        if part.indices.is_empty() {
            continue;
        }
        *total_indices += part.indices.len();
        *total_vertices += part.positions.len();
        ensure!(
            *total_indices <= MAX_INDICES && *total_vertices <= MAX_INDICES,
            "too many glTF vertices or triangle indices (limit {MAX_INDICES})"
        );
        part.name = name;
        pending.add_part(part, id)?;
    }
    Ok(())
}

fn geometry(
    primitive: &::gltf::Primitive<'_>,
    buffers: &[Vec<u8>],
    uv_set: Option<u32>,
    pending: &mut Pending,
    name: &str,
    target: MeshTarget<'_>,
) -> Result<Part> {
    let positions = primitive
        .get(&Semantic::Positions)
        .context("glTF primitive missing POSITION")?;
    expect_accessor(&positions, buffers, Dim::Vec3, &[Ty::F32])?;
    let len = positions.count();
    let attribute = |semantic, dimensions, types: &[Ty]| -> Result<bool> {
        if let Some(a) = primitive.get(&semantic) {
            expect_accessor(&a, buffers, dimensions, types)?;
            ensure!(a.count() == len, "glTF vertex attribute count mismatch");
            if matches!(semantic, Semantic::TexCoords(_) | Semantic::Weights(_))
                && a.data_type() != Ty::F32
            {
                ensure!(
                    a.normalized(),
                    "glTF integer UVs and weights must be normalized"
                );
            }
            Ok(true)
        } else {
            Ok(false)
        }
    };
    let has_normals = attribute(Semantic::Normals, Dim::Vec3, &[Ty::F32])?;
    let uv_channel = uv_set.unwrap_or(0);
    let has_uv = attribute(
        Semantic::TexCoords(uv_channel),
        Dim::Vec2,
        &[Ty::F32, Ty::U8, Ty::U16],
    )?;
    if primitive
        .attributes()
        .any(|(name, _)| matches!(name,Semantic::Colors(set) if set>0))
    {
        pending
            .model
            .warnings
            .push(format!("{name}: only COLOR_0 affects base color"));
    }
    if let Some(color) = primitive.get(&Semantic::Colors(0)) {
        ensure!(
            matches!(color.dimensions(), Dim::Vec3 | Dim::Vec4)
                && (color.data_type() == Ty::F32 || color.normalized()),
            "invalid glTF vertex color type"
        );
        attribute(
            Semantic::Colors(0),
            color.dimensions(),
            &[Ty::F32, Ty::U8, Ty::U16],
        )?;
    }
    let shape_count = primitive.morph_targets().len();
    ensure!(
        shape_count <= engine::scene::model::MAX_MORPH_TARGETS,
        "too many glTF shape keys"
    );
    ensure!(
        target
            .weights
            .is_none_or(|w| w.len() == shape_count && w.iter().all(|v| v.is_finite())),
        "invalid default shape key weights"
    );
    for shape in primitive.morph_targets() {
        for a in [shape.positions(), shape.normals(), shape.tangents()]
            .into_iter()
            .flatten()
        {
            expect_accessor(&a, buffers, Dim::Vec3, &[Ty::F32])?;
            ensure!(a.count() == len, "shape key vertex count mismatch");
            pending.morph_bytes += len * 12;
            ensure!(
                pending.morph_bytes <= engine::scene::model::MAX_BYTES,
                "shape key data exceeds model budget"
            );
        }
    }
    if let Some(indices) = primitive.indices() {
        expect_accessor(&indices, buffers, Dim::Scalar, &[Ty::U8, Ty::U16, Ty::U32])?;
    }
    let reader = primitive.reader(|b| Some(&buffers[b.index()]));
    let mut colors = Vec::new();
    if let Some(values) = reader.read_colors(0) {
        let mut alpha = false;
        for [r, g, b, a] in values.into_rgba_f32() {
            ensure!(
                [r, g, b, a].iter().all(|v| (0.0..=1.).contains(v)),
                "invalid glTF vertex colors"
            );
            colors.push([r, g, b]);
            alpha |= a != 1.;
        }
        ensure!(colors.len() == len, "invalid glTF vertex color count");
        if alpha && primitive.material().alpha_mode() != ::gltf::material::AlphaMode::Opaque {
            pending
                .model
                .warnings
                .push(format!("{name}: per-vertex alpha ignored by material mask"));
        }
    }
    let mut targets = Vec::with_capacity(shape_count);
    for (i, (p, n, _)) in reader.read_morph_targets().enumerate() {
        let positions: Vec<_> = p.into_iter().flatten().collect();
        let normals: Vec<_> = n.into_iter().flatten().collect();
        ensure!(
            positions
                .iter()
                .chain(&normals)
                .flatten()
                .all(|v| v.is_finite()),
            "invalid glTF shape key delta"
        );
        targets.push(engine::scene::model::MorphTarget {
            weight: target.weights.map_or(0., |w| w[i]),
            positions,
            normals,
        });
    }
    let positions: Vec<_> = reader
        .read_positions()
        .context("reading glTF positions")?
        .collect();
    ensure!(
        positions.len() == len && positions.iter().flatten().all(|v| v.is_finite()),
        "invalid glTF positions"
    );
    let ids: Vec<_> = reader.read_indices().map_or_else(
        || (0..len as u32).collect(),
        |indices| indices.into_u32().collect(),
    );
    ensure!(
        ids.iter().all(|&i| (i as usize) < len),
        "glTF triangle index out of bounds"
    );
    if primitive.mode() == Mode::Triangles {
        ensure!(
            ids.len().is_multiple_of(3),
            "glTF triangle list index count must be a multiple of 3"
        );
    }
    let mut indices = Vec::new();
    let mut normals = vec![[0.; 3]; len];
    let mut fallback = vec![None; len];
    let mut degenerate = 0;
    let mut add_triangle = |triangle: [u32; 3]| -> Result<()> {
        let [a, b, c] = triangle.map(|i| positions[i as usize]);
        let normal = triangle_normal(a, b, c);
        if normal == [0.; 3] {
            degenerate += 1;
            return Ok(());
        }
        ensure!(
            indices.len() + 3 <= MAX_INDICES,
            "glTF primitive index limit exceeded"
        );
        indices.extend(triangle);
        if !has_normals {
            for i in triangle.map(|i| i as usize) {
                add(&mut normals[i], normal);
                fallback[i].get_or_insert(normal);
            }
        }
        Ok(())
    };
    match primitive.mode() {
        Mode::Triangles => {
            for &triangle in ids.as_chunks::<3>().0 {
                add_triangle(triangle)?;
            }
        }
        Mode::TriangleStrip => {
            for (i, &[a, b, c]) in ids.array_windows::<3>().enumerate() {
                add_triangle(if i.is_multiple_of(2) {
                    [a, b, c]
                } else {
                    [b, a, c]
                })?;
            }
        }
        Mode::TriangleFan => {
            if let Some((&first, rest)) = ids.split_first() {
                for &[b, c] in rest.array_windows::<2>() {
                    add_triangle([first, b, c])?;
                }
            }
        }
        _ => unreachable!(),
    }
    if degenerate > 0 {
        pending
            .model
            .warnings
            .push(format!("{name}: skipped {degenerate} degenerate triangles"));
    }
    let normals = if has_normals {
        reader
            .read_normals()
            .context("reading glTF normals")?
            .map(|v| unit(v.map(f64::from)))
            .collect::<Result<Vec<_>>>()?
    } else {
        normals
            .into_iter()
            .zip(fallback)
            .map(|(sum, first)| {
                first.map_or(Ok([0., 1., 0.]), |first| unit(sum).or_else(|_| unit(first)))
            })
            .collect::<Result<Vec<_>>>()?
    };
    let uv = if has_uv {
        reader
            .read_tex_coords(uv_channel)
            .context("reading glTF texture coordinates")?
            .into_f32()
            .collect()
    } else {
        if uv_set.is_some() {
            pending.model.warnings.push(format!(
                "{name}: missing TEXCOORD_{uv_channel}, using zero coordinates"
            ));
        }
        vec![[0.; 2]; len]
    };
    ensure!(
        normals.len() == len && uv.len() == len && uv.iter().flatten().all(|v| v.is_finite()),
        "invalid glTF normals or UVs"
    );

    let mut joints = Vec::new();
    let mut weights = Vec::new();
    if let Some(skin) = target.skin {
        let joint_count = pending.model.skins[skin].joints.len();
        let mut sets: Vec<_> = primitive
            .attributes()
            .filter_map(|(name, _)| match name {
                Semantic::Joints(set) | Semantic::Weights(set) => Some(set),
                _ => None,
            })
            .collect();
        sets.sort_unstable();
        sets.dedup();
        ensure!(
            sets.first() == Some(&0) && sets.len() <= 8,
            "glTF skin requires JOINTS_0 and WEIGHTS_0 and supports up to eight sets"
        );
        let mut influences = vec![Vec::<(u16, f32)>::new(); len];
        for set in sets {
            ensure!(
                attribute(Semantic::Joints(set), Dim::Vec4, &[Ty::U8, Ty::U16])?
                    && attribute(
                        Semantic::Weights(set),
                        Dim::Vec4,
                        &[Ty::F32, Ty::U8, Ty::U16]
                    )?,
                "glTF skin joint and weight sets must match"
            );
            let js = reader
                .read_joints(set)
                .context("reading glTF joint indices")?
                .into_u16();
            let ws = reader
                .read_weights(set)
                .context("reading glTF joint weights")?
                .into_f32();
            for ((js, ws), influences) in js.zip(ws).zip(&mut influences) {
                for (joint, weight) in js.into_iter().zip(ws) {
                    ensure!(
                        (joint as usize) < joint_count
                            && weight.is_finite()
                            && (0. ..=1.).contains(&weight),
                        "invalid glTF skin influence"
                    );
                    if weight > 0. {
                        if let Some((_, sum)) = influences.iter_mut().find(|(id, _)| *id == joint) {
                            *sum += weight;
                        } else {
                            influences.push((joint, weight));
                        }
                    }
                }
            }
        }
        let mut truncated = false;
        for mut influences in influences {
            ensure!(
                !influences.is_empty(),
                "glTF skinned vertex has zero total weight"
            );
            influences.sort_by(|(_, a), (_, b)| b.total_cmp(a));
            truncated |= influences.len() > 4;
            let sum: f32 = influences.iter().take(4).map(|(_, w)| w).sum();
            joints.push(std::array::from_fn(|i| {
                influences.get(i).map_or(0, |(j, _)| *j)
            }));
            weights.push(std::array::from_fn(|i| {
                influences.get(i).map_or(0., |(_, w)| *w / sum)
            }));
        }
        if truncated {
            pending.model.warnings.push(format!(
                "{name}: preserved four strongest skin influences per vertex"
            ));
        }
    } else if primitive.get(&Semantic::Joints(0)).is_some()
        || primitive.get(&Semantic::Weights(0)).is_some()
    {
        pending.model.warnings.push(format!(
            "{name}: skin attributes ignored on an unskinned node"
        ));
    }
    Ok(Part {
        node: target.node,
        skin: target.skin,
        positions,
        normals,
        uv,
        indices,
        joints,
        weights,
        colors,
        targets,
        ..Part::default()
    })
}

fn import_animations(
    doc: &Document,
    remap: &[Option<usize>],
    buffers: &[Vec<u8>],
    pending: &mut Pending,
) -> Result<()> {
    let mut count = 0;
    for animation in doc.animations() {
        let mut clip = Clip {
            name: animation
                .name()
                .map_or_else(|| format!("Animation {}", animation.index()), str::to_owned),
            tracks: Vec::new(),
        };
        let mut properties = HashSet::new();
        for channel in animation.channels() {
            let Some(node) = remap[channel.target().node().index()] else {
                continue;
            };
            let property = channel.target().property();
            let property = match property {
                Property::Translation => "translation",
                Property::Rotation => "rotation",
                Property::Scale => "scale",
                Property::MorphTargetWeights => "weights",
            };
            ensure!(
                properties.insert((node, property)),
                "duplicate glTF animation channel target"
            );
            let sampler = channel.sampler();
            let (interpolation, stride) = match sampler.interpolation() {
                Interpolation::Linear => ("LINEAR", 1),
                Interpolation::Step => ("STEP", 1),
                Interpolation::CubicSpline => ("CUBICSPLINE", 3),
            };
            let width = if property == "weights" {
                let width = pending
                    .model
                    .parts
                    .iter()
                    .find(|p| p.node == node)
                    .map_or(0, |p| p.targets.len());
                ensure!(width > 0, "weight animation without shape keys");
                width
            } else {
                1
            };
            let input = sampler.input();
            let output = sampler.output();
            expect_accessor(&input, buffers, Dim::Scalar, &[Ty::F32])?;
            expect_accessor(
                &output,
                buffers,
                match property {
                    "rotation" => Dim::Vec4,
                    "weights" => Dim::Scalar,
                    _ => Dim::Vec3,
                },
                &[Ty::F32],
            )?;
            ensure!(
                output.count() == input.count() * stride * width,
                "glTF animation sample/value count mismatch"
            );
            count += input.count() + output.count();
            ensure!(
                count <= MAX_ANIMATION_VALUES,
                "glTF animation sample budget exceeded"
            );
            let reader = channel.reader(|b| Some(&buffers[b.index()]));
            let times: Vec<_> = reader
                .read_inputs()
                .context("reading animation times")?
                .collect();
            ensure!(
                times.iter().all(|t| t.is_finite() && *t >= 0.)
                    && times.array_windows::<2>().all(|[a, b]| a < b),
                "glTF animation times must be finite, nonnegative and strictly increasing"
            );
            let pack = |[x, y, z]: [f32; 3]| [x, y, z, 0.];
            let values: Vec<_> = match reader.read_outputs().context("reading animation values")? {
                ReadOutputs::Translations(v) => v.map(pack).collect(),
                ReadOutputs::Rotations(v) => v.into_f32().collect(),
                ReadOutputs::Scales(v) => v.map(pack).collect(),
                ReadOutputs::MorphTargetWeights(v) => {
                    // Each glTF weight sample contains width consecutive scalars.
                    // In cubic tracks each tangent is a separate width-wide sample.
                    let scalars: Vec<_> = v.into_f32().collect();
                    ensure!(
                        scalars.len() == output.count(),
                        "invalid shape key sample count"
                    );
                    scalars
                        .chunks_exact(width)
                        .flat_map(|sample| sample.chunks(4))
                        .map(|group| {
                            let mut packed = [0.; 4];
                            packed[..group.len()].copy_from_slice(group);
                            packed
                        })
                        .collect()
                }
            };
            ensure!(
                times.len() == input.count()
                    && values.len() == input.count() * stride * width.div_ceil(4)
                    && values.iter().flatten().all(|v| v.is_finite()),
                "invalid glTF animation values"
            );
            if property == "rotation" {
                let key = if stride == 3 { 1 } else { 0 };
                ensure!(
                    values
                        .iter()
                        .skip(key)
                        .step_by(stride)
                        .all(|q| q.iter().any(|v| *v != 0.)),
                    "zero quaternion in glTF animation"
                );
            }
            clip.tracks.push(Track {
                node,
                property: property.into(),
                interpolation: interpolation.into(),
                times,
                values,
            });
        }
        if !clip.tracks.is_empty() {
            pending.model.clips.push(clip);
        }
    }
    Ok(())
}
