//! A standalone cooked asset for Rust games. Build with `engine model file.glb
//! --out object.rmodel`; the same data can be embedded with include_bytes! on
//! a freestanding target. No image decoder or interchange parser in the game.
use crate::{
    assets::{Kind, Pack},
    scene::{Environment, Model, SurfaceMaps},
};
use alloc::sync::Arc;
pub struct ModelAsset {
    pub model: Arc<Model>,
    pub maps: Option<SurfaceMaps>,
    pub environment: Option<Environment>,
}
impl ModelAsset {
    pub fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        let pack = Pack::open(bytes).map_err(|_| "invalid model package")?;
        let (entry, mesh) = pack.get("model", 0).ok_or("no model in package")?;
        if entry.kind != Kind::Mesh {
            return Err("wrong model asset kind");
        }
        let model = Arc::new(Model::decode(mesh)?);
        let texture = |name: &str| -> Result<_, &'static str> {
            let Some((e, b)) = pack.get(name, 0) else {
                return Ok(None);
            };
            if e.kind != Kind::Texture || e.width > 2048 || e.height > 2048 {
                return Err("invalid asset texture");
            }
            Ok(Some((e.width, e.height, b)))
        };
        let maps = match (texture("albedo")?, texture("normal")?, texture("aux")?) {
            (None, None, None) if !model.uses_atlas() => None,
            (Some((w, h, c)), Some((nw, nh, n)), aux) if w == nw && h == nh => {
                let maps = match aux {
                    Some((aw, ah, a)) if aw == w && ah == h => {
                        SurfaceMaps::new_with_aux(w, h, c.to_vec(), n.to_vec(), a.to_vec())
                    }
                    Some(_) => return Err("invalid auxiliary texture"),
                    None => SurfaceMaps::new(w, h, c.to_vec(), n.to_vec()),
                };
                Some(maps.map_err(|_| "invalid material maps")?)
            }
            _ => return Err("missing or inconsistent material textures"),
        };
        let environment = match pack.get("environment", 0) {
            None => None,
            Some((e, env)) if e.kind == Kind::Data => {
                Some(Environment::decode(env).map_err(|_| "invalid environment")?)
            }
            _ => return Err("unexpected environment asset kind"),
        };
        Ok(Self {
            model,
            maps,
            environment,
        })
    }
    pub fn resident_bytes(&self) -> usize {
        self.model.resident_bytes()
            + self.maps.as_ref().map_or(0, SurfaceMaps::resident_bytes)
            + self
                .environment
                .as_ref()
                .map_or(0, Environment::resident_bytes)
    }
}
