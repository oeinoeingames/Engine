//! Source project validation and publication of generated model assets.
use anyhow::{bail, ensure, Context, Result};
use clap::{Args, Subcommand};
use engine::level::{Diagnostic, LevelProject};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

const DEFAULT_INDEXES: [&str; 2] = ["levels/index.json", "project.levels.json"];

#[derive(Args)]
pub(crate) struct Arguments {
    /// Project-relative index path. Defaults to Cargo metadata or the conventional path.
    #[arg(long, global = true)]
    index: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate the level graph, dependencies and model artifacts.
    Check,
    /// Publish changed model artifacts, preserving authored level data.
    Reimport,
    /// Report changes as JSON records until interrupted.
    Watch {
        /// Report the current project state and exit.
        #[arg(long)]
        once: bool,
        /// Reimport changed models as part of each scan.
        #[arg(long)]
        reimport: bool,
        /// Time between scans in milliseconds.
        #[arg(long, default_value_t = 500, value_parser = clap::value_parser!(u64).range(50..=60_000))]
        interval_ms: u64,
    },
}

#[derive(Serialize)]
struct AssetStatus {
    id: String,
    source: Option<String>,
    environment: Option<String>,
    artifact: String,
    status: &'static str,
}

#[derive(Default, Serialize)]
struct Report {
    passed: bool,
    index: String,
    scenes: Vec<String>,
    assets: Vec<AssetStatus>,
    diagnostics: Vec<Diagnostic>,
}

impl Report {
    fn error(&mut self, field: String, error: impl std::fmt::Display) {
        self.diagnostics.push(Diagnostic {
            file: self.index.clone(),
            field,
            message: error.to_string(),
        });
    }

    fn finish(mut self) -> Self {
        self.passed = self.diagnostics.is_empty();
        self
    }
}

type Snapshot = BTreeMap<String, Option<u64>>;

fn configured_index(root: &Path) -> Result<Option<String>> {
    let manifest = root.join("Cargo.toml");
    let text = match fs::read_to_string(&manifest) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| manifest.display().to_string()),
    };
    let table: toml::Value =
        toml::from_str(&text).with_context(|| manifest.display().to_string())?;
    let value = table
        .get("package")
        .and_then(|table| table.get("metadata"))
        .and_then(|table| table.get("relay"))
        .and_then(|table| table.get("level_index"));
    value
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .context("Cargo.toml: package.metadata.relay.level_index must be a string")
        })
        .transpose()
}

fn default_index(root: &Path) -> Result<Option<String>> {
    Ok(configured_index(root)?.or_else(|| {
        DEFAULT_INDEXES
            .iter()
            .find(|path| root.join(path).exists())
            .map(|path| (*path).to_owned())
    }))
}

pub(crate) fn has_default_index(root: &Path) -> bool {
    // A malformed opt-in must reach check so its error is visible.
    default_index(root).map_or(true, |index| index.is_some())
}

pub(crate) fn check(root: &Path) -> Result<Value> {
    let index = choose_index(root, None)?;
    let root = root.canonicalize()?;
    let (report, _) = inspect(&root, &index, false);
    if !report.passed {
        let messages: Vec<_> = report.diagnostics.iter().map(ToString::to_string).collect();
        bail!("{}", messages.join("\n"));
    }
    Ok(serde_json::to_value(report)?)
}

fn choose_index(root: &Path, index: Option<String>) -> Result<String> {
    let index = match index {
        Some(index) => index,
        None => default_index(root)?.unwrap_or_else(|| DEFAULT_INDEXES[0].to_owned()),
    };
    relative(&index).with_context(|| format!("invalid level index {index:?}"))?;
    Ok(index)
}

pub(crate) fn run(root: Option<&Path>, args: Arguments, json: bool) -> Result<Value> {
    let root = match root {
        Some(root) => root.canonicalize()?,
        None => std::env::current_dir()?,
    };
    let index = choose_index(&root, args.index)?;
    let (watch, reimport, interval) = match args.command {
        Command::Check => (false, false, 0),
        Command::Reimport => (false, true, 0),
        Command::Watch {
            once,
            reimport,
            interval_ms,
        } => (!once, reimport, interval_ms),
    };
    let (mut report, mut observed) = inspect(&root, &index, reimport);
    if !watch {
        return Ok(serde_json::to_value(report)?);
    }
    let mut changed: Vec<String> = Vec::new();
    loop {
        let mut event = serde_json::to_value(report)?;
        event["changed"] = json!(changed);
        let mut stdout = io::stdout().lock();
        if json {
            serde_json::to_writer(&mut stdout, &event)?;
        } else {
            serde_json::to_writer_pretty(&mut stdout, &event)?;
        }
        writeln!(stdout)?;
        stdout.flush()?;
        drop(stdout);
        loop {
            std::thread::sleep(Duration::from_millis(interval));
            changed = observed
                .iter()
                .filter(|(path, old)| fingerprint(&root, path) != **old)
                .map(|(path, _)| path.clone())
                .collect();
            if !changed.is_empty() {
                break;
            }
        }
        (report, observed) = inspect(&root, &index, reimport);
    }
}

