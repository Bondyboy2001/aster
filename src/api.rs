//! The HTTP side: the JSON API the UI talks to, its event streams, the
//! figure files and the embedded UI itself.
//!
//! Every route is in `router`; the shapes are those of `docs/design.md`.
//! Only requests from this machine's own pages are served: a `Host` or
//! `Origin` naming anything but localhost is refused, so another website
//! open in the browser can't drive the API (or read it through DNS tricks).

use std::convert::Infallible;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, FromRequest, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use futures_util::Stream;
use serde::Deserialize;
use tower_http::catch_panic::CatchPanicLayer;

use crate::app::{App, Doc, SaveReply, SaveRequest};
use crate::edits::MAX_EDIT;
use crate::engine::{Engine, EngineInfo};
use crate::error::{ApiError, ApiResult, blocking};
use crate::ocr::{FIGURES, OcrPage, OcrStatus};
use crate::settings::SettingsBody;
use crate::web;

/// The largest PDF accepted, in bytes.
const MAX_UPLOAD: usize = 2 << 30;
/// The largest body of a page edit: JSON escapes can make an edit of
/// `MAX_EDIT` bytes up to six times as long.
const MAX_EDIT_BODY: usize = 8 * MAX_EDIT;

type Shared = Arc<App>;

// ---- the shapes the API sends and takes ----

#[derive(Deserialize)]
struct EngineBody {
    engine: Engine,
}

#[derive(Deserialize)]
struct ConnectBody {
    url: String,
    key: String,
}

#[derive(Deserialize)]
struct UploadQuery {
    name: Option<String>,
}

#[derive(Deserialize)]
struct RunBody {
    engine: Option<Engine>,
    pages: Vec<u32>,
    /// Read the pages again even if they are done.
    #[serde(default)]
    again: bool,
}

#[derive(Deserialize)]
struct EditBody {
    md: String,
}

#[derive(Deserialize)]
struct FocusBody {
    page: u32,
    #[serde(default)]
    preview: bool,
}

/// A settings change: only the folder (the engine changes through
/// `/api/engine`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FolderBody {
    output_dir: String,
}

/// `Json`, with a malformed body answered in the API's error shape.
struct JsonBody<T>(T);

impl<T, S> FromRequest<S> for JsonBody<T>
where
    T: serde::de::DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(v)) => Ok(JsonBody(v)),
            Err(e) => Err(ApiError::Invalid(e.body_text())),
        }
    }
}

// ---- the router ----

pub fn router(app: Shared) -> Router {
    let api = Router::new()
        .route("/status", get(status))
        .route("/prewarm", get(warming).put(set_warming))
        .route("/docs/{id}/history/{n}", get(history))
        .route(
            "/docs/{id}/text/{n}",
            put(extract_text).layer(DefaultBodyLimit::max(MAX_EDIT_BODY)),
        )
        .route("/batch", get(batch_list).post(batch))
        .route("/storage", get(storage).delete(clean))
        .route("/docs/{id}/readings/{n}", get(readings))
        .route("/billing", get(crate::billing::summary))
        .route("/benchmark", get(report))
        .route("/benchmark/study", get(study))
        .route("/benchmark/source", get(source))
        .route(
            "/benchmark/grade",
            post(grade).layer(DefaultBodyLimit::max(8 << 20)),
        )
        .route("/docs/{id}/benchmark", post(benchmark))
        .route("/connect", post(connect))
        .route("/settings", get(get_settings).put(put_settings))
        .route("/engine", post(set_engine))
        .route("/engines", get(engines))
        .route(
            "/docs",
            get(list_docs)
                .post(upload)
                .layer(DefaultBodyLimit::max(MAX_UPLOAD)),
        )
        .route("/docs/{id}", delete(delete_doc))
        .route("/docs/{id}/file", get(doc_file))
        .route("/docs/{id}/index", get(page_index))
        .route("/docs/{id}/pages", get(doc_pages))
        .route(
            "/docs/{id}/pages/{n}",
            get(doc_page)
                .put(edit_page)
                .layer(DefaultBodyLimit::max(MAX_EDIT_BODY)),
        )
        .route("/docs/{id}/pages/{n}/edit", delete(drop_edit))
        .route("/docs/{id}/alternative", post(alternative))
        .route("/docs/{id}/choices", get(choices).put(choose))
        .route("/docs/{id}/run", post(run))
        .route("/docs/{id}/focus", post(focus))
        .route("/docs/{id}/stop", post(stop))
        .route("/docs/{id}/events", get(events))
        .route("/docs/{id}/save", post(save_note))
        .fallback(|| async { ApiError::NotFound("no such API".into()) });
    Router::new()
        .route(
            &format!("{FIGURES}/{{key}}/{{settings}}/{{name}}"),
            get(figure),
        )
        .nest("/api", api)
        .fallback(web::serve)
        .with_state(app)
        .layer(middleware::from_fn(local_only))
        .layer(CatchPanicLayer::custom(panicked))
}

