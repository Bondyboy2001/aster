//! Starting and stopping the server.
//!
//! It listens on 127.0.0.1 only, port 7070. Files live in
//! `~/Library/Application Support/aster/` (documents, saved OCR pages, page
//! edits, jobs, settings, the record of saved notes, the engines'
//! connection files) and `~/Library/Caches/aster/` (rebuildable PDF page keys);
//! on Linux, `~/.local/share/aster/` and `~/.cache/aster/`.
//!
//! The environment can change that:
//! - `ASTER_PORT`: another port (still on 127.0.0.1).
//! - `ASTER_HOME`: keep everything in this folder instead (the cache in
//!   its `cache/`).
//! - `ASTER_FAKE=1`: use the in-process fake model (`fake_model`) instead
//!   of the real ones. Every engine's connection file is in the data folder's
//!   `fake/` (MinerU's points at the fake), so the real ones are never
//!   touched, its pages are cached in `fake/cache/`
//!   (never mixed with real ones), and notes go to the data folder's
//!   `fake-out/` until another folder is chosen, without opening in Orchid
//!   (a real save opens its note there).
//!   Tests run it with `HOME` pointing at a temporary folder, which isolates
//!   everything.
//! - `ASTER_PDFIUM`: the pdfium library to use (see `find_pdfium`).
//! - `ASTER_WEB_DIR`: serve the UI from this folder instead of the copy
//!   embedded at build time (see `web`).
//!
//! Ctrl-C (or SIGTERM) stops it cleanly: pages in flight go back in the
//! queue, `jobs.json` is saved, and event streams are ended so connections
//! can close.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::api;
use crate::app::{App, Dirs};
use crate::engine::Engine;
use crate::fake_model;
use crate::ocr::client::{Client, Timeouts};
use crate::ocr::config::{self, Connection};
use crate::ocr::pdf::LIBRARY;

/// The port unless `ASTER_PORT` says otherwise.
const PORT: u16 = 7070;
/// How long a stop waits for requests still being answered.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// Where apps keep their data and caches, in the home folder.
#[cfg(target_os = "macos")]
const DATA: &str = "Library/Application Support";
#[cfg(target_os = "macos")]
const CACHE: &str = "Library/Caches";
#[cfg(not(target_os = "macos"))]
const DATA: &str = ".local/share";
#[cfg(not(target_os = "macos"))]
const CACHE: &str = ".cache";

/// Where notes go until a folder is chosen, when Orchid has no default vault.
#[cfg(target_os = "macos")]
const NOTES: &str = "Library/Mobile Documents/iCloud~md~obsidian/Documents/obsidian";
#[cfg(not(target_os = "macos"))]
const NOTES: &str = "Documents";

/// Where the server keeps its files.
struct Home {
    data: PathBuf,
    cache: PathBuf,
}

impl Home {
    fn resolve() -> Result<Home, String> {
        if let Some(dir) = std::env::var_os("ASTER_HOME").filter(|d| !d.is_empty()) {
            let data = PathBuf::from(dir);
            return Ok(Home {
                cache: data.join("cache"),
                data,
            });
        }
        let home = user_home()?;
        Ok(Home {
            data: home.join(DATA).join("aster"),
            cache: home.join(CACHE).join("aster"),
        })
    }
}

fn user_home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_string())
}