fn relative(path: &str) -> Result<&Path> {
    let checked = Path::new(path);
    ensure!(
        !path.is_empty()
            && !path.contains(['\\', ':'])
            && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
            && checked
                .components()
                .all(|part| matches!(part, Component::Normal(_))),
        "expected a project-relative file path"
    );
    Ok(checked)
}

fn read(root: &Path, path: &str) -> Result<Vec<u8>> {
    let file = crate::import::asset_path(root, relative(path)?)?;
    fs::read(file).with_context(|| format!("reading {path}"))
}

fn content_hash(bytes: &[u8]) -> u64 {
    let mut hash = DefaultHasher::new();
    bytes.hash(&mut hash);
    hash.finish()
}

fn fingerprint(root: &Path, path: &str) -> Option<u64> {
    read(root, path).ok().map(|bytes| content_hash(&bytes))
}

fn tracked_read(root: &Path, path: &str, observed: &mut Snapshot) -> Result<Vec<u8>> {
    let result = read(root, path);
    observed.insert(path.to_owned(), result.as_deref().ok().map(content_hash));
    result
}

fn output_identity(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(canonical) = ancestor.canonicalize() {
            return canonical.join(path.strip_prefix(ancestor).unwrap());
        }
    }
    path.to_owned()
}

fn inspect(root: &Path, index: &str, reimport: bool) -> (Report, Snapshot) {
    let mut report = Report {
        index: index.to_owned(),
        ..Default::default()
    };
    let mut observed = Snapshot::new();
    let mut protected = BTreeSet::new();
    let loaded = LevelProject::load(index, |path| {
        protected.insert(root.join(path));
        let result = tracked_read(root, path, &mut observed);
        if let Ok(file) = root.join(path).canonicalize() {
            protected.insert(file);
        }
        result.ok()
    });
    let project = match loaded {
        Ok(project) => project,
        Err(diagnostics) => {
            report.diagnostics = diagnostics;
            return (report.finish(), observed);
        }
    };
    report.scenes = project
        .index()
        .scenes
        .iter()
        .map(|scene| scene.id.clone())
        .collect();

    // A generated path must belong to a single asset and cannot alias authored content.
    let mut outputs = BTreeMap::<PathBuf, usize>::new();
    for asset in &project.index().assets {
        let artifact = root.join(project.content_path(&asset.path));
        let canonical = output_identity(&artifact);
        *outputs.entry(canonical).or_default() += 1;
        for input in asset.source.iter().chain(
            asset
                .environment
                .iter()
                .map(|environment| &environment.path),
        ) {
            let input = root.join(project.content_path(input));
            protected.insert(output_identity(&input));
            protected.insert(input);
        }
    }
    for (index, asset) in project.index().assets.iter().enumerate() {
        let artifact = project.content_path(&asset.path);
        let source = asset
            .source
            .as_deref()
            .map(|source| project.content_path(source));
        let environment = asset
            .environment
            .as_ref()
            .map(|config| project.content_path(&config.path));
        let mut status = "current";
        let existing = tracked_read(root, &artifact, &mut observed);
        if let Some(source) = &source {
            let source_bytes = tracked_read(root, source, &mut observed);
            let lighting = environment
                .as_deref()
                .zip(asset.environment.as_ref())
                .map(|(path, config)| read_environment(root, path, config, &mut observed))
                .transpose();
            let artifact_path = root.join(&artifact);
            let canonical = output_identity(&artifact_path);
            let error = match (source_bytes, lighting) {
                (Err(error), _) => Some(("source", error)),
                (_, Err(error)) => Some(("environment.path", error)),
                (Ok(_), _) if protected.contains(&artifact_path)
                    || protected.contains(&canonical)
                    || outputs[&canonical] != 1 =>
                {
                    Some(("path", anyhow::anyhow!("generated artifact {artifact:?} must have a unique path separate from authored files")))
                }
                (Ok(bytes), Ok(lighting)) => match generated(
                    root, source, &bytes, &artifact, existing.as_deref().ok(), lighting.as_ref(), reimport,
                ) {
                    Ok((asset_status, fingerprint)) => {
                        status = asset_status;
                        if let Some(fingerprint) = fingerprint {
                            observed.insert(artifact.clone(), Some(fingerprint));
                        }
                        if status == "stale" {
                            report.error(
                                format!("assets[{index}].path"),
                                format!("{artifact:?} is out of date with its source inputs. Run engine level reimport."),
                            );
                        }
                        None
                    }
                    Err(error) => Some(("path", error)),
                },
            };
            if let Some((field, error)) = error {
                report.error(format!("assets[{index}].{field}"), format!("{error:#}"));
                status = "error";
            }
        } else if let Err(error) = existing.and_then(|bytes| validate_artifact(&artifact, &bytes)) {
            report.error(format!("assets[{index}].path"), format!("{error:#}"));
            status = "error";
        }
        report.assets.push(AssetStatus {
            id: asset.id.clone(),
            source,
            environment,
            artifact,
            status,
        });
    }
    (report.finish(), observed)
}

