//! Versioned settings and checkpoints stored as independent JSON records.
//! Call on the game thread and commit after the player confirms a change or
//! reaches a checkpoint. The storage backend handles interrupted writes.

use crate::{actions::BindingOverride, storage};
use alloc::{string::String, vec::Vec};
use core::fmt;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

pub const SETTINGS_KEY: &str = "settings";
pub const CHECKPOINT_KEY: &str = "checkpoint";
pub const SETTINGS_VERSION: u32 = 3;

/// Fixed 16:9 internal render sizes supported by the desktop hosts.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum RenderResolution {
    #[serde(rename = "540p")]
    Sd,
    #[default]
    #[serde(rename = "720p")]
    Hd,
    #[serde(rename = "1080p")]
    FullHd,
    #[serde(rename = "1440p")]
    Qhd,
    #[serde(rename = "2160p")]
    Uhd,
}

impl RenderResolution {
    pub const PRESETS: [Self; 5] = [Self::Sd, Self::Hd, Self::FullHd, Self::Qhd, Self::Uhd];

    pub const fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Sd => (960, 540),
            Self::Hd => (1280, 720),
            Self::FullHd => (1920, 1080),
            Self::Qhd => (2560, 1440),
            Self::Uhd => (3840, 2160),
        }
    }
}

/// Shared player preferences. Gains are linear and range from 0 to 1. Text
/// scale ranges from 1 to 2. Locale tags use hyphen-separated ASCII segments,
/// such as `en` or `ko-KR`. Apply the binding overrides to the game's action map.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Settings {
    pub master_volume: f32,
    pub music_volume: f32,
    pub effects_volume: f32,
    pub text_scale: f32,
    pub locale: String,
    pub rebindings: Vec<BindingOverride>,
    #[serde(default)]
    pub render_resolution: RenderResolution,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            master_volume: 1.0,
            music_volume: 1.0,
            effects_volume: 1.0,
            text_scale: 1.0,
            locale: "en".into(),
            rebindings: Vec::new(),
            render_resolution: RenderResolution::default(),
        }
    }
}

impl Settings {
    fn is_valid(&self) -> bool {
        [self.master_volume, self.music_volume, self.effects_volume]
            .iter()
            .all(|gain| (0.0..=1.0).contains(gain))
            && (1.0..=2.0).contains(&self.text_scale)
            && self.locale.len() <= 64
            && self.locale.split('-').all(|part| {
                !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadStatus {
    Current,
    Missing,
    Migrated,
    Corrupt,
    UnsupportedVersion(u32),
}

/// Holds a usable value even when a record is missing or invalid. Physical
/// bank recovery is reported separately by [`storage::Storage::recovered`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded<T> {
    pub value: T,
    pub status: LoadStatus,
}

impl<T> Loaded<T> {
    fn new(value: T, status: LoadStatus) -> Self {
        Self { value, status }
    }
}

#[derive(Debug)]
pub enum Error {
    InvalidSettings,
    InvalidVersion,
    UnsupportedVersion(u32),
    Encoding(serde_json::Error),
    Storage(storage::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSettings => f.write_str("invalid volume, text scale, or locale"),
            Self::InvalidVersion => f.write_str("record version must be greater than zero"),
            Self::UnsupportedVersion(version) => {
                write!(f, "record version {version} is newer than the writer")
            }
            Self::Encoding(error) => write!(f, "record encoding failed: {error}"),
            Self::Storage(error) => error.fmt(f),
        }
    }
}

impl core::error::Error for Error {}

impl From<storage::Error> for Error {
    fn from(error: storage::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Deserialize)]
#[serde(default)]
struct SettingsV1 {
    master_volume: f32,
    music_volume: f32,
    effects_volume: f32,
    locale: String,
}

impl Default for SettingsV1 {
    fn default() -> Self {
        let current = Settings::default();
        Self {
            master_volume: current.master_volume,
            music_volume: current.music_volume,
            effects_volume: current.effects_volume,
            locale: current.locale,
        }
    }
}

impl From<SettingsV1> for Settings {
    fn from(old: SettingsV1) -> Self {
        Self {
            master_volume: old.master_volume,
            music_volume: old.music_volume,
            effects_volume: old.effects_volume,
            locale: old.locale,
            ..Self::default()
        }
    }
}

#[derive(Serialize)]
struct SettingsRecord<'a> {
    version: u32,
    #[serde(flatten)]
    settings: &'a Settings,
}

#[derive(Serialize)]
struct CheckpointRecord<'a, T> {
    version: u32,
    data: &'a T,
}

