//! HTTP/1.1 server (hyper) and routes of the agent API.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, HOST, HeaderMap, HeaderName, ORIGIN,
};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;

use super::auth::{self, RequestHeaders};
use super::bridge::{BridgeError, Frontend};

pub const API_VERSION: u32 = 1;
const MAX_BODY_BYTES: usize = 64 * 1024;
const STATUS_TIMEOUT: Duration = Duration::from_secs(2);
const MUTATION_TIMEOUT: Duration = Duration::from_secs(5);

/// Adjustment keys accepted by `POST /v1/adjustments`, with the slider range of the UI.
const NUMERIC_ADJUSTMENTS: &[(&str, f64, f64)] = &[("exposure", -5.0, 5.0)];

pub struct Ctx {
    pub token: String,
    pub port: u16,
    pub version: String,
    pub frontend: Arc<dyn Frontend>,
}

/// Accepts connections until the listener fails. One task per connection.
pub async fn serve(listener: TcpListener, ctx: Arc<Ctx>) {
    loop {
        let (stream, _) = match listener.accept().await {
            Ok(conn) => conn,
            Err(e) => {
                log::warn!("agent API: accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let service = service_fn(move |req| handle(ctx.clone(), req));
            if let Err(e) = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                log::debug!("agent API: connection error: {e}");
            }
        });
    }
}

type HttpResponse = Response<Full<Bytes>>;

async fn handle(ctx: Arc<Ctx>, req: Request<Incoming>) -> Result<HttpResponse, Infallible> {
    let headers = req.headers();
    let checked = RequestHeaders {
        origin: header_present(headers, &ORIGIN),
        host: header_value(headers, &HOST),
        authorization: header_value(headers, &AUTHORIZATION),
        duplicated: headers.get_all(HOST).iter().count() > 1
            || headers.get_all(AUTHORIZATION).iter().count() > 1,
    };
    if let Err(e) = auth::check_request(&checked, &ctx.token, ctx.port) {
        return Ok(error(e.status(), e.code(), e.message()));
    }

    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let response = match (method, path.as_str()) {
        (Method::GET, "/v1/status") => status(&ctx).await,
        (Method::POST, "/v1/adjustments") => match read_json(req).await {
            Ok(body) => set_adjustments(&ctx, body).await,
            Err(response) => response,
        },
        (_, "/v1/status" | "/v1/adjustments") => error(
            405,
            "method_not_allowed",
            "Method not allowed for this route.",
        ),
        _ => error(404, "not_found", "Unknown route."),
    };
    Ok(response)
}

async fn status(ctx: &Ctx) -> HttpResponse {
    let (frontend, editor) = match ctx
        .frontend
        .request("status", json!({}), STATUS_TIMEOUT)
        .await
    {
        Ok(data) => ("ok", data),
        Err(BridgeError::Timeout) => ("unreachable", Value::Null),
        Err(BridgeError::Unavailable(_)) => ("unavailable", Value::Null),
        Err(BridgeError::Frontend { .. }) => ("error", Value::Null),
    };
    ok(json!({
        "app": "RapidRAW",
        "version": ctx.version,
        "agentApi": { "enabled": true, "apiVersion": API_VERSION, "port": ctx.port },
        "frontend": frontend,
        "image": editor.get("image").cloned().unwrap_or(Value::Null),
        "editor": editor,
    }))
}

async fn set_adjustments(ctx: &Ctx, body: Value) -> HttpResponse {
    let patch = match parse_adjustments_patch(&body) {
        Ok(patch) => patch,
        Err(message) => return error(400, "invalid_args", &message),
    };
    match ctx
        .frontend
        .request("set_adjustments", patch, MUTATION_TIMEOUT)
        .await
    {
        Ok(data) => ok(data),
        Err(e) => bridge_error(e),
    }
}

