//! Talking to the OCR model: an OpenAI-compatible chat endpoint (vLLM on Modal).
//!
//! `Client::ocr` sends one page image and streams the markdown back token by
//! token. It tries once: a page the network lost is the runner's to send
//! again (behind a warm-up, a few times).

use std::fmt;
use std::future::Future;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Serialize;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::config::Connection;
use super::{MAX_TOKENS, PROMPT, datalab, unlimited, xiaomi};

/// How long to wait at each stage of a request.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    /// Opening the connection.
    pub connect: Duration,
    /// From sending the request to the first token. Long, because a cold
    /// server has to start and load the model first.
    pub first_token: Duration,
    /// Between one token and the next, once text is flowing.
    pub idle: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            connect: Duration::from_secs(30),
            first_token: Duration::from_secs(900),
            idle: Duration::from_secs(120),
        }
    }
}

/// How one page went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finish {
    /// Tokens the model produced.
    pub tokens: u32,
    /// The model stopped because it ran out of its token budget, so the page's
    /// text is probably cut short.
    pub hit_max_tokens: bool,
    /// How long the request took, in milliseconds.
    pub ms: u32,
}

/// Why a request failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    /// The server refused the key (401 or 403).
    Unauthorized,
    /// No such endpoint (404): the URL is wrong.
    NotFound,
    /// The server took too long to answer or went quiet.
    Timeout,
    /// The connection failed or dropped.
    Network(String),
    /// The server answered with an error status.
    Server(u16, String),
    Cancelled,
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::Unauthorized => write!(f, "the OCR server rejected the key"),
            ClientError::NotFound => write!(f, "the OCR server has no such address"),
            ClientError::Timeout => write!(f, "the OCR server took too long to answer"),
            ClientError::Network(m) => write!(f, "can't reach the OCR server: {m}"),
            ClientError::Server(code, m) => write!(f, "the OCR server failed ({code}): {m}"),
            ClientError::Cancelled => write!(f, "cancelled"),
        }
    }
}

impl std::error::Error for ClientError {}

impl ClientError {
    /// The key was refused or the address is wrong: nothing will work until
    /// the connection changes.
    pub fn is_refusal(&self) -> bool {
        matches!(self, ClientError::Unauthorized | ClientError::NotFound)
    }

    /// The network or a busy, restarting server lost the request: it may
    /// well work if sent again.
    pub fn is_loss(&self) -> bool {
        match self {
            ClientError::Timeout | ClientError::Network(_) => true,
            ClientError::Server(code, _) => matches!(*code, 408 | 429 | 500..),
            ClientError::Unauthorized | ClientError::NotFound | ClientError::Cancelled => false,
        }
    }
}

/// The pause between health checks of a server on this Mac, which is up a
/// second or so after it starts.
const LOCAL_HEALTH_PAUSE: Duration = Duration::from_millis(100);
/// The pause between health checks of a cloud server. Modal holds a request
/// while the container starts, then the adapter answers 503 until the model
/// has loaded; a short pause starts the pages soon after it has.
const CLOUD_HEALTH_PAUSE: Duration = Duration::from_millis(250);
/// A model loads well within this; a cloud server still failing after it is
/// broken rather than starting, so it is asked only every `CLOUD_SLOW_PAUSE`.
const CLOUD_FAST_FOR: Duration = Duration::from_secs(180);
const CLOUD_SLOW_PAUSE: Duration = Duration::from_secs(2);

/// The longest an error response's body is waited for.
const ERROR_BODY: Duration = Duration::from_secs(10);

/// The share of likely tokens sampled from when the temperature is above 0.
const TOP_P: f32 = 0.9;

/// A connection to the OCR server.
#[derive(Debug, Clone)]
pub struct Client {
    retries: Arc<AtomicU32>,
    conn: Connection,
    timeouts: Timeouts,
    http: reqwest::Client,
    uploads: Arc<tokio::sync::Mutex<Instant>>,
    pending_headers: Arc<tokio::sync::Semaphore>,
    /// 0 reads a page the same way every time; above it, a page read again
    /// can come out differently.
    temperature: f32,
}

impl Client {
    pub(super) fn record_retry(&self) {
        self.retries.fetch_add(1, Ordering::Relaxed);
        if std::env::var_os("ASTER_BENCH_TRACE").is_some() {
            crate::log!("benchmark retry");
        }
    }

    pub(super) fn retries(&self) -> u32 {
        self.retries.load(Ordering::Relaxed)
    }

    pub fn new(c: Connection, timeouts: Timeouts) -> Client {
        // No overall request timeout: a page can legitimately stream for a
        // long time. The first-token and idle limits are enforced by hand.
        let http = reqwest::Client::builder()
            .connect_timeout(timeouts.connect)
            .pool_max_idle_per_host(64)
            .build()
            .unwrap_or_default();
        Client {
            retries: Arc::default(),
            conn: c,
            timeouts,
            http,
            uploads: Arc::new(tokio::sync::Mutex::new(Instant::now())),
            pending_headers: Arc::new(tokio::sync::Semaphore::new(16)),
            temperature: 0.0,
        }
    }

    /// The same client, sampling at `temperature` (with nucleus sampling
    /// when above 0).
    #[must_use]
    pub fn with_temperature(&self, temperature: f32) -> Client {
        Client {
            temperature,
            ..self.clone()
        }
    }

    /// The address of an API path. The saved URL may end in `/` or `/v1`.
    fn endpoint(&self, path: &str) -> String {
        self.at(&format!("v1/{path}"))
    }

    fn at(&self, path: &str) -> String {
        let base = self.conn.url.trim().trim_end_matches('/');
        let base = base.strip_suffix("/v1").unwrap_or(base);
        format!("{base}/{path}")
    }

    pub(super) fn is_modal(&self) -> bool {
        reqwest::Url::parse(self.conn.url.trim()).is_ok_and(|url| {
            url.scheme() == "https"
                && url
                    .domain()
                    .is_some_and(|host| host.ends_with(".modal.run"))
        })
    }

    fn is_local(&self) -> bool {
        reqwest::Url::parse(self.conn.url.trim())
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .is_some_and(|h| h == "127.0.0.1" || h == "localhost" || h == "[::1]")
    }

    fn authorized(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.conn.key.is_empty() {
            req
        } else {
            req.bearer_auth(&self.conn.key)
        }
    }

