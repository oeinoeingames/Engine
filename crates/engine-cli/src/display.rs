use anyhow::{ensure, Result};
use clap::Args;
use engine::host::{HdrMode, DEBUG_VIEWS};
use std::path::PathBuf;

#[derive(Args, Default)]
pub(crate) struct Settings {
    /// Output policy. On enables a floating-point target for offscreen Metal.
    #[arg(long,value_parser=["auto","sdr","on"])]
    pub hdr: Option<String>,
    /// Simulated headroom for --offscreen --hdr on, in multiples of SDR white.
    #[arg(long)]
    pub hdr_headroom: Option<f32>,
    /// Exposure in stops before tone mapping.
    #[arg(long, allow_hyphen_values = true)]
    pub exposure_ev: Option<f32>,
    /// Wireframe, overdraw and triangle-id use the CPU reference.
    #[arg(long,value_parser=["lit","albedo","normal","roughness","metallic","uv","depth","shadow","reflection","emission","occlusion","wireframe","overdraw","triangle-id"])]
    pub view: Option<String>,
    /// Capture linear float RGB as a PFM on Metal.
    #[arg(long, alias = "capture-hdr", value_name = "FILE.pfm")]
    pub hdr_capture: Option<PathBuf>,
    /// Record a Metal trace for Xcode. Requires MTL_CAPTURE_ENABLED=1.
    #[arg(long, value_name = "FILE.gputrace")]
    pub metal_trace: Option<PathBuf>,
}
impl Settings {
    pub fn id(&self) -> u32 {
        let view = self.view.as_deref().unwrap_or("lit");
        DEBUG_VIEWS
            .into_iter()
            .chain(["wireframe", "overdraw", "triangle-id"])
            .position(|s| s == view)
            .unwrap_or(0) as u32
    }
    pub fn hdr_mode(&self) -> HdrMode {
        match self.hdr.as_deref() {
            Some("sdr") => HdrMode::Sdr,
            Some("on") => HdrMode::On,
            _ => HdrMode::Auto,
        }
    }
    pub fn ev(&self) -> f32 {
        self.exposure_ev.unwrap_or_default()
    }
    pub fn resolve(&mut self, project: &game::Display, headless: bool) -> Result<()> {
        self.view.get_or_insert_with(|| project.view.clone());
        self.exposure_ev.get_or_insert(project.exposure_ev);
        self.hdr.get_or_insert_with(|| {
            match project.hdr {
                HdrMode::Auto if self.hdr_capture.is_some() => "on",
                HdrMode::Sdr => "sdr",
                HdrMode::On => "on",
                HdrMode::Auto => "auto",
            }
            .into()
        });
        ensure!(
            (-16.0..=16.0).contains(&self.ev()),
            "exposure must be in -16..16"
        );
        ensure!(
            (1.0..=64.0).contains(&self.hdr_headroom.unwrap_or(4.)),
            "headroom must be in 1..64"
        );
        ensure!(
            headless || self.id() < DEBUG_VIEWS.len() as u32,
            "use --headless for wireframe, overdraw and triangle-id"
        );
        ensure!(
            !headless || (self.hdr_capture.is_none() && self.metal_trace.is_none()),
            "HDR readback and Metal traces require --offscreen"
        );
        if let Some(path) = &self.hdr_capture {
            ensure!(
                path.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pfm")),
                "expected a .pfm output"
            );
            crate::parent(path)?;
        }
        if let Some(path) = &self.metal_trace {
            ensure!(
                path.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("gputrace"))
                    && !path.exists(),
                "choose a new .gputrace path"
            );
            ensure!(
                std::env::var("MTL_CAPTURE_ENABLED").is_ok_and(|s| s == "1"),
                "run with MTL_CAPTURE_ENABLED=1 to collect a Metal trace"
            );
            crate::parent(path)?;
        }
        Ok(())
    }
    #[cfg(feature = "3d")]
    pub fn debug(&self) -> engine::scene::DebugView {
        views()[self.id() as usize].1
    }
}

#[cfg(feature = "3d")]
pub fn views() -> [(&'static str, engine::scene::DebugView); 14] {
    use engine::scene::DebugView::*;
    [
        ("lit", Lit),
        ("albedo", Albedo),
        ("normal", Normal),
        ("roughness", Roughness),
        ("metallic", Metallic),
        ("uv", Uv),
        ("depth", Depth),
        ("shadow", Shadow),
        ("reflection", Reflection),
        ("emission", Emission),
        ("occlusion", Occlusion),
        ("wireframe", Wireframe),
        ("overdraw", Overdraw),
        ("triangle-id", TriangleId),
    ]
}

#[cfg(all(any(target_os = "macos", windows), feature = "host"))]
pub(crate) struct Paths {
    pub png: Option<std::ffi::CString>,
    pub pfm: Option<std::ffi::CString>,
    pub trace: Option<std::ffi::CString>,
}
#[cfg(all(any(target_os = "macos", windows), feature = "host"))]
impl Paths {
    pub fn new(capture: Option<&std::path::Path>, settings: &Settings) -> Result<Self> {
        let c = |p: &std::path::Path| -> Result<_> {
            #[cfg(windows)]
            let bytes = p
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("capture path must be valid Unicode"))?
                .as_bytes();
            #[cfg(not(windows))]
            let bytes = p.as_os_str().as_encoded_bytes();
            Ok(std::ffi::CString::new(bytes)?)
        };
        Ok(Self {
            png: capture.map(c).transpose()?,
            pfm: settings.hdr_capture.as_deref().map(c).transpose()?,
            trace: settings.metal_trace.as_deref().map(c).transpose()?,
        })
    }
    pub fn options(&self, settings: &Settings) -> engine::host::Options<'_> {
        engine::host::Options {
            capture_path: self.png.as_deref(),
            hdr_capture_path: self.pfm.as_deref(),
            metal_trace_path: self.trace.as_deref(),
            debug_view: settings.id(),
            hdr: settings.hdr_mode(),
            exposure_ev: settings.ev(),
            hdr_headroom: settings.hdr_headroom.unwrap_or(4.),
            ..Default::default()
        }
    }
    pub fn stats(s: &engine::host::Stats) -> serde_json::Value {
        serde_json::json!({"output":match s.output_mode{1=>"edr",2=>"offscreen-float",_=>"sdr"},
            "headroom":s.headroom,"potential_headroom":s.potential_headroom,"peak_linear":s.peak_linear,"switches":s.hdr_switches})
    }
}
