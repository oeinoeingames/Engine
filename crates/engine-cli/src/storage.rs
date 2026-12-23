use anyhow::{ensure, Context, Result};
use clap::{Args, Subcommand};
use engine::storage::Storage;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

#[derive(Args)]
pub(crate) struct Arguments {
    /// Isolated directory, e.g. a development fixture.
    #[arg(
        long,
        conflicts_with = "namespace",
        required_unless_present = "namespace"
    )]
    dir: Option<PathBuf>,
    /// Per-user game namespace selected explicitly.
    #[arg(long)]
    namespace: Option<String>,
    #[arg(long, default_value_t = 1048576)]
    quota: usize,
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    List,
    Get {
        key: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    Put {
        key: String,
        #[arg(conflicts_with = "file", required_unless_present = "file")]
        value: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    Remove {
        key: String,
    },
}
pub fn run(args: Arguments) -> Result<Value> {
    let mut store = match args.dir {
        Some(dir) => Storage::directory(dir, args.quota)?,
        None => Storage::open(
            args.namespace.as_deref().context("missing namespace")?,
            args.quota,
        )?,
    };
    let data = match args.action {
        Action::List => json!(store
            .keys()
            .map(|key| json!({"key":key,"bytes":store.get(key).unwrap().len()}))
            .collect::<Vec<_>>()),
        Action::Put { key, value, file } => {
            let bytes = if let Some(file) = file {
                ensure!(
                    file.metadata()?.len() <= args.quota as u64,
                    "value exceeds storage quota"
                );
                fs::read(file)?
            } else {
                value.context("missing value")?.into_bytes()
            };
            store.put(&key, &bytes)?;
            json!({"key":key,"bytes":bytes.len()})
        }
        Action::Get { key, out } => {
            let bytes = store.get(&key).context("storage key not found")?;
            if let Some(path) = out {
                engine::storage::replace_file(&path, bytes)?;
                json!({"key":key,"bytes":bytes.len(),"out":path})
            } else {
                json!({"key":key,"value":std::str::from_utf8(bytes).context("use --out to export binary data")?})
            }
        }
        Action::Remove { key } => json!({"removed":store.remove(&key)?}),
    };
    Ok(
        json!({"passed":true,"generation":store.generation(),"recovered":store.recovered(),"limit":store.limit_bytes(),"used":store.used_bytes(),"data":data}),
    )
}
