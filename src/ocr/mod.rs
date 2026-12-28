//! OCR: turning PDF pages into markdown with a cloud model.
//!
//! The pieces (rendering, the model client, post-processing, the page cache
//! and the job queue) live in their own modules; `Ocr` (in `runner`) ties
//! them into background jobs owned by the server, which browser tabs attach
//! to (one event stream per document) and detach from without affecting the
//! work.

pub mod cache;
pub mod client;
pub mod config;
pub mod datalab;
#[cfg(test)]
pub(crate) mod fake;
pub mod indent;
pub mod maths;
pub mod misread;
pub mod pdf;
mod pdf_lazy;
pub mod post;
pub mod queue;
pub(crate) mod runner;
pub mod unlimited;
pub mod xiaomi;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub use runner::{Ocr, OcrPaths, Subscription};

// ---- the settings every page is OCR'd with (the cache is keyed by them) ----

/// The prompt sent with each page: grounding mode, which gives figure boxes.
pub const PROMPT: &str = "grounding";

fn page_prompt(model: &str) -> &'static str {
    use crate::engine::Engine;
    if model == Engine::Glm.spec().model {
        "Text Recognition:"
    } else if model == Engine::Nanonets.spec().model {
        "Transcribe this page in natural reading order. Return Markdown with HTML tables, LaTeX equations and short descriptions for images."
    } else {
        PROMPT
    }
}

/// The longest side of a page image sent to the model, in pixels.
pub const MAX_SIDE: u32 = 2048;
/// The model's token budget per page.
pub const MAX_TOKENS: u32 = 6144;
/// Sampling for a page read again, so it can come out differently (every
/// first reading is at 0). Not part of the cache key: the new reading
/// replaces the old.
pub const AGAIN_TEMPERATURE: f32 = 0.2;

/// Where cached figures are served: `<FIGURES>/<key>/<settings>/figN.png`.
pub const FIGURES: &str = "/api/figures";

/// Whether `s` is a settings hash (as `settings_hash` makes them).
pub fn is_settings_hash(s: &str) -> bool {
    crate::is_hex(s, 16)
}

/// The settings hash that names a page's cache entry: 16 hex characters, over
/// the model and the settings above.
pub fn settings_hash(model: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    for part in [model.as_bytes(), page_prompt(model).as_bytes()] {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    hasher.update(&MAX_SIDE.to_le_bytes());
    hasher.update(&MAX_TOKENS.to_le_bytes());
    hasher.finalize().to_hex()[..16].to_string()
}

/// Whether the OCR server can be used. Never carries the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum OcrStatus {
    /// No connection file.
    NotConnected,
    Connected,
    /// The server is starting (a cold start takes minutes).
    Warming,
    Unreachable {
        message: String,
        /// The key was refused or the address is wrong: nothing is sent
        /// until the next connect or Run.
        refused: bool,
    },
}

/// Where one grounding block of a page went: lines `line..end` of the page's
/// markdown (split on `\n`, 0-based, the end left out) came from the block the
/// model placed at `box`, `[x1, y1, x2, y2]` on a 0 to 1000 scale of the page
/// image (x to the right, y down).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct BlockBox {
    pub line: u32,
    pub end: u32,
    pub r#box: [u32; 4],
}

/// One page's result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OcrPage {
    pub page: u32,
    /// The markdown; figures are `![alt](figN.png)`, relative to `fig_base`.
    pub md: String,
    /// Where the page's figures are served: `/api/figures/<key>/<settings>/`.
    pub fig_base: String,
    /// How long the model took, in milliseconds.
    pub ms: u32,
    /// Completion tokens reported by the model (0 when unknown).
    pub tokens: u32,
    /// The model ran away or out of tokens, so the page may be incomplete.
    pub truncated: bool,
    /// Where each block's lines came from on the page; none for a page done
    /// without grounding, cached before boxes were kept, or edited.
    pub boxes: Vec<BlockBox>,
    /// `md` is the user's edit, not the model's.
    pub edited: bool,
    /// The engine that produced this page, if known (not set for PDF text).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub engine: Option<crate::engine::Engine>,
}

/// What a job streams to its subscribers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OcrEvent {
    /// Sent once, when a subscriber attaches: where every page stands.
    State {
        total: u32,
        done: Vec<u32>,
        pending: Vec<u32>,
        running: Vec<u32>,
        failed: Vec<(u32, String)>,
    },
    /// The server is starting; pages wait for it.
    Warming,
    Started {
        page: u32,
    },
    /// More of a running page's text (raw model output).
    Tokens {
        page: u32,
        text: String,
    },
    PageDone {
        page: OcrPage,
    },
    PageFailed {
        page: u32,
        message: String,
    },
    /// The job has nothing left to do (or was stopped).
    Finished,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_model_has_its_own_settings_hash() {
        let a = settings_hash("model one");
        assert_eq!(a.len(), 16);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, settings_hash("model two"));
        assert_eq!(a, settings_hash("model one"));
    }

    #[test]
    fn json_shapes_match_the_api_contract() {
        let status = OcrStatus::Unreachable {
            message: "down".into(),
            refused: true,
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({"state": "unreachable", "message": "down", "refused": true})
        );
        assert_eq!(
            serde_json::to_value(OcrStatus::NotConnected).unwrap(),
            serde_json::json!({"state": "notConnected"})
        );
        let page = OcrPage {
            page: 2,
            md: "x".into(),
            fig_base: "/api/figures/k/s/".into(),
            ms: 5,
            tokens: 12,
            truncated: false,
            boxes: vec![BlockBox {
                line: 0,
                end: 1,
                r#box: [1, 2, 3, 4],
            }],
            edited: false,
            engine: None,
        };
        assert_eq!(
            serde_json::to_value(OcrEvent::PageDone { page }).unwrap(),
            serde_json::json!({"kind": "pageDone", "page": {
                "page": 2, "md": "x", "figBase": "/api/figures/k/s/", "ms": 5, "tokens": 12, "truncated": false,
                "boxes": [{"line": 0, "end": 1, "box": [1, 2, 3, 4]}], "edited": false
            }})
        );
        assert_eq!(
            serde_json::to_value(OcrEvent::State {
                total: 2,
                done: vec![1],
                pending: vec![],
                running: vec![2],
                failed: vec![(3, "bad".into())],
            })
            .unwrap(),
            serde_json::json!({"kind": "state", "total": 2, "done": [1], "pending": [],
                "running": [2], "failed": [[3, "bad"]]})
        );
    }
}
