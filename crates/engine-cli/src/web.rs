//! Browser artifacts: one self-contained page, or a module for an existing page.
use crate::package::bundle_compiler;
use crate::Target;
use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) const TRIPLE: &str = "wasm32-unknown-unknown";
const RENDERER: &str = include_str!("../../../platform/web/renderer.js");
const HOST: &str = include_str!("../../../platform/web/host.js");
const TYPES: &str = include_str!("../../../platform/web/relay.d.ts");
const PAGE: &str = include_str!("../../../platform/web/index.html");
const EXAMPLE: &str = include_str!("../../../platform/web/example.html");
const LICENSE: &str = include_str!("../../engine/fonts/OFL.txt");

pub(crate) fn compiler(root: &Path, dir: &Path, verb: &str, build: &Path) -> Result<Command> {
    let mut cargo = bundle_compiler(root, dir, Target::Web)?;
    cargo
        .args([verb, "--release", "--target", TRIPLE, "--target-dir"])
        .arg(build);
    Ok(cargo)
}

pub(crate) fn module(build: &Path, name: &str) -> PathBuf {
    build
        .join(TRIPLE)
        .join("release")
        .join(format!("{name}.wasm"))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn embed(bytes: &[u8]) -> Result<String> {
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gzip.write_all(bytes)?;
    Ok(STANDARD.encode(gzip.finish()?))
}

/// Replace each {{KEY}} once, without scanning the inserted text again.
fn fill(template: &str, values: &[(&str, &str)]) -> Result<String> {
    let mut parts = template.split("{{");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (key, rest) = part
            .split_once("}}")
            .context("unclosed page template key")?;
        let (_, value) = values
            .iter()
            .find(|(name, _)| *name == key)
            .with_context(|| format!("unknown page template key {key}"))?;
        out.push_str(value);
        out.push_str(rest);
    }
    Ok(out)
}

pub(crate) fn package(
    target: Target,
    out: &Path,
    wasm: &Path,
    pack: Option<&[u8]>,
    name: &str,
    title: &str,
) -> Result<PathBuf> {
    let wasm = fs::read(wasm).with_context(|| wasm.display().to_string())?;
    let title = escape(title);
    let relay = format!("{RENDERER}\n{HOST}");
    if target == Target::Web {
        let page = fill(
            PAGE,
            &[
                ("TITLE", &title),
                ("LICENSE", LICENSE),
                ("WASM", &embed(&wasm)?),
                ("PACK", &pack.map(embed).transpose()?.unwrap_or_default()),
                ("RELAY", &relay),
            ],
        )?;
        let path = out.join(format!("{name}.html"));
        fs::write(&path, page)?;
        return Ok(path);
    }
    let dir = out.join(format!("{name}-web"));
    fs::create_dir_all(&dir)?;
    let data = if pack.is_some() {
        "\n            pack: './game.pak',"
    } else {
        ""
    };
    let example = fill(
        EXAMPLE,
        &[("TITLE", &title), ("NAME", name), ("PACK", data)],
    )?;
    fs::write(dir.join(format!("{name}.wasm")), wasm)?;
    fs::write(dir.join("relay.js"), relay)?;
    fs::write(dir.join("relay.d.ts"), TYPES)?;
    fs::write(dir.join("example.html"), example)?;
    fs::write(dir.join("NanumGothic-OFL.txt"), LICENSE)?;
    if let Some(pack) = pack {
        fs::write(dir.join("game.pak"), pack)?;
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_page_contains_the_module_pack_and_escaped_title() {
        let tmp = tempfile::tempdir().unwrap();
        let wasm = tmp.path().join("a.wasm");
        fs::write(&wasm, b"\0asm{{TITLE}}").unwrap();
        let make = |target, pack| package(target, tmp.path(), &wasm, pack, "a", "A<b>&").unwrap();
        let page = fs::read_to_string(make(Target::Web, Some(b"pack".as_slice()))).unwrap();
        assert!(page.contains("<title>A&lt;b&gt;&amp;</title>"));
        assert!(page.contains(&embed(b"\0asm{{TITLE}}").unwrap()));
        assert!(page.contains(&embed(b"pack").unwrap()));
        assert!(page.contains("SIL OPEN FONT LICENSE") && !page.contains("{{"));
        let dir = make(Target::WebLib, None);
        assert_eq!(fs::read(dir.join("a.wasm")).unwrap(), b"\0asm{{TITLE}}");
        assert!(!dir.join("game.pak").exists());
        assert!(!fs::read_to_string(dir.join("example.html"))
            .unwrap()
            .contains("pack:"));
    }
}
