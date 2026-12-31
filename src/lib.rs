//! Aster: turns PDF pages into markdown notes with OCR models on your own graphics card,
//! from a small web app at http://localhost:7070.
//!
//! `server` starts everything; `api` is the HTTP side and `web` the UI it
//! serves; `app` holds the stores and the reader's workflows; `ocr` does the
//! work (rendering, the model client, post-processing, the cache, the job
//! queue); `engine` is the table of engines that read pages and `engines`
//! switches between them; `docs`, `edits`,
//! `settings` and `save` are the uploaded PDFs, the user's edits of pages, the
//! user's settings and the saved notes. `fake_model` stands in for the OCR
//! server when `ASTER_FAKE=1`.

/// The app's name, as the people using it see it.
pub const APP: &str = "Aster";

/// `eprintln!` with the binary's name in front, so each log line says who
/// wrote it.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        eprintln!("{}: {}", env!("CARGO_PKG_NAME"), format_args!($($arg)*))
    };
}

mod api;
mod app;
mod docs;
mod edits;
mod engine;
mod engines;
mod error;
mod fake_model;
mod files;
pub mod ocr;
mod save;
pub mod server;
mod settings;
mod web;
mod wire;

/// Whether `s` is `len` lowercase hex characters, as the app's ids, page keys
/// and settings hashes are.
fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
