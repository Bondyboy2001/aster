//! The API end to end, in process: requests go through the whole router
//! (`tower::ServiceExt::oneshot`), the OCR server is the shared fake from
//! `ocr::fake`, and every file lives in a temporary folder.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::router;
use crate::app::{App, Dirs};
use crate::engine::{ENGINES, Engine};
use crate::fake_model::ANSWERS;
use crate::ocr::config::{self, Connection};
use crate::ocr::fake::Fake;
use crate::ocr::runner::tests::{
    Gate, PAGE, answer, chats, docs, fixture, gated, paths, quick_client, server,
};

/// The key the fake server is connected with: it must never be sent back.
const KEY: &str = "sk-test-secret-key-4f1c9a";

struct Harness {
    dir: tempfile::TempDir,
    app: Arc<App>,
    router: Router,
    /// Every response body seen, to check none carries the key.
    seen: parking_lot::Mutex<Vec<String>>,
}

/// A fake OCR server answering each page with a recorded answer.
fn model() -> Fake {
    server(|n, s| answer(s, ANSWERS[n % ANSWERS.len()], 400, Duration::ZERO))
}

/// The app's folders under `dir`, as the server lays them out.
fn dirs(dir: &Path) -> Dirs {
    Dirs {
        data: dir.join("data"),
        pages: dir.join("data/pages"),
        cache: dir.join("cache"),
        connections: dir.join("data"),
        pdfium: paths(dir).pdfium,
        output: dir.join("out"),
        open_notes: false,
    }
}

fn base_file(dir: &Path) -> std::path::PathBuf {
    dirs(dir).connections.join(Engine::Mineru.spec().file)
}

fn open(dir: tempfile::TempDir) -> Harness {
    std::fs::create_dir_all(dir.path().join("out")).unwrap();
    // MinerU, whose recorded answers the fake servers give.
    let settings = dir.path().join("data/settings.json");
    if !settings.exists() {
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(settings, r#"{"outputDir": "", "engine": "mineru"}"#).unwrap();
    }
    let app = Arc::new(App::open(&dirs(dir.path()), quick_client));
    Harness {
        dir,
        router: router(app.clone()),
        app,
        seen: parking_lot::Mutex::new(Vec::new()),
    }
}

/// The app over a fresh temporary folder, connected to `fake` (or not).
fn harness(fake: Option<&Fake>) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    if let Some(fake) = fake {
        let conn = Connection {
            url: fake.url.clone(),
            key: KEY.into(),
        };
        config::save(&base_file(dir.path()), &conn).unwrap();
    }
    open(dir)
}

struct Reply {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&self.body)))
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

impl Harness {
    fn request(&self, method: Method, uri: &str) -> axum::http::request::Builder {
        Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:7070")
    }

    async fn send(&self, req: Request<Body>) -> Reply {
        let resp = self.router.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let body = resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec();
        self.seen
            .lock()
            .push(String::from_utf8_lossy(&body).into_owned());
        Reply {
            status,
            headers,
            body,
        }
    }

    async fn get(&self, uri: &str) -> Reply {
        self.send(self.request(Method::GET, uri).body(Body::empty()).unwrap())
            .await
    }

    async fn post(&self, uri: &str, body: Value) -> Reply {
        let req = self
            .request(Method::POST, uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        self.send(req).await
    }

    async fn delete(&self, uri: &str) -> Reply {
        self.send(
            self.request(Method::DELETE, uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn put_settings(&self, dir: &str) -> Reply {
        let req = self
            .request(Method::PUT, "/api/settings")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"outputDir": dir}).to_string()))
            .unwrap();
        self.send(req).await
    }

    async fn upload(&self, name: &str, bytes: Vec<u8>) -> Reply {
        let req = self
            .request(Method::POST, &format!("/api/docs?name={name}"))
            .header(header::CONTENT_TYPE, "application/pdf")
            .body(Body::from(bytes))
            .unwrap();
        self.send(req).await
    }

    async fn upload_fixture(&self) -> String {
        let r = self
            .upload("maths-3p.pdf", std::fs::read(fixture()).unwrap())
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        r.json()["id"].as_str().unwrap().to_string()
    }

    async fn events(&self, doc: &str) -> Events {
        let req = self
            .request(Method::GET, &format!("/api/docs/{doc}/events"))
            .body(Body::empty())
            .unwrap();
        let resp = self.router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "text/event-stream");
        Events {
            body: resp.into_body(),
            buf: String::new(),
            raw: String::new(),
        }
    }

    fn never_saw_the_key(&self) {
        for body in self.seen.lock().iter() {
            assert!(!body.contains(KEY), "the key was sent: {body}");
        }
    }
}

/// Reads `ocr` events off an SSE body.
struct Events {
    body: Body,
    buf: String,
    /// Everything read, for the key check.
    raw: String,
}

impl Events {
    async fn next(&mut self) -> Value {
        loop {
            if let Some(end) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..end + 2).collect();
                let mut kind = None;
                let mut data = String::new();
                for line in block.lines() {
                    if let Some(k) = line.strip_prefix("event:") {
                        kind = Some(k.trim().to_string());
                    } else if let Some(d) = line.strip_prefix("data:") {
                        data.push_str(d.trim_start());
                    }
                }
                if kind.as_deref() == Some("ocr") {
                    return serde_json::from_str(&data).unwrap();
                }
                continue;
            }
            let frame = tokio::time::timeout(Duration::from_secs(30), self.body.frame())
                .await
                .expect("an event within 30 s")
                .expect("the stream is open")
                .unwrap();
            if let Ok(data) = frame.into_data() {
                let text = String::from_utf8_lossy(&data).into_owned();
                self.raw.push_str(&text);
                self.buf.push_str(&text);
            }
        }
    }

    /// Events until `finished`, that one included.
    async fn until_finished(&mut self) -> Vec<Value> {
        let mut all = Vec::new();
        loop {
            let e = self.next().await;
            let done = e["kind"] == "finished";
            all.push(e);
            if done {
                return all;
            }
        }
    }
}

