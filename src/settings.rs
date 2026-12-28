//! The user's settings: the folder notes are saved into, and the OCR engine.
//!
//! Kept in `settings.json` in the data folder. A missing or unreadable file
//! gives the defaults.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::engine::Engine;
use crate::error::{ApiError, ApiResult};
use crate::files::write_json;

/// The settings as the API shows them. A `PUT` changes only the folder; the
/// engine is changed through `Settings::set_engine`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "Settings")]
pub struct SettingsBody {
    pub output_dir: String,
    #[serde(default)]
    pub engine: Engine,
}

type Stamp = Option<(u64, Option<SystemTime>)>;

pub struct Settings {
    path: PathBuf,
    default_dir: PathBuf,
    /// Held across a read-modify-write.
    lock: Mutex<()>,
    cache: RwLock<Option<(Stamp, SettingsBody)>>,
}

impl Settings {
    /// Settings stored at `path`; the output folder is `default_dir` until
    /// one is chosen.
    pub fn new(path: PathBuf, default_dir: PathBuf) -> Settings {
        Settings {
            path,
            default_dir,
            lock: Mutex::new(()),
            cache: RwLock::new(None),
        }
    }

    fn stamp(&self) -> Stamp {
        let m = std::fs::metadata(&self.path).ok()?;
        Some((m.len(), m.modified().ok()))
    }

    fn read_body(&self) -> SettingsBody {
        let saved = std::fs::read(&self.path)
            .ok()
            .and_then(|b| serde_json::from_slice::<SettingsBody>(&b).ok());
        let engine = saved.as_ref().map(|s| s.engine).unwrap_or_default();
        saved
            .filter(|s| !s.output_dir.trim().is_empty())
            .unwrap_or_else(|| SettingsBody {
                output_dir: self.default_dir.display().to_string(),
                engine,
            })
    }

    pub fn get(&self) -> SettingsBody {
        let stamp = self.stamp();
        if let Some((cached_stamp, body)) = &*self.cache.read()
            && *cached_stamp == stamp
        {
            return body.clone();
        }
        let body = self.read_body();
        *self.cache.write() = Some((stamp, body.clone()));
        body
    }

    /// Choose a new output folder: a full path (`~` is the home folder) to a
    /// folder that exists, or that can be made inside one that does.
    pub fn put(&self, output_dir: &str) -> ApiResult<SettingsBody> {
        // Choosing a new folder inside an existing one makes it (a save
        // never makes folders); a deeper path is more likely a typo.
        let wanted = expand(output_dir);
        if wanted.is_absolute() && !wanted.exists() && wanted.parent().is_some_and(Path::is_dir) {
            std::fs::create_dir(&wanted)
                .map_err(|e| ApiError::Folder(format!("can't make {}: {e}", wanted.display())))?;
        }
        let dir = folder(output_dir)?;
        let _held = self.lock.lock();
        let saved = SettingsBody {
            output_dir: dir.display().to_string(),
            engine: self.get().engine,
        };
        self.write(&saved)?;
        Ok(saved)
    }

    /// Choose the engine, keeping the folder.
    pub fn set_engine(&self, engine: Engine) -> ApiResult<()> {
        let _held = self.lock.lock();
        self.write(&SettingsBody {
            engine,
            ..self.get()
        })
    }

    /// Write `settings` to the file; the caller holds the lock.
    fn write(&self, settings: &SettingsBody) -> ApiResult<()> {
        write_json(&self.path, settings)?;
        *self.cache.write() = Some((self.stamp(), settings.clone()));
        Ok(())
    }
}

/// `path` with a leading `~` meaning the home folder.
pub fn expand(path: &str) -> PathBuf {
    let path = path.trim();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(path),
    }
}

/// The folder `path` names, if it is an absolute path to an existing folder;
/// a `Folder` error otherwise.
pub fn folder(path: &str) -> ApiResult<PathBuf> {
    if path.trim().is_empty() {
        return Err(ApiError::Folder("no folder given".into()));
    }
    let dir = expand(path);
    if !dir.is_absolute() {
        return Err(ApiError::Folder(format!(
            "not a full path: {}",
            dir.display()
        )));
    }
    if !Path::new(&dir).is_dir() {
        return Err(ApiError::Folder(format!(
            "the folder doesn't exist: {}",
            dir.display()
        )));
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_then_saved_folder() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings::new(dir.path().join("settings.json"), "/default/notes".into());
        assert_eq!(s.get().output_dir, "/default/notes");
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let saved = s.put(&out.display().to_string()).unwrap();
        assert_eq!(saved.output_dir, out.display().to_string());
        assert_eq!(s.get(), saved);
        // Survives a restart.
        let again = Settings::new(dir.path().join("settings.json"), "/default/notes".into());
        assert_eq!(again.get(), saved);
    }

    #[test]
    fn a_missing_or_relative_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings::new(dir.path().join("settings.json"), "/d".into());
        for bad in ["", "relative/dir", "/no/such/folder/anywhere"] {
            let r = s.put(bad);
            assert!(matches!(r, Err(ApiError::Folder(_))), "{bad}: {r:?}");
        }
        let deep = dir.path().join("a/b");
        let r = s.put(&deep.display().to_string());
        assert!(matches!(r, Err(ApiError::Folder(_))), "{r:?}");
        assert!(!dir.path().join("a").exists());
        // One new folder inside an existing one is made.
        let new = dir.path().join("notes");
        s.put(&new.display().to_string()).unwrap();
        assert!(new.is_dir());
        // A file is not a folder.
        let file = dir.path().join("f");
        std::fs::write(&file, "x").unwrap();
        assert!(matches!(
            folder(&file.display().to_string()),
            Err(ApiError::Folder(_))
        ));
        assert_eq!(s.get().output_dir, new.display().to_string());
    }

    #[test]
    fn the_engine_is_kept_apart_from_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings::new(dir.path().join("settings.json"), "/default/notes".into());
        assert_eq!(s.get().engine, Engine::LightOn);
        s.set_engine(Engine::Indra).unwrap();
        assert_eq!(s.get().engine, Engine::Indra);
        assert_eq!(s.get().output_dir, "/default/notes");
        // A folder change keeps the engine, whatever the body says.
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let saved = s.put(&out.display().to_string()).unwrap();
        assert_eq!(saved.engine, Engine::Indra);
        s.set_engine(Engine::LightOn).unwrap();
        assert_eq!(s.get().output_dir, out.display().to_string());
        // A file from before engines were chosen reads as LightOnOCR.
        std::fs::write(dir.path().join("settings.json"), r#"{"outputDir": "/x"}"#).unwrap();
        assert_eq!(s.get().engine, Engine::LightOn);
    }

    #[test]
    fn tilde_is_home() {
        let home = PathBuf::from(std::env::var("HOME").unwrap());
        assert_eq!(expand("~/x/y"), home.join("x/y"));
        assert_eq!(expand("~"), home);
        assert_eq!(expand("~other/x"), PathBuf::from("~other/x"));
        assert_eq!(expand(" /a/b "), PathBuf::from("/a/b"));
    }
}
