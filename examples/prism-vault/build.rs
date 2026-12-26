use std::{env, fs, io, path::Path};

fn include_files(dir: &Path, source: &mut String) -> io::Result<()> {
    let mut children = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    children.sort_by_key(|entry| entry.file_name());
    for child in children {
        let path = child.path();
        if child.file_type()?.is_dir() {
            include_files(&path, source)?;
        } else if child.file_type()?.is_file() {
            let key = path
                .to_str()
                .expect("asset path must be UTF-8")
                .replace('\\', "/");
            let absolute = path.canonicalize()?;
            let absolute = absolute.to_str().expect("asset path must be UTF-8");
            source.push_str(&format!(
                "    {key:?} => Some(include_bytes!({absolute:?})),\n"
            ));
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    for input in ["project.levels.json", "levels", "assets"] {
        println!("cargo:rerun-if-changed={input}");
    }
    let mut source =
        String::from("fn embedded_level(path: &str) -> Option<&'static [u8]> { match path {\n");
    include_files(Path::new("levels"), &mut source)?;
    include_files(Path::new("assets"), &mut source)?;
    let index = Path::new("project.levels.json").canonicalize()?;
    let index = index.to_str().expect("content index path must be UTF-8");
    source.push_str(&format!(
        "    \"project.levels.json\" => Some(include_bytes!({index:?})),\n"
    ));
    source.push_str("    _ => None,\n} }\n");
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("levels.rs"),
        source,
    )
}
