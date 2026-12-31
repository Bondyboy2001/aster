//! The OCR connection file: where the model runs and the key to use it.
//!
//! It is one small JSON file per engine in the app's data folder
//! (`surya.json` for Surya), holding `{url, key}`; the model comes from the
//! engine table (files from before 2026-11-17 also name it, which is ignored).
//! The key is a secret, so the file is private to the user (mode 0600), and the
//! key is kept out of every `Debug` print, out of the logs and out of the
//! webview.

use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{ApiError, ApiResult};
use crate::files::write_json_private;

/// Where the OCR server is and how to talk to it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Connection {
    pub url: String,
    pub key: String,
}

impl Connection {
    /// The server is on this computer.
    pub fn is_local(&self) -> bool {
        reqwest::Url::parse(self.url.trim())
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .is_some_and(|h| h == "127.0.0.1" || h == "localhost" || h == "[::1]")
    }
}

// Written by hand so the key can never show up in a log line or a panic.
impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("url", &self.url)
            .field("key", &"<redacted>")
            .finish()
    }
}

/// Read the connection file. A missing, unreadable or malformed file, or one
/// with no URL, counts as "not connected" (`None`).
pub fn load(path: &Path) -> Option<Connection> {
    let bytes = std::fs::read(path).ok()?;
    let c: Connection = serde_json::from_slice(&bytes).ok()?;
    (!c.url.trim().is_empty()).then_some(c)
}

pub fn save(path: &Path, c: &Connection) -> ApiResult<()> {
    write_json_private(path, c).map_err(|e| ApiError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Connection {
        Connection {
            url: "https://example.org".into(),
            key: "sk-secret-123".into(),
        }
    }

    #[test]
    fn config_saved_with_0600() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("ocr.json");
        save(&path, &sample()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(load(&path), Some(sample()));
        // No temp file is left behind.
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1);
    }

    #[test]
    fn save_replaces_an_existing_file_and_keeps_0600() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ocr.json");
        std::fs::write(&path, "{}").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let mut c = sample();
        c.key = "second".into();
        save(&path, &c).unwrap();
        assert_eq!(load(&path).unwrap().key, "second");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn load_is_none_for_missing_malformed_or_empty_url() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ocr.json");
        assert_eq!(load(&path), None);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(load(&path), None);
        std::fs::write(&path, r#"{"url":"","key":"k"}"#).unwrap();
        assert_eq!(load(&path), None);
    }

    #[test]
    fn debug_never_shows_the_key() {
        let shown = format!("{:?}", sample());
        assert!(!shown.contains("sk-secret-123"));
        assert!(shown.contains("redacted"));
    }
}
