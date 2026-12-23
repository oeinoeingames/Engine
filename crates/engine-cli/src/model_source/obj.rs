use super::{
    add, identity_node, stem, triangle_normal, unit, Part, Pending, SourceFiles, MAX_INDICES,
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

mod mtl;

const MAX_FACE: usize = 1_024;
const MAX_EAR_CHECKS: usize = 30_000_000;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Corner {
    v: usize,
    uv: Option<usize>,
    normal: Option<usize>,
}

struct Face {
    corners: Vec<Corner>,
    triangles: Vec<[usize; 3]>,
    normal: [f64; 3],
    group: usize,
    smoothing: Option<usize>,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum NormalKey {
    Provided,
    Flat(usize),
    Smooth(usize),
}

#[derive(Default)]
struct Geometry {
    positions: Vec<[f32; 3]>,
    colors: Vec<Option<[f32; 3]>>,
    normals: Vec<[f32; 3]>,
    uv: Vec<[f32; 2]>,
}

#[derive(Default)]
struct Group {
    name: String,
    material: String,
}

pub(super) fn read(files: &mut SourceFiles<'_>, path: &Path, bytes: &[u8]) -> Result<Pending> {
    let mut pending = Pending::default();
    let name = stem(path);
    pending.model.nodes.push(identity_node(name.clone()));
    let mut geometry = Geometry::default();
    let mut libraries = mtl::Libraries::new();
    let mut loaded_libraries = std::collections::HashSet::new();
    let mut objects = String::new();
    let mut group = String::new();
    let mut material = String::new();
    let mut groups = Vec::<Group>::new();
    let mut group_ids = HashMap::new();
    let mut faces = Vec::new();
    let mut smoothing = None;
    let mut smooth_ids = HashMap::new();
    let mut index_count = 0;
    let mut ear_budget = MAX_EAR_CHECKS;
    let mut extra_vertex_data = false;
    for statement in Statements::new(bytes)? {
        let (line, statement) = statement?;
        let (kind, args) = split_statement(&statement);
        let parse = || format!("OBJ line {line} ({kind})");
        match kind {
            "v" => {
                let mut fields = args.split_ascii_whitespace();
                let mut xyz = floats(&mut fields).with_context(parse)?;
                let mut color = None;
                if let Some(value) = fields.next() {
                    if let Some(green) = fields.next() {
                        if let Some(blue) = fields.next() {
                            let rgb = [float(value)?, float(green)?, float(blue)?];
                            ensure!(
                                rgb.iter().all(|v| (0.0..=1.0).contains(v)),
                                "OBJ line {line}: invalid vertex color"
                            );
                            // Blender exports OBJ point colors in sRGB.
                            color = Some(rgb.map(super::atlas::srgb_to_linear));
                            extra_vertex_data |= fields.next().is_some();
                        } else {
                            extra_vertex_data = true;
                        }
                    } else {
                        let w = float(value).with_context(parse)?;
                        ensure!(w != 0., "OBJ line {line}: zero homogeneous w");
                        xyz = xyz.map(|v| v / w);
                        ensure!(
                            xyz.iter().all(|v| v.is_finite()),
                            "OBJ line {line}: invalid position"
                        );
                    }
                }
                ensure!(
                    geometry.positions.len() < MAX_INDICES,
                    "too many OBJ positions"
                );
                if color.is_some() || !geometry.colors.is_empty() {
                    geometry.colors.resize(geometry.positions.len(), None);
                    geometry.colors.push(color);
                }
                geometry.positions.push(xyz);
            }
            "vt" => {
                let [u, v] = floats(&mut args.split_ascii_whitespace()).with_context(parse)?;
                ensure!(
                    geometry.uv.len() < MAX_INDICES,
                    "too many OBJ UV coordinates"
                );
                geometry.uv.push([u, 1. - v]);
            }
            "vn" => {
                let normal: [f32; 3] =
                    floats(&mut args.split_ascii_whitespace()).with_context(parse)?;
                ensure!(geometry.normals.len() < MAX_INDICES, "too many OBJ normals");
                geometry
                    .normals
                    .push(unit(normal.map(f64::from)).with_context(parse)?);
            }
            "f" => {
                let corners: Vec<_> = args
                    .split_ascii_whitespace()
                    .take(MAX_FACE + 1)
                    .map(|word| corner(word, &geometry))
                    .collect::<Result<_>>()
                    .with_context(parse)?;
                ensure!(
                    (3..=MAX_FACE).contains(&corners.len()),
                    "OBJ line {line}: expected 3..={MAX_FACE} face corners"
                );
                index_count += (corners.len() - 2) * 3;
                ensure!(
                    index_count <= MAX_INDICES,
                    "too many triangle indices (limit {MAX_INDICES})"
                );
                let (triangles, normal) =
                    triangulate(&corners, &geometry, &mut ear_budget).with_context(parse)?;
                let key = (objects.clone(), group.clone(), material.clone());
                let group = *group_ids.entry(key).or_insert_with(|| {
                    let id = groups.len();
                    let base = match (objects.is_empty(), group.is_empty()) {
                        (false, false) => format!("{objects}/{group}"),
                        (false, true) => objects.clone(),
                        (true, false) => group.clone(),
                        (true, true) => name.clone(),
                    };
                    let name = if material.is_empty() {
                        base
                    } else {
                        format!("{base}/{material}")
                    };
                    groups.push(Group {
                        name,
                        material: material.clone(),
                    });
                    id
                });
                ensure!(groups.len() <= super::MAX_PARTS, "too many OBJ mesh parts");
                faces.push(Face {
                    corners,
                    triangles,
                    normal,
                    group,
                    smoothing,
                });
            }
            "o" => {
                objects = full_name(args).with_context(parse)?;
                group.clear();
            }
            "g" => group = full_name(args).with_context(parse)?,
            "usemtl" => material = full_name(args).with_context(parse)?,
            "s" => {
                smoothing = if matches!(args, "off" | "0" | "") {
                    None
                } else {
                    let key = if args == "on" { "1" } else { args };
                    let next = smooth_ids.len();
                    Some(*smooth_ids.entry(key.to_owned()).or_insert(next))
                };
            }
            "mtllib" => {
                let words = words(args).with_context(parse)?;
                ensure!(!words.is_empty(), "OBJ line {line}: mtllib path missing");
                let paths = material_paths(files, path, &words).with_context(parse)?;
                for library in paths {
                    if loaded_libraries.insert(library.clone()) {
                        libraries.read(files, &library, &mut pending.model.warnings)?;
                    }
                }
            }
            "l" | "p" | "curv" | "surf" => {
                let warning = format!("OBJ {kind} geometry ignored (triangle meshes only)");
                if !pending.model.warnings.contains(&warning) {
                    pending.model.warnings.push(warning);
                }
            }
            _ => {}
        }
    }
    if extra_vertex_data {
        pending
            .model
            .warnings
            .push("OBJ vertex fields beyond xyz RGB ignored".into());
    }

    // Generate missing normals across material and UV boundaries in smoothing groups.
    let mut smooth_normals = HashMap::<(usize, usize), [f64; 3]>::new();
    for face in &faces {
        if let Some(id) = face.smoothing {
            for corner in &face.corners {
                add(
                    smooth_normals.entry((id, corner.v)).or_default(),
                    face.normal,
                );
            }
        }
    }

    let mut parts: Vec<_> = groups
        .into_iter()
        .map(|group| {
            (
                Part {
                    name: group.name,
                    ..Part::default()
                },
                HashMap::new(),
                group.material,
                false,
            )
        })
        .collect();
    for (face_id, face) in faces.into_iter().enumerate() {
        let (part, unique, _, no_uv) = &mut parts[face.group];
        for triangle in face.triangles {
            for i in triangle {
                let corner = face.corners[i];
                let key = if corner.normal.is_some() {
                    NormalKey::Provided
                } else {
                    face.smoothing
                        .map_or(NormalKey::Flat(face_id), NormalKey::Smooth)
                };
                let index = match unique.get(&(corner, key)) {
                    Some(&index) => index,
                    None => {
                        let index = part.positions.len() as u32;
                        part.positions.push(geometry.positions[corner.v]);
                        let color = geometry.colors.get(corner.v).copied().flatten();
                        if color.is_some() || !part.colors.is_empty() {
                            part.colors.resize(index as usize, [1.; 3]);
                            part.colors.push(color.unwrap_or([1.; 3]));
                        }
                        part.uv
                            .push(corner.uv.map_or([0.; 2], |uv| geometry.uv[uv]));
                        *no_uv |= corner.uv.is_none();
                        let normal = match key {
                            NormalKey::Provided => geometry.normals[corner.normal.unwrap()],
                            NormalKey::Flat(_) => unit(face.normal)?,
                            NormalKey::Smooth(id) => unit(smooth_normals[&(id, corner.v)])
                                .or_else(|_| unit(face.normal))?,
                        };
                        part.normals.push(normal);
                        unique.insert((corner, key), index);
                        index
                    }
                };
                part.indices.push(index);
            }
        }
    }
    for (part, _, material, no_uv) in parts {
        let id = libraries.surface(files, &mut pending, &material)?;
        if no_uv && pending.surfaces[id].uv_set().is_some() {
            pending.model.warnings.push(format!(
                "{} is missing some OBJ UVs, using zero coordinates",
                part.name
            ));
        }
        pending.add_part(part, id)?;
    }
    Ok(pending)
}

fn material_paths(files: &SourceFiles<'_>, path: &Path, words: &[String]) -> Result<Vec<PathBuf>> {
    if let Ok(file) = files.resolve(path, &words.join(" ")) {
        return Ok(vec![file]);
    }
    let separated = || {
        words
            .iter()
            .map(|word| files.resolve(path, word))
            .collect::<Result<Vec<_>>>()
    };
    if let Ok(paths) = separated() {
        return Ok(paths);
    }
    // The MTL extension also delimits unquoted paths containing spaces.
    let mut start = 0;
    let mut libraries = Vec::new();
    for (i, word) in words.iter().enumerate() {
        if Path::new(word)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mtl"))
        {
            libraries.push(files.resolve(path, &words[start..=i].join(" "))?);
            start = i + 1;
        }
    }
    if start == words.len() {
        return Ok(libraries);
    }
    separated()
}

fn corner(word: &str, geom: &Geometry) -> Result<Corner> {
    let mut fields = word.split('/');
    let v = index(fields.next().unwrap_or(""), geom.positions.len())?;
    let optional = |s: Option<&str>, len| {
        s.filter(|s| !s.is_empty())
            .map(|s| index(s, len))
            .transpose()
    };
    let uv = optional(fields.next(), geom.uv.len())?;
    let normal = optional(fields.next(), geom.normals.len())?;
    ensure!(fields.next().is_none(), "invalid OBJ face corner {word}");
    Ok(Corner { v, uv, normal })
}

fn index(field: &str, len: usize) -> Result<usize> {
    let value = field
        .parse::<i64>()
        .with_context(|| format!("invalid OBJ index {field}"))?;
    let value = if value > 0 {
        value - 1
    } else if value < 0 {
        len as i64 + value
    } else {
        -1
    };
    ensure!(
        value >= 0 && value < len as i64,
        "OBJ index {field} out of bounds"
    );
    Ok(value as usize)
}

fn triangulate(
    corners: &[Corner],
    geometry: &Geometry,
    budget: &mut usize,
) -> Result<(Vec<[usize; 3]>, [f64; 3])> {
    let positions: Vec<_> = corners.iter().map(|c| geometry.positions[c.v]).collect();
    let mut face = [0.; 3];
    for pair in positions[1..].windows(2) {
        add(&mut face, triangle_normal(positions[0], pair[0], pair[1]));
    }
    let direction = unit(face).context("degenerate OBJ polygon")?;
    if positions.len() == 3 {
        return Ok((vec![[0, 1, 2]], face));
    }

    // Project on the dominant plane and ear-clip without changing authored winding.
    let axis = (0..3)
        .max_by(|&a, &b| direction[a].abs().total_cmp(&direction[b].abs()))
        .unwrap();
    let points: Vec<[f64; 2]> = positions
        .iter()
        .map(|p| [f64::from(p[(axis + 1) % 3]), f64::from(p[(axis + 2) % 3])])
        .collect();
    let sign = direction[axis].signum() as f64;
    let orient = |a: usize, b: usize, c: usize| {
        let [x, y] = points[a];
        let [u, v] = points[b];
        let [s, t] = points[c];
        ((u - x) * (t - y) - (v - y) * (s - x)) * sign
    };
    let epsilon = face[axis].abs() * 1e-12;
    let mut remainder: Vec<_> = (0..points.len()).collect();
    let mut triangles = Vec::with_capacity(points.len() - 2);
    while remainder.len() > 3 {
        let n = remainder.len();
        let mut ear = None;
        for i in 0..n {
            *budget = budget
                .checked_sub(n)
                .context("OBJ polygon triangulation work limit exceeded")?;
            let a = remainder[(i + n - 1) % n];
            let b = remainder[i];
            let c = remainder[(i + 1) % n];
            if orient(a, b, c) <= epsilon {
                continue;
            }
            let contains = remainder.iter().any(|&p| {
                p != a
                    && p != b
                    && p != c
                    && orient(a, b, p) >= -epsilon
                    && orient(b, c, p) >= -epsilon
                    && orient(c, a, p) >= -epsilon
            });
            if !contains {
                ear = Some((i, [a, b, c]));
                break;
            }
        }
        let Some((i, triangle)) = ear else {
            bail!("cannot triangulate non-simple or degenerate OBJ polygon")
        };
        triangles.push(triangle);
        remainder.remove(i);
    }
    ensure!(
        orient(remainder[0], remainder[1], remainder[2]) > epsilon,
        "degenerate last triangle in OBJ polygon"
    );
    triangles.push([remainder[0], remainder[1], remainder[2]]);
    Ok((triangles, face))
}

fn float(word: &str) -> Result<f32> {
    let v: f32 = word
        .parse()
        .with_context(|| format!("invalid OBJ/MTL number {word}"))?;
    ensure!(v.is_finite(), "nonfinite OBJ/MTL number");
    Ok(v)
}

fn floats<const N: usize>(fields: &mut dyn Iterator<Item = &str>) -> Result<[f32; N]> {
    let mut output = [0.; N];
    for component in &mut output {
        *component = float(fields.next().context("missing numeric component")?)?;
    }
    Ok(output)
}

fn split_statement(statement: &str) -> (&str, &str) {
    statement
        .split_once(char::is_whitespace)
        .map_or((statement, ""), |(kind, args)| (kind, args.trim()))
}

fn full_name(args: &str) -> Result<String> {
    ensure!(args.len() <= 4096, "OBJ/MTL name exceeds 4096 bytes");
    if args.starts_with(['"', '\'']) {
        return Ok(words(args)?.join(" "));
    }
    Ok(args.to_owned())
}

fn words(value: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars
                .peek()
                .is_some_and(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '#')) =>
            {
                word.push(chars.next().unwrap());
            }
            '"' | '\'' if word.is_empty() && quote.is_none() => quote = Some(ch),
            ch if quote == Some(ch) => quote = None,
            ch if ch.is_whitespace() && quote.is_none() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            ch => word.push(ch),
        }
    }
    ensure!(quote.is_none(), "unclosed quoted asset path");
    if !word.is_empty() {
        words.push(word);
    }
    Ok(words)
}