fn panicked(_: Box<dyn std::any::Any + Send + 'static>) -> Response {
    ApiError::Internal("something went wrong".into()).into_response()
}

/// Refuse requests that don't come from a page on this machine.
async fn local_only(req: Request, next: Next) -> Response {
    let headers = req.headers();
    let host_ok = headers
        .get(header::HOST)
        .is_none_or(|h| h.to_str().is_ok_and(is_local_host));
    let origin_ok = headers.get(header::ORIGIN).is_none_or(|o| {
        o.to_str().is_ok_and(|o| {
            o.strip_prefix("http://")
                .or_else(|| o.strip_prefix("https://"))
                .is_some_and(is_local_host)
        })
    });
    if host_ok && origin_ok {
        next.run(req).await
    } else {
        let body = serde_json::json!({"kind": "forbidden", "message": format!("only this computer may use {}", crate::APP)});
        (StatusCode::FORBIDDEN, Json(body)).into_response()
    }
}

/// `localhost`, `127.0.0.1` or `[::1]`, with or without a port.
fn is_local_host(host: &str) -> bool {
    let name = if let Some(rest) = host.strip_prefix('[') {
        match rest.split_once(']') {
            Some((name, port)) if port.is_empty() || is_port(port) => name,
            _ => return false,
        }
    } else {
        match host.rsplit_once(':') {
            Some((name, port)) if is_port(port) => name,
            Some(_) => return false,
            None => host,
        }
    };
    name.eq_ignore_ascii_case("localhost") || matches!(name, "127.0.0.1" | "::1")
}

fn is_port(s: &str) -> bool {
    let digits = s.strip_prefix(':').unwrap_or(s);
    !digits.is_empty() && digits.len() <= 5 && digits.bytes().all(|b| b.is_ascii_digit())
}

// ---- the server and settings ----

use crate::ocr::{cache::Storage, queue::Schedule};

#[derive(Deserialize)]
struct Batch {
    ids: Vec<String>,
    schedule: Schedule,
}

async fn batch(
    State(app): State<Shared>,
    JsonBody(body): JsonBody<Batch>,
) -> ApiResult<Json<usize>> {
    blocking(move || app.batch(&body.ids, body.schedule))
        .await
        .map(Json)
}
async fn batch_list(State(app): State<Shared>) -> Json<Vec<(String, Schedule)>> {
    Json(app.ocr.schedules())
}
async fn storage(State(app): State<Shared>) -> ApiResult<Json<Storage>> {
    blocking(move || app.storage(false)).await.map(Json)
}
async fn clean(State(app): State<Shared>) -> ApiResult<Json<Storage>> {
    blocking(move || app.storage(true)).await.map(Json)
}
async fn readings(
    State(app): State<Shared>,
    Path((id, n)): Path<(String, u32)>,
) -> ApiResult<Json<Vec<(Engine, OcrPage)>>> {
    blocking(move || app.readings(&id, n)).await.map(Json)
}

