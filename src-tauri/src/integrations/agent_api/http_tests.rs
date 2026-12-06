//! Route tests over real HTTP, with a fake window (bridge) and a fake backend.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::backend::Backend;
use super::bridge::{BridgeError, Frontend};
use super::server::{Ctx, HEADER_READ_TIMEOUT, MAX_BODY_BYTES, MAX_CONNECTIONS, serve_with_limits};

const TOKEN: &str = "abababababababababababababababababababababababababababababababab";

type Responder = Box<dyn Fn(&str, &Value) -> Result<Value, BridgeError> + Send + Sync>;

struct FakeFrontend {
    calls: Mutex<Vec<(String, Value)>>,
    respond: Responder,
}

impl FakeFrontend {
    fn actions(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(a, _)| a.clone())
            .collect()
    }
    fn last(&self, action: &str) -> Value {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(a, _)| a == action)
            .map(|(_, v)| v.clone())
            .unwrap_or(Value::Null)
    }
}

impl Frontend for FakeFrontend {
    fn request(
        &self,
        action: &str,
        args: Value,
        _: Duration,
    ) -> BoxFuture<'static, Result<Value, BridgeError>> {
        let result = (self.respond)(action, &args);
        self.calls.lock().unwrap().push((action.to_string(), args));
        Box::pin(async move { result })
    }
}

#[derive(Default)]
struct FakeBackend {
    calls: Mutex<Vec<(String, Value)>>,
    /// Extra entries of `list_luts`.
    luts: Mutex<Vec<Value>>,
}

fn test_jpeg(width: u32, height: u32) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(width, height, image::Rgb([200, 100, 50]));
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
        .encode_image(&img)
        .unwrap();
    out
}

impl Backend for FakeBackend {
    fn list_images(&self, folder: String) -> BoxFuture<'static, Result<Vec<Value>, String>> {
        self.calls
            .lock()
            .unwrap()
            .push(("list_images".into(), json!(folder)));
        let file = json!({"path": format!("{folder}/a.jpg"), "rating": 2, "tags": ["user:x"], "is_edited": true});
        Box::pin(async move { Ok(vec![file]) })
    }
    fn saved_adjustments(&self, path: String) -> BoxFuture<'static, Result<Value, String>> {
        self.calls
            .lock()
            .unwrap()
            .push(("saved_adjustments".into(), json!(path)));
        Box::pin(async move { Ok(json!({"exposure": 0.1})) })
    }
    fn render_jpeg(
        &self,
        path: String,
        adjustments: Value,
    ) -> BoxFuture<'static, Result<Vec<u8>, String>> {
        self.calls
            .lock()
            .unwrap()
            .push(("render_jpeg".into(), json!([path, adjustments])));
        Box::pin(async move { Ok(test_jpeg(400, 300)) })
    }
    fn list_presets(&self) -> BoxFuture<'static, Result<Value, String>> {
        Box::pin(
            async move { Ok(json!([{"preset": {"id": "p1", "name": "Warm", "adjustments": {}}}])) },
        )
    }
    fn list_luts(&self) -> BoxFuture<'static, Result<Value, String>> {
        let mut luts = vec![json!({"name": "Film", "path": "/l/film.cube", "isBuiltIn": true})];
        luts.extend(self.luts.lock().unwrap().iter().cloned());
        Box::pin(async move { Ok(json!(luts)) })
    }
}

