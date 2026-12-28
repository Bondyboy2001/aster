//! Zero-buffering streaming passthrough proxy for Modal vLLM / SGLang containers.
//!
//! Replaces `python3 /root/adapter.py --proxy <model>` with a single native binary:
//!   GET  /health               -> 200 {} once upstream GET {VLLM_URL}/models is 2xx, else 503
//!   GET  /v1/models            -> Bearer auth, returns the served model id
//!   POST /v1/chat/completions  -> Bearer auth, optional PROXY_EXTRA_BODY_JSON merge,
//!                                 zero-buffering streaming passthrough to {VLLM_URL}/chat/completions

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Map, Value, json};

mod indra;
mod ocria;

/// 64 MiB max request body (large base64 page PNGs).
const MAX_BODY: usize = 64 * 1024 * 1024;

#[derive(Clone)]
struct AppState {
    model: String,
    upstream: String,
    expected_auth: String,
    extra_body: Option<Arc<Map<String, Value>>>,
    up: Arc<AtomicBool>,
    health_http: reqwest::Client,
    stream_http: reqwest::Client,
}

impl AppState {
    fn new(
        model: String,
        upstream: String,
        key: String,
        extra_body: Option<Map<String, Value>>,
    ) -> Self {
        let health_http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .expect("health http client");
        let stream_http = reqwest::Client::builder()
            .no_proxy()
            .pool_max_idle_per_host(64)
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(600))
            .build()
            .expect("stream http client");
        Self {
            model,
            upstream: upstream.trim_end_matches('/').to_string(),
            expected_auth: format!("Bearer {key}"),
            extra_body: extra_body.map(Arc::new),
            up: Arc::new(AtomicBool::new(false)),
            health_http,
            stream_http,
        }
    }

    fn authorized(&self, headers: &HeaderMap) -> bool {
        let Some(given) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        else {
            return false;
        };
        ct_eq(given.as_bytes(), self.expected_auth.as_bytes())
    }
}

/// Constant-time byte slice equality.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn error_response(code: StatusCode, message: impl Into<String>) -> Response {
    let body = json!({
        "error": {
            "message": message.into(),
            "code": code.as_u16(),
        }
    });
    (code, Json(body)).into_response()
}

async fn health(State(st): State<AppState>) -> Response {
    if !st.up.load(Ordering::Acquire) {
        let url = format!("{}/models", st.upstream);
        if let Ok(resp) = st.health_http.get(&url).send().await
            && resp.status().is_success()
        {
            st.up.store(true, Ordering::Release);
        }
    }
    if st.up.load(Ordering::Acquire) {
        (StatusCode::OK, Json(json!({}))).into_response()
    } else {
        error_response(StatusCode::SERVICE_UNAVAILABLE, "loading the model")
    }
}

async fn models(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !st.authorized(&headers) {
        return error_response(StatusCode::UNAUTHORIZED, "the key was refused");
    }
    Json(json!({
        "object": "list",
        "data": [{ "id": st.model, "object": "model" }],
    }))
    .into_response()
}

async fn completions(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if !st.authorized(&headers) {
        return error_response(StatusCode::UNAUTHORIZED, "the key was refused");
    }
    let payload: Vec<u8> = if let Some(extra) = &st.extra_body {
        match serde_json::from_slice::<Value>(&body) {
            Ok(Value::Object(mut obj)) => {
                for (k, v) in extra.iter() {
                    obj.insert(k.clone(), v.clone());
                }
                match serde_json::to_vec(&Value::Object(obj)) {
                    Ok(buf) => buf,
                    Err(e) => return error_response(StatusCode::BAD_REQUEST, e.to_string()),
                }
            }
            Ok(_) => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "the request body must be a JSON object",
                );
            }
            Err(e) => return error_response(StatusCode::BAD_REQUEST, e.to_string()),
        }
    } else {
        body.to_vec()
    };

    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json");
    let url = format!("{}/chat/completions", st.upstream);
    let upstream = match st
        .stream_http
        .post(&url)
        .header(header::CONTENT_TYPE, content_type)
        .body(payload)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(e) => return error_response(StatusCode::BAD_GATEWAY, format!("upstream error: {e}")),
    };

    let status =
        StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let resp_ct = upstream
        .headers()
        .get(header::CONTENT_TYPE)
        .cloned()
        .unwrap_or_else(|| HeaderValue::from_static("text/event-stream"));

    let stream = upstream.bytes_stream();
    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = status;
    resp.headers_mut().insert(header::CONTENT_TYPE, resp_ct);
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    resp
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(completions))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(state)
}