async fn status(State(app): State<Shared>) -> Json<OcrStatus> {
    Json(app.status())
}

async fn connect(
    State(app): State<Shared>,
    JsonBody(body): JsonBody<ConnectBody>,
) -> ApiResult<Json<OcrStatus>> {
    app.connect(&body.url, &body.key).await.map(Json)
}

async fn set_engine(
    State(app): State<Shared>,
    JsonBody(body): JsonBody<EngineBody>,
) -> ApiResult<Json<OcrStatus>> {
    blocking(move || app.use_engine(body.engine))
        .await
        .map(Json)
}

#[derive(Deserialize)]
struct StudyQuery {
    #[serde(default)]
    published: bool,
}

impl StudyQuery {
    fn file(&self, app: &App, name: &str) -> std::path::PathBuf {
        if self.published {
            app.benchmark.with_file_name("published").join(name)
        } else {
            app.study_file(name)
        }
    }
}

async fn study(State(app): State<Shared>, Query(query): Query<StudyQuery>) -> ApiResult<Response> {
    match tokio::fs::read(query.file(&app, "study.json")).await {
        Ok(data) => Ok((
            [
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            data,
        )
            .into_response()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(Json(serde_json::Value::Null).into_response())
        }
        Err(e) => Err(e.into()),
    }
}

async fn grade(JsonBody(items): JsonBody<Vec<serde_json::Value>>) -> ApiResult<Response> {
    use std::{process::Stdio, time::Duration};
    use tokio::{io::AsyncWriteExt, process::Command, time::timeout};
    if items.is_empty()
        || items.len() > 500
        || items.iter().any(|i| {
            [&i["sample"]["reference"], &i["reading"]["md"]]
                .into_iter()
                .any(|s| s.as_str().is_none_or(|v| v.len() > 100_000))
        })
    {
        return Err(ApiError::Invalid("Expected 1–500 page comparisons".into()));
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("benchmark");
    let mut child = Command::new(root.join(".venv/bin/python"))
        .arg(root.join("evaluate.py"))
        .arg("--stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| {
            ApiError::Internal("Install the local evaluator with sh benchmark/setup.sh".into())
        })?;
    let mut input = child.stdin.take().expect("piped stdin");
    input
        .write_all(&serde_json::to_vec(&items).map_err(|e| ApiError::Invalid(e.to_string()))?)
        .await?;
    drop(input);
    let output = timeout(Duration::from_secs(150), child.wait_with_output())
        .await
        .map_err(|_| ApiError::Internal("Scoring timed out".into()))??;
    if !output.status.success() {
        return Err(ApiError::Invalid("Could not score these samples. Check the reference formatting and local evaluator installation.".into()));
    }
    Ok(([(header::CONTENT_TYPE, "application/json")], output.stdout).into_response())
}

async fn report(State(app): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    match tokio::fs::read(&app.benchmark).await {
        Ok(data) => serde_json::from_slice(&data)
            .map(Json)
            .map_err(|e| ApiError::Io(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Json(serde_json::Value::Null)),
        Err(e) => Err(e.into()),
    }
}

#[derive(Deserialize)]
struct Sample {
    engine: Engine,
    pages: Vec<u32>,
}

async fn benchmark(
    State(app): State<Shared>,
    Path(id): Path<String>,
    JsonBody(sample): JsonBody<Sample>,
) -> ApiResult<Response> {
    use tokio::time::{Duration, sleep, timeout};
    let stop = app.stopping();
    let (dir, runner, id) = blocking(move || {
        let dir = tempfile::tempdir()?;
        let (runner, id) = app.benchmark_runner(sample.engine, dir.path(), &id, &sample.pages)?;
        runner.start(&id, &sample.pages, false)?;
        Ok((dir, runner, id))
    })
    .await?;
    let wait = async {
        while runner.job(&id).is_some_and(|j| j.running) {
            if let OcrStatus::Unreachable {
                message,
                refused: true,
            } = runner.status()
            {
                return Err(ApiError::Unreachable(message));
            }
            sleep(Duration::from_millis(300)).await;
        }
        Ok(())
    };
    tokio::select! {
        _ = stop.cancelled() => return Err(ApiError::Unreachable("Server stopped".into())),
        result = timeout(Duration::from_secs(900), wait) => {
            result.map_err(|_| ApiError::Unreachable("Benchmark timed out".into()))??;
        }
    }
    blocking(move || {
        let pages = runner.pages(&id)?;
        runner.shutdown();
        drop(dir);
        let (warm, retries) = runner.benchmark_stats();
        Ok((
            [
                ("x-warmup-ms", warm.to_string()),
                ("x-retries", retries.to_string()),
            ],
            Json(pages),
        )
            .into_response())
    })
    .await
}

async fn engines(State(app): State<Shared>) -> ApiResult<Json<Vec<EngineInfo>>> {
    blocking(move || Ok(app.engines())).await.map(Json)
}

async fn get_settings(State(app): State<Shared>) -> Json<SettingsBody> {
    Json(app.settings())
}

async fn put_settings(
    State(app): State<Shared>,
    JsonBody(body): JsonBody<FolderBody>,
) -> ApiResult<Json<SettingsBody>> {
    blocking(move || app.choose_folder(&body.output_dir))
        .await
        .map(Json)
}

// ---- documents ----

async fn list_docs(State(app): State<Shared>) -> ApiResult<Json<Vec<Doc>>> {
    blocking(move || Ok(app.list())).await.map(Json)
}

async fn upload(
    State(app): State<Shared>,
    Query(q): Query<UploadQuery>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Json<Doc>> {
    // Only a PDF upload: also keeps other websites out, as a browser asks
    // first (a CORS preflight, never answered) before sending this type.
    let kind = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    if !kind.eq_ignore_ascii_case("application/pdf")
        && !kind.eq_ignore_ascii_case("application/octet-stream")
    {
        return Err(ApiError::Invalid("send the PDF as application/pdf".into()));
    }
    let name = q.name.unwrap_or_default();
    blocking(move || app.add(&name, &bytes)).await.map(Json)
}

async fn delete_doc(State(app): State<Shared>, Path(id): Path<String>) -> ApiResult<StatusCode> {
    blocking(move || app.delete(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn doc_file(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    pdf_response(app.pdf(&id)?, headers).await
}

async fn source(
    State(app): State<Shared>,
    Query(query): Query<StudyQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    pdf_response(query.file(&app, "source.pdf"), headers).await
}

async fn pdf_response(path: std::path::PathBuf, headers: HeaderMap) -> ApiResult<Response> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut file = tokio::fs::File::open(path).await?;
    let len = file.metadata().await?.len();
    let cache = HeaderValue::from_static("private, max-age=31536000, immutable");
    let pdf = HeaderValue::from_static("application/pdf");
    let accept_ranges = HeaderValue::from_static("bytes");

    if let Some(range_hdr) = headers.get(header::RANGE).and_then(|v| v.to_str().ok())
        && let Some(spec) = range_hdr.strip_prefix("bytes=")
        && !spec.contains(',')
        && let Some((a, b)) = spec.split_once('-')
    {
        let parsed = if a.is_empty() {
            b.parse::<u64>()
                .ok()
                .filter(|&n| n > 0 && len > 0)
                .map(|n| (len.saturating_sub(n), len - 1))
        } else {
            a.parse::<u64>().ok().and_then(|start| {
                let end = if b.is_empty() {
                    len.checked_sub(1)?
                } else {
                    b.parse::<u64>().ok()?.min(len.checked_sub(1)?)
                };
                (start <= end).then_some((start, end))
            })
        };
        let Some((start, end)) = parsed else {
            return Ok((
                StatusCode::RANGE_NOT_SATISFIABLE,
                [
                    (header::CONTENT_RANGE, format!("bytes */{len}")),
                    (header::ACCEPT_RANGES, "bytes".to_string()),
                ],
            )
                .into_response());
        };
        let take = end - start + 1;
        file.seek(std::io::SeekFrom::Start(start)).await?;
        let body = Body::from_stream(tokio_util::io::ReaderStream::with_capacity(
            file.take(take),
            64 * 1024,
        ));
        let content_range = HeaderValue::from_str(&format!("bytes {start}-{end}/{len}"))
            .unwrap_or_else(|_| HeaderValue::from_static("bytes 0-0/0"));
        return Ok((
            StatusCode::PARTIAL_CONTENT,
            [
                (header::CONTENT_TYPE, pdf),
                (header::CONTENT_LENGTH, HeaderValue::from(take)),
                (header::CONTENT_RANGE, content_range),
                (header::ACCEPT_RANGES, accept_ranges),
                (header::CACHE_CONTROL, cache),
            ],
            body,
        )
            .into_response());
    }

    let body = Body::from_stream(tokio_util::io::ReaderStream::with_capacity(file, 64 * 1024));
    Ok((
        [
            (header::CONTENT_TYPE, pdf),
            (header::CONTENT_LENGTH, HeaderValue::from(len)),
            (header::ACCEPT_RANGES, accept_ranges),
            // Stored by content: the bytes under an id never change.
            (header::CACHE_CONTROL, cache),
        ],
        body,
    )
        .into_response())
}

async fn page_index(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> ApiResult<Json<crate::app::PageIndex>> {
    blocking(move || app.page_index(&id)).await.map(Json)
}

#[derive(Deserialize)]
struct PageQuery {
    from: Option<u32>,
    to: Option<u32>,
}

async fn doc_pages(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<PageQuery>,
) -> ApiResult<Json<Vec<OcrPage>>> {
    let range = match (q.from, q.to) {
        (Some(from), Some(to)) => Some((from, to)),
        (None, None) => None,
        _ => return Err(ApiError::Invalid("both range bounds are required".into())),
    };
    blocking(move || app.pages(&id, range)).await.map(Json)
}

fn page_number(n: &str) -> ApiResult<u32> {
    n.parse()
        .map_err(|_| ApiError::NotFound(format!("page {n}")))
}

async fn doc_page(
    State(app): State<Shared>,
    Path((id, n)): Path<(String, String)>,
) -> ApiResult<Json<Option<OcrPage>>> {
    let n = page_number(&n)?;
    blocking(move || app.page(&id, n)).await.map(Json)
}

async fn warming(State(app): State<Shared>) -> Json<(bool, bool)> {
    Json(app.warming())
}
async fn set_warming(
    State(app): State<Shared>,
    JsonBody(enabled): JsonBody<bool>,
) -> ApiResult<Json<(bool, bool)>> {
    blocking(move || app.set_warming(enabled)).await.map(Json)
}
async fn history(
    State(app): State<Shared>,
    Path((id, n)): Path<(String, String)>,
) -> ApiResult<Json<Vec<crate::app::Version>>> {
    let n = page_number(&n)?;
    blocking(move || app.history(&id, n)).await.map(Json)
}
async fn extract_text(
    State(app): State<Shared>,
    Path((id, n)): Path<(String, String)>,
    JsonBody(body): JsonBody<EditBody>,
) -> ApiResult<Json<OcrPage>> {
    let n = page_number(&n)?;
    blocking(move || app.extract(&id, n, &body.md))
        .await
        .map(Json)
}

async fn edit_page(
    State(app): State<Shared>,
    Path((id, n)): Path<(String, String)>,
    JsonBody(body): JsonBody<EditBody>,
) -> ApiResult<Json<OcrPage>> {
    let n = page_number(&n)?;
    blocking(move || app.edit(&id, n, &body.md)).await.map(Json)
}

async fn drop_edit(
    State(app): State<Shared>,
    Path((id, n)): Path<(String, String)>,
) -> ApiResult<Json<OcrPage>> {
    let n = page_number(&n)?;
    blocking(move || app.drop_edit(&id, n)).await.map(Json)
}

// ---- jobs ----

async fn run(
    State(app): State<Shared>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<RunBody>,
) -> ApiResult<StatusCode> {
    blocking(move || app.run(&id, &body.pages, body.again, body.engine)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn focus(
    State(app): State<Shared>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<FocusBody>,
) -> ApiResult<StatusCode> {
    blocking(move || app.focus(&id, body.page, body.preview)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn stop(State(app): State<Shared>, Path(id): Path<String>) -> ApiResult<StatusCode> {
    blocking(move || app.stop(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn events(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let stopping = app.stopping();
    let events = blocking(move || app.events(&id)).await?;
    let stream =
        futures_util::stream::unfold((events, stopping), |(mut events, stopping)| async move {
            let event = tokio::select! {
                biased;
                () = stopping.cancelled() => None,
                e = events.next() => e,
            }?;
            let event = Event::default()
                .event("ocr")
                .json_data(&event)
                .unwrap_or_else(|_| Event::default().comment("unserialisable event"));
            Some((Ok(event), (events, stopping)))
        });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

// ---- figures and saving ----

async fn figure(
    State(app): State<Shared>,
    Path((key, settings, name)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let file = app
        .figure(&key, &settings, &name)
        .ok_or_else(|| ApiError::NotFound("no such figure".into()))?;
    // A page read again replaces its figures under the same name, so the
    // browser asks each time; the tag (size and time written) says whether
    // its copy still holds.
    let meta = tokio::fs::metadata(&file).await?;
    if !meta.is_file() {
        return Err(ApiError::NotFound("no such figure".into()));
    }
    let written = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let tag = format!("\"{:x}-{written:x}\"", meta.len());
    let fresh = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == tag));
    let cache = [
        (header::ETAG, tag.clone()),
        (header::CACHE_CONTROL, "private, no-cache".to_string()),
    ];
    if fresh {
        return Ok((StatusCode::NOT_MODIFIED, cache).into_response());
    }
    let bytes = tokio::fs::read(file).await?;
    Ok((
        [(header::CONTENT_TYPE, "image/png".to_string())],
        cache,
        bytes,
    )
        .into_response())
}

async fn save_note(
    State(app): State<Shared>,
    Path(id): Path<String>,
    JsonBody(req): JsonBody<SaveRequest>,
) -> ApiResult<Json<SaveReply>> {
    blocking(move || app.save(&id, req)).await.map(Json)
}

#[derive(Deserialize)]
struct Alternative {
    page: u32,
    engine: Engine,
    region: Option<[u32; 4]>,
}

async fn alternative(
    State(app): State<Shared>,
    Path(id): Path<String>,
    JsonBody(req): JsonBody<Alternative>,
) -> ApiResult<Json<OcrPage>> {
    app.alternative(&id, req.page, req.engine, req.region)
        .await
        .map(Json)
}
#[derive(Deserialize)]
struct Choice {
    page: u32,
    engine: Engine,
    base: Engine,
}

async fn choose(
    State(app): State<Shared>,
    Path(id): Path<String>,
    JsonBody(req): JsonBody<Choice>,
) -> ApiResult<Json<OcrPage>> {
    blocking(move || app.choose(&id, req.page, req.engine, req.base))
        .await
        .map(Json)
}
async fn choices(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> ApiResult<Json<std::collections::BTreeMap<u32, Engine>>> {
    blocking(move || app.choices(&id)).await.map(Json)
}

#[cfg(test)]
mod tests;
