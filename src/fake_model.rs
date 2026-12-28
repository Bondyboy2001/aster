//! A stand-in for the OCR server, for trying the UI without Modal
//! (`ASTER_FAKE=1`).
//!
//! It runs inside the app, on a loopback port of its own, and speaks just
//! enough of the real server's API: `/health` (slow the first time, like a
//! cold start), `/v1/models`, and `/v1/chat/completions`, which streams one of
//! the recorded grounding answers in `cloud/fixtures` (pages 1, 2, 3 in turn)
//! a few characters at a time. It never touches the network.

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::stream;

/// The model the fake lists itself as.
const MODEL: &str = "aster-fake";

/// The real model's recorded answers, one per page of
/// `cloud/fixtures/maths-3p.pdf`.
pub const ANSWERS: [&str; 3] = [
    include_str!("../cloud/fixtures/cloud_grounding_p1.txt"),
    include_str!("../cloud/fixtures/cloud_grounding_p2.txt"),
    include_str!("../cloud/fixtures/cloud_grounding_p3.txt"),
];

#[derive(Clone, Copy)]
pub struct Pace {
    /// The first `/health` waits this long (a cold start).
    pub cold: Duration,
    /// Characters per streamed event.
    pub piece: usize,
    /// The pause between events.
    pub gap: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Pace {
            cold: Duration::from_millis(1500),
            piece: 24,
            gap: Duration::from_millis(12),
        }
    }
}

struct Fake {
    pace: Pace,
    warm: AtomicBool,
    pages: AtomicUsize,
}

/// Start the fake on a free loopback port; gives its URL.
pub async fn start(pace: Pace) -> std::io::Result<String> {
    let fake = Arc::new(Fake {
        pace,
        warm: AtomicBool::new(false),
        pages: AtomicUsize::new(0),
    });
    let app = Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(chat))
        .layer(axum::extract::DefaultBodyLimit::max(32 << 20))
        .with_state(fake);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(url)
}

async fn health(axum::extract::State(fake): axum::extract::State<Arc<Fake>>) -> &'static str {
    if !fake.warm.swap(true, Ordering::SeqCst) {
        tokio::time::sleep(fake.pace.cold).await;
    }
    "ok"
}

async fn models() -> impl IntoResponse {
    axum::Json(serde_json::json!({"object": "list", "data": [{"id": MODEL, "object": "model"}]}))
}

async fn chat(
    axum::extract::State(fake): axum::extract::State<Arc<Fake>>,
    axum::Json(request): axum::Json<serde_json::Value>,
) -> Response {
    let n = fake.pages.fetch_add(1, Ordering::SeqCst);
    let answer = match request["model"].as_str() {
        Some(crate::ocr::datalab::SURYA_MODEL) => {
            r#"<div data-bbox="20 20 900 100" data-label="Text"><p>Surya example.</p></div>"#
        }
        Some(crate::ocr::datalab::CHANDRA_MODEL) => {
            r#"<div data-bbox="20 20 900 100" data-label="Text"><p>Chandra example.</p></div>"#
        }
        _ => ANSWERS[n % ANSWERS.len()],
    };
    let chars: Vec<char> = answer.chars().collect();
    let pieces: Vec<String> = chars
        .chunks(fake.pace.piece.max(1))
        .map(|c| c.iter().collect())
        .collect();
    let count = pieces.len();
    let gap = fake.pace.gap;
    let mut events: Vec<String> = pieces
        .into_iter()
        .map(|text| {
            let delta = serde_json::json!({"choices": [{"index": 0, "delta": {"content": text}, "finish_reason": null}]});
            format!("data: {delta}\n\n")
        })
        .collect();
    let end = serde_json::json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
        "usage": {"completion_tokens": count}});
    events.push(format!("data: {end}\n\n"));
    events.push("data: [DONE]\n\n".to_string());
    let body = stream::unfold(events.into_iter(), move |mut rest| async move {
        let next = rest.next()?;
        tokio::time::sleep(gap).await;
        Some((Ok::<_, Infallible>(Bytes::from(next)), rest))
    });
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        Body::from_stream(body),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::client::{Client, Timeouts};
    use crate::ocr::config::Connection;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn streams_a_recorded_page_through_the_real_client() {
        let pace = Pace {
            cold: Duration::from_millis(50),
            piece: 500,
            gap: Duration::ZERO,
        };
        let url = start(pace).await.unwrap();
        let client = Client::new(
            Connection {
                url,
                key: "fake".into(),
            },
            Timeouts::default(),
        );
        let never = CancellationToken::new();
        client.health(&never).await.unwrap();
        client.check().await.unwrap();
        let mut text = String::new();
        let done = client
            .ocr(b"png", MODEL, |t| text.push_str(t), &never)
            .await
            .unwrap();
        assert_eq!(text, ANSWERS[0]);
        assert!(!done.hit_max_tokens);
        let mut second = String::new();
        client
            .ocr(b"png", MODEL, |t| second.push_str(t), &never)
            .await
            .unwrap();
        assert_eq!(second, ANSWERS[1]);
    }
}