#[cfg(feature = "3d")]
fn validate_artifact(path: &str, bytes: &[u8]) -> Result<()> {
    if has_extension(path, "rmodel") {
        engine::model_asset::ModelAsset::decode(bytes)
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("decoding {path:?}"))?;
    }
    Ok(())
}

#[cfg(not(feature = "3d"))]
fn validate_artifact(_: &str, _: &[u8]) -> Result<()> {
    Ok(())
}

#[cfg(feature = "3d")]
fn has_extension(path: &str, extension: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
}

#[cfg(feature = "3d")]
struct Lighting<'a> {
    path: &'a str,
    fingerprint: u64,
    cooked: Vec<u8>,
}

#[cfg(feature = "3d")]
fn read_environment<'a>(
    root: &Path,
    path: &'a str,
    config: &engine::level::ModelEnvironment,
    observed: &mut Snapshot,
) -> Result<Lighting<'a>> {
    let bytes = tracked_read(root, path, observed)?;
    let file = crate::import::asset_path(root, relative(path)?)?;
    let cooked = crate::environment::load(&file, 128, config.intensity, config.yaw)
        .with_context(|| format!("importing environment {path:?}"))?
        .encode();
    Ok(Lighting {
        path,
        fingerprint: content_hash(&bytes),
        cooked,
    })
}

#[cfg(not(feature = "3d"))]
type Lighting<'a> = &'a ();

#[cfg(not(feature = "3d"))]
fn read_environment<'a>(
    _: &Path,
    path: &'a str,
    _: &engine::level::ModelEnvironment,
    _: &mut Snapshot,
) -> Result<Lighting<'a>> {
    bail!("importing environment {path:?} requires the CLI's 3d feature")
}

#[cfg(feature = "3d")]
fn generated(
    root: &Path,
    source: &str,
    source_bytes: &[u8],
    artifact: &str,
    existing: Option<&[u8]>,
    lighting: Option<&Lighting<'_>>,
    reimport: bool,
) -> Result<(&'static str, Option<u64>)> {
    use engine::assets::Pack;
    ensure!(
        has_extension(artifact, "rmodel"),
        "generated artifact must be a .rmodel: {artifact:?}"
    );
    let cooked;
    let desired = if has_extension(source, "rmodel") {
        source_bytes
    } else {
        ensure!(
            has_extension(source, "glb"),
            "expected a self-contained .glb or .rmodel source: {source:?}"
        );
        let glb = gltf::Gltf::from_slice(source_bytes)
            .with_context(|| format!("reading GLB {source:?}"))?;
        ensure!(
            glb.document.buffers().all(|buffer| match buffer.source() {
                gltf::buffer::Source::Bin => true,
                gltf::buffer::Source::Uri(uri) => uri.starts_with("data:"),
            }) && glb.document.images().all(|image| match image.source() {
                gltf::image::Source::View { .. } => true,
                gltf::image::Source::Uri { uri, .. } => uri.starts_with("data:"),
            }),
            "GLB {source:?} has external data. Export with embedded resources."
        );
        let environment = lighting
            .map(|lighting| lighting.cooked.as_slice())
            .or_else(|| {
                existing
                    .and_then(|bytes| Pack::open(bytes).ok())
                    .and_then(|pack| pack.get("environment", 0))
                    .map(|(_, bytes)| bytes)
            });
        let source_file = crate::import::asset_path(root, relative(source)?)?;
        cooked = crate::model::cook(root, &source_file, 2048, environment)?;
        cooked.as_slice()
    };
    validate_artifact(artifact, desired)?;
    if existing == Some(desired) {
        return Ok(("current", None));
    }
    if !reimport {
        return Ok(("stale", None));
    }

    let output = root.join(relative(artifact)?);
    ensure!(
        output_identity(&output).starts_with(root),
        "artifact path escapes project: {artifact:?}"
    );
    ensure!(
        match fs::symlink_metadata(&output) {
            Ok(meta) => meta.is_file() && existing.is_some(),
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        },
        "refusing to replace unreadable or non-regular artifact {artifact:?}"
    );
    ensure!(
        read(root, source)?.as_slice() == source_bytes
            && read(root, artifact).ok().as_deref() == existing
            && lighting.is_none_or(|lighting| {
                fingerprint(root, lighting.path) == Some(lighting.fingerprint)
            }),
        "asset changed during import. Retry {source:?}."
    );
    engine::storage::replace_file(&output, desired)
        .with_context(|| format!("publishing {artifact:?}"))?;
    Ok(("reimported", Some(content_hash(desired))))
}

#[cfg(not(feature = "3d"))]
fn generated(
    _: &Path,
    source: &str,
    _: &[u8],
    _: &str,
    _: Option<&[u8]>,
    _: Option<&Lighting<'_>>,
    _: bool,
) -> Result<(&'static str, Option<u64>)> {
    bail!("reimporting {source:?} requires the CLI's 3d feature")
}