    /// Ask the server for its model list: proves the address and key work, and
    /// wakes a cold server.
    pub async fn check(&self) -> Result<(), ClientError> {
        let never = CancellationToken::new();
        let deadline = Instant::now() + self.timeouts.first_token;
        let req = self.authorized(self.http.get(self.endpoint("models")));
        let resp = guarded(req.send(), deadline, &never)
            .await?
            .map_err(net_error)?;
        self.check_status(resp, deadline, &never).await.map(|_| ())
    }

    /// Wait for a cold server to come up: `GET /health` (no key needed) until
    /// it answers 200, or the first-token allowance runs out. Redirects are
    /// followed: Modal answers 303 to a request still waiting after 150 s.
    /// Page requests must wait for this: Modal stops a starting container
    /// whose request is dropped.
    pub async fn health(&self, cancel: &CancellationToken) -> Result<(), ClientError> {
        let start = Instant::now();
        let deadline = start + self.timeouts.first_token;
        loop {
            let pause = if self.is_local() {
                LOCAL_HEALTH_PAUSE
            } else if start.elapsed() < CLOUD_FAST_FOR {
                CLOUD_HEALTH_PAUSE
            } else {
                CLOUD_SLOW_PAUSE
            };
            let sent = guarded(self.http.get(self.at("health")).send(), deadline, cancel).await?;
            let err = match sent {
                Ok(resp) => match self.check_status(resp, deadline, cancel).await {
                    Ok(_) => return Ok(()),
                    Err(e) => e,
                },
                Err(e) => net_error(e),
            };
            let left = deadline.saturating_duration_since(Instant::now());
            let terminal = err.is_refusal() || err == ClientError::Cancelled;
            if terminal || left.is_zero() {
                return Err(err);
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(ClientError::Cancelled),
                () = tokio::time::sleep(pause.min(left)) => {}
            }
        }
    }

    /// OCR one page image (PNG bytes) with `model`, calling `on_token` with
    /// each piece of markdown as it arrives.
    #[cfg(test)]
    pub async fn ocr(
        &self,
        png: &[u8],
        model: &str,
        mut on_token: impl FnMut(&str),
        cancel: &CancellationToken,
    ) -> Result<Finish, ClientError> {
        let mut raw = String::new();
        self.ocr_into(png, model, &mut raw, &mut on_token, cancel)
            .await
    }

    /// Let 16 pages start together, then add one every 80 ms. Only the
    /// upload starts are paced. The GPU streams can all run concurrently.
    async fn pace_upload(&self) {
        const STEP: Duration = Duration::from_millis(80);
        let mut next = self.uploads.lock().await;
        let now = Instant::now();
        let start = (*next).max(now);
        if start > now + STEP * 15 {
            tokio::time::sleep_until(start - STEP * 15).await;
        }
        *next = start + STEP;
    }

    /// OCR one page image into `raw`, streaming tokens to `on_token`.
    /// For Surya 2.5, Chandra 2, Xiaomi-OCR-0, and Unlimited-OCR-2 (which run
    /// directly on vLLM/SGLang behind `adapter.py --proxy` without a Python
    /// parser), sends each model's prompt/sampling, cuts off streaming
    /// repetition loops, and retries once if cut short.
    pub async fn ocr_into(
        &self,
        png: &[u8],
        model: &str,
        raw: &mut String,
        on_token: &mut impl FnMut(&str),
        cancel: &CancellationToken,
    ) -> Result<Finish, ClientError> {
        let image = encode_data_url(png);
        if datalab::is_datalab(model) {
            let opts = RequestOpts::datalab(model, self.temperature, datalab::TOP_P);
            let finish = self
                .stream_once(&image, model, opts, raw, on_token, cancel)
                .await?;
            if !finish.hit_max_tokens {
                return Ok(finish);
            }
            self.record_retry();
            raw.clear();
            let retry = RequestOpts::datalab(
                model,
                self.temperature.max(0.0) + datalab::RETRY_TEMPERATURE,
                datalab::RETRY_TOP_P,
            );
            return self
                .stream_once(&image, model, retry, raw, on_token, cancel)
                .await;
        }
        if model == xiaomi::MODEL {
            let mut opts = RequestOpts::xiaomi(self.temperature, 0.0);
            let finish = self
                .stream_once(&image, model, opts, raw, on_token, cancel)
                .await?;
            if !finish.hit_max_tokens {
                return Ok(finish);
            }
            self.record_retry();
            raw.clear();
            opts.presence_penalty = Some(xiaomi::RETRY_PRESENCE_PENALTY);
            return self
                .stream_once(&image, model, opts, raw, on_token, cancel)
                .await;
        }
        if model == unlimited::MODEL {
            let opts = RequestOpts::unlimited(self.temperature, None);
            let finish = self
                .stream_once(&image, model, opts, raw, on_token, cancel)
                .await?;
            if !finish.hit_max_tokens {
                return Ok(finish);
            }
            self.record_retry();
            raw.clear();
            let retry = RequestOpts::unlimited(
                self.temperature.max(0.0) + unlimited::RETRY_TEMPERATURE,
                Some(unlimited::RETRY_TOP_P),
            );
            return self
                .stream_once(&image, model, retry, raw, on_token, cancel)
                .await;
        }
        let opts = RequestOpts::default_with(model, self.temperature);
        self.stream_once(&image, model, opts, raw, on_token, cancel)
            .await
    }

    async fn stream_once(
        &self,
        image: &str,
        model: &str,
        opts: RequestOpts,
        raw: &mut String,
        on_token: &mut impl FnMut(&str),
        cancel: &CancellationToken,
    ) -> Result<Finish, ClientError> {
        // A cold worker can take longer to accept an upload than the pacing
        // interval. Bound unacknowledged requests separately from live streams.
        let upload = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(ClientError::Cancelled),
            permit = async {
                let permit = self.pending_headers.acquire().await.expect("never closed");
                if model == datalab::CHANDRA_MODEL {
                    self.pace_upload().await;
                }
                permit
            } => permit,
        };
        let body = build_request_body(image, model, opts);
        let started = &mut false;
        let began = Instant::now();
        let first_deadline = began + self.timeouts.first_token;
        let req = self.authorized(
            self.http
                .post(self.endpoint("chat/completions"))
                .json(&body),
        );
        let resp = guarded(req.send(), first_deadline, cancel)
            .await?
            .map_err(net_error)?;
        drop(upload);
        let mut resp = self.check_status(resp, first_deadline, cancel).await?;