struct Statements<'a> {
    lines: std::iter::Enumerate<std::str::Lines<'a>>,
}

impl<'a> Statements<'a> {
    fn new(bytes: &'a [u8]) -> Result<Self> {
        let text = std::str::from_utf8(bytes).context("OBJ/MTL is not UTF-8")?;
        Ok(Self {
            lines: text.trim_start_matches('\u{feff}').lines().enumerate(),
        })
    }
}

impl Iterator for Statements<'_> {
    type Item = Result<(usize, String)>;

    fn next(&mut self) -> Option<Self::Item> {
        let (index, mut line) = self.lines.next()?;
        let mut statement = String::new();
        loop {
            // A hash after whitespace starts a comment. Hashes inside quoted names
            // and file names survive.
            let mut quote = None;
            let mut escaped = false;
            let mut whitespace = true;
            let comment = line.char_indices().find_map(|(i, c)| {
                if !escaped {
                    if Some(c) == quote {
                        quote = None;
                    } else if quote.is_none() && whitespace && matches!(c, '"' | '\'') {
                        quote = Some(c);
                    } else if quote.is_none() && c == '#' && whitespace {
                        return Some(i);
                    }
                }
                whitespace = c.is_whitespace();
                escaped = c == '\\' && !escaped;
                None
            });
            let line_text = &line[..comment.unwrap_or(line.len())].trim();
            if statement.len() + line_text.len() > 65_536 {
                return Some(Err(anyhow::anyhow!(
                    "OBJ/MTL statement at line {} is too long",
                    index + 1
                )));
            }
            let Some(prefix) = line_text.strip_suffix('\\') else {
                statement.push_str(line_text);
                return Some(Ok((index + 1, statement.trim().to_owned())));
            };
            statement.push_str(prefix);
            statement.push(' ');
            let Some((_, next)) = self.lines.next() else {
                return Some(Err(anyhow::anyhow!(
                    "unterminated line continuation at {}",
                    index + 1
                )));
            };
            line = next;
        }
    }
}