/// Run the server until Ctrl-C or SIGTERM.
pub async fn run() -> Result<(), String> {
    let fake = std::env::var("ASTER_FAKE").is_ok_and(|v| v == "1");
    let port = match std::env::var("ASTER_PORT") {
        Ok(p) => p
            .parse::<u16>()
            .map_err(|_| format!("ASTER_PORT is not a port: {p}"))?,
        Err(_) => PORT,
    };
    let home = Home::resolve()?;
    let make = |dir: &Path| {
        std::fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))
    };
    make(&home.data)?;
    let dirs = if fake {
        Dirs {
            pages: home.data.join("fake/pages"),
            cache: home.data.join("fake/cache"),
            connections: home.data.join("fake"),
            output: home.data.join("fake-out"),
            open_notes: false,
            ..dirs(&home)?
        }
    } else {
        dirs(&home)?
    };
    if fake {
        make(&dirs.output)?;
        let url = fake_model::start(fake_model::Pace::default())
            .await
            .map_err(|e| format!("can't start the fake model: {e}"))?;
        let conn = Connection {
            url,
            key: "fake".into(),
        };
        for engine in [Engine::Mineru, Engine::Surya, Engine::Chandra] {
            config::save(&dirs.connections.join(engine.spec().file), &conn)
                .map_err(|e| e.to_string())?;
        }
    }

    let app = Arc::new(App::open(&dirs, |c| Client::new(c, Timeouts::default())));

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| format!("can't listen on 127.0.0.1:{port}: {e}"))?;
    let mode = if fake { " (fake model)" } else { "" };
    crate::log!("serving http://localhost:{port}{mode}");
    axum::serve(listener, api::router(app.clone()))
        .with_graceful_shutdown(stopped(app))
        .await
        .map_err(|e| e.to_string())?;
    crate::log!("stopped");
    Ok(())
}

/// Wait for Ctrl-C or SIGTERM, then wind down.
async fn stopped(app: Arc<App>) {
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = term => {}
    }
    crate::log!("stopping");
    app.shutdown();
    // The jobs are saved; a request still running (a connect to a cold
    // server can take minutes) isn't worth waiting for.
    tokio::spawn(async {
        tokio::time::sleep(STOP_GRACE).await;
        crate::log!("stopped (requests still open were dropped)");
        std::process::exit(0);
    });
}

fn default_output(home: &Path) -> PathBuf {
    let vault = home.join(DATA).join("dev.orchid.app/default-vault.json");
    std::fs::read(vault)
        .ok()
        .and_then(|data| serde_json::from_slice::<PathBuf>(&data).ok())
        .filter(|dir| dir.is_absolute() && dir.is_dir())
        .map(|dir| {
            let books = dir.join("Books");
            if books.is_dir() { books } else { dir }
        })
        .unwrap_or_else(|| home.join(NOTES))
}

/// The files of a real run in `home`.
fn dirs(home: &Home) -> Result<Dirs, String> {
    Ok(Dirs {
        data: home.data.clone(),
        pages: home.data.join("pages"),
        cache: home.cache.clone(),
        connections: home.data.clone(),
        pdfium: find_pdfium(),
        output: default_output(&user_home()?),
        open_notes: true,
    })
}

/// The pdfium library: `ASTER_PDFIUM` if set, else the first
/// `resources/pdfium/` library (`pdf::LIBRARY`) found beside the binary (`../resources`
/// from its folder, as in an installed layout), above it (`../../resources`,
/// the repo root when the binary is `target/release/aster`), or in the
/// source tree it was built from.
fn find_pdfium() -> PathBuf {
    if let Some(p) = std::env::var_os("ASTER_PDFIUM").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join(LIBRARY);
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf));
    let mut candidates = Vec::new();
    if let Some(dir) = exe_dir {
        candidates.push(dir.join("..").join(LIBRARY));
        candidates.push(dir.join("../..").join(LIBRARY));
    }
    candidates.push(built.clone());
    first_real(&candidates).unwrap_or(built)
}

/// The first of `candidates` that is a non-empty file.
fn first_real(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdfium_is_the_first_real_file() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty.dylib");
        let real = dir.path().join("real.dylib");
        std::fs::write(&empty, b"").unwrap();
        std::fs::write(&real, b"lib").unwrap();
        let missing = dir.path().join("missing.dylib");
        assert_eq!(
            first_real(&[missing.clone(), empty, real.clone()]),
            Some(real)
        );
        assert_eq!(first_real(&[missing]), None);
    }
}