/// Validates `{ "exposure": 0.7 }` (absolute) or `{ "delta": { "exposure": 0.3 } }` (relative)
/// and returns `{ "set": {...}, "delta": {...} }` for the frontend.
pub fn parse_adjustments_patch(body: &Value) -> Result<Value, String> {
    let Some(object) = body.as_object() else {
        return Err("Body must be a JSON object, e.g. {\"exposure\": 0.7}.".into());
    };
    let mut set = Map::new();
    let mut delta = Map::new();

    for (key, value) in object {
        if key == "delta" {
            let Some(deltas) = value.as_object() else {
                return Err(
                    "\"delta\" must be an object, e.g. {\"delta\": {\"exposure\": 0.3}}.".into(),
                );
            };
            for (delta_key, delta_value) in deltas {
                let (_, min, max) = known_key(delta_key)?;
                let span = max - min;
                delta.insert(
                    delta_key.clone(),
                    json!(number_in(delta_key, delta_value, -span, span)?),
                );
            }
        } else {
            let (_, min, max) = known_key(key)?;
            set.insert(key.clone(), json!(number_in(key, value, min, max)?));
        }
    }

    if let Some(key) = set.keys().find(|key| delta.contains_key(*key)) {
        return Err(format!(
            "\"{key}\" is given both as a value and as a delta."
        ));
    }
    if set.is_empty() && delta.is_empty() {
        return Err("Nothing to change.".into());
    }
    Ok(json!({ "set": set, "delta": delta }))
}

fn known_key(key: &str) -> Result<(&'static str, f64, f64), String> {
    NUMERIC_ADJUSTMENTS
        .iter()
        .find(|(name, _, _)| *name == key)
        .copied()
        .ok_or_else(|| {
            let known: Vec<&str> = NUMERIC_ADJUSTMENTS
                .iter()
                .map(|(name, _, _)| *name)
                .collect();
            format!(
                "Unknown adjustment \"{key}\". Supported: {}.",
                known.join(", ")
            )
        })
}

fn number_in(key: &str, value: &Value, min: f64, max: f64) -> Result<f64, String> {
    match value.as_f64() {
        Some(n) if n.is_finite() && (min..=max).contains(&n) => Ok(n),
        Some(_) => Err(format!("\"{key}\" must be between {min} and {max}.")),
        None => Err(format!("\"{key}\" must be a number.")),
    }
}

async fn read_json(req: Request<Incoming>) -> Result<Value, HttpResponse> {
    let is_json = header_value(req.headers(), &CONTENT_TYPE)
        .map(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
        .unwrap_or(false);
    if !is_json {
        return Err(error(
            415,
            "unsupported_media_type",
            "Content-Type must be application/json.",
        ));
    }
    let bytes = match Limited::new(req.into_body(), MAX_BODY_BYTES)
        .collect()
        .await
    {
        Ok(collected) => collected.to_bytes(),
        Err(e)
            if e.downcast_ref::<http_body_util::LengthLimitError>()
                .is_some() =>
        {
            return Err(error(413, "body_too_large", "Request body is too large."));
        }
        Err(_) => {
            return Err(error(
                400,
                "bad_request",
                "Could not read the request body.",
            ));
        }
    };
    serde_json::from_slice(&bytes)
        .map_err(|e| error(400, "invalid_json", &format!("Invalid JSON: {e}")))
}

fn bridge_error(e: BridgeError) -> HttpResponse {
    match e {
        BridgeError::Timeout => error(
            504,
            "frontend_timeout",
            "The RapidRAW window did not answer in time. Is the main window open?",
        ),
        BridgeError::Unavailable(detail) => error(
            503,
            "frontend_unavailable",
            &format!("Could not reach the RapidRAW window: {detail}"),
        ),
        BridgeError::Frontend { code, message } => {
            let status = match code.as_str() {
                "no_image" | "image_not_ready" => 409,
                "invalid_args" => 400,
                "unknown_action" => 501,
                _ => 500,
            };
            error(status, &code, &message)
        }
    }
}

fn header_value<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Present-or-not, even when the value is not valid UTF-8.
fn header_present<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    headers.get(name).map(|v| v.to_str().unwrap_or(""))
}

fn ok(data: Value) -> HttpResponse {
    json_response(200, json!({ "ok": true, "data": data }))
}

fn error(status: u16, code: &str, message: &str) -> HttpResponse {
    json_response(
        status,
        json!({ "ok": false, "error": { "code": code, "message": message } }),
    )
}

