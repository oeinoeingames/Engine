use crate::{Chart, Config};
#[cfg(feature = "3d")]
use alloc::vec::Vec;
use engine::{
    assets::{fingerprint, Kind, Pack},
    graphics::Texture,
    memory::{Budget, MIB},
};

#[derive(Default)]
pub(crate) struct Visual<'a> {
    pub mesh: Option<&'a [u8]>,
    pub surface: Option<(Texture<'a>, Texture<'a>)>,
    pub aux: Option<Texture<'a>>,
    pub environment: Option<&'a [u8]>,
    #[cfg(feature = "3d")]
    pub prepared: core::cell::OnceCell<Prepared>,
}
/// Maximum expanded vertices plus CPU mesh, native triple buffers and staging.
/// The original encoded bytes already contribute to pack_size.
pub(crate) fn geometry_bytes(bytes: &[u8]) -> usize {
    #[cfg(feature = "3d")]
    if engine::scene::Model::is_encoded(bytes) {
        let count = engine::scene::Model::expanded_vertices(bytes).unwrap_or(300_000);
        return count * 112 * 5 + bytes.len() * 3;
    }
    bytes.len() * 20
}
#[cfg(feature = "3d")]
#[derive(Default)]
pub(crate) struct Prepared {
    model: Option<engine::scene::Model>,
    legacy: Option<engine::scene::Mesh>,
    environment: Option<engine::scene::Environment>,
}
#[cfg(feature = "3d")]
impl Visual<'_> {
    fn prepare(&self) -> Result<Prepared, &'static str> {
        use engine::scene::{Environment, Model};
        let mut p = Prepared::default();
        if let Some(bytes) = self.mesh {
            if Model::is_encoded(bytes) {
                let m = Model::decode(bytes)?;
                if m.uses_atlas() && self.surface.is_none() {
                    return Err("model requires material maps");
                }
                p.model = Some(m);
            } else {
                p.legacy = Some(mesh(bytes)?);
            }
        }
        if let Some(bytes) = self.environment {
            p.environment =
                Some(Environment::decode(bytes).map_err(|_| "invalid environment map")?);
        }
        Ok(p)
    }
    fn validate(&self, animation: &crate::Animation) -> Result<(), &'static str> {
        if self.prepared.get().is_none() {
            let _ = self.prepared.set(self.prepare()?);
        }
        if let Some(name) = &animation.clip {
            let model = self
                .prepared
                .get()
                .and_then(|p| p.model.as_ref())
                .ok_or("animation requires a model")?;
            if !model.clips().iter().any(|c| &c.name == name) {
                return Err("unknown animation clip");
            }
        }
        Ok(())
    }
    /// Rebuild from immutable cooked data only after a cached stage was evicted.
    pub fn stage(
        &mut self,
        animation: &crate::Animation,
    ) -> Result<engine::scene::Stage, &'static str> {
        use engine::scene::{Stage, SurfaceMaps};
        let prepared = match self.prepared.take() {
            Some(p) => p,
            None => self.prepare()?,
        };
        let mut stage = Stage::new();
        if let Some((color, normal)) = self.surface {
            let bounds = color.bounds();
            let (w, h) = (bounds.w as u32, bounds.h as u32);
            let c = color.bytes().to_vec();
            let n = normal.bytes().to_vec();
            let maps = match self.aux {
                Some(aux) => SurfaceMaps::new_with_aux(w, h, c, n, aux.bytes().to_vec()),
                None => SurfaceMaps::new(w, h, c, n),
            }
            .map_err(|_| "invalid material maps")?;
            stage.set_surface_maps(maps);
        }
        if let Some(model) = prepared.model {
            stage.set_feature_model(animation.player(model)?, animation.start_seconds);
        } else {
            stage.set_feature_mesh(prepared.legacy);
        }
        stage.set_environment(prepared.environment);
        Ok(stage)
    }
    pub fn prepared_bytes(&self) -> usize {
        self.prepared.get().map_or(0, |p| {
            p.model.as_ref().map_or(0, |v| v.resident_bytes())
                + p.legacy.as_ref().map_or(0, |v| v.resident_bytes())
                + p.environment.as_ref().map_or(0, |v| v.resident_bytes())
        })
    }
}
/// Validated project content. PCM and image views borrow the mapped or embedded package.
pub struct Content<'a> {
    pub config: Config,
    pub chart: Chart,
    pub(crate) music: Option<crate::stream::Music<'a>>,
    pub(crate) background: Option<Texture<'a>>,
    pub(crate) visual: Visual<'a>,
    pub(crate) pack_size: usize,
}
impl Content<'_> {
    pub fn demo() -> Self {
        Self {
            config: Config::default(),
            chart: Chart::demo(),
            music: None,
            background: None,
            visual: Visual::default(),
            pack_size: 0,
        }
    }
    pub fn recording_info(&self) -> crate::RecordingInfo {
        crate::RecordingInfo {
            engine: env!("CARGO_PKG_VERSION").into(),
            music_id: self.music.as_ref().map_or_else(
                || fingerprint(b"Night Relay / synth / 1"),
                crate::stream::Music::checksum,
            ),
            offset_samples: self.config.offset_samples,
        }
    }
    /// Fingerprint the chosen mip data and replay once, before timed work.
    /// Music uses its pack checksum, so this does not fault in streamed PCM.
    pub fn workload_id(&self, replay: Option<&crate::Replay>) -> alloc::string::String {
        let image = |texture: Texture<'_>| {
            let r = texture.bounds();
            (r.w, r.h, fingerprint(texture.bytes()))
        };
        let identity = (
            &self.config,
            self.chart_id(),
            self.recording_info(),
            replay,
            self.background.map(image),
            self.visual.mesh.map(fingerprint),
            self.visual.environment.map(fingerprint),
            self.visual.aux.map(image),
            self.visual.surface.map(|(a, b)| (image(a), image(b))),
        );
        let bytes = serde_json::to_vec(&identity).expect("valid workload");
        alloc::format!("{:016x}", fingerprint(&bytes))
    }
    pub fn chart_id(&self) -> u64 {
        fingerprint(&serde_json::to_vec(&self.chart).expect("chart serialization"))
    }
    /// Local save namespace. Render and audio profiles share progress.
    /// Slot zero retains the original bundled example's SD path.
    pub fn save_slot(&self) -> u64 {
        let chart = self.chart_id();
        if self.config.title == "Night Relay" && chart == Self::demo().chart_id() {
            return 0;
        }
        let key = (&self.config.title, chart);
        fingerprint(&serde_json::to_vec(&key).expect("save key serialization")).max(1)
    }
    /// Each title and chart owns an independent key/value namespace.
    pub fn storage_name(&self) -> alloc::string::String {
        match self.save_slot() {
            0 => "night-relay".into(),
            slot => alloc::format!("relay-{slot:016x}"),
        }
    }
    pub fn has_surface(&self) -> bool {
        self.visual.surface.is_some()
    }
    pub fn has_environment(&self) -> bool {
        self.visual.environment.is_some()
    }
    pub fn required_bytes(&self) -> usize {
        // Includes transient upload, CPU overlay and optional vertex expansion.
        let scene = if cfg!(feature = "3d") { 4 * MIB } else { 0 };
        self.pack_size
            + 8 * MIB
            + scene
            + self.chart.notes.len() * 32
            // Transformed vertices, native triple buffers and the indexed mesh.
            + self.visual.mesh.map_or(0,geometry_bytes)
            + self.visual.environment.map_or(0,|m|m.len()*3)
            // Owned material pair, GPU textures and temporary transfer storage.
            + self.visual.surface.map_or(0, |(color,_)| color.bytes().len()*6)
            + self.visual.aux.map_or(0,|a|a.bytes().len()*3)
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        self.config.validate()?;
        self.chart.validate()?;
        let offset = self.config.offset_samples as i64;
        if self.chart.notes.iter().any(|&(center, _)| {
            let target = center as i64 - offset;
            !(0..self.chart.duration as i64).contains(&target)
        }) {
            return Err("offset_samples moves a note outside the playable timeline");
        }
        if !Budget::new(self.config.budget_mib as usize * MIB).fits(0, self.required_bytes()) {
            return Err("asset and runtime working set exceeds the memory budget");
        }
        if self
            .music
            .as_ref()
            .is_some_and(|b| b.bytes() / 8 < self.chart.duration as usize)
        {
            return Err("music is shorter than chart duration");
        }
        if let Some((color, normal)) = self.visual.surface {
            if !cfg!(feature = "3d") {
                return Err("3D materials need a 3D build");
            }
            let r = color.bounds();
            if r != normal.bounds()
                || self.visual.aux.is_some_and(|a| a.bounds() != r)
                || r.w > 2048
                || r.h > 2048
            {
                return Err("invalid material texture dimensions");
            }
        }
        if self.visual.aux.is_some() && !self.has_surface() {
            return Err("auxiliary map requires color and normal");
        }
        #[cfg(feature = "3d")]
        self.visual.validate(&self.config.animation)?;
        #[cfg(not(feature = "3d"))]
        if self.visual.mesh.is_some()
            || self.visual.environment.is_some()
            || self.config.animation.clip.is_some()
        {
            return Err("model or environment needs a 3D build");
        }
        Ok(())
    }
}
impl<'a> Content<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, &'static str> {
        let pack = Pack::open(bytes).map_err(|_| "invalid package directory or payload")?;
        let fetch = |name: &str, kind: Kind| {
            let Some((e, data)) = pack.get(name, 0) else {
                return Ok(None);
            };
            if e.kind != kind {
                return Err("unexpected asset kind");
            }
            Ok(Some(data))
        };
        let mut config: Config =
            serde_json::from_slice(fetch("config", Kind::Json)?.ok_or("missing config")?)
                .map_err(|_| "invalid config")?;
        config.resolve_budget();
        let chart = serde_json::from_slice(fetch("chart", Kind::Json)?.ok_or("missing chart")?)
            .map_err(|_| "invalid chart")?;
        let background = match pack.get("background", 0) {
            Some((e, data)) if e.kind == Kind::Texture => {
                Some(Texture::new(e.width, e.height, data).ok_or("invalid image")?)
            }
            None => None,
            _ => return Err("invalid background asset"),
        };
        let surface = match (pack.get("albedo", 0), pack.get("normal", 0)) {
            (None, None) => None,
            (Some((c, a)), Some((n, b))) if c.kind == Kind::Texture && n.kind == Kind::Texture => {
                Some((
                    Texture::new(c.width, c.height, a).ok_or("invalid albedo")?,
                    Texture::new(n.width, n.height, b).ok_or("invalid normal texture")?,
                ))
            }
            _ => return Err("invalid material map pair"),
        };
        let aux = match pack.get("aux", 0) {
            Some((e, bytes)) if e.kind == Kind::Texture => {
                Some(Texture::new(e.width, e.height, bytes).ok_or("invalid material aux")?)
            }
            None => None,
            _ => return Err("invalid auxiliary texture"),
        };
        let out = Self {
            visual: Visual {
                surface,
                aux,
                mesh: fetch("model", Kind::Mesh)?,
                environment: fetch("environment", Kind::Data)?,
                #[cfg(feature = "3d")]
                prepared: Default::default(),
            },
            config,
            chart,
            background,
            music: fetch("music", Kind::Music)?.map(crate::stream::Music::InMemory),
            pack_size: bytes.len(),
        };
        out.validate()?;
        Ok(out)
    }
}
#[cfg(feature = "3d")]
pub(crate) fn mesh(bytes: &[u8]) -> Result<engine::scene::Mesh, &'static str> {
    // Triangle-list payload. Each vertex is xyz, normal xyz, uv, little endian f32.
    if bytes.is_empty() || !bytes.len().is_multiple_of(96) || bytes.len() > 32 * 300_000 {
        return Err("invalid triangle count");
    }
    let n = bytes.len() / 32;
    let mut pos = Vec::with_capacity(n);
    let mut norm = Vec::with_capacity(n);
    let mut uv = Vec::with_capacity(n);
    for v in bytes.as_chunks::<32>().0 {
        let attr: [f32; 8] =
            core::array::from_fn(|i| f32::from_le_bytes(v[i * 4..i * 4 + 4].try_into().unwrap()));
        if attr.iter().any(|x| !x.is_finite()) {
            return Err("nonfinite vertex attribute");
        }
        pos.push([attr[0], attr[1], attr[2]]);
        norm.push([attr[3], attr[4], attr[5]]);
        uv.push([attr[6], attr[7]]);
    }
    let indices: Vec<_> = (0..n as u32).collect();
    engine::scene::Mesh::from_indexed(&pos, Some(&norm), Some(&uv), &indices)
        .map_err(|_| "mesh conversion failed")
}