        let mut sse = Sse::default();
        let mut run = Run::default();
        let mut checked = 0usize;
        let mut looped = false;
        let mut finished = false;
        loop {
            let deadline = if *started {
                Instant::now() + self.timeouts.idle
            } else {
                first_deadline
            };
            let chunk = guarded(resp.chunk(), deadline, cancel)
                .await?
                .map_err(net_error)?;
            let Some(chunk) = chunk else { break };
            let stop = sse.push(&chunk, |data| {
                let mut done = false;
                let mut forward = |t: &str| {
                    raw.push_str(t);
                    on_token(t);
                };
                if run.apply(data, &mut forward, started)? {
                    done = true;
                }
                if opts.loop_detect
                    && (raw.len().saturating_sub(checked) >= LOOP_CHECK_EVERY || done)
                {
                    checked = raw.len();
                    if let Some(cut) = loop_start(raw) {
                        raw.truncate(cut);
                        looped = true;
                        return Ok(true);
                    }
                }
                if done {
                    finished = true;
                    return Ok(true);
                }
                Ok(false)
            })?;
            if stop {
                break;
            }
        }
        if looped {
            let mut f = run.finish(began);
            f.hit_max_tokens = true;
            return Ok(f);
        }
        if finished {
            return Ok(run.finish(began));
        }
        if let Some(data) = sse.finish() {
            let mut forward = |t: &str| {
                raw.push_str(t);
                on_token(t);
            };
            if run.apply(&data, &mut forward, started)? {
                return Ok(run.finish(began));
            }
        }
        // The stream ended. A finish reason means the model had completed.
        if run.finish_reason.is_some() {
            Ok(run.finish(began))
        } else {
            Err(ClientError::Network("the stream ended early".into()))
        }
    }

    /// Pass a good response through; turn a bad status into its error. The
    /// error body is only read for a short look (it helps diagnose), so a
    /// server that sends the head and then stalls can't hold up the caller:
    /// past `deadline`, or `ERROR_BODY` at most, the error goes without it.
    async fn check_status(
        &self,
        resp: reqwest::Response,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<reqwest::Response, ClientError> {
        let code = resp.status().as_u16();
        match code {
            200..=299 => Ok(resp),
            401 | 403 => Err(ClientError::Unauthorized),
            404 => Err(ClientError::NotFound),
            _ => {
                let wait = Instant::now() + self.timeouts.idle.min(ERROR_BODY);
                let text = match guarded(resp.text(), deadline.min(wait), cancel).await {
                    Err(ClientError::Cancelled) => return Err(ClientError::Cancelled),
                    Ok(Ok(text)) => text,
                    Ok(Err(_)) | Err(_) => String::new(),
                };
                let text: String = text.trim().chars().take(300).collect();
                if code == 408 && std::env::var_os("ASTER_BENCH_TRACE").is_some() {
                    crate::log!(
                        "benchmark 408 missing_input={}",
                        text.starts_with("Missing request")
                    );
                }
                Err(ClientError::Server(code, text))
            }
        }
    }
}

/// Pre-sized `"data:image/png;base64,<b64>"` with a single allocation.
fn encode_data_url(png: &[u8]) -> String {
    const PREFIX: &str = "data:image/png;base64,";
    let mut url = String::with_capacity(PREFIX.len() + png.len().div_ceil(3) * 4);
    url.push_str(PREFIX);
    BASE64.encode_string(png, &mut url);
    url
}

#[derive(Clone, Copy)]
struct RequestOpts {
    prompt: &'static str,
    max_tokens: u32,
    temperature: f32,
    top_p: Option<f32>,
    stop: Option<&'static [&'static str]>,
    presence_penalty: Option<f32>,
    disable_thinking: bool,
    loop_detect: bool,
}

impl RequestOpts {
    fn default_with(model: &str, temperature: f32) -> Self {
        let prompt = super::page_prompt(model);
        Self {
            prompt,
            max_tokens: MAX_TOKENS,
            temperature: if temperature > 0.0 { temperature } else { 0.0 },
            top_p: (temperature > 0.0).then_some(TOP_P),
            stop: None,
            presence_penalty: None,
            disable_thinking: false,
            loop_detect: prompt != PROMPT,
        }
    }

    fn datalab(model: &str, temperature: f32, top_p: f32) -> Self {
        let is_surya = model == datalab::SURYA_MODEL;
        Self {
            prompt: if is_surya {
                datalab::SURYA_PROMPT
            } else {
                datalab::CHANDRA_PROMPT
            },
            max_tokens: datalab::MAX_TOKENS,
            temperature: temperature.max(0.0),
            top_p: Some(top_p),
            stop: is_surya.then_some(datalab::SURYA_STOP),
            presence_penalty: None,
            disable_thinking: false,
            loop_detect: true,
        }
    }

    fn xiaomi(temperature: f32, presence_penalty: f32) -> Self {
        Self {
            prompt: xiaomi::PROMPT,
            max_tokens: xiaomi::MAX_TOKENS,
            temperature: temperature.max(0.0),
            top_p: Some(xiaomi::TOP_P),
            stop: None,
            presence_penalty: Some(presence_penalty),
            disable_thinking: true,
            loop_detect: true,
        }
    }

    fn unlimited(temperature: f32, top_p: Option<f32>) -> Self {
        Self {
            prompt: unlimited::PROMPT,
            max_tokens: unlimited::MAX_TOKENS,
            temperature: temperature.max(0.0),
            top_p,
            stop: None,
            presence_penalty: None,
            disable_thinking: false,
            loop_detect: true,
        }
    }
}

struct Temperature(f32);

