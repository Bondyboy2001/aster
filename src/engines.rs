//! Points the runner at the chosen Modal engine.

use std::path::PathBuf;

use parking_lot::Mutex;

use crate::engine::{ENGINES, Engine, EngineInfo};
use crate::error::{ApiError, ApiResult};
use crate::ocr::Ocr;
use crate::ocr::config::{self, Connection};

pub struct Engines {
    /// Where the cloud engines' connection files are.
    dir: PathBuf,
    /// The engine selected last.
    current: Mutex<Engine>,
}

impl Engines {
    /// The cloud engines' connection files in `connections`.
    pub fn new(connections: PathBuf) -> Engines {
        Engines {
            dir: connections,
            current: Mutex::new(Engine::default()),
        }
    }

    /// Read pages with the given engine, or wait for its connection.
    pub fn select(&self, ocr: &Ocr, engine: Engine) {
        let spec = engine.spec();
        let conn = config::load(&self.dir.join(spec.file));
        ocr.use_connection(spec.model.into(), conn, spec.dispatch_limit());
        *self.current.lock() = engine;
    }

    /// The engine reading pages now.
    pub fn current(&self) -> Engine {
        *self.current.lock()
    }

    /// Every engine, with whether a connection file is saved.
    pub fn list(&self) -> Vec<EngineInfo> {
        ENGINES
            .iter()
            .map(|spec| spec.info(config::load(&self.dir.join(spec.file)).is_some()))
            .collect()
    }

    /// Check the server at `url` takes `key`, read through it, and save it
    /// as the engine's connection. On a cold server this can take minutes.
    pub async fn connect(&self, ocr: &Ocr, url: &str, key: &str) -> ApiResult<()> {
        let spec = self.current().spec();
        let path = self.dir.join(spec.file);
        let url = url.trim();
        if url.is_empty() {
            return Err(ApiError::Unreachable("no address given".into()));
        }
        let conn = Connection {
            url: url.to_string(),
            key: key.trim().to_string(),
        };
        ocr.connect(spec.model, conn.clone(), spec.dispatch_limit())
            .await?;
        config::save(&path, &conn)
    }
}