/// The longest line of a page's markdown without a figure: a saved note
/// carries it as it is (its figure links are rewritten), so it finds the
/// page there.
fn plain_line(page: &Value) -> &str {
    page["md"]
        .as_str()
        .unwrap()
        .lines()
        .filter(|l| !l.contains("](fig"))
        .max_by_key(|l| l.len())
        .unwrap()
}

fn kinds(events: &[Value]) -> Vec<&str> {
    events.iter().map(|e| e["kind"].as_str().unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn import_warms_only_the_selected_engine_once() {
    let h = harness(None);
    let mut servers = Vec::new();
    for spec in ENGINES {
        let fake = model();
        let conn = Connection {
            url: fake.url.clone(),
            key: KEY.into(),
        };
        config::save(&dirs(h.dir.path()).connections.join(spec.file), &conn).unwrap();
        servers.push(fake);
    }
    let enabled = std::env::var("ASTER_PREWARM").as_deref() != Ok("0");
    for (spec, fake) in ENGINES.iter().zip(&servers) {
        h.app.use_engine(spec.id).unwrap();
        h.upload_fixture().await;
        h.upload_fixture().await;
        if enabled {
            tokio::time::timeout(Duration::from_secs(3), async {
                while fake.requests().is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("selected engine should warm on import");
        }
    }
    for fake in servers {
        let requests = fake.requests();
        assert_eq!(requests.len(), usize::from(enabled));
        if enabled {
            assert!(requests[0].head.starts_with("GET /health "));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_run_stream_and_save() {
    let fake = model();
    let h = harness(Some(&fake));
    assert_eq!(
        h.get("/api/status").await.json(),
        json!({"state": "connected"})
    );

    let id = h.upload_fixture().await;
    let docs = h.get("/api/docs").await.json();
    assert_eq!(docs.as_array().unwrap().len(), 1);
    let doc = &docs[0];
    assert_eq!(doc["id"], id.as_str());
    assert_eq!(doc["name"], "maths-3p.pdf");
    assert_eq!(
        (doc["pages"].as_u64(), doc["done"].as_u64()),
        (Some(3), Some(0))
    );
    assert_eq!(doc["running"], false);
    assert!(doc["addedAt"].as_u64().unwrap() > 1_700_000_000_000);
    assert_eq!(
        h.get(&format!("/api/docs/{id}/pages")).await.json(),
        json!([])
    );
    let file = h.get(&format!("/api/docs/{id}/file")).await;
    assert_eq!(file.headers[header::CONTENT_TYPE], "application/pdf");
    assert_eq!(file.body, std::fs::read(fixture()).unwrap());

    if std::env::var("ASTER_PREWARM").as_deref() == Ok("0") {
        assert!(fake.requests().is_empty(), "import woke the OCR server");
    }

    // The stream: the state first (nothing done, no job), then the run.
    let mut events = h.events(&id).await;
    assert_eq!(
        events.next().await,
        json!({"kind": "state", "total": 0, "done": [], "pending": [], "running": [], "failed": []})
    );
    let run = h
        .post(&format!("/api/docs/{id}/run"), json!({"pages": [1, 2, 3]}))
        .await;
    assert_eq!(run.status, StatusCode::NO_CONTENT);
    let seen = events.until_finished().await;
    let k = kinds(&seen);
    assert_eq!(k.iter().filter(|k| **k == "pageDone").count(), 3, "{k:?}");
    assert!(k.contains(&"started") && k.contains(&"tokens"), "{k:?}");
    assert!(!k.contains(&"state"), "state comes once: {k:?}");
    for e in seen.iter().filter(|e| e["kind"] == "pageDone") {
        let page = &e["page"];
        let base = page["figBase"].as_str().unwrap();
        assert!(
            base.starts_with("/api/figures/") && base.ends_with('/'),
            "{base}"
        );
        assert!(!page["md"].as_str().unwrap().is_empty());
    }

    // Now cached: listed, and counted.
    let pages = h.get(&format!("/api/docs/{id}/pages")).await.json();
    assert_eq!(pages.as_array().unwrap().len(), 3);
    assert_eq!(h.get("/api/docs").await.json()[0]["done"], 3);
    assert_eq!(chats(&fake), 3);

    let range = format!("/api/docs/{id}/pages?from=2&to=3");
    assert_eq!(h.get(&range).await.json(), json!([pages[1], pages[2]]));
    for query in ["from=0&to=1", "from=3&to=2", "from=1&to=4", "to=2"] {
        let response = h.get(&format!("/api/docs/{id}/pages?{query}")).await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST);
    }

    // Figures are served from figBase.
    let with_figure = pages
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["md"].as_str().unwrap().contains("](fig1.png)"))
        .expect("a page with a figure");
    let fig = h
        .get(&format!(
            "{}fig1.png",
            with_figure["figBase"].as_str().unwrap()
        ))
        .await;
    assert_eq!(fig.status, StatusCode::OK);
    assert_eq!(fig.headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(&fig.body[1..4], b"PNG");
    // Asked again with its tag: still the same, so no body.
    let uri = format!("{}fig1.png", with_figure["figBase"].as_str().unwrap());
    let req = h
        .request(Method::GET, &uri)
        .header(header::IF_NONE_MATCH, fig.headers[header::ETAG].clone())
        .body(Body::empty())
        .unwrap();
    let again = h.send(req).await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    assert!(again.body.is_empty());

    // A tab attaching now sees every page done, from the cache.
    let mut late = h.events(&id).await;
    let state = late.next().await;
    assert_eq!(state["kind"], "state");
    assert_eq!(state["done"], json!([1, 2, 3]));

    // Save, to the default folder (the settings').
    let saved = h
        .post(&format!("/api/docs/{id}/save"), json!({"onlyDone": false}))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text());
    let out = h.dir.path().join("out");
    let path = saved.json()["path"].as_str().unwrap().to_string();
    assert_eq!(Path::new(&path), out.join("maths-3p.md"));
    let note = std::fs::read_to_string(&path).unwrap();
    assert!(
        note.starts_with("---\nlink: [maths-3p.pdf](.pdf/maths-3p.pdf)\n---\n\n"),
        "{note}"
    );
    // The pages in order, with no marks between them.
    assert!(!note.contains("<!--"), "{note}");
    let at: Vec<usize> = h
        .pages(&id)
        .await
        .iter()
        .map(|p| note.find(plain_line(p)).unwrap())
        .collect();
    assert!(at.len() == 3 && at.is_sorted(), "{at:?}");
    assert!(note.contains("](.attachments/maths-3p/p"), "{note}");
    assert!(!note.contains("](fig1.png)"));
    let figs: Vec<String> = std::fs::read_dir(out.join(".attachments/maths-3p"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(!figs.is_empty());
    for f in &figs {
        assert!(
            note.contains(&format!(".attachments/maths-3p/{f})")),
            "{f} not embedded"
        );
    }

    // Again, to a folder given in the request: numbered, never overwritten.
    let other = h.dir.path().join("other folder");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("maths-3p.md"), "mine").unwrap();
    let saved = h
        .post(
            &format!("/api/docs/{id}/save"),
            json!({"folder": other.display().to_string(), "onlyDone": true}),
        )
        .await;
    assert_eq!(
        Path::new(saved.json()["path"].as_str().unwrap()),
        other.join("maths-3p 2.md")
    );
    assert_eq!(
        std::fs::read_to_string(other.join("maths-3p.md")).unwrap(),
        "mine"
    );

    // Nothing left running.
    let docs = h.get("/api/docs").await.json();
    assert!(
        docs.as_array()
            .unwrap()
            .iter()
            .all(|d| d["running"] == false)
    );

    h.never_saw_the_key();
    assert!(!events.raw.contains(KEY) && !late.raw.contains(KEY));
}

#[tokio::test(flavor = "multi_thread")]
async fn save_refuses_an_incomplete_document_unless_asked_for_done_pages() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    let mut events = h.events(&id).await;
    events.next().await;
    h.post(&format!("/api/docs/{id}/run"), json!({"pages": [2]}))
        .await;
    events.until_finished().await;

    let r = h
        .post(&format!("/api/docs/{id}/save"), json!({"onlyDone": false}))
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.json()["kind"], "incomplete");
    let out = h.dir.path().join("out");
    assert!(
        std::fs::read_dir(&out).unwrap().next().is_none(),
        "nothing written"
    );

    let r = h
        .post(&format!("/api/docs/{id}/save"), json!({"onlyDone": true}))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let note = std::fs::read_to_string(r.json()["path"].as_str().unwrap()).unwrap();
    let done = h.pages(&id).await;
    assert_eq!(done.len(), 1);
    assert!(note.contains(plain_line(&done[0])), "{note}");

    // Missing pages are found before a changed note.
    h.put(&format!("/api/docs/{id}/pages/2"), json!({"md": "changed"}))
        .await;
    let r = h
        .post(&format!("/api/docs/{id}/save"), json!({"onlyDone": false}))
        .await;
    assert_eq!(r.json()["kind"], "incomplete");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_range_saves_as_a_note_of_its_own() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    let mut events = h.events(&id).await;
    events.next().await;
    h.post(&format!("/api/docs/{id}/run"), json!({"pages": [2, 3]}))
        .await;
    events.until_finished().await;
    let save_uri = format!("/api/docs/{id}/save");
    let save = |body: Value| h.post(&save_uri, body);

    // Pages 2–3 are done, so they save though page 1 isn't.
    let r = save(json!({"onlyDone": false, "pages": [2, 3]})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let path = r.json()["path"].as_str().unwrap().to_string();
    assert!(path.ends_with("maths-3p p2–3.md"), "{path}");
    let note = std::fs::read_to_string(&path).unwrap();
    for page in h.pages(&id).await {
        assert!(note.contains(plain_line(&page)), "{note}");
    }

    // One page is named on its own; a range with a missing page is incomplete.
    let r = save(json!({"onlyDone": false, "pages": [3, 3]})).await;
    assert!(
        r.json()["path"]
            .as_str()
            .unwrap()
            .ends_with("maths-3p p3.md")
    );
    let r = save(json!({"onlyDone": false, "pages": [1, 2]})).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.json()["kind"], "incomplete");

    // Each part keeps its own record: saving 2–3 again changes nothing, and
    // the whole document is still a new note.
    let r = save(json!({"onlyDone": false, "pages": [2, 3]})).await;
    assert_eq!(r.json()["unchanged"], true);
    let r = save(json!({"onlyDone": true})).await;
    assert!(r.json()["path"].as_str().unwrap().ends_with("maths-3p.md"));

    for bad in [json!([0, 2]), json!([3, 2]), json!([2, 4])] {
        let r = save(json!({"onlyDone": true, "pages": bad})).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_read_again_is_sent_to_the_model_again() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    let mut events = h.events(&id).await;
    events.next().await;
    let run = format!("/api/docs/{id}/run");
    h.post(&run, json!({"pages": [1]})).await;
    events.until_finished().await;
    h.post(&run, json!({"pages": [1]})).await;
    events.until_finished().await;
    assert_eq!(chats(&fake), 1, "a done page comes from the cache");
    h.post(&run, json!({"pages": [1], "again": true})).await;
    let seen = events.until_finished().await;
    assert!(kinds(&seen).contains(&"started"), "{:?}", kinds(&seen));
    assert_eq!(chats(&fake), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_figure_route_names_nothing_but_cached_figures() {
    let h = harness(None);
    // Something worth stealing, just outside the cache.
    std::fs::create_dir_all(h.dir.path().join("cache")).unwrap();
    std::fs::write(h.dir.path().join("cache/fig1.png"), "secret").unwrap();
    let key = "0123456789abcdef0123456789abcdef";
    let settings = "0123456789abcdef";
    for uri in [
        format!("/api/figures/{key}/{settings}/fig1.png"),
        format!("/api/figures/{key}/{settings}/page.md"),
        format!("/api/figures/{key}/{settings}/..%2Ffig1.png"),
        format!("/api/figures/..%2F..%2F/{settings}/fig1.png"),
        format!("/api/figures/{key}/..%2F..%2F..%2F/fig1.png"),
        "/api/figures/../../cache/fig1.png".to_string(),
        "/api/figures/%2e%2e/%2e%2e/fig1.png".to_string(),
    ] {
        let r = h.get(&uri).await;
        assert!(r.status.is_client_error(), "{uri}: {}", r.status);
        assert!(!r.text().contains("secret"), "{uri}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_checks_saves_and_never_echoes_the_key() {
    let fake = model();
    let h = harness(None);
    assert_eq!(
        h.get("/api/status").await.json(),
        json!({"state": "notConnected"})
    );
    let id = h.upload_fixture().await;
    let r = h
        .post(&format!("/api/docs/{id}/run"), json!({"pages": [1]}))
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.json()["kind"], "notConnected");

    let r = h
        .post("/api/connect", json!({"url": fake.url, "key": KEY}))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), json!({"state": "connected"}));
    let file = base_file(h.dir.path());
    assert_eq!(config::load(&file).unwrap().key, KEY);
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    for uri in ["/api/status", "/api/settings", "/api/docs"] {
        assert_eq!(h.get(uri).await.status, StatusCode::OK, "{uri}");
    }

    // A refused key is reported, and not saved.
    let refusing = Fake::routed(|_, _, s| crate::ocr::fake::status(s, "401 Unauthorized", ""));
    let r = h
        .post(
            "/api/connect",
            json!({"url": refusing.url, "key": "sk-wrong"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_GATEWAY);
    assert_eq!(r.json()["kind"], "unauthorized");
    assert_eq!(config::load(&file).unwrap().key, KEY);
    h.never_saw_the_key();
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_document_stops_its_job_and_keeps_the_cache() {
    let gate = Gate::default();
    let fake = gated(&gate);
    let h = harness(Some(&fake));
    h.app.ocr.set_limit(1);
    let id = h.upload_fixture().await;
    let mut events = h.events(&id).await;
    events.next().await;
    h.post(&format!("/api/docs/{id}/run"), json!({"pages": [1, 2, 3]}))
        .await;
    while chats(&fake) < 1 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let del = h.delete(&format!("/api/docs/{id}")).await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    let after = events.until_finished().await;
    assert!(!kinds(&after).contains(&"pageDone"));
    assert_eq!(h.get("/api/docs").await.json(), json!([]));
    assert!(!docs(h.dir.path()).join(format!("{id}.pdf")).exists());
    assert_eq!(
        h.get(&format!("/api/docs/{id}/pages")).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.delete(&format!("/api/docs/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
    gate.open();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(chats(&fake), 1, "nothing more is sent");
    // The cache (here the page keys) is kept, and the same PDF comes back
    // under the same id.
    assert!(
        paths(h.dir.path())
            .keys
            .read_dir()
            .unwrap()
            .next()
            .is_some()
    );
    assert_eq!(h.upload_fixture().await, id);
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_requests_get_the_error_shape() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    let check = |r: &Reply, status: StatusCode, kind: &str| {
        assert_eq!(r.status, status, "{}", r.text());
        let j = r.json();
        assert_eq!(j["kind"], kind, "{j}");
        assert!(j["message"].is_string());
    };
    let run_uri = format!("/api/docs/{id}/run");
    let run = |body: Value| h.post(&run_uri, body);
    check(
        &h.get("/api/docs/0123456789abcdef/pages").await,
        StatusCode::NOT_FOUND,
        "notFound",
    );
    check(
        &h.get("/api/docs/..%2F..%2Fetc/pages").await,
        StatusCode::NOT_FOUND,
        "notFound",
    );
    check(
        &h.get("/api/nothing").await,
        StatusCode::NOT_FOUND,
        "notFound",
    );
    for body in [
        json!({"pages": [0]}),
        json!({"pages": [4]}),
        json!({"pages": []}),
        json!({"page": 1}),
    ] {
        check(&run(body).await, StatusCode::BAD_REQUEST, "invalid");
    }
    // Nothing done yet.
    check(
        &h.post(&format!("/api/docs/{id}/save"), json!({"onlyDone": true}))
            .await,
        StatusCode::BAD_REQUEST,
        "invalid",
    );
    check(
        &h.post(
            &format!("/api/docs/{id}/save"),
            json!({"folder": "/no/such/folder", "onlyDone": true}),
        )
        .await,
        StatusCode::BAD_REQUEST,
        "folder",
    );
    check(
        &h.put_settings("/no/such/folder").await,
        StatusCode::BAD_REQUEST,
        "folder",
    );
    check(
        &h.upload("x.pdf", b"not a pdf".to_vec()).await,
        StatusCode::BAD_REQUEST,
        "badPdf",
    );
    let wrong_type = h
        .request(Method::POST, "/api/docs?name=x.pdf")
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::from(std::fs::read(fixture()).unwrap()))
        .unwrap();
    check(
        &h.send(wrong_type).await,
        StatusCode::BAD_REQUEST,
        "invalid",
    );
    assert_eq!(h.get("/api/docs").await.json().as_array().unwrap().len(), 1);

    // Focus and stop with nothing running are fine.
    for path in ["focus", "stop"] {
        let r = h
            .post(&format!("/api/docs/{id}/{path}"), json!({"page": 2}))
            .await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{path}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_round_trip() {
    let h = harness(None);
    let out = h.dir.path().join("out");
    assert_eq!(
        h.get("/api/settings").await.json(),
        json!({"outputDir": out.display().to_string(), "engine": "mineru"})
    );
    let notes = h.dir.path().join("notes");
    std::fs::create_dir(&notes).unwrap();
    let r = h.put_settings(&notes.display().to_string()).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        h.get("/api/settings").await.json(),
        json!({"outputDir": notes.display().to_string(), "engine": "mineru"})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn another_engine_has_pages_of_its_own() {
    let cloud = model();
    let h = harness(Some(&cloud));
    let id = h.upload_fixture().await;
    h.run_pages(&id, &[1]).await;
    let theirs = h.pages(&id).await;
    assert_eq!(theirs.len(), 1);

    // Another engine's server: page 1 answered with page 2's text.
    let other = server(|_, s| answer(s, ANSWERS[1], 400, Duration::ZERO));
    h.post("/api/engine", json!({"engine": "xiaomi"})).await;
    assert_eq!(
        h.get(&format!("/api/docs/{id}/pages")).await.json(),
        json!([])
    );
    assert_eq!(h.get("/api/docs").await.json()[0]["done"], 0);
    let r = h
        .post("/api/connect", json!({"url": other.url, "key": KEY}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    h.run_pages(&id, &[1]).await;
    let ours = h.pages(&id).await;
    assert_ne!(ours[0]["md"], theirs[0]["md"]);
    assert_eq!(chats(&other), 1);

    // Back to the cloud model: its page again, from the cache.
    let r = h.post("/api/engine", json!({"engine": "mineru"})).await;
    assert_eq!(r.json(), json!({"state": "connected"}));
    assert_eq!(h.pages(&id).await, theirs);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_engine_reads_with_its_own_connection_file() {
    let cloud = model();
    let h = harness(Some(&cloud));
    let id = h.upload_fixture().await;
    let base = base_file(h.dir.path());

    for spec in ENGINES.iter().filter(|s| s.id != Engine::Mineru) {
        let file = spec.file;
        let (engine, model) = (serde_json::to_value(spec.id).unwrap(), spec.model);
        // Not deployed yet: chosen, and not connected, so the Connect form asks.
        let r = h.post("/api/engine", json!({"engine": engine})).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        assert_eq!(r.json(), json!({"state": "notConnected"}), "{engine}");
        assert_eq!(h.get("/api/settings").await.json()["engine"], engine);

        // Connecting saves the engine's file, asking for its model;
        // MinerU's is kept.
        let server = server(|_, s| answer(s, ANSWERS[1], 400, Duration::ZERO));
        let r = h
            .post("/api/connect", json!({"url": server.url, "key": KEY}))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        let saved = config::load(&base.with_file_name(file)).unwrap();
        assert_eq!(saved.url, server.url);
        assert_eq!(config::load(&base).unwrap().url, cloud.url);
        h.run_pages(&id, &[1]).await;
        let page = server
            .requests()
            .into_iter()
            .find(|r| r.head.starts_with("POST "));
        let page: Value = serde_json::from_str(&page.expect("the page was sent").body).unwrap();
        assert_eq!(page["model"], model, "{engine}: asked for its own model");
    }

    // Back to MinerU: its own connection again.
    let r = h.post("/api/engine", json!({"engine": "mineru"})).await;
    assert_eq!(r.json(), json!({"state": "connected"}));
}

#[tokio::test(flavor = "multi_thread")]
async fn choosing_an_engine_is_checked_and_remembered() {
    let cloud = model();
    let h = harness(Some(&cloud));
    let r = h.post("/api/engine", json!({"engine": "mineru"})).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(h.get("/api/settings").await.json()["engine"], "mineru");
    let r = h
        .post("/api/connect", json!({"url": cloud.url, "key": KEY}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let r = h.post("/api/engine", json!({"engine": "tesseract"})).await;
    assert!(r.status.is_client_error());
    assert!(r.json()["kind"].is_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn only_local_pages_may_call() {
    let h = harness(None);
    let with = |host: &str, origin: Option<&str>| {
        let mut b = Request::builder()
            .uri("/api/status")
            .header(header::HOST, host);
        if let Some(o) = origin {
            b = b.header(header::ORIGIN, o);
        }
        b.body(Body::empty()).unwrap()
    };
    for (host, origin) in [
        ("localhost:7070", None),
        ("127.0.0.1:7070", Some("http://127.0.0.1:7070")),
        ("localhost:5173", Some("http://localhost:5173")),
        ("[::1]:7070", None),
    ] {
        let r = h.send(with(host, origin)).await;
        assert_eq!(r.status, StatusCode::OK, "{host} {origin:?}");
    }
    for (host, origin) in [
        ("evil.example:7070", None),
        ("localhost.evil.example", None),
        ("localhost:7070", Some("https://evil.example")),
        ("localhost:7070", Some("null")),
        ("localhost:70x0", None),
    ] {
        let r = h.send(with(host, origin)).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{host} {origin:?}");
        assert_eq!(r.json()["kind"], "forbidden");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_ui_is_served_for_other_paths() {
    let h = harness(None);
    for uri in ["/", "/some/client/route"] {
        let r = h.get(uri).await;
        assert_eq!(r.status, StatusCode::OK);
        let kind = r.headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .to_string();
        assert!(kind.starts_with("text/html"), "{kind}");
        assert!(r.text().contains("Aster"));
    }
}

impl Harness {
    async fn put(&self, uri: &str, body: Value) -> Reply {
        let req = self
            .request(Method::PUT, uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        self.send(req).await
    }

    /// Run `pages` of `doc` and wait for the job to finish.
    async fn run_pages(&self, doc: &str, pages: &[u32]) -> Vec<Value> {
        let mut events = self.events(doc).await;
        events.next().await;
        let r = self
            .post(&format!("/api/docs/{doc}/run"), json!({ "pages": pages }))
            .await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
        events.until_finished().await
    }

    async fn pages(&self, doc: &str) -> Vec<Value> {
        let r = self.get(&format!("/api/docs/{doc}/pages")).await;
        r.json().as_array().unwrap().clone()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pages_carry_the_boxes_of_their_blocks() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    // Only page 1, so the fake answers it with page 1's recorded answer.
    let seen = h.run_pages(&id, &[1]).await;
    let done = seen.iter().find(|e| e["kind"] == "pageDone").unwrap();
    let page = &done["page"];
    assert_eq!(page["edited"], false);
    let boxes = page["boxes"].as_array().unwrap();
    assert_eq!(
        boxes[..3],
        [
            json!({"line": 0, "end": 1, "box": [88, 70, 239, 85]}),
            json!({"line": 2, "end": 3, "box": [99, 88, 454, 135]}),
            json!({"line": 4, "end": 5, "box": [99, 137, 266, 148]}),
        ]
    );
    let lines: Vec<&str> = page["md"].as_str().unwrap().split('\n').collect();
    assert_eq!(lines[0], "**Algorithm 3: QNN-H**");
    // The same from the cache.
    assert_eq!(h.pages(&id).await[0], *page);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_edit_is_kept_shown_saved_and_undone() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    let edit_uri = |n: &str| format!("/api/docs/{id}/pages/{n}");
    assert!(h.get(&edit_uri("1")).await.json().is_null());
    // Only done pages can be edited.
    let r = h.put(&edit_uri("1"), json!({"md": "mine"})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json()["kind"], "notFound");
    h.run_pages(&id, &[1]).await;
    let original = h.pages(&id).await[0].clone();
    assert!(!original["boxes"].as_array().unwrap().is_empty());

    let r = h.put(&edit_uri("1"), json!({"md": "My own words."})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let edited = r.json();
    assert_eq!(h.get(&edit_uri("1")).await.json(), edited);
    assert_eq!(
        h.get(&format!("/api/docs/{id}/index")).await.json(),
        json!({"done":[1],"edited":[1],"truncated":[]})
    );
    assert_eq!(edited["md"], "My own words.");
    assert_eq!(edited["edited"], true);
    assert_eq!(edited["boxes"], json!([]));
    assert_eq!(edited["figBase"], original["figBase"]);
    assert_eq!(h.pages(&id).await, std::slice::from_ref(&edited));

    for uri in [
        edit_uri("2"),
        edit_uri("9"),
        edit_uri("0"),
        edit_uri("x"),
        "/api/docs/0123456789abcdef/pages/1".into(),
    ] {
        let r = h.put(&uri, json!({"md": "x"})).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(r.json()["kind"], "notFound", "{uri}");
    }
    let long = "é".repeat(crate::edits::MAX_EDIT / 2 + 1);
    let r = h.put(&edit_uri("1"), json!({ "md": long })).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["kind"], "invalid");
    let r = h.put(&edit_uri("1"), json!({"text": "x"})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        h.pages(&id).await,
        std::slice::from_ref(&edited),
        "unchanged"
    );

    // Saved as edited.
    let saved = h
        .post(&format!("/api/docs/{id}/save"), json!({"onlyDone": true}))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text());
    let note = std::fs::read_to_string(saved.json()["path"].as_str().unwrap()).unwrap();
    assert!(
        note.ends_with("---\nlink: [maths-3p.pdf](.pdf/maths-3p.pdf)\n---\n\nMy own words.\n"),
        "{note}"
    );

    // Kept across deleting and adding the PDF again.
    h.delete(&format!("/api/docs/{id}")).await;
    assert_eq!(h.upload_fixture().await, id);
    assert_eq!(h.pages(&id).await, [edited]);

    // Undone: the model's page again; undoing again is fine.
    for _ in 0..2 {
        let r = h.delete(&format!("{}/edit", edit_uri("1"))).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        assert_eq!(r.json(), original);
    }
    assert_eq!(h.pages(&id).await, [original]);
    let r = h.delete(&format!("{}/edit", edit_uri("2"))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn running_a_page_again_drops_its_edit() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    h.run_pages(&id, &[1, 2]).await;
    for n in [1, 2] {
        let r = h
            .put(
                &format!("/api/docs/{id}/pages/{n}"),
                json!({ "md": format!("edit {n}") }),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK);
    }
    // Page 1 comes back from the cache: done at once, never started, nothing
    // sent to the model.
    let seen = h.run_pages(&id, &[1]).await;
    assert_eq!(kinds(&seen), ["pageDone", "finished"]);
    assert_eq!(seen[0]["page"]["edited"], false);
    assert_eq!(chats(&fake), 2);
    let pages = h.pages(&id).await;
    assert_eq!(pages[0], seen[0]["page"]);
    assert_eq!(pages[1]["edited"], true);
    assert_eq!(pages[1]["md"], "edit 2");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_cant_start_keeps_the_edits() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    h.run_pages(&id, &[1]).await;
    h.put(&format!("/api/docs/{id}/pages/1"), json!({"md": "kept"}))
        .await;
    h.app.ocr.shutdown();
    // The same folders, with no connection.
    std::fs::remove_file(base_file(h.dir.path())).unwrap();
    let h2 = open(h.dir);
    let r = h2
        .post(&format!("/api/docs/{id}/run"), json!({"pages": [1]}))
        .await;
    assert_eq!(r.json()["kind"], "notConnected");
    assert_eq!(h2.pages(&id).await[0]["md"], "kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn documents_count_their_failed_pages() {
    // The first page asked for fails; the other waits for the gate.
    let gate = Gate::default();
    let held = gate.clone();
    let fake = server(move |n, s| {
        if n == 0 {
            crate::ocr::fake::status(s, "400 Bad Request", "{}");
        } else {
            held.wait();
            answer(s, PAGE, 4, Duration::ZERO);
        }
    });
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    assert_eq!(h.get("/api/docs").await.json()[0]["failed"], 0);
    let mut events = h.events(&id).await;
    events.next().await;
    h.post(&format!("/api/docs/{id}/run"), json!({"pages": [1, 3]}))
        .await;
    loop {
        let e = events.next().await;
        if e["kind"] == "pageFailed" {
            break;
        }
    }
    let doc = &h.get("/api/docs").await.json()[0];
    assert_eq!(doc["failed"], 1);
    assert_eq!(doc["running"], true);
    // How far the job has got: none of its 2 pages done (one failed).
    assert_eq!(doc["job"], json!({"done": 0, "total": 2}));
    gate.open();
    events.until_finished().await;
    // A finished job leaves the queue (on the runner's next take), and its
    // count goes with it.
    let mut doc = Value::Null;
    for _ in 0..100 {
        doc = h.get("/api/docs").await.json()[0].clone();
        if doc["failed"] == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(doc["failed"], 0);
    assert_eq!(doc["done"], 1);
    assert!(doc.get("job").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_again_asks_first_and_can_replace_the_note() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    h.run_pages(&id, &[1, 2, 3]).await;
    let save_uri = format!("/api/docs/{id}/save");
    let save = |body: Value| h.post(&save_uri, body);
    let out = h.dir.path().join("out");
    let note = out.join("maths-3p.md");
    let reply =
        |unchanged: bool| json!({"path": note.display().to_string(), "unchanged": unchanged});
    let got = |r: &Reply| {
        let j = r.json();
        json!({"path": j["path"], "unchanged": j["unchanged"]})
    };

    let r = save(json!({"onlyDone": false})).await;
    assert_eq!(got(&r), reply(false));
    let first = std::fs::read_to_string(&note).unwrap();
    // The same again: nothing written.
    let r = save(json!({"onlyDone": false})).await;
    assert_eq!(got(&r), reply(true));

    // An edited page: asks, naming the note. The page edited is the one
    // with figures (which page that is depends on the fake's order).
    let pages = h.pages(&id).await;
    let with_figures = pages
        .iter()
        .find(|p| p["md"].as_str().unwrap().contains("](fig1.png)"))
        .expect("a page with a figure")["page"]
        .as_u64()
        .unwrap();
    h.put(
        &format!("/api/docs/{id}/pages/{with_figures}"),
        json!({"md": "My page, without figures."}),
    )
    .await;
    let r = save(json!({"onlyDone": false})).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.json(), json!({"kind": "saved", "message": "maths-3p.md"}));
    // The note changed in Obsidian since.
    std::fs::write(&note, format!("{first}\nA thought.\n")).unwrap();
    let r = save(json!({"onlyDone": false})).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(
        r.json(),
        json!({"kind": "savedEdited", "message": "maths-3p.md"})
    );
    assert!(
        std::fs::read_to_string(&note)
            .unwrap()
            .ends_with("A thought.\n")
    );

    // Replaced in place; the edited page's figures go, as nothing uses
    // them now, and every figure left is used.
    let figures = |prefix: &str| -> Vec<String> {
        std::fs::read_dir(out.join(".attachments/maths-3p"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|f| f.starts_with(prefix))
            .collect()
    };
    let gone = format!("p{with_figures}-fig");
    assert!(!figures(&gone).is_empty());
    let r = save(json!({"onlyDone": false, "mode": "replace"})).await;
    assert_eq!(got(&r), reply(false));
    let text = std::fs::read_to_string(&note).unwrap();
    assert!(text.contains("\n\nMy page, without figures.\n"), "{text}");
    assert!(!text.contains("A thought."));
    assert_eq!(figures(&gone), Vec::<String>::new());
    for f in figures("") {
        assert!(text.contains(&format!(".attachments/maths-3p/{f})")), "{f}");
    }
    assert_eq!(got(&save(json!({"onlyDone": false})).await), reply(true));

    // Or a new note beside it, which the next save compares with.
    let r = save(json!({"onlyDone": false, "mode": "new"})).await;
    let second = out.join("maths-3p 2.md");
    assert_eq!(r.json()["path"], second.display().to_string());
    assert_eq!(r.json()["unchanged"], false);
    let r = save(json!({"onlyDone": false})).await;
    assert_eq!(r.json()["path"], second.display().to_string());
    assert_eq!(r.json()["unchanged"], true);

    let r = save(json!({"onlyDone": false, "mode": "overwrite"})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["kind"], "invalid");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_note_comes_with_a_link_to_open_it_in_orchid() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    h.run_pages(&id, &[1]).await;
    let vault = h.dir.path().join("My Vault");
    let folder = vault.join("Notes #1 ü");
    std::fs::create_dir_all(&folder).unwrap();
    let r = h
        .post(
            &format!("/api/docs/{id}/save"),
            json!({"folder": folder.display().to_string(), "onlyDone": true}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let note = folder.join("maths-3p.md");
    assert_eq!(r.json()["path"], note.display().to_string());
    let url = r.json()["openUrl"].as_str().unwrap().to_string();
    let encoded = url.strip_prefix("orchid://open?path=").unwrap();
    assert!(
        encoded.ends_with("/My%20Vault/Notes%20%231%20%C3%BC/maths-3p.md"),
        "{url}"
    );
    let decoded = percent_encoding::percent_decode_str(encoded)
        .decode_utf8()
        .unwrap();
    assert_eq!(decoded, note.to_string_lossy());
}

#[tokio::test(flavor = "multi_thread")]
async fn engines_report_which_ones_are_connected() {
    let fake = model();
    let h = harness(Some(&fake));
    let by_id = |list: &Value, id: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == id)
            .unwrap()
            .clone()
    };
    let list = h.get("/api/engines").await.json();
    assert_eq!(by_id(&list, "mineru")["connected"], true);
    assert_eq!(by_id(&list, "xiaomi")["connected"], false);
    assert_eq!(by_id(&list, "surya")["connected"], false);
    assert_eq!(by_id(&list, "chandra")["connected"], false);

    // Connecting Xiaomi flips it to connected.
    h.post("/api/engine", json!({"engine": "xiaomi"})).await;
    let r = h
        .post("/api/connect", json!({"url": fake.url, "key": KEY}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let list = h.get("/api/engines").await.json();
    assert_eq!(by_id(&list, "xiaomi")["connected"], true);
}

#[tokio::test]
async fn benchmark_reads_are_isolated() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    let path = format!("/api/docs/{id}/benchmark");
    assert!(h.get("/api/benchmark").await.json().is_null());
    let invalid = h.post(&path, json!({"engine":"mineru","pages":[0]})).await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let result = h.post(&path, json!({"engine":"mineru","pages":[2]})).await;
    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.json()[0]["page"], 2);
    assert!(h.pages(&id).await.is_empty());
    assert_eq!(h.get("/api/settings").await.json()["engine"], "mineru");
}

#[tokio::test(flavor = "multi_thread")]
async fn background_preset_keeps_the_base_model_and_protects_existing_pages() {
    let base = model();
    let h = harness(Some(&base));
    let id = h.upload_fixture().await;
    let other = server(|_, s| answer(s, ANSWERS[1], 400, Duration::ZERO));
    config::save(
        &base_file(h.dir.path()).with_file_name(Engine::Xiaomi.spec().file),
        &Connection {
            url: other.url.clone(),
            key: KEY.into(),
        },
    )
    .unwrap();
    let path = format!("/api/docs/{id}/run");
    let mut events = h.events(&id).await;
    events.next().await;
    let body = json!({"pages":[1], "engine":"xiaomi"});
    let r = h.post(&path, body.clone()).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
    events.until_finished().await;
    assert_eq!(chats(&base), 0);
    assert_eq!(chats(&other), 1);
    assert_eq!(h.get("/api/settings").await.json()["engine"], "mineru");
    assert_eq!(
        h.get(&format!("/api/docs/{id}/choices")).await.json()["1"],
        "xiaomi"
    );
    let edited = h
        .put(
            &format!("/api/docs/{id}/pages/1"),
            json!({"md":"keep this edit"}),
        )
        .await;
    assert_eq!(edited.status, StatusCode::OK);
    assert_eq!(h.post(&path, body).await.status, StatusCode::BAD_REQUEST);
    h.run_pages(&id, &[2]).await;
    assert_eq!(chats(&base), 1);
    assert_eq!(h.pages(&id).await[0]["md"], "keep this edit");
}

#[tokio::test]
async fn save_keeps_the_pdf_name_and_page_content() {
    let fake = model();
    let h = harness(Some(&fake));
    let id = h.upload_fixture().await;
    h.run_pages(&id, &[1]).await;
    let uri = format!("/api/docs/{id}/pages/1");
    let md = "# ---\n\nBy Alice\n\n# Chapter one";
    assert_eq!(h.put(&uri, json!({"md": md})).await.status, StatusCode::OK);
    let saved = h
        .post(&format!("/api/docs/{id}/save"), json!({"onlyDone": true}))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text());
    let reply = saved.json();
    let path = reply["path"].as_str().unwrap();
    assert!(path.ends_with("/maths-3p.md"), "got {path}");
    let copy = std::path::Path::new(path)
        .parent()
        .unwrap()
        .join(".pdf/maths-3p.pdf");
    let original = std::fs::read(fixture()).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), original);
    std::fs::remove_file(&copy).unwrap();
    let again = h
        .post(&format!("/api/docs/{id}/save"), json!({"onlyDone": true}))
        .await;
    assert_eq!(again.json()["unchanged"], true);
    assert_eq!(std::fs::read(copy).unwrap(), original);
    let note = std::fs::read_to_string(path).unwrap();
    assert!(
        note.ends_with(
            "---\nlink: [maths-3p.pdf](.pdf/maths-3p.pdf)\n---\n\n# ---\n\nBy Alice\n\n# Chapter one\n"
        ),
        "{note}"
    );
    assert_eq!(h.get(&uri).await.json()["md"], md);
}

#[tokio::test(flavor = "multi_thread")]
async fn conversions_persist_durably_with_model_across_switches_and_restarts() {
    let cloud = model();
    let h = harness(Some(&cloud));
    let id = h.upload_fixture().await;
    h.run_pages(&id, &[1, 2]).await;

    // Pages carry the engine that converted them, and live in durable data/pages.
    let pages = h.pages(&id).await;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0]["engine"], "mineru");
    assert!(h.dir.path().join("data/pages").is_dir());

    // Switching to another engine still reports the saved MinerU conversion.
    h.post("/api/engine", json!({"engine": "chandra"})).await;
    let docs = h.get("/api/docs").await.json();
    assert_eq!(docs[0]["done"], 0);
    assert_eq!(
        docs[0]["conversions"],
        json!([{"engine": "mineru", "done": 2}])
    );

    // Even if cache/ is wiped and the app restarts, the conversion and its model survive.
    let _ = std::fs::remove_dir_all(h.dir.path().join("cache"));
    let restarted = App::open(&dirs(h.dir.path()), quick_client);
    let listed = restarted.list();
    assert_eq!(listed[0].done, 0);
    assert_eq!(
        listed[0].conversions,
        Some(vec![crate::app::DocConversion {
            engine: Engine::Mineru,
            done: 2,
        }])
    );
    restarted.use_engine(Engine::Mineru).unwrap();
    assert_eq!(restarted.pages(&id, None).unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn preset_conversion_records_model_in_saved_note_front_matter() {
    let base = model();
    let other = server(|_, s| answer(s, ANSWERS[1], 400, Duration::ZERO));
    let h = harness(Some(&base));
    let id = h.upload_fixture().await;
    config::save(
        &base_file(h.dir.path()).with_file_name(Engine::Xiaomi.spec().file),
        &Connection {
            url: other.url.clone(),
            key: KEY.into(),
        },
    )
    .unwrap();
    let mut events = h.events(&id).await;
    events.next().await;
    let r = h
        .post(
            &format!("/api/docs/{id}/run"),
            json!({"pages":[1], "engine":"xiaomi"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
    events.until_finished().await;

    let docs = h.get("/api/docs").await.json();
    assert_eq!(
        docs[0]["conversions"],
        json!([{"engine": "xiaomi", "done": 1}])
    );
    let saved = h
        .post(&format!("/api/docs/{id}/save"), json!({"onlyDone": true}))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text());
    let note = std::fs::read_to_string(saved.json()["path"].as_str().unwrap()).unwrap();
    assert!(!note.contains("ocr:"), "got {note}");
}