fn json_response(status: u16, body: Value) -> HttpResponse {
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header(CONTENT_TYPE, "application/json")
        .header(CACHE_CONTROL, "no-store")
        .body(Full::new(Bytes::from(body.to_string())))
        .expect("static response parts are valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::future::BoxFuture;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    const TOKEN: &str = "abababababababababababababababababababababababababababababababab";

    type Responder = Box<dyn Fn(&str, &Value) -> Result<Value, BridgeError> + Send + Sync>;

    struct FakeFrontend {
        calls: Mutex<Vec<(String, Value)>>,
        respond: Responder,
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

    async fn start(respond: Responder) -> (u16, Arc<FakeFrontend>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let frontend = Arc::new(FakeFrontend {
            calls: Mutex::new(Vec::new()),
            respond,
        });
        let ctx = Arc::new(Ctx {
            token: TOKEN.into(),
            port,
            version: "9.9.9".into(),
            frontend: frontend.clone(),
        });
        tokio::spawn(serve(listener, ctx));
        (port, frontend)
    }

    fn open_image(action: &str, args: &Value) -> Result<Value, BridgeError> {
        match action {
            "status" => Ok(json!({ "image": { "path": "/photos/a.jpg", "isReady": true } })),
            "set_adjustments" => Ok(json!({ "after": args })),
            _ => Err(BridgeError::Frontend {
                code: "unknown_action".into(),
                message: "?".into(),
            }),
        }
    }

    /// Sends a raw HTTP/1.1 request; `extra` are header lines without the trailing CRLF.
    async fn send(
        port: u16,
        method: &str,
        path: &str,
        extra: &[String],
        body: &str,
    ) -> (u16, Value) {
        let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
        for line in extra {
            request.push_str(line);
            request.push_str("\r\n");
        }
        if !body.is_empty() {
            request.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        request.push_str("\r\n");
        request.push_str(body);

        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        // The server may answer (413) and close before the whole body is written: ignore that.
        let _ = stream.write_all(request.as_bytes()).await;
        let mut raw = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => raw.extend_from_slice(&chunk[..n]),
            }
        }
        let text = String::from_utf8_lossy(&raw);
        let status: u16 = text.split(' ').nth(1).unwrap().parse().unwrap();
        let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        (status, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    fn good_headers(port: u16) -> Vec<String> {
        vec![
            format!("Host: 127.0.0.1:{port}"),
            format!("Authorization: Bearer {TOKEN}"),
        ]
    }

    fn json_headers(port: u16) -> Vec<String> {
        let mut h = good_headers(port);
        h.push("Content-Type: application/json".into());
        h
    }

    #[tokio::test]
    async fn status_reports_version_and_open_image() {
        let (port, _) = start(Box::new(open_image)).await;
        let (code, body) = send(port, "GET", "/v1/status", &good_headers(port), "").await;
        assert_eq!(code, 200);
        assert_eq!(body["ok"], true);
        assert_eq!(body["data"]["version"], "9.9.9");
        assert_eq!(body["data"]["agentApi"]["enabled"], true);
        assert_eq!(body["data"]["frontend"], "ok");
        assert_eq!(body["data"]["image"]["path"], "/photos/a.jpg");
    }

    #[tokio::test]
    async fn status_still_answers_when_window_does_not() {
        let (port, _) = start(Box::new(|_, _| Err(BridgeError::Timeout))).await;
        let (code, body) = send(port, "GET", "/v1/status", &good_headers(port), "").await;
        assert_eq!(code, 200);
        assert_eq!(body["data"]["frontend"], "unreachable");
        assert_eq!(body["data"]["image"], Value::Null);
    }

    #[tokio::test]
    async fn missing_or_wrong_token_is_401() {
        let (port, frontend) = start(Box::new(open_image)).await;
        let host = vec![format!("Host: 127.0.0.1:{port}")];
        let (code, body) = send(port, "GET", "/v1/status", &host, "").await;
        assert_eq!(code, 401);
        assert_eq!(body["error"]["code"], "unauthorized");

        let mut wrong = host.clone();
        wrong.push("Authorization: Bearer nope".into());
        let (code, _) = send(port, "GET", "/v1/status", &wrong, "").await;
        assert_eq!(code, 401);
        assert!(
            frontend.calls.lock().unwrap().is_empty(),
            "frontend must not be reached"
        );
    }

    #[tokio::test]
    async fn origin_header_is_403() {
        let (port, frontend) = start(Box::new(open_image)).await;
        let mut h = json_headers(port);
        h.push("Origin: http://evil.example".into());
        let (code, body) = send(port, "POST", "/v1/adjustments", &h, r#"{"exposure":1}"#).await;
        assert_eq!(code, 403);
        assert_eq!(body["error"]["code"], "origin_not_allowed");
        assert!(frontend.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn foreign_or_duplicated_host_is_403() {
        let (port, _) = start(Box::new(open_image)).await;
        let h = vec![
            format!("Host: rebind.example:{port}"),
            format!("Authorization: Bearer {TOKEN}"),
        ];
        let (code, body) = send(port, "GET", "/v1/status", &h, "").await;
        assert_eq!(code, 403);
        assert_eq!(body["error"]["code"], "bad_host");

        let h = vec![
            format!("Host: 127.0.0.1:{}", port.wrapping_add(1)),
            format!("Authorization: Bearer {TOKEN}"),
        ];
        let (code, _) = send(port, "GET", "/v1/status", &h, "").await;
        assert_eq!(code, 403);
    }

    #[tokio::test]
    async fn adjustments_are_validated_then_forwarded() {
        let (port, frontend) = start(Box::new(open_image)).await;
        let (code, body) = send(
            port,
            "POST",
            "/v1/adjustments",
            &json_headers(port),
            r#"{"exposure":0.7}"#,
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(body["data"]["after"]["set"]["exposure"], 0.7);

        let (code, _) = send(
            port,
            "POST",
            "/v1/adjustments",
            &json_headers(port),
            r#"{"delta":{"exposure":-0.25}}"#,
        )
        .await;
        assert_eq!(code, 200);
        let calls = frontend.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].1["delta"]["exposure"], -0.25);
    }

    #[tokio::test]
    async fn bad_bodies_are_rejected_before_the_frontend() {
        let (port, frontend) = start(Box::new(open_image)).await;
        for body in [
            r#"{"exposure":9}"#,
            r#"{"exposure":"1"}"#,
            r#"{"contrast":10}"#,
            r#"{}"#,
            r#"[1]"#,
            r#"{"exposure":1,"delta":{"exposure":1}}"#,
            "not json",
        ] {
            let (code, _) = send(port, "POST", "/v1/adjustments", &json_headers(port), body).await;
            assert_eq!(code, 400, "body {body}");
        }
        let (code, _) = send(
            port,
            "POST",
            "/v1/adjustments",
            &good_headers(port),
            r#"{"exposure":1}"#,
        )
        .await;
        assert_eq!(code, 415);
        let big = format!(r#"{{"exposure":1,"pad":"{}"}}"#, "x".repeat(MAX_BODY_BYTES));
        let (code, _) = send(port, "POST", "/v1/adjustments", &json_headers(port), &big).await;
        assert_eq!(code, 413);
        assert!(frontend.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn frontend_errors_map_to_http_status() {
        let (port, _) = start(Box::new(|_, _| {
            Err(BridgeError::Frontend {
                code: "no_image".into(),
                message: "No image is open in the editor.".into(),
            })
        }))
        .await;
        let (code, body) = send(
            port,
            "POST",
            "/v1/adjustments",
            &json_headers(port),
            r#"{"exposure":1}"#,
        )
        .await;
        assert_eq!(code, 409);
        assert_eq!(body["error"]["code"], "no_image");

        let (port, _) = start(Box::new(|_, _| Err(BridgeError::Timeout))).await;
        let (code, body) = send(
            port,
            "POST",
            "/v1/adjustments",
            &json_headers(port),
            r#"{"exposure":1}"#,
        )
        .await;
        assert_eq!(code, 504);
        assert_eq!(body["error"]["code"], "frontend_timeout");
    }

    #[tokio::test]
    async fn unknown_route_and_wrong_method() {
        let (port, _) = start(Box::new(open_image)).await;
        let (code, _) = send(port, "GET", "/v1/nope", &good_headers(port), "").await;
        assert_eq!(code, 404);
        let (code, _) = send(port, "GET", "/v1/adjustments", &good_headers(port), "").await;
        assert_eq!(code, 405);
    }

    #[test]
    fn patch_parsing() {
        assert_eq!(
            parse_adjustments_patch(&json!({"exposure": 5})).unwrap(),
            json!({"set": {"exposure": 5.0}, "delta": {}})
        );
        assert!(parse_adjustments_patch(&json!({"exposure": 5.01})).is_err());
        assert!(parse_adjustments_patch(&json!({"delta": {"exposure": 10.0}})).is_ok());
        assert!(parse_adjustments_patch(&json!({"delta": {"exposure": 10.5}})).is_err());
        assert!(parse_adjustments_patch(&json!({"delta": 1})).is_err());
    }
}
