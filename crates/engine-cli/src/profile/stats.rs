use anyhow::Result;
use engine::{
    diagnostics::{Detail, Profile},
    host::FrameSample,
};
use serde_json::{json, Value};
use std::io::Write;

macro_rules! fields {
    ($s:ident, $d:ident, $sink:ident, [$($sample:ident),*],[$($detail:ident),*]) => {
        $( $sink(stringify!($sample),$s.$sample); )*
        $( $sink(stringify!($detail),$d.$detail); )*
    }
}
fn each(s: &FrameSample, d: &Detail, mut emit: impl FnMut(&'static str, u64)) {
    fields!(
        s,
        d,
        emit,
        [
            start_ns,
            interval_ns,
            cpu_ns,
            wait_ns,
            update_ns,
            upload_ns,
            encode_ns,
            present_ns,
            audio_ns,
            audio_calls,
            audio_max_ns,
            audio_frames,
            gpu_ns,
            shadow_ns,
            world_ns,
            overlay_ns,
            process_bytes,
            heap_bytes,
            gpu_bytes,
            upload_bytes,
            vertices,
            draws,
            render_width,
            render_height
        ],
        [
            sample,
            tick,
            simulation_ns,
            stream_ns,
            resources_ns,
            scene_ns,
            ui_ns,
            substep_ns,
            snapshot_ns,
            view_bytes,
            scene_bytes,
            vertex_bytes,
            map_bytes,
            environment_bytes,
            model_bytes,
            audio_bytes,
            cache_bytes,
            cache_limit,
            evictions,
            allocations,
            allocated_bytes,
            freed_bytes,
            rust_live_bytes,
            ui_commands
        ]
    );
}
fn describe(values: &mut [u64]) -> Value {
    let n = values.len();
    if n == 0 {
        return Value::Null;
    }
    let (start, end) = (values[0], values[n - 1]);
    let total = values.iter().map(|&v| v as u128).sum::<u128>();
    values.sort_unstable();
    let q = |p: usize| values[(n * p).div_ceil(100) - 1];
    json!({"min":values[0],"mean":total as f64/n as f64,"p50":q(50),"p95":q(95),"p99":q(99),"max":values[n-1],
        "first":start,"last":end,"change":end as f64-start as f64,"nonzero":n-values.partition_point(|v|*v==0)})
}
pub fn summary(p: &Profile) -> Value {
    let start = p.warmup as usize;
    let budget = 1_000_000_000 / p.frame_hz as u64;
    let mut columns = Vec::new();
    let blank = Detail::default();
    each(&FrameSample::default(), &blank, |name, _| {
        columns.push((name, Vec::with_capacity(p.samples.len() - start), 0u64))
    });
    let mut peak = 0;
    let mut slow = 0;
    let mut over = 0;
    let mut cpu_over = 0;
    let mut gpu_over = 0;
    let mut interval_over = 0;
    for (i, s) in p.samples.iter().enumerate() {
        let mut j = 0;
        each(s, p.details.get(i).unwrap_or(&blank), |name, v| {
            columns[j].2 = columns[j].2.max(v);
            if i >= start && (name != "interval_ns" || i > 0) {
                columns[j].1.push(v);
            }
            j += 1;
        });
        if i < start {
            continue;
        }
        let cost = s.cpu_ns.max(s.gpu_ns);
        if cost > peak || i == start {
            peak = cost;
            slow = i;
        }
        over += usize::from(cost > budget);
        cpu_over += usize::from(s.cpu_ns > budget);
        gpu_over += usize::from(s.gpu_ns > budget);
        interval_over += usize::from(s.interval_ns > budget);
    }
    let mut metrics = json!({});
    for (key, mut values, mut peak) in columns {
        if key == "process_bytes" {
            peak = peak.max(p.process_peak_bytes);
        }
        if key == "gpu_ns" && values.iter().any(|&ns| ns > 0) {
            // Delayed or unavailable readbacks leave zero rows in the trace.
            // A GPU percentile uses only completed measurements.
            values.retain(|&ns| ns > 0);
        }
        metrics[key] = describe(&mut values);
        if !metrics[key].is_null() {
            metrics[key]["max_all"] = peak.into();
        }
    }
    json!({"version":1,"frames":p.samples.len(),"measured":p.samples.len()-start,"warmup":start,
        "total_frames":p.total_frames,"truncated":p.total_frames>p.samples.len()as u64,"budget_ns":budget,
        "over_budget":over,"cpu_over_budget":cpu_over,"gpu_over_budget":gpu_over,"interval_over_budget":interval_over,
        "worst_frame":slow,"metrics":metrics})
}
pub fn csv(p: &Profile, out: &mut impl Write) -> Result<()> {
    use std::fmt::Write as _;
    let mut row = String::from("frame");
    let blank = Detail::default();
    each(&FrameSample::default(), &blank, |name, _| {
        row.push(',');
        row.push_str(name);
    });
    writeln!(out, "{row}")?;
    for (i, s) in p.samples.iter().enumerate() {
        row.clear();
        write!(row, "{i}")?;
        each(s, p.details.get(i).unwrap_or(&blank), |_, v| {
            write!(row, ",{v}").unwrap()
        });
        writeln!(out, "{row}")?;
    }
    Ok(())
}
/// Chrome/Perfetto trace. Pass and audio counters have duration but no absolute
/// start timestamp, so those are counter tracks rather than invented spans.
pub fn trace(p: &Profile, out: &mut impl Write) -> Result<()> {
    use serde::ser::{SerializeSeq, Serializer};
    out.write_all(b"{\"displayTimeUnit\":\"ns\",\"traceEvents\":")?;
    let mut writer = serde_json::Serializer::new(&mut *out);
    let mut list = writer.serialize_seq(None)?;
    let us = |ns: u64| ns as f64 / 1000.;
    for (id, name) in [
        (1, "Frame thread"),
        (2, "CPU stage durations"),
        (3, "Game zones"),
        (4, "GPU timings"),
        (5, "Memory"),
        (6, "Audio"),
    ] {
        list.serialize_element(
            &json!({"ph":"M","name":"thread_name","pid":1,"tid":id,"args":{"name":name}}),
        )?;
    }
    for (i, s) in p.samples.iter().enumerate() {
        let t = s.start_ns;
        let work = t.saturating_add(s.wait_ns);
        let d = p.details.get(i).copied().unwrap_or_default();
        for (name, start, duration) in [
            ("Wait", t, s.wait_ns),
            ("Frame CPU", work, s.cpu_ns),
            ("Update", work, s.update_ns),
        ] {
            if duration != 0 {
                list.serialize_element(&json!({"ph":"X","name":name,"cat":"CPU","pid":1,"tid":1,"ts":us(start),
                    "dur":us(duration),"args":{"frame":i,"sample":d.sample,"draws":s.draws,"vertices":s.vertices}}))?;
            }
        }
        for (tid, name, args) in [
            (
                2,
                "CPU stages (µs)",
                json!({"simulation":us(d.simulation_ns),"service":us(d.stream_ns),"resources":us(d.resources_ns),
                "scene":us(d.scene_ns),"ui":us(d.ui_ns),"substeps":us(d.substep_ns),"readback":us(d.snapshot_ns),
                "upload":us(s.upload_ns),"encode":us(s.encode_ns),"present":us(s.present_ns)}),
            ),
            (4, "GPU time (µs)", json!({"total":us(s.gpu_ns)})),
            (
                4,
                "GPU passes (µs)",
                json!({"shadow":us(s.shadow_ns),"world":us(s.world_ns),"overlay":us(s.overlay_ns)}),
            ),
            (5, "Process (bytes)", json!({"footprint":s.process_bytes})),
            (
                5,
                "GPU allocations (bytes)",
                json!({"allocated":s.gpu_bytes}),
            ),
            (
                5,
                "Rust requests (bytes)",
                json!({"alloc":d.allocated_bytes,"free":d.freed_bytes}),
            ),
            (
                6,
                "Audio cost (µs)",
                json!({"callbacks":us(s.audio_ns),"max":us(s.audio_max_ns)}),
            ),
        ] {
            list.serialize_element(
                &json!({"ph":"C","name":name,"pid":1,"tid":tid,"ts":us(t),"args":args}),
            )?;
        }
    }
    for marker in &p.markers {
        let s = p.samples[marker.frame as usize];
        let start = s
            .start_ns
            .saturating_add(s.wait_ns)
            .saturating_add(marker.start_ns);
        list.serialize_element(
            &json!({"ph":"X","name":marker.name,"cat":"game","pid":1,"tid":3,"ts":us(start),
            "dur":us(marker.duration_ns),"args":{"frame":marker.frame}}),
        )?;
    }
    list.end()?;
    out.write_all(b"}")?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nearest_rank_excludes_warmup_and_trace_is_valid() {
        let mut p = Profile::new(
            "demo",
            "virtual",
            (0..=100)
                .map(|i| FrameSample {
                    cpu_ns: if i == 0 { 999 } else { i },
                    start_ns: i * 150,
                    ..Default::default()
                })
                .collect(),
        );
        p.warmup = 1;
        p.samples[0].process_bytes = 1024;
        p.samples[3].process_bytes = 512;
        let s = summary(&p);
        assert_eq!(s["metrics"]["cpu_ns"]["p95"], 95);
        assert_eq!(s["worst_frame"], 100);
        assert_eq!(s["metrics"]["process_bytes"]["max_all"], 1024);
        assert_eq!(s["metrics"]["process_bytes"]["max"], 512);
        let mut data = vec![];
        trace(&p, &mut data).unwrap();
        let t: Value = serde_json::from_slice(&data).unwrap();
        assert!(t["traceEvents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "Frame CPU" && v["ts"] == 0.15));
    }
}