impl Serialize for Temperature {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.0 == 0.0 {
            s.serialize_u8(0)
        } else {
            s.serialize_f32(self.0)
        }
    }
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: [ChatMessage<'a>; 1],
    max_tokens: u32,
    temperature: Temperature,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop: Option<&'static [&'static str]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    presence_penalty: Option<f32>,
    stream: bool,
    stream_options: StreamOptions,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_template_kwargs: Option<ThinkingKwargs>,
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'static str,
    content: [ContentPart<'a>; 2],
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ContentPart<'a> {
    ImageUrl { image_url: ImageUrl<'a> },
    Text { text: &'a str },
}

#[derive(Serialize)]
struct ImageUrl<'a> {
    url: &'a str,
}

#[derive(Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Serialize)]
struct ThinkingKwargs {
    enable_thinking: bool,
}

fn build_request_body<'a>(image: &'a str, model: &'a str, opts: RequestOpts) -> ChatRequest<'a> {
    ChatRequest {
        model,
        messages: [ChatMessage {
            role: "user",
            content: [
                ContentPart::ImageUrl {
                    image_url: ImageUrl { url: image },
                },
                ContentPart::Text { text: opts.prompt },
            ],
        }],
        max_tokens: opts.max_tokens,
        temperature: Temperature(opts.temperature),
        top_p: opts.top_p,
        stop: opts.stop,
        presence_penalty: opts.presence_penalty,
        stream: true,
        stream_options: StreamOptions {
            include_usage: true,
        },
        chat_template_kwargs: opts.disable_thinking.then_some(ThinkingKwargs {
            enable_thinking: false,
        }),
    }
}

/// How often (in bytes) the streamed reply is checked for a repetition loop.
const LOOP_CHECK_EVERY: usize = 200;
const LOOP_WINDOW: usize = 250;
const LOOP_SPAN: usize = 1200;
const LOOP_BASE_REPEATS: f64 = 4.0;
const LOOP_SCALING: f64 = 3.0;

/// Byte offset where a repetition loop at the end of `text` begins (after its
/// first round), or `None` when `text` doesn't end in a loop.
/// Same rule as Datalab/Xiaomi's `detect_repeat_token` (`cloud/adapter.py`).
pub(crate) fn loop_start(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.len() < LOOP_SPAN {
        return None;
    }
    let tail_start = bytes.len() - LOOP_SPAN;
    let tail = &bytes[tail_start..];
    let rest = &tail[LOOP_WINDOW..];
    let mut end = LOOP_SPAN - 1;
    while let Some(at) = rfind_bytes(&tail[..end], rest) {
        let period = LOOP_WINDOW - at;
        end = at + rest.len() - 1;
        if let Some(start) = repeats_byte(bytes, period) {
            // Walk back to a valid UTF-8 char boundary if needed.
            let mut boundary = start;
            while boundary > 0 && !text.is_char_boundary(boundary) {
                boundary -= 1;
            }
            return Some(boundary);
        }
        if end < rest.len() {
            break;
        }
    }
    None
}

fn rfind_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

fn repeats_byte(bytes: &[u8], period: usize) -> Option<usize> {
    if period == 0 || bytes.len() < period {
        return None;
    }
    let tail = &bytes[bytes.len() - period..];
    let mut rounds = 0usize;
    let mut at = bytes.len() - period;
    loop {
        if &bytes[at..at + period] != tail {
            break;
        }
        rounds += 1;
        if at < period {
            break;
        }
        at -= period;
    }
    let start_of_first = if &bytes[at..at + period] == tail {
        at
    } else {
        at + period
    };
    if rounds * period >= LOOP_SPAN
        && (rounds as f64) > LOOP_BASE_REPEATS * (1.0 + LOOP_SCALING / (period as f64))
    {
        Some(start_of_first + period)
    } else {
        None
    }
}

async fn guarded<T>(
    fut: impl Future<Output = T>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<T, ClientError> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(ClientError::Cancelled),
        r = tokio::time::timeout_at(deadline, fut) => r.map_err(|_| ClientError::Timeout),
    }
}

/// Turn a transport failure into a `ClientError`, with the whole cause chain
/// in the message (reqwest's own text is just "error sending request").
fn net_error(e: reqwest::Error) -> ClientError {
    if e.is_timeout() {
        return ClientError::Timeout;
    }
    let e = e.without_url();
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(cause) = source {
        msg.push_str(": ");
        msg.push_str(&cause.to_string());
        source = cause.source();
    }
    ClientError::Network(msg)
}

/// Cuts a server-sent-events byte stream into events. Lines may end in `\n` or
/// `\r\n`, and arrive split anywhere across reads.
#[derive(Default)]
struct Sse {
    /// Bytes of a line that hasn't ended yet.
    line: Vec<u8>,
    /// The `data:` payload of the event being read, reused across events.
    event: String,
    has_data: bool,
}

impl Sse {
    fn feed_line(
        &mut self,
        raw: &[u8],
        on_event: &mut impl FnMut(&str) -> Result<bool, ClientError>,
    ) -> Result<bool, ClientError> {
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        let lossy;
        let line = match std::str::from_utf8(raw) {
            Ok(s) => s,
            Err(_) => {
                lossy = String::from_utf8_lossy(raw);
                &lossy
            }
        };
        if line.is_empty() {
            if self.has_data {
                let stop = on_event(&self.event)?;
                self.event.clear();
                self.has_data = false;
                return Ok(stop);
            }
        } else if let Some(rest) = line.strip_prefix("data:") {
            let val = rest.strip_prefix(' ').unwrap_or(rest);
            if self.has_data {
                self.event.push('\n');
            }
            self.event.push_str(val);
            self.has_data = true;
        }
        // Other lines (`:` comments such as keep-alives, `event:`, `id:`) carry
        // nothing the chat API needs.
        Ok(false)
    }

    /// Feed more bytes, invoking `on_event` for each completed event.
    /// Returns `Ok(true)` if `on_event` requested early termination.
    fn push(
        &mut self,
        mut bytes: &[u8],
        mut on_event: impl FnMut(&str) -> Result<bool, ClientError>,
    ) -> Result<bool, ClientError> {
        while let Some(nl) = bytes.iter().position(|&b| b == b'\n') {
            let seg = &bytes[..nl];
            bytes = &bytes[nl + 1..];
            if self.line.is_empty() {
                if self.feed_line(seg, &mut on_event)? {
                    return Ok(true);
                }
            } else {
                self.line.extend_from_slice(seg);
                let mut line_buf = std::mem::take(&mut self.line);
                let stop = self.feed_line(&line_buf, &mut on_event);
                line_buf.clear();
                self.line = line_buf;
                if stop? {
                    return Ok(true);
                }
            }
        }
        self.line.extend_from_slice(bytes);
        Ok(false)
    }

    /// The stream ended: hand back an event that never got its blank line.
    fn finish(&mut self) -> Option<String> {
        let raw = std::mem::take(&mut self.line);
        let tail = String::from_utf8_lossy(&raw);
        let tail = tail.trim_end_matches('\r');
        if let Some(rest) = tail.strip_prefix("data:") {
            let val = rest.strip_prefix(' ').unwrap_or(rest);
            if self.has_data {
                self.event.push('\n');
            }
            self.event.push_str(val);
            self.has_data = true;
        }
        if self.has_data {
            self.has_data = false;
            Some(std::mem::take(&mut self.event))
        } else {
            self.event.clear();
            None
        }
    }
}

