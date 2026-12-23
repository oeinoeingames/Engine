use super::{layers, snapshot, stats};
use anyhow::Result;
use engine::diagnostics::{FrameCapture, Profile};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
};
fn stream(
    path: &Path,
    writer: impl FnOnce(&mut BufWriter<&mut fs::File>) -> Result<()>,
) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(crate::parent(path)?)?;
    {
        let mut out = BufWriter::new(temp.as_file_mut());
        writer(&mut out)?;
        out.flush()?;
    }
    temp.persist(path)?;
    Ok(())
}
pub fn write(
    dir: &Path,
    mut profile: Profile,
    frame: Option<&FrameCapture>,
    dump: bool,
    existing: Option<Value>,
) -> Result<Value> {
    fs::create_dir_all(dir)?;
    let regions = if let Some(f) = frame.filter(|_| dump) {
        let data = snapshot::write(&dir.join("frame.ram"), f)?;
        profile.dump_id = data["fingerprint"].as_str().map(str::to_owned);
        data
    } else {
        existing.unwrap_or(Value::Null)
    };
    let p = &profile;
    let ev = p.exposure_ev;
    let summary = stats::summary(p);
    crate::write_json(&dir.join("summary.json"), &summary)?;
    stream(&dir.join("profile.json"), |out| {
        Ok(serde_json::to_writer(out, p)?)
    })?;
    stream(&dir.join("frames.csv"), |out| stats::csv(p, out))?;
    stream(&dir.join("trace.json"), |out| stats::trace(p, out))?;
    let memory = json!({"first":p.details.first(),"last":p.details.last(),"dump":regions,
        "process":summary["metrics"]["process_bytes"],"gpu":summary["metrics"]["gpu_bytes"],
        "heap":summary["metrics"]["heap_bytes"],"views":summary["metrics"]["view_bytes"],
        "cache":summary["metrics"]["cache_bytes"],"audio":summary["metrics"]["audio_bytes"],
        "live_rust":summary["metrics"]["rust_live_bytes"]});
    crate::write_json(&dir.join("memory.json"), &memory)?;
    let graphics = frame.map(|f| layers::build(dir, f, ev)).transpose()?;
    // Keep every chart and texture embedded so that file:// works offline.
    // User-controlled labels cannot terminate the inert JSON script element.
    stream(&dir.join("report.html"), |out| {
        out.write_all(include_bytes!("viewer/layout.html"))?;
        out.write_all(b"<style>")?;
        out.write_all(include_bytes!("viewer/style.css"))?;
        out.write_all(b"</style><script type=application/json id=recording>")?;
        let json = serde_json::to_string(&(p, &summary, &memory, &graphics))?;
        out.write_all(json.replace('<', "\\u003c").as_bytes())?;
        out.write_all(b"</script><script>")?;
        out.write_all(include_bytes!("viewer/viewer.js"))?;
        out.write_all(b"</script></body></html>")?;
        Ok(())
    })?;
    Ok(
        json!({"passed":true,"directory":dir,"report":dir.join("report.html"),"frames":p.samples.len(),"over_budget":summary["over_budget"],
        "cpu_p95_ns":summary["metrics"]["cpu_ns"]["p95"],"gpu_p95_ns":summary["metrics"]["gpu_ns"]["p95"],
        "peak_bytes":summary["metrics"]["process_bytes"]["max_all"],"worst_frame":summary["worst_frame"],
        "selected_frame":frame.map(|f|f.index),"dump":(dump && frame.is_some()).then(||dir.join("frame.ram")),
        "previous_dump_present":!dump && dir.join("frame.ram").is_file(),"workload":p.workload}),
    )
}