fn ground(engine: &str) -> Result<(), Box<dyn std::error::Error>> {
    let input = io::stdin().lock();
    let blocks = match engine {
        "indra" => indra::grounded(&serde_json::from_reader(input)?),
        "ocria" => {
            let data: Value = serde_json::from_reader(input)?;
            let page = data["pages"].get(0).ok_or("LiteParse read no page")?;
            ocria::grounded(page)
        }
        _ => return Err(format!("unknown grounding engine: {engine}").into()),
    };
    serde_json::to_writer(io::stdout().lock(), &blocks)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [flag, engine] if flag == "--ground" => ground(engine),
        [flag, model] if flag == "--proxy" => {
            serve(model.clone());
            Ok(())
        }
        [model] if !model.starts_with('-') => {
            serve(model.clone());
            Ok(())
        }
        _ => Err("usage: aster-proxy [--proxy] <model> or --ground <ocria|indra>".into()),
    }
}

#[tokio::main]
async fn serve(model: String) {
    let key = std::env::var("ORCHID_OCR_KEY").unwrap_or_default();
    if key.is_empty() {
        eprintln!("proxy: ORCHID_OCR_KEY is not set");
        std::process::exit(1);
    }

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8000);
    let upstream =
        std::env::var("VLLM_URL").unwrap_or_else(|_| "http://127.0.0.1:8080/v1".to_string());
    let extra_body = match std::env::var("PROXY_EXTRA_BODY_JSON") {
        Ok(raw) if !raw.trim().is_empty() => match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Object(map)) => Some(map),
            Ok(_) => {
                eprintln!("proxy: PROXY_EXTRA_BODY_JSON must be a JSON object");
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!("proxy: invalid PROXY_EXTRA_BODY_JSON: {e}");
                std::process::exit(1);
            }
        },
        _ => None,
    };

    let app = router(AppState::new(model, upstream, key, extra_body));
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("bind proxy port");
    axum::serve(listener, app).await.expect("serve proxy");
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn read_json(resp: Response) -> Value {
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn health_models_and_auth() {
        let app = router(AppState::new(
            "org/model".into(),
            "http://127.0.0.1:1/v1".into(),
            "secret".into(),
            None,
        ));

        let r = app
            .clone()
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);

        let r = app
            .clone()
            .oneshot(Request::get("/v1/models").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

        let r = app
            .clone()
            .oneshot(
                Request::get("/v1/models")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let v = read_json(r).await;
        assert_eq!(v["data"][0]["id"], "org/model");
    }

    #[tokio::test]
    async fn streams_and_merges_extra_body() {
        let upstream_router = Router::new()
            .route("/v1/models", get(|| async { Json(json!({"data": []})) }))
            .route(
                "/v1/chat/completions",
                post(|Json(body): Json<Value>| async move {
                    let s = format!("data: {}\n\ndata: [DONE]\n\n", body);
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        s,
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, upstream_router).await.unwrap();
        });

        let mut extra = Map::new();
        extra.insert("skip_special_tokens".into(), Value::Bool(false));
        let app = router(AppState::new(
            "org/model".into(),
            format!("http://{addr}/v1"),
            "secret".into(),
            Some(extra),
        ));

        let r = app
            .clone()
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        let r = app
            .clone()
            .oneshot(
                Request::post("/v1/chat/completions")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"model":"org/model","stream":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let text =
            String::from_utf8(r.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
        assert!(text.contains(r#""skip_special_tokens":false"#));
        assert!(text.contains("data: [DONE]"));
    }
}