struct Server {
    port: u16,
    frontend: Arc<FakeFrontend>,
    backend: Arc<FakeBackend>,
    dir: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A temp dir with `photos/a.jpg`, `photos/notes.txt`, `look.cube` and an `exports/` root.
async fn start(respond: Responder) -> Server {
    start_limited(respond, MAX_CONNECTIONS, HEADER_READ_TIMEOUT).await
}

async fn start_limited(
    respond: Responder,
    max_connections: usize,
    header_read_timeout: Duration,
) -> Server {
    start_with(respond, max_connections, header_read_timeout, &[]).await
}

/// `library`: sub-folders of the temp dir used as library roots (empty: the whole temp dir).
async fn start_with(
    respond: Responder,
    max_connections: usize,
    header_read_timeout: Duration,
    library: &[&str],
) -> Server {
    let dir = std::env::temp_dir().join(format!("agent-api-http-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    std::fs::create_dir_all(dir.join("photos")).unwrap();
    std::fs::create_dir_all(dir.join("exports")).unwrap();
    std::fs::write(dir.join("photos/a.jpg"), b"x").unwrap();
    std::fs::write(dir.join("photos/notes.txt"), b"x").unwrap();
    std::fs::write(dir.join("look.cube"), b"x").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let frontend = Arc::new(FakeFrontend {
        calls: Mutex::new(Vec::new()),
        respond,
    });
    let backend = Arc::new(FakeBackend::default());
    let ctx = Arc::new(Ctx::new(
        TOKEN.into(),
        port,
        "9.9.9".into(),
        frontend.clone(),
        backend.clone(),
        vec![dir.join("exports")],
        if library.is_empty() {
            vec![dir.clone()]
        } else {
            library.iter().map(|sub| dir.join(sub)).collect()
        },
    ));
    tokio::spawn(serve_with_limits(
        listener,
        ctx,
        max_connections,
        header_read_timeout,
    ));
    Server {
        port,
        frontend,
        backend,
        dir,
    }
}

fn editor(action: &str, args: &Value) -> Result<Value, BridgeError> {
    match action {
        "status" => Ok(json!({
            "image": { "path": "/photos/a.jpg", "state": "ready", "isReady": true },
            "revision": 7,
            "library": { "currentFolder": "/photos", "loading": false },
        })),
        "render_input" => Ok(json!({ "path": "/photos/open.jpg", "adjustments": {"exposure": 1} })),
        "export_status" => Ok(json!({ "status": "success", "exportedCount": 1 })),
        _ => Ok(json!({ "echo": args })),
    }
}

struct Reply {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

async fn send_raw(port: u16, method: &str, path: &str, extra: &[String], body: &str) -> Reply {
    let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    for line in extra {
        request.push_str(line);
        request.push_str("\r\n");
    }
    request.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    request.push_str(body);

    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    // The server may answer (413) and close before the whole body is written: ignore that.
    let _ = stream.write_all(request.as_bytes()).await;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 16384];
    loop {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
        }
    }
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(raw.len());
    let headers = String::from_utf8_lossy(&raw[..split]).to_string();
    let status = headers.split(' ').nth(1).unwrap().parse().unwrap();
    let body = raw.get(split + 4..).unwrap_or_default().to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

fn auth(port: u16) -> Vec<String> {
    vec![
        format!("Host: 127.0.0.1:{port}"),
        format!("Authorization: Bearer {TOKEN}"),
    ]
}

fn json_auth(port: u16) -> Vec<String> {
    let mut h = auth(port);
    h.push("Content-Type: application/json".into());
    h
}

async fn get(s: &Server, path: &str) -> Reply {
    send_raw(s.port, "GET", path, &auth(s.port), "").await
}

async fn post(s: &Server, path: &str, body: Value) -> Reply {
    send_raw(s.port, "POST", path, &json_auth(s.port), &body.to_string()).await
}

fn photo(s: &Server) -> String {
    s.dir.join("photos/a.jpg").to_string_lossy().into_owned()
}

// ----------------------------------------------------------------------------------------------
// Security and plumbing

#[tokio::test]
async fn status_reports_version_revision_and_open_image() {
    let s = start(Box::new(editor)).await;
    let r = get(&s, "/v1/status").await;
    assert_eq!(r.status, 200);
    let body = r.json();
    assert_eq!(body["data"]["version"], "9.9.9");
    assert_eq!(body["data"]["agentApi"]["apiVersion"], 2);
    assert_eq!(body["data"]["frontend"], "ok");
    assert_eq!(body["data"]["image"]["state"], "ready");
    assert_eq!(body["data"]["revision"], 7);
}

#[tokio::test]
async fn status_still_answers_when_window_does_not() {
    let s = start(Box::new(|_, _| Err(BridgeError::Timeout))).await;
    let r = get(&s, "/v1/status").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["data"]["frontend"], "unreachable");
    assert_eq!(r.json()["data"]["image"], Value::Null);
}

#[tokio::test]
async fn every_route_requires_token_host_and_no_origin() {
    let s = start(Box::new(editor)).await;
    for (method, path) in super::routes::ROUTES {
        let host_only = vec![format!("Host: 127.0.0.1:{}", s.port)];
        let r = send_raw(s.port, method, path, &host_only, "").await;
        assert_eq!(r.status, 401, "{method} {path} without token");

        let mut with_origin = auth(s.port);
        with_origin.push("Origin: http://evil.example".into());
        let r = send_raw(s.port, method, path, &with_origin, "").await;
        assert_eq!(r.status, 403, "{method} {path} with Origin");

        let foreign = vec![
            format!("Host: rebind.example:{}", s.port),
            format!("Authorization: Bearer {TOKEN}"),
        ];
        let r = send_raw(s.port, method, path, &foreign, "").await;
        assert_eq!(r.status, 403, "{method} {path} with foreign Host");
    }
    assert!(
        s.frontend.actions().is_empty(),
        "frontend must not be reached"
    );
}

/// Reads until the server closes the connection; panics if it stays open longer than `within`.
async fn closed_by_server(stream: &mut TcpStream, within: Duration) {
    let mut buf = [0u8; 1024];
    tokio::time::timeout(within, async {
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    })
    .await
    .expect("the server should have closed the connection");
}

#[tokio::test]
async fn idle_connections_are_capped_and_timed_out() {
    // Regression: unauthenticated idle connections were kept forever, so any local process (of
    // any user) could use up the app's file descriptors ("Too many open files" when opening photos).
    let s = start_limited(Box::new(editor), 2, Duration::from_millis(300)).await;
    let mut idle1 = TcpStream::connect(("127.0.0.1", s.port)).await.unwrap();
    let mut idle2 = TcpStream::connect(("127.0.0.1", s.port)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Every slot is taken: a new connection is closed at once instead of holding a descriptor.
    let mut extra = TcpStream::connect(("127.0.0.1", s.port)).await.unwrap();
    closed_by_server(&mut extra, Duration::from_millis(250)).await;

    // Connections that never send complete headers are closed after the header timeout.
    closed_by_server(&mut idle1, Duration::from_secs(3)).await;
    closed_by_server(&mut idle2, Duration::from_secs(3)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    // The slots are free again for the real client.
    assert_eq!(get(&s, "/v1/status").await.status, 200);
}

#[tokio::test]
async fn unknown_route_wrong_method_media_type_and_size() {
    let s = start(Box::new(editor)).await;
    assert_eq!(get(&s, "/v1/nope").await.status, 404);
    assert_eq!(get(&s, "/v1/undo").await.status, 405);
    let r = send_raw(
        s.port,
        "POST",
        "/v1/adjustments",
        &auth(s.port),
        r#"{"exposure":1}"#,
    )
    .await;
    assert_eq!(r.status, 415);
    let big = format!(r#"{{"exposure":1,"pad":"{}"}}"#, "x".repeat(MAX_BODY_BYTES));
    let r = send_raw(s.port, "POST", "/v1/adjustments", &json_auth(s.port), &big).await;
    assert_eq!(r.status, 413);
    // An empty POST body is fine for routes without arguments.
    let r = send_raw(s.port, "POST", "/v1/undo", &auth(s.port), "").await;
    assert_eq!(r.status, 200);
    let r = post(&s, "/v1/undo", json!({"x": 1})).await;
    assert_eq!(r.status, 400);
}

#[tokio::test]
async fn frontend_errors_map_to_http_status() {
    let cases = [
        ("no_image", 409),
        ("image_not_ready", 409),
        ("revision_conflict", 409),
        ("superseded", 409),
        ("unknown_adjustment", 400),
        ("out_of_range", 400),
        ("not_found", 404),
        ("ai_unavailable", 503),
        ("ai_failed", 502),
        ("ai_timeout", 504),
        ("load_timeout", 504),
        ("something_else", 500),
    ];
    for (code, status) in cases {
        let s = start(Box::new(move |_, _| {
            Err(BridgeError::Frontend {
                code: code.into(),
                message: "m".into(),
            })
        }))
        .await;
        let r = post(&s, "/v1/adjustments", json!({"exposure": 1})).await;
        assert_eq!(r.status, status, "{code}");
        assert_eq!(r.json()["error"]["code"], code);
    }
    let s = start(Box::new(|_, _| Err(BridgeError::Timeout))).await;
    let r = post(&s, "/v1/adjustments", json!({"exposure": 1})).await;
    assert_eq!(r.status, 504);
    assert_eq!(r.json()["error"]["code"], "frontend_timeout");
}

// ----------------------------------------------------------------------------------------------
// Adjustments

#[tokio::test]
async fn adjustment_patches_are_normalised_and_forwarded() {
    let s = start(Box::new(editor)).await;
    let r = post(&s, "/v1/adjustments", json!({"exposure": 0.7})).await;
    assert_eq!(r.status, 200);
    assert_eq!(
        s.frontend.last("set_adjustments"),
        json!({"set": {"exposure": 0.7}, "delta": {}, "expectedRevision": null, "label": null})
    );

    let r = post(
        &s,
        "/v1/adjustments",
        json!({"set": {"hsl.blues.saturation": -20, "monochromeEnabled": true, "toneMapper": "basic"},
               "delta": {"contrast": 10}, "expectedRevision": 3, "label": "warmer"}),
    )
    .await;
    assert_eq!(r.status, 200);
    let sent = s.frontend.last("set_adjustments");
    assert_eq!(sent["set"]["hsl.blues.saturation"], -20);
    assert_eq!(sent["delta"]["contrast"], 10.0);
    assert_eq!(sent["expectedRevision"], 3);
    assert_eq!(sent["label"], "warmer");
}

#[tokio::test]
async fn bad_adjustment_bodies_never_reach_the_window() {
    let s = start(Box::new(editor)).await;
    for body in [
        json!({"exposure": "1".repeat(100)}),
        json!({"exposure": [1]}),
        json!({"exposure": null}),
        json!({"set": 1}),
        json!({"delta": {"exposure": "x"}}),
        json!({"set": {"exposure": 1}, "delta": {"exposure": 1}}),
        json!({"set": {"../x": 1}}),
        json!({"set": {"a..b": 1}}),
        json!({"expectedRevision": -1, "exposure": 1}),
        json!({"label": "line\nbreak", "exposure": 1}),
        json!([1]),
    ] {
        let r = post(&s, "/v1/adjustments", body.clone()).await;
        assert_eq!(r.status, 400, "{body}");
    }
    assert!(s.frontend.actions().is_empty());
}

#[tokio::test]
async fn copy_reset_and_masks_validate_their_arguments() {
    let s = start(Box::new(editor)).await;
    let p = photo(&s);
    assert_eq!(
        post(&s, "/v1/adjustments/copy", json!({"to": [p]}))
            .await
            .status,
        200
    );
    assert_eq!(s.frontend.last("copy_adjustments")["from"], Value::Null);
    assert_eq!(
        post(&s, "/v1/adjustments/copy", json!({"to": []}))
            .await
            .status,
        400
    );
    assert_eq!(
        post(&s, "/v1/adjustments/copy", json!({"to": ["/nope/x.jpg"]}))
            .await
            .status,
        400
    );
    assert_eq!(
        post(&s, "/v1/adjustments/reset", json!({"expectedRevision": 2}))
            .await
            .status,
        200
    );

    // masks
    assert_eq!(
        post(&s, "/v1/masks/ai", json!({"kind": "text"}))
            .await
            .status,
        400
    );
    assert_eq!(
        post(&s, "/v1/masks/ai", json!({"kind": "moon"}))
            .await
            .status,
        400
    );
    assert_eq!(
        post(
            &s,
            "/v1/masks/ai",
            json!({"kind": "sky", "rect": {"x":0,"y":0,"width":1,"height":1}})
        )
        .await
        .status,
        400
    );
    assert_eq!(
        post(
            &s,
            "/v1/masks/ai",
            json!({"kind": "subject", "rect": {"x":0,"y":0,"width":2,"height":1}})
        )
        .await
        .status,
        400
    );
    let r = post(
        &s,
        "/v1/masks/ai",
        json!({"kind": "sky", "name": "Sky", "set": {"exposure": -0.5}}),
    )
    .await;
    assert_eq!(r.status, 200);
    let sent = s.frontend.last("create_ai_mask");
    assert_eq!(sent["kind"], "sky");
    assert_eq!(sent["set"]["exposure"], -0.5);
    assert_eq!(sent["invert"], false);

    assert_eq!(
        post(&s, "/v1/masks/update", json!({"set": {"exposure": 1}}))
            .await
            .status,
        400,
        "maskId required"
    );
    let r = post(
        &s,
        "/v1/masks/update",
        json!({"maskId": "m1", "opacity": 50, "delta": {"saturation": 5}}),
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(s.frontend.last("update_mask")["opacity"], 50.0);
    assert_eq!(
        post(
            &s,
            "/v1/masks/update",
            json!({"maskId": "m1", "opacity": 101})
        )
        .await
        .status,
        400
    );
    assert_eq!(
        post(&s, "/v1/masks/delete", json!({"maskId": "m1"}))
            .await
            .status,
        200
    );
}

// ----------------------------------------------------------------------------------------------
// Library

#[tokio::test]
async fn library_routes_validate_paths_before_the_window() {
    let s = start(Box::new(editor)).await;
    let folder = s.dir.join("photos").to_string_lossy().into_owned();

    for (route, body) in [
        ("/v1/library/open", json!({"folder": "relative/dir"})),
        (
            "/v1/library/open",
            json!({"folder": format!("{folder}/../photos")}),
        ),
        ("/v1/library/open", json!({"folder": photo(&s)})),
        ("/v1/library/select", json!({"path": "/does/not/exist.jpg"})),
        (
            "/v1/library/select",
            json!({"path": s.dir.join("photos/notes.txt")}),
        ),
        ("/v1/library/select", json!({"path": folder})),
    ] {
        let r = post(&s, route, body.clone()).await;
        assert_eq!(r.status, 400, "{route} {body}");
        assert_eq!(r.json()["error"]["code"], "invalid_path");
    }
    assert!(s.frontend.actions().is_empty());

    assert_eq!(
        post(
            &s,
            "/v1/library/open",
            json!({"folder": format!("{folder}/")})
        )
        .await
        .status,
        200
    );
    assert_eq!(s.frontend.last("open_folder")["folder"], folder);
    assert_eq!(
        post(&s, "/v1/library/select", json!({"path": photo(&s)}))
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn images_are_listed_from_the_given_or_current_folder() {
    let s = start(Box::new(editor)).await;
    let folder = s.dir.join("photos").to_string_lossy().into_owned();
    let r = post(&s, "/v1/library/images", json!({"folder": folder})).await;
    assert_eq!(r.status, 200);
    let data = r.json()["data"].clone();
    assert_eq!(data["count"], 1);
    assert_eq!(data["images"][0]["tags"], json!(["x"]));
    assert_eq!(data["images"][0]["edited"], true);

    let r = post(&s, "/v1/library/images", json!({})).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["data"]["folder"], "/photos");

    let s = start(Box::new(|action, _| match action {
        "status" => Ok(json!({"library": {"currentFolder": null}})),
        _ => Ok(json!({})),
    }))
    .await;
    let r = post(&s, "/v1/library/images", json!({})).await;
    assert_eq!(r.status, 409);
    assert_eq!(r.json()["error"]["code"], "no_folder");
}

#[tokio::test]
async fn metadata_changes_are_checked() {
    let s = start(Box::new(editor)).await;
    let p = photo(&s);
    for body in [
        json!({"paths": [p], "rating": 6}),
        json!({"paths": [p], "rating": 2.5}),
        json!({"paths": [p], "flag": "maybe"}),
        json!({"paths": [p], "colorLabel": "pink"}),
        json!({"paths": [p], "addTags": ["user:x"]}),
        json!({"paths": [p]}),
        json!({"rating": 3}),
        json!({"paths": [p], "stars": 3}),
    ] {
        assert_eq!(
            post(&s, "/v1/library/metadata", body.clone()).await.status,
            400,
            "{body}"
        );
    }
    let r = post(
        &s,
        "/v1/library/metadata",
        json!({"paths": [p], "rating": 4, "flag": null, "addTags": [" Sunset "], "colorLabel": "red"}),
    )
    .await;
    assert_eq!(r.status, 200);
    let sent = s.frontend.last("set_metadata");
    assert_eq!(sent["rating"], 4);
    assert_eq!(sent["flag"], Value::Null);
    assert_eq!(sent["addTags"], json!(["sunset"]));
}

// ----------------------------------------------------------------------------------------------
// Preview, presets, LUT, export

#[tokio::test]
async fn preview_of_open_image_uses_live_adjustments_and_is_resized() {
    let s = start(Box::new(editor)).await;
    let r = post(&s, "/v1/preview", json!({"maxSize": 200})).await;
    assert_eq!(r.status, 200);
    assert!(r.headers.contains("image/jpeg"), "{}", r.headers);
    let img = image::load_from_memory(&r.body).unwrap();
    assert_eq!((img.width(), img.height()), (200, 150));
    let calls = s.backend.calls.lock().unwrap().clone();
    assert_eq!(
        calls[0],
        (
            "render_jpeg".to_string(),
            json!(["/photos/open.jpg", {"exposure": 1}])
        )
    );
}

#[tokio::test]
async fn preview_of_another_photo_uses_its_sidecar() {
    let s = start(Box::new(editor)).await;
    let p = photo(&s);
    let r = post(&s, "/v1/preview", json!({"path": p})).await;
    assert_eq!(r.status, 200);
    let img = image::load_from_memory(&r.body).unwrap();
    assert_eq!((img.width(), img.height()), (400, 300), "never enlarged");
    let calls = s.backend.calls.lock().unwrap().clone();
    assert_eq!(calls[0].0, "saved_adjustments");
    assert_eq!(calls[1].1, json!([p, {"exposure": 0.1}]));

    assert_eq!(
        post(&s, "/v1/preview", json!({"maxSize": 10})).await.status,
        400
    );
    assert_eq!(
        post(&s, "/v1/preview", json!({"path": "/etc/passwd"}))
            .await
            .status,
        400
    );
}

#[tokio::test]
async fn presets_luts_are_listed_and_lut_paths_checked() {
    let s = start(Box::new(editor)).await;
    let r = get(&s, "/v1/presets").await;
    assert_eq!(r.json()["data"]["presets"][0]["name"], "Warm");
    let r = get(&s, "/v1/luts").await;
    assert_eq!(r.json()["data"]["luts"][0]["name"], "Film");

    assert_eq!(post(&s, "/v1/presets/apply", json!({})).await.status, 400);
    assert_eq!(
        post(&s, "/v1/presets/apply", json!({"name": "Warm"}))
            .await
            .status,
        200
    );
    assert!(s.frontend.last("apply_preset")["intensity"].is_null());
    assert_eq!(
        post(
            &s,
            "/v1/presets/apply",
            json!({"id": "p1", "intensity": 150})
        )
        .await
        .status,
        200
    );
    assert_eq!(s.frontend.last("apply_preset")["intensity"], 150.0);
    for bad in [json!(-1), json!(201), json!("50")] {
        let r = post(
            &s,
            "/v1/presets/apply",
            json!({"id": "p1", "intensity": bad}),
        )
        .await;
        assert_eq!(r.status, 400, "{bad}");
    }

    let lut = s.dir.join("look.cube").to_string_lossy().into_owned();
    assert_eq!(
        post(
            &s,
            "/v1/lut/apply",
            json!({"path": photo(&s).replace("a.jpg", "notes.txt")})
        )
        .await
        .status,
        400
    );
    assert_eq!(
        post(&s, "/v1/lut/apply", json!({"path": lut, "intensity": 60}))
            .await
            .status,
        200
    );
    assert_eq!(s.frontend.last("apply_lut")["intensity"], 60.0);
    assert_eq!(
        post(&s, "/v1/lut/apply", json!({"path": null}))
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn export_is_confined_to_the_export_roots() {
    let s = start(Box::new(editor)).await;
    let outside = s.dir.join("photos").to_string_lossy().into_owned();
    let r = post(
        &s,
        "/v1/export",
        json!({"folder": outside, "format": "jpeg"}),
    )
    .await;
    assert_eq!(r.status, 403);
    assert_eq!(r.json()["error"]["code"], "export_folder_not_allowed");
    let r = post(
        &s,
        "/v1/export",
        json!({"folder": format!("{}/exports/../photos", s.dir.display())}),
    )
    .await;
    assert_eq!(r.status, 403);
    assert!(s.frontend.actions().is_empty());

    let inside = s.dir.join("exports/day1");
    for body in [
        json!({"folder": inside, "format": "bmp"}),
        json!({"folder": inside, "quality": 0}),
        json!({"folder": inside, "onConflict": "replace"}),
        json!({"folder": inside, "filenameTemplate": "../x"}),
        json!({"folder": inside, "longEdge": 1}),
        json!({"folder": inside, "keepMetadata": "no"}),
        json!({"folder": inside, "paths": [photo(&s)], "wait": "yes"}),
    ] {
        assert_eq!(
            post(&s, "/v1/export", body.clone()).await.status,
            400,
            "{body}"
        );
    }
    // Refused requests write nothing: no folder, no export started.
    assert!(!inside.exists(), "a refused export created {inside:?}");
    assert!(s.frontend.actions().is_empty());

    let r = post(
        &s,
        "/v1/export",
        json!({"folder": inside, "format": "JPEG", "quality": 80, "longEdge": 2048, "paths": [photo(&s)], "wait": true}),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.json());
    assert_eq!(r.json()["data"]["result"]["status"], "success");
    let sent = s.frontend.last("export");
    assert_eq!(sent["folder"], inside.to_string_lossy().as_ref());
    assert_eq!(sent["format"], "jpg");
    assert_eq!(sent["longEdge"], 2048);
    assert_eq!(sent["onConflict"], "createUnique");
    assert_eq!(sent["keepMetadata"], true);
    assert_eq!(sent["stripGps"], true, "GPS and serials go by default");
    assert!(inside.is_dir());
}

#[tokio::test]
async fn the_agent_cannot_keep_gps_and_serial_numbers() {
    let s = start(Box::new(editor)).await;
    let inside = s.dir.join("exports/client");
    let r = post(
        &s,
        "/v1/export",
        json!({"folder": inside, "paths": [photo(&s)], "stripGps": false}),
    )
    .await;
    assert_eq!(r.status, 403);
    assert_eq!(r.json()["error"]["code"], "metadata_locked");
    assert!(s.frontend.actions().is_empty());
    // Regression: the folder used to be created before the refusal and was left empty.
    assert!(!inside.exists(), "the refused export created {inside:?}");

    let r = post(
        &s,
        "/v1/export",
        json!({"folder": inside, "paths": [photo(&s)], "stripGps": true, "keepMetadata": false}),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.json());
    let sent = s.frontend.last("export");
    assert_eq!(sent["stripGps"], true);
    assert_eq!(sent["keepMetadata"], false);
    let status = get(&s, "/v1/status").await;
    assert_eq!(status.json()["data"]["agentApi"]["exportStripsGps"], true);
}

#[tokio::test]
async fn paths_outside_the_library_roots_are_refused() {
    // Regression: the agent could preview any photo on the disk and rewrite the sidecar (rating,
    // reject flag, adjustments) of any photo, e.g. when steered by a prompt injection.
    let s = start_with(
        Box::new(editor),
        MAX_CONNECTIONS,
        HEADER_READ_TIMEOUT,
        &["photos", "exports"],
    )
    .await;
    let other = s.dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("b.jpg"), b"x").unwrap();
    let secret = other.join("b.jpg").to_string_lossy().into_owned();
    let other_dir = other.to_string_lossy().into_owned();
    let lut = s.dir.join("look.cube").to_string_lossy().into_owned();
    let export_dir = s.dir.join("exports").to_string_lossy().into_owned();

    for (route, body) in [
        ("/v1/library/open", json!({"folder": other_dir})),
        ("/v1/library/images", json!({"folder": other_dir})),
        ("/v1/library/select", json!({"path": secret})),
        (
            "/v1/library/metadata",
            json!({"paths": [photo(&s), secret], "rating": 1}),
        ),
        ("/v1/adjustments/copy", json!({"to": [secret]})),
        (
            "/v1/adjustments/copy",
            json!({"from": secret, "to": [photo(&s)]}),
        ),
        ("/v1/preview", json!({"path": secret})),
        ("/v1/lut/apply", json!({"path": lut})),
        (
            "/v1/export",
            json!({"paths": [secret], "folder": export_dir}),
        ),
    ] {
        let r = post(&s, route, body.clone()).await;
        assert_eq!(r.status, 403, "{route} {body}");
        assert_eq!(r.json()["error"]["code"], "path_not_allowed", "{route}");
    }
    assert!(
        s.frontend.actions().is_empty(),
        "{:?}",
        s.frontend.actions()
    );
    assert!(s.backend.calls.lock().unwrap().is_empty());

    // A link inside a root that points outside does not help.
    #[cfg(unix)]
    {
        let link = s.dir.join("photos/link.jpg");
        std::os::unix::fs::symlink(other.join("b.jpg"), &link).unwrap();
        let r = post(&s, "/v1/library/select", json!({"path": link})).await;
        assert_eq!(r.status, 403);
    }

    // A link inside a root that points inside: the window gets the resolved path, never the link
    // (TOCTOU: the link could be re-pointed between the check and the use).
    #[cfg(unix)]
    {
        let link = s.dir.join("photos/alias.jpg");
        std::os::unix::fs::symlink(s.dir.join("photos/a.jpg"), &link).unwrap();
        let link = link.to_string_lossy().into_owned();
        let r = post(&s, "/v1/library/select", json!({"path": link})).await;
        assert_eq!(r.status, 200);
        assert_eq!(s.frontend.last("open_image")["path"], photo(&s));
        let r = post(
            &s,
            "/v1/library/metadata",
            json!({"paths": [format!("{link}?vc=2")], "rating": 3}),
        )
        .await;
        assert_eq!(r.status, 200);
        assert_eq!(
            s.frontend.last("set_metadata")["paths"],
            json!([format!("{}?vc=2", photo(&s))])
        );
        let folder_link = s.dir.join("photos/here");
        std::os::unix::fs::symlink(s.dir.join("photos"), &folder_link).unwrap();
        let r = post(&s, "/v1/library/open", json!({"folder": folder_link})).await;
        assert_eq!(r.status, 200);
        assert_eq!(
            s.frontend.last("open_folder")["folder"],
            s.dir.join("photos").to_string_lossy().as_ref()
        );
        // A link named like a photo that resolves to something else is refused.
        let fake = s.dir.join("photos/fake.jpg");
        std::os::unix::fs::symlink(s.dir.join("photos/notes.txt"), &fake).unwrap();
        let r = post(&s, "/v1/library/select", json!({"path": fake})).await;
        assert_eq!(r.status, 400, "{:?}", r.json());
        assert_eq!(r.json()["error"]["code"], "invalid_path");
    }

    // Inside the roots everything still works; a LUT listed by RapidRAW is allowed anywhere.
    assert_eq!(
        post(&s, "/v1/library/select", json!({"path": photo(&s)}))
            .await
            .status,
        200
    );
    s.backend
        .luts
        .lock()
        .unwrap()
        .push(json!({"name": "Look", "path": lut, "isBuiltIn": false}));
    assert_eq!(
        post(&s, "/v1/lut/apply", json!({"path": lut})).await.status,
        200
    );
    let status = get(&s, "/v1/status").await.json();
    assert_eq!(
        status["data"]["agentApi"]["libraryRoots"][0],
        s.dir.join("photos").to_string_lossy().as_ref()
    );
}