/// One streamed chat chunk, as far as `Run::apply` reads it.
#[derive(serde::Deserialize)]
struct Chunk<'a> {
    #[serde(default)]
    error: Present,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default, borrow)]
    choices: Vec<Choice<'a>>,
}

/// Whether the field was there at all, whatever its value (`null` included).
#[derive(Default)]
struct Present(bool);

impl<'de> serde::Deserialize<'de> for Present {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        serde::de::IgnoredAny::deserialize(d).map(|_| Present(true))
    }
}

#[derive(serde::Deserialize)]
struct Usage {
    completion_tokens: Option<u64>,
}

#[derive(serde::Deserialize)]
struct Choice<'a> {
    #[serde(default, borrow)]
    delta: Option<Delta<'a>>,
    #[serde(default, borrow)]
    finish_reason: Option<std::borrow::Cow<'a, str>>,
}

#[derive(serde::Deserialize)]
struct Delta<'a> {
    #[serde(default, borrow)]
    content: Option<std::borrow::Cow<'a, str>>,
}

/// What has been read of one reply so far.
#[derive(Default)]
struct Run {
    /// Pieces of text seen.
    pieces: u32,
    /// The server's own token count, when it sent one.
    usage_tokens: Option<u32>,
    finish_reason: Option<String>,
}

impl Run {
    /// Handle one event. `Ok(true)` means the reply is complete.
    fn apply(
        &mut self,
        data: &str,
        on_token: &mut impl FnMut(&str),
        started: &mut bool,
    ) -> Result<bool, ClientError> {
        let data = data.trim();
        if data == "[DONE]" {
            return Ok(true);
        }
        // The common chunk, read without building a JSON tree. Anything else (an
        // error, a field of an unexpected type) takes the general path below.
        if let Ok(chunk) = serde_json::from_str::<Chunk>(data)
            && !chunk.error.0
        {
            if let Some(n) = chunk.usage.and_then(|u| u.completion_tokens) {
                self.usage_tokens = Some(u32::try_from(n).unwrap_or(u32::MAX));
            }
            let Some(choice) = chunk.choices.into_iter().next() else {
                return Ok(false);
            };
            if let Some(text) = choice.delta.and_then(|d| d.content)
                && !text.is_empty()
            {
                *started = true;
                self.pieces += 1;
                on_token(&text);
            }
            if let Some(reason) = choice.finish_reason {
                self.finish_reason = Some(reason.into_owned());
            }
            return Ok(false);
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
            return Ok(false);
        };
        if let Some(err) = v.get("error") {
            let message = err
                .get("message")
                .and_then(|m| m.as_str())
                .or_else(|| err.as_str())
                .unwrap_or("unknown error");
            let code = err.get("code").and_then(serde_json::Value::as_u64);
            let code = code.and_then(|c| u16::try_from(c).ok()).unwrap_or(500);
            return Err(ClientError::Server(
                code,
                message.chars().take(300).collect(),
            ));
        }
        if let Some(n) = v
            .pointer("/usage/completion_tokens")
            .and_then(serde_json::Value::as_u64)
        {
            self.usage_tokens = Some(u32::try_from(n).unwrap_or(u32::MAX));
        }
        let Some(choice) = v.pointer("/choices/0") else {
            return Ok(false);
        };
        if let Some(text) = choice.pointer("/delta/content").and_then(|t| t.as_str())
            && !text.is_empty()
        {
            *started = true;
            self.pieces += 1;
            on_token(text);
        }
        if let Some(reason) = choice.get("finish_reason").and_then(|r| r.as_str()) {
            self.finish_reason = Some(reason.to_string());
        }
        Ok(false)
    }