fn version(data: &Value) -> Option<u32> {
    let raw = data.get("version")?.as_u64()?;
    u32::try_from(raw).ok().filter(|&number| number != 0)
}

fn read(store: &storage::Storage, key: &str) -> Result<(u32, Value), LoadStatus> {
    let data = store.get(key).ok_or(LoadStatus::Missing)?;
    let data = serde_json::from_slice(data).map_err(|_| LoadStatus::Corrupt)?;
    Ok((version(&data).ok_or(LoadStatus::Corrupt)?, data))
}

fn write(
    store: &mut storage::Storage,
    key: &str,
    version: u32,
    record: &impl Serialize,
) -> Result<(), Error> {
    if version == 0 {
        return Err(Error::InvalidVersion);
    }
    if let Ok((stored, _)) = read(store, key) {
        if stored > version {
            return Err(Error::UnsupportedVersion(stored));
        }
    }
    let bytes = serde_json::to_vec(record).map_err(Error::Encoding)?;
    store.put(key, &bytes)?;
    Ok(())
}

/// Version 1 stored volumes and the locale. Version 2 added text scale and
/// rebindings. Both migrate to a default internal resolution of 1280 × 720.
pub fn load_settings(store: &storage::Storage) -> Loaded<Settings> {
    let decode = || {
        let (stored, mut record) = read(store, SETTINGS_KEY)?;
        let (settings, status) = match stored {
            1 => (
                serde_json::from_value::<SettingsV1>(record).map(Settings::from),
                LoadStatus::Migrated,
            ),
            2 => {
                record
                    .as_object_mut()
                    .ok_or(LoadStatus::Corrupt)?
                    .remove("render_resolution");
                (serde_json::from_value(record), LoadStatus::Migrated)
            }
            SETTINGS_VERSION => (serde_json::from_value(record), LoadStatus::Current),
            other => return Err(LoadStatus::UnsupportedVersion(other)),
        };
        let settings = settings.map_err(|_| LoadStatus::Corrupt)?;
        if !settings.is_valid() {
            return Err(LoadStatus::Corrupt);
        }
        Ok(Loaded::new(settings, status))
    };
    decode().unwrap_or_else(|status| Loaded::new(Settings::default(), status))
}

/// Persist the settings as the current schema. A newer record is preserved.
pub fn save_settings(store: &mut storage::Storage, settings: &Settings) -> Result<(), Error> {
    if !settings.is_valid() {
        return Err(Error::InvalidSettings);
    }
    write(
        store,
        SETTINGS_KEY,
        SETTINGS_VERSION,
        &SettingsRecord {
            version: SETTINGS_VERSION,
            settings,
        },
    )
}

/// Load a payload from the matching game-owned schema version.
pub fn load_checkpoint<T: DeserializeOwned>(
    store: &storage::Storage,
    schema_version: u32,
) -> Loaded<Option<T>> {
    load_checkpoint_with_migration(store, schema_version, |_, _| None)
}

/// Try to migrate an older checkpoint. The callback receives the original
/// version and JSON payload. Returning `None` leaves that version unsupported.
pub fn load_checkpoint_with_migration<T: DeserializeOwned>(
    store: &storage::Storage,
    schema_version: u32,
    migrate: impl FnOnce(u32, Value) -> Option<T>,
) -> Loaded<Option<T>> {
    let decode = || {
        let (stored, mut record) = read(store, CHECKPOINT_KEY)?;
        if stored > schema_version {
            return Err(LoadStatus::UnsupportedVersion(stored));
        }
        let payload = record
            .as_object_mut()
            .and_then(|record| record.remove("data"))
            .ok_or(LoadStatus::Corrupt)?;
        if stored == schema_version {
            let value = serde_json::from_value(payload).map_err(|_| LoadStatus::Corrupt)?;
            return Ok(Loaded::new(Some(value), LoadStatus::Current));
        }
        let value = migrate(stored, payload).ok_or(LoadStatus::UnsupportedVersion(stored))?;
        Ok(Loaded::new(Some(value), LoadStatus::Migrated))
    };
    decode().unwrap_or_else(|status| Loaded::new(None, status))
}

