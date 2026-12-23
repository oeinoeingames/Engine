use crate::model_source::{SourceFiles, MAX_FILE, MAX_INDICES};
use ::gltf::{
    accessor::{DataType, Dimensions},
    buffer::{Source, View},
    Accessor, Document,
};
use anyhow::{bail, ensure, Context, Result};
use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
    Engine,
};
use std::path::Path;

pub(super) fn buffers(
    document: &Document,
    mut blob: Option<Vec<u8>>,
    files: &mut SourceFiles<'_>,
    source: &Path,
) -> Result<Vec<Vec<u8>>> {
    let mut buffers = Vec::new();
    for buffer in document.buffers() {
        ensure!(
            buffer.length() as u64 <= MAX_FILE,
            "glTF buffer exceeds size limit"
        );
        let mut data = match buffer.source() {
            Source::Bin => blob.take().context("missing GLB binary buffer")?,
            Source::Uri(uri) => uri_bytes(files, source, uri)?.0,
        };
        ensure!(
            buffer.length() <= data.len(),
            "glTF buffer {} is shorter than declared",
            buffer.index()
        );
        data.truncate(buffer.length());
        buffers.push(data);
    }
    for view in document.views() {
        ensure!(
            view_bytes(&view, &buffers).is_some(),
            "out-of-bounds glTF buffer view {}",
            view.index()
        );
    }
    Ok(buffers)
}

pub(super) fn uri_bytes<'a>(
    files: &mut SourceFiles<'_>,
    source: &Path,
    uri: &'a str,
) -> Result<(Vec<u8>, Option<&'a str>)> {
    if let Some(data_uri) = uri.strip_prefix("data:") {
        let (header, payload) = data_uri.split_once(',').context("missing data URI comma")?;
        let mut fields = header.split(';');
        let mime = fields.next().filter(|v| !v.is_empty());
        let base64 = fields.any(|v| v == "base64");
        let payload = percent_decode(payload)?;
        ensure!(
            payload.len() as u64 <= MAX_FILE,
            "embedded asset exceeds size limit"
        );
        let bytes = if base64 {
            STANDARD
                .decode(&payload)
                .or_else(|_| STANDARD_NO_PAD.decode(&payload))
                .context("invalid data URI base64")?
        } else {
            payload
        };
        return Ok((bytes, mime));
    }
    ensure!(
        !uri.contains([':', '?', '#', '\\']),
        "glTF URI must reference a project-local file without query or fragment"
    );
    let decoded = String::from_utf8(percent_decode(uri)?).context("glTF URI path is not UTF-8")?;
    ensure!(
        !decoded.starts_with(['/', '\\']),
        "glTF URI must be relative"
    );
    let path = files.resolve(source, &decoded)?;
    Ok((files.read(&path)?, None))
}

fn percent_decode(text: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut chars = text.bytes();
    while let Some(ch) = chars.next() {
        if ch != b'%' {
            bytes.push(ch);
            continue;
        }
        let hex = |ch: Option<u8>| {
            ch.and_then(|ch| (ch as char).to_digit(16))
                .context("invalid percent escape")
        };
        bytes.push(((hex(chars.next())? << 4) | hex(chars.next())?) as u8);
    }
    Ok(bytes)
}

pub(super) fn view_bytes<'a>(view: &View<'_>, buffers: &'a [Vec<u8>]) -> Option<&'a [u8]> {
    buffers
        .get(view.buffer().index())?
        .get(view.offset()..view.offset().checked_add(view.length())?)
}

pub(super) fn expect_accessor(
    a: &Accessor<'_>,
    buffers: &[Vec<u8>],
    dims: Dimensions,
    types: &[DataType],
) -> Result<()> {
    ensure!(
        a.dimensions() == dims && types.contains(&a.data_type()),
        "glTF accessor {} has the wrong type or dimensions",
        a.index()
    );
    accessor(a, buffers)
}

fn accessor(a: &Accessor<'_>, buffers: &[Vec<u8>]) -> Result<()> {
    let index = a.index();
    ensure!(
        (1..=MAX_INDICES).contains(&a.count()),
        "glTF accessor {index} exceeds element limit or is empty"
    );
    if let Some(view) = a.view() {
        checked_range(a.offset(), a.count(), a.size(), &view)
            .with_context(|| format!("glTF accessor {index}"))?;
    } else {
        ensure!(a.sparse().is_some(), "glTF accessor {index} has no data");
    }
    if let Some(sparse) = a.sparse() {
        let count = sparse.count();
        ensure!(
            (1..=a.count()).contains(&count),
            "invalid glTF sparse accessor count"
        );
        let indices = sparse.indices();
        let view = indices.view();
        let size = indices.index_type().size();
        ensure!(
            view.stride().is_none() && sparse.values().view().stride().is_none(),
            "sparse glTF views must be tightly packed"
        );
        checked_range(indices.offset(), count, size, &view)?;
        checked_range(
            sparse.values().offset(),
            count,
            a.size(),
            &sparse.values().view(),
        )?;
        let bytes = view_bytes(&view, buffers).context("glTF sparse accessor buffer missing")?;
        let start = indices.offset();
        let values = &bytes[start..start + count * size];
        let mut previous = None;
        for value in values.chunks_exact(size) {
            let mut bytes = [0; 4];
            bytes[..size].copy_from_slice(value);
            let value = u32::from_le_bytes(bytes) as usize;
            ensure!(
                value < a.count() && previous.is_none_or(|prev| value > prev),
                "invalid glTF sparse accessor index"
            );
            previous = Some(value);
        }
    }
    Ok(())
}

fn checked_range(offset: usize, count: usize, size: usize, view: &View<'_>) -> Result<()> {
    let stride = view.stride().unwrap_or(size);
    if stride < size {
        bail!("glTF accessor stride smaller than its element");
    }
    let last = stride
        .checked_mul(count - 1)
        .and_then(|last| offset.checked_add(last))
        .and_then(|end| end.checked_add(size));
    ensure!(
        last.is_some_and(|end| end <= view.length()),
        "glTF accessor exceeds its buffer view"
    );
    Ok(())
}