    fn finish(&self, began: Instant) -> Finish {
        Finish {
            tokens: self.usage_tokens.unwrap_or(self.pieces),
            hit_max_tokens: self.finish_reason.as_deref() == Some("length"),
            ms: u32::try_from(began.elapsed().as_millis()).unwrap_or(u32::MAX),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::fake::{Fake, delta, finish, sse_head, status};
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};
    use std::thread;
    use std::time::Instant;

    fn client(url: &str, timeouts: Timeouts) -> Client {
        Client::new(
            Connection {
                url: url.into(),
                key: "sk-test-key".into(),
            },
            timeouts,
        )
    }

    const MODEL: &str = "lightonai/LightOnOCR-3-4B";

    fn quick() -> Timeouts {
        Timeouts {
            connect: Duration::from_secs(5),
            first_token: Duration::from_secs(5),
            idle: Duration::from_secs(5),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn chandra_clones_share_the_burst_and_cancel_without_sending() {
        let c = client("http://localhost", quick());
        let start = tokio::time::Instant::now();
        for _ in 0..16 {
            c.clone().pace_upload().await;
        }
        let next = *c.uploads.lock().await;
        assert_eq!(start.elapsed(), Duration::ZERO);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let result = c.ocr(b"png", datalab::CHANDRA_MODEL, |_| {}, &cancel).await;
        assert_eq!(result, Err(ClientError::Cancelled));
        assert_eq!(*c.uploads.lock().await, next);
        c.pace_upload().await;
        assert_eq!(start.elapsed(), Duration::from_millis(80));
        tokio::time::advance(Duration::from_secs(5)).await;
        let resumed = tokio::time::Instant::now();
        for _ in 0..16 {
            c.pace_upload().await;
        }
        assert_eq!(resumed.elapsed(), Duration::ZERO);
    }

    #[tokio::test]
    async fn queued_chandra_upload_can_be_cancelled_without_sending() {
        let fake = Fake::start(|_, s| status(s, "500 Unexpected", ""));
        let c = client(&fake.url, quick());
        let _full = c.pending_headers.acquire_many(16).await.unwrap();
        let next = *c.uploads.lock().await;
        let cancel = CancellationToken::new();
        let request = c.ocr(b"png", datalab::CHANDRA_MODEL, |_| {}, &cancel);
        tokio::pin!(request);
        tokio::select! {
            biased;
            result = &mut request => panic!("unexpected response: {result:?}"),
            () = tokio::task::yield_now() => cancel.cancel(),
        }
        assert_eq!(request.await, Err(ClientError::Cancelled));
        assert_eq!(*c.uploads.lock().await, next);
        assert!(fake.requests().is_empty());
    }

    #[tokio::test]
    async fn chandra_releases_upload_capacity_before_stream_finishes() {
        let (release, wait) = std::sync::mpsc::channel();
        let wait = std::sync::Mutex::new(wait);
        let fake = Fake::start(move |n, stream| {
            sse_head(stream);
            if n == 0 {
                wait.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(4))
                    .unwrap();
            }
            write!(
                stream,
                "{}{}data: [DONE]\n\n",
                delta("page"),
                finish("stop")
            )
            .unwrap();
        });
        let mut c = client(&fake.url, quick());
        c.pending_headers = Arc::new(tokio::sync::Semaphore::new(1));
        let read = |client: Client| async move {
            client
                .ocr(
                    b"png",
                    datalab::CHANDRA_MODEL,
                    |_| {},
                    &CancellationToken::new(),
                )
                .await
        };
        let first = tokio::spawn(read(c.clone()));
        tokio::time::timeout(Duration::from_secs(2), async {
            while fake.requests().is_empty() {
                tokio::task::yield_now().await;
            }
            read(c.clone()).await.unwrap();
        })
        .await
        .unwrap();
        assert!(!first.is_finished());
        release.send(()).unwrap();
        first.await.unwrap().unwrap();
        assert_eq!(c.pending_headers.available_permits(), 1);
    }

    async fn collect(c: &Client) -> (Result<Finish, ClientError>, String) {
        let mut out = String::new();
        let r = c
            .ocr(
                b"png",
                MODEL,
                |t| out.push_str(t),
                &CancellationToken::new(),
            )
            .await;
        (r, out)
    }

    #[tokio::test]
    async fn streams_tokens_in_order() {
        let fake = Fake::start(|_, s| {
            sse_head(s);
            for t in ["# Ti", "tle\n", "body"] {
                s.write_all(delta(t).as_bytes()).unwrap();
            }
            s.write_all(finish("stop").as_bytes()).unwrap();
            s.write_all(b"data: [DONE]\n\n").unwrap();
        });
        let c = client(&fake.url, quick());
        let mut pieces = Vec::new();
        let f = c
            .ocr(
                b"png",
                MODEL,
                |t| pieces.push(t.to_string()),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(pieces, ["# Ti", "tle\n", "body"]);
        assert_eq!(f.tokens, 3);
        assert!(!f.hit_max_tokens);
        let req = &fake.requests()[0];
        assert!(req.head.starts_with("POST /v1/chat/completions "));
        assert!(
            req.head
                .to_ascii_lowercase()
                .contains("authorization: bearer sk-test-key")
        );
    }

    #[tokio::test]
    async fn handles_crlf_and_events_split_across_reads() {
        let fake = Fake::start(|_, s| {
            sse_head(s);
            let wire = format!(
                "{}{}data: [DONE]\r\n\r\n",
                delta("héllo ").replace('\n', "\r\n"),
                delta("wörld").replace('\n', "\r\n")
            );
            // One byte at a time: every split point, including mid-UTF-8.
            for b in wire.as_bytes() {
                s.write_all(&[*b]).unwrap();
                s.flush().unwrap();
            }
        });
        let (r, out) = collect(&client(&fake.url, quick())).await;
        r.unwrap();
        assert_eq!(out, "héllo wörld");
    }

    #[tokio::test]
    async fn finish_reason_length_sets_hit_max_tokens() {
        let fake = Fake::start(|_, s| {
            sse_head(s);
            s.write_all(delta("cut").as_bytes()).unwrap();
            s.write_all(finish("length").as_bytes()).unwrap();
            s.write_all(b"data: [DONE]\n\n").unwrap();
        });
        let (r, _) = collect(&client(&fake.url, quick())).await;
        assert!(r.unwrap().hit_max_tokens);
    }

    #[tokio::test]
    async fn usage_chunk_sets_the_token_count() {
        let fake = Fake::start(|_, s| {
            sse_head(s);
            s.write_all(delta("a").as_bytes()).unwrap();
            s.write_all(finish("stop").as_bytes()).unwrap();
            s.write_all(b"data: {\"choices\":[],\"usage\":{\"completion_tokens\":42}}\n\n")
                .unwrap();
            s.write_all(b"data: [DONE]\n\n").unwrap();
        });
        let (r, _) = collect(&client(&fake.url, quick())).await;
        assert_eq!(r.unwrap().tokens, 42);
    }

    #[tokio::test]
    async fn cold_start_waits_within_timeout() {
        let fake = Fake::start(|_, s| {
            thread::sleep(Duration::from_millis(120));
            sse_head(s);
            s.write_all(delta("warm").as_bytes()).unwrap();
            s.write_all(b"data: [DONE]\n\n").unwrap();
        });
        let t = Timeouts {
            first_token: Duration::from_secs(2),
            ..quick()
        };
        let (r, out) = collect(&client(&fake.url, t)).await;
        r.unwrap();
        assert_eq!(out, "warm");
        assert_eq!(fake.requests().len(), 1);
    }

    #[tokio::test]
    async fn silence_past_first_token_timeout_is_a_timeout() {
        let fake = Fake::start(|_, s| {
            thread::sleep(Duration::from_secs(2));
            sse_head(s);
        });
        let t = Timeouts {
            first_token: Duration::from_millis(200),
            ..quick()
        };
        let c = client(&fake.url, t);
        let (r, _) = collect(&c).await;
        assert_eq!(r, Err(ClientError::Timeout));
    }

    #[tokio::test]
    async fn offline_is_a_loss() {
        // A port nothing listens on: bind, note it, close.
        let url = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}", l.local_addr().unwrap())
        };
        let (r, _) = collect(&client(&url, quick())).await;
        assert!(
            matches!(&r, Err(e @ ClientError::Network(_)) if e.is_loss()),
            "{r:?}"
        );
    }

    #[tokio::test]
    async fn a_busy_server_is_a_loss_and_asked_once() {
        let fake = Fake::start(|_, s| status(s, "503 Service Unavailable", "busy"));
        let (r, _) = collect(&client(&fake.url, quick())).await;
        assert_eq!(r, Err(ClientError::Server(503, "busy".into())));
        assert!(r.unwrap_err().is_loss());
        assert!(ClientError::Server(408, String::new()).is_loss());
        assert!(!ClientError::Server(400, String::new()).is_loss());
        assert_eq!(fake.requests().len(), 1);
    }

    /// A server that sends an error's head, promising a body it never sends.
    fn stalled_error() -> Fake {
        Fake::start(|_, s| {
            s.write_all(
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 100\r\nConnection: close\r\n\r\nbu",
            )
            .unwrap();
            let _ = s.flush();
            thread::sleep(Duration::from_secs(20));
        })
    }

    fn short_idle() -> Timeouts {
        Timeouts {
            idle: Duration::from_millis(80),
            ..quick()
        }
    }

    #[tokio::test]
    async fn a_stalled_error_body_doesnt_hold_up_a_page() {
        let fake = stalled_error();
        let start = Instant::now();
        let (r, _) = collect(&client(&fake.url, short_idle())).await;
        // Still a server error (so a loss), without the body.
        assert_eq!(r, Err(ClientError::Server(503, String::new())));
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "{:?}",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn a_stalled_error_body_doesnt_hold_up_a_check_or_warm_up() {
        let fake = stalled_error();
        let start = Instant::now();
        let r = client(&fake.url, short_idle()).check().await;
        assert_eq!(r, Err(ClientError::Server(503, String::new())));
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
        // A warm-up keeps asking until its ceiling, each ask cut short.
        let t = Timeouts {
            first_token: Duration::from_millis(240),
            ..short_idle()
        };
        let start = Instant::now();
        let r = client(&fake.url, t).health(&CancellationToken::new()).await;
        assert!(matches!(r, Err(ClientError::Server(503, _))), "{r:?}");
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn a_refused_key_or_wrong_address_is_a_refusal() {
        for (code, error) in [
            ("401 Unauthorized", ClientError::Unauthorized),
            ("404 Not Found", ClientError::NotFound),
        ] {
            let fake = Fake::start(move |_, s| status(s, code, "no"));
            let (r, _) = collect(&client(&fake.url, quick())).await;
            assert_eq!(r.as_ref(), Err(&error));
            assert!(error.is_refusal() && !error.is_loss());
        }
    }

    #[tokio::test]
    async fn a_stream_cut_short_is_a_loss() {
        let fake = Fake::start(|_, s| {
            sse_head(s);
            s.write_all(delta("half").as_bytes()).unwrap();
            // Hangs up with no [DONE].
        });
        let (r, out) = collect(&client(&fake.url, quick())).await;
        assert!(
            matches!(&r, Err(e @ ClientError::Network(_)) if e.is_loss()),
            "{r:?}"
        );
        assert_eq!(out, "half");
    }

    #[tokio::test]
    async fn an_error_event_in_the_stream_is_reported() {
        let fake = Fake::start(|_, s| {
            sse_head(s);
            s.write_all(b"data: {\"error\":{\"message\":\"out of memory\",\"code\":500}}\n\n")
                .unwrap();
        });
        let c = client(&fake.url, quick());
        let (r, _) = collect(&c).await;
        assert_eq!(r, Err(ClientError::Server(500, "out of memory".into())));
    }

    #[tokio::test]
    async fn cancel_stops_mid_stream() {
        let fake = Fake::start(|_, s| {
            sse_head(s);
            s.write_all(delta("one").as_bytes()).unwrap();
            thread::sleep(Duration::from_millis(100));
            s.write_all(delta("two").as_bytes()).unwrap();
            thread::sleep(Duration::from_secs(10));
        });
        let c = client(&fake.url, quick());
        let cancel = CancellationToken::new();
        let mut out = String::new();
        let start = Instant::now();
        let r = c
            .ocr(
                b"png",
                MODEL,
                |t| {
                    out.push_str(t);
                    cancel.cancel();
                },
                &cancel,
            )
            .await;
        assert_eq!(r, Err(ClientError::Cancelled));
        assert_eq!(out, "one");
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn cancel_before_the_server_answers() {
        let fake = Fake::start(|_, _| thread::sleep(Duration::from_secs(10)));
        let c = client(&fake.url, quick());
        let cancel = CancellationToken::new();
        let stopper = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            stopper.cancel();
        });
        let r = c.ocr(b"png", MODEL, |_| {}, &cancel).await;
        assert_eq!(r, Err(ClientError::Cancelled));
    }

    fn request_json(fake: &Fake) -> serde_json::Value {
        serde_json::from_str(&fake.requests()[0].body).unwrap()
    }

    fn ok_script() -> impl Fn(usize, &mut TcpStream) + Send + Sync + 'static {
        |_, s| {
            sse_head(s);
            s.write_all(delta("x").as_bytes()).unwrap();
            s.write_all(b"data: [DONE]\n\n").unwrap();
        }
    }

    #[tokio::test]
    async fn a_page_is_its_image_then_the_prompt() {
        let fake = Fake::start(ok_script());
        collect(&client(&fake.url, quick())).await.0.unwrap();
        let body = request_json(&fake);
        let content = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        // "png" is base64 "cG5n".
        assert_eq!(content[0]["image_url"]["url"], "data:image/png;base64,cG5n");
        assert_eq!(content[1]["text"], PROMPT);
        assert_eq!(body["model"], MODEL);
        assert_eq!(body["temperature"], 0);
        assert!(body.get("top_p").is_none());
        assert_eq!(body["stream"], true);
        assert_eq!(body["max_tokens"], MAX_TOKENS);
    }

    #[tokio::test]
    async fn a_client_with_a_temperature_samples() {
        let fake = Fake::start(ok_script());
        let c = client(&fake.url, quick()).with_temperature(0.2);
        collect(&c).await.0.unwrap();
        let body = request_json(&fake);
        assert!((body["temperature"].as_f64().unwrap() - 0.2).abs() < 1e-6);
        assert!((body["top_p"].as_f64().unwrap() - 0.9).abs() < 1e-6);
    }

    #[tokio::test]
    async fn trailing_slash_and_v1_in_the_url_are_tolerated() {
        let fake = Fake::start(ok_script());
        let url = format!("{}/v1/", fake.url);
        collect(&client(&url, quick())).await.0.unwrap();
        assert!(
            fake.requests()[0]
                .head
                .starts_with("POST /v1/chat/completions ")
        );
    }

    #[tokio::test]
    async fn check_gets_the_model_list() {
        let fake = Fake::start(|_, s| status(s, "200 OK", "{\"data\":[]}"));
        client(&fake.url, quick()).check().await.unwrap();
        let req = &fake.requests()[0];
        assert!(req.head.starts_with("GET /v1/models "));
        assert!(
            req.head
                .to_ascii_lowercase()
                .contains("authorization: bearer sk-test-key")
        );
    }

    #[tokio::test]
    async fn check_reports_a_bad_key() {
        let fake = Fake::start(|_, s| status(s, "401 Unauthorized", ""));
        assert_eq!(
            client(&fake.url, quick()).check().await,
            Err(ClientError::Unauthorized)
        );
    }

    #[test]
    fn debug_of_the_client_hides_the_key() {
        let c = client("http://x", quick());
        assert!(!format!("{c:?}").contains("sk-test-key"));
    }

    #[tokio::test]
    async fn health_waits_until_the_server_is_up() {
        let fake = Fake::start(|n, s| {
            if n < 2 {
                status(s, "503 Service Unavailable", "starting");
            } else {
                status(s, "200 OK", "");
            }
        });
        let c = client(&fake.url, quick());
        let start = Instant::now();
        c.health(&CancellationToken::new()).await.unwrap();
        // A server on this Mac is asked again soon.
        assert!(start.elapsed() < Duration::from_secs(2));
        let seen = fake.requests();
        assert_eq!(seen.len(), 3);
        assert!(seen[0].head.starts_with("GET /health "), "{}", seen[0].head);
        // The health check needs no key, so none is sent.
        assert!(!seen[0].head.to_ascii_lowercase().contains("authorization"));
    }

    #[tokio::test]
    async fn health_follows_redirects() {
        // Modal answers 303 to a request still waiting after 150 s.
        let fake = Fake::start(|n, s| {
            if n == 0 {
                s.write_all(
                    b"HTTP/1.1 303 See Other\r\nLocation: /health?wait=1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            } else {
                status(s, "200 OK", "");
            }
        });
        let c = client(&fake.url, quick());
        c.health(&CancellationToken::new()).await.unwrap();
        let seen = fake.requests();
        assert_eq!(seen.len(), 2);
        assert!(seen[1].head.starts_with("GET /health?wait=1 "));
    }

    #[tokio::test]
    async fn health_gives_up_on_a_wrong_address_or_a_refused_key() {
        for (line, error) in [
            ("404 Not Found", ClientError::NotFound),
            ("401 Unauthorized", ClientError::Unauthorized),
            ("403 Forbidden", ClientError::Unauthorized),
        ] {
            let fake = Fake::start(move |_, s| status(s, line, ""));
            let c = client(&fake.url, quick());
            assert_eq!(c.health(&CancellationToken::new()).await, Err(error));
            assert_eq!(fake.requests().len(), 1, "{line}");
        }
    }

    #[tokio::test]
    async fn health_gives_up_at_the_ceiling() {
        let fake = Fake::start(|_, s| status(s, "503 Service Unavailable", "starting"));
        let t = Timeouts {
            first_token: Duration::from_millis(300),
            ..quick()
        };
        let c = client(&fake.url, t);
        let start = Instant::now();
        let r = c.health(&CancellationToken::new()).await;
        assert!(r.is_err(), "{r:?}");
        assert!(start.elapsed() < Duration::from_secs(3));
        assert!(fake.requests().len() > 1);
    }

    #[tokio::test]
    async fn health_can_be_cancelled() {
        let fake = Fake::start(|_, s| status(s, "503 Service Unavailable", "starting"));
        let c = client(&fake.url, quick());
        let cancel = CancellationToken::new();
        let stopper = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            stopper.cancel();
        });
        assert_eq!(c.health(&cancel).await, Err(ClientError::Cancelled));
    }