/// Persist one game-defined checkpoint. Versions start at 1. A newer record
/// is preserved so an older build cannot automatically replace it.
pub fn save_checkpoint(
    store: &mut storage::Storage,
    schema_version: u32,
    checkpoint: &impl Serialize,
) -> Result<(), Error> {
    write(
        store,
        CHECKPOINT_KEY,
        schema_version,
        &CheckpointRecord {
            version: schema_version,
            data: checkpoint,
        },
    )
}

/// Remove the checkpoint explicitly, including one from a newer game version.
pub fn clear_checkpoint(store: &mut storage::Storage) -> Result<bool, Error> {
    Ok(store.remove(CHECKPOINT_KEY)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_migration_corruption_and_future_version() {
        let mut store = storage::Storage::memory(4096).unwrap();
        assert_eq!(
            load_settings(&store),
            Loaded::new(Settings::default(), LoadStatus::Missing)
        );
        store
            .put(
                SETTINGS_KEY,
                br#"{"version":1,"music_volume":0.25,"effects_volume":0.75,"locale":"ko"}"#,
            )
            .unwrap();
        let loaded = load_settings(&store);
        assert_eq!(loaded.status, LoadStatus::Migrated);
        assert_eq!(
            loaded.value,
            Settings {
                music_volume: 0.25,
                effects_volume: 0.75,
                locale: "ko".into(),
                ..Settings::default()
            }
        );
        save_settings(&mut store, &loaded.value).unwrap();
        assert_eq!(
            load_settings(&store),
            Loaded::new(loaded.value, LoadStatus::Current)
        );

        let old_settings = br#"{
            "version":2,
            "master_volume":1.0,
            "music_volume":0.6,
            "effects_volume":0.8,
            "text_scale":1.5,
            "locale":"ko",
            "rebindings":[]
        }"#;
        store.put(SETTINGS_KEY, old_settings).unwrap();
        let loaded = load_settings(&store);
        assert_eq!(loaded.status, LoadStatus::Migrated);
        assert_eq!(loaded.value.render_resolution, RenderResolution::Hd);
        assert_eq!(loaded.value.music_volume, 0.6);
        assert_eq!(loaded.value.text_scale, 1.5);
        assert_eq!(loaded.value.locale, "ko");

        store.put(SETTINGS_KEY, br#"{"version":2}"#).unwrap();
        assert_eq!(
            load_settings(&store),
            Loaded::new(Settings::default(), LoadStatus::Corrupt)
        );
        assert!(matches!(
            save_settings(
                &mut store,
                &Settings {
                    text_scale: f32::NAN,
                    ..Settings::default()
                }
            ),
            Err(Error::InvalidSettings)
        ));

        let future = br#"{"version":10,"future":true}"#;
        store.put(SETTINGS_KEY, future).unwrap();
        assert_eq!(
            load_settings(&store),
            Loaded::new(Settings::default(), LoadStatus::UnsupportedVersion(10))
        );
        assert!(matches!(
            save_settings(&mut store, &Settings::default()),
            Err(Error::UnsupportedVersion(10))
        ));
        assert_eq!(store.get(SETTINGS_KEY), Some(future.as_slice()));
    }

    #[test]
    fn checkpoint_versions_are_separate_and_game_owned() {
        let mut store = storage::Storage::memory(4096).unwrap();
        let settings = Settings {
            text_scale: 1.5,
            ..Settings::default()
        };
        save_settings(&mut store, &settings).unwrap();
        save_checkpoint(&mut store, 1, &12u32).unwrap();
        assert_eq!(
            load_checkpoint::<u32>(&store, 2),
            Loaded::new(None, LoadStatus::UnsupportedVersion(1))
        );
        let migrated = load_checkpoint_with_migration(&store, 2, |version, data| {
            assert_eq!(version, 1);
            Some(alloc::format!("level-{}", data.as_u64()?))
        });
        assert_eq!(
            migrated,
            Loaded::new(Some(String::from("level-12")), LoadStatus::Migrated)
        );
        save_checkpoint(&mut store, 2, &migrated.value.unwrap()).unwrap();
        assert_eq!(
            load_checkpoint::<String>(&store, 2),
            Loaded::new(Some(String::from("level-12")), LoadStatus::Current)
        );
        assert_eq!(
            load_checkpoint::<u32>(&store, 2),
            Loaded::new(None, LoadStatus::Corrupt)
        );
        assert!(matches!(
            save_checkpoint(&mut store, 1, &12u32),
            Err(Error::UnsupportedVersion(2))
        ));
        assert!(clear_checkpoint(&mut store).unwrap());
        assert!(!clear_checkpoint(&mut store).unwrap());
        assert_eq!(load_settings(&store).value, settings);
    }

    #[cfg(feature = "std")]
    #[test]
    fn disk_reopen_migrates_records_and_recovers_from_damage() {
        use crate::actions::{ActionId, BindingSource, ContextId, Control};
        use std::{fs, time::SystemTime};

        let root = std::env::temp_dir().join(alloc::format!(
            "relay-progress-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let open = || storage::Storage::directory(&root, 4096).unwrap();
        let load_level = |store: &storage::Storage| {
            load_checkpoint_with_migration(store, 2, |_, old| {
                Some(alloc::format!("room-{}", old.as_u64()?))
            })
        };

        let mut first = open();
        first
            .transaction(|edit| {
                edit.put(SETTINGS_KEY, br#"{"version":1,"music_volume":0.25}"#)?;
                edit.put(CHECKPOINT_KEY, br#"{"version":1,"data":3}"#)
            })
            .unwrap();
        drop(first);

        let mut upgraded = open();
        let loaded = load_settings(&upgraded);
        assert_eq!(loaded.status, LoadStatus::Migrated);
        assert_eq!(loaded.value.music_volume, 0.25);
        let settings = Settings {
            render_resolution: RenderResolution::Uhd,
            rebindings: alloc::vec![BindingOverride {
                context: ContextId(1),
                action: ActionId(2),
                slot: 0,
                source: Some(BindingSource::button(Control::Keyboard(7))),
            }],
            ..loaded.value
        };
        let checkpoint = load_level(&upgraded);
        assert_eq!(checkpoint.status, LoadStatus::Migrated);
        assert_eq!(checkpoint.value.as_deref(), Some("room-3"));
        save_settings(&mut upgraded, &settings).unwrap();
        save_checkpoint(&mut upgraded, 2, &checkpoint.value.unwrap()).unwrap();
        drop(upgraded);

        let current = open();
        let stored: Value = serde_json::from_slice(current.get(SETTINGS_KEY).unwrap()).unwrap();
        assert_eq!(stored["version"], SETTINGS_VERSION);
        assert_eq!(stored["render_resolution"], "2160p");
        assert_eq!(
            load_settings(&current),
            Loaded::new(settings.clone(), LoadStatus::Current)
        );
        assert_eq!(
            load_level(&current),
            Loaded::new(Some(String::from("room-3")), LoadStatus::Current)
        );
        let bank = current.generation() % 2;
        drop(current);
        fs::write(root.join(alloc::format!("data.{bank}")), b"damaged").unwrap();

        let mut recovered = open();
        assert!(recovered.recovered());
        assert_eq!(load_settings(&recovered).value, settings);
        assert_eq!(load_level(&recovered).status, LoadStatus::Migrated);
        recovered
            .put(CHECKPOINT_KEY, br#"{"version":2,"data":42}"#)
            .unwrap();
        drop(recovered);

        let repaired = open();
        assert!(!repaired.recovered());
        assert_eq!(load_settings(&repaired).value, settings);
        assert_eq!(
            load_level(&repaired),
            Loaded::new(None, LoadStatus::Corrupt)
        );
        fs::remove_dir_all(root).unwrap();
    }
}