    #[tokio::test]
    async fn datalab_sends_model_prompt_stop_and_retries_once() {
        let fake = Fake::start(|n, s| {
            sse_head(s);
            if n == 0 {
                s.write_all(delta("cut").as_bytes()).unwrap();
                s.write_all(finish("length").as_bytes()).unwrap();
            } else {
                s.write_all(delta("recovered").as_bytes()).unwrap();
                s.write_all(finish("stop").as_bytes()).unwrap();
            }
            s.write_all(b"data: [DONE]\n\n").unwrap();
        });
        let c = client(&fake.url, quick());
        let mut out = String::new();
        let f = c
            .ocr(
                b"png",
                datalab::SURYA_MODEL,
                |t| out.push_str(t),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(out, "cutrecovered");
        assert!(!f.hit_max_tokens);
        let reqs = fake.requests();
        assert_eq!(reqs.len(), 2);

        let first: serde_json::Value = serde_json::from_str(&reqs[0].body).unwrap();
        assert_eq!(first["model"], datalab::SURYA_MODEL);
        assert_eq!(
            first["messages"][0]["content"][1]["text"],
            datalab::SURYA_PROMPT
        );
        assert_eq!(first["max_tokens"], datalab::MAX_TOKENS);
        assert_eq!(first["temperature"], 0);
        assert!((first["top_p"].as_f64().unwrap() - 0.1).abs() < 1e-6);
        assert_eq!(first["stop"], serde_json::json!(["<|im_end|>"]));

        let second: serde_json::Value = serde_json::from_str(&reqs[1].body).unwrap();
        assert!((second["temperature"].as_f64().unwrap() - 0.2).abs() < 1e-6);
        assert!((second["top_p"].as_f64().unwrap() - 0.95).abs() < 1e-6);
    }

    #[tokio::test]
    async fn whole_page_models_use_their_own_prompts() {
        use crate::engine::Engine;
        for (engine, expected) in [
            (Engine::Glm, "Text Recognition:"),
            (Engine::Nanonets, "Transcribe this page"),
        ] {
            let fake = Fake::start(ok_script());
            let model = engine.spec().model;
            client(&fake.url, quick())
                .ocr(b"png", model, |_| {}, &CancellationToken::new())
                .await
                .unwrap();
            let body = request_json(&fake);
            assert_eq!(body["model"], model);
            let prompt = body["messages"][0]["content"][1]["text"].as_str().unwrap();
            assert!(prompt.starts_with(expected));
        }
    }

    #[tokio::test]
    async fn chandra_sends_layout_prompt_without_stop() {
        let fake = Fake::start(ok_script());
        let c = client(&fake.url, quick());
        c.ocr(
            b"png",
            datalab::CHANDRA_MODEL,
            |_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        let body = request_json(&fake);
        assert_eq!(body["model"], datalab::CHANDRA_MODEL);
        assert_eq!(
            body["messages"][0]["content"][1]["text"],
            datalab::CHANDRA_PROMPT
        );
        assert_eq!(body["max_tokens"], datalab::MAX_TOKENS);
        assert!(body.get("stop").is_none());
    }
}
