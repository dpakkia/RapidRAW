//! HTTP/1.1 server (hyper) of the agent API: connection handling, request checks, JSON helpers.
//! The routes are in `routes.rs`.

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HOST, HeaderMap, HeaderName, ORIGIN,
};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

use super::auth::{self, RequestHeaders};
use super::backend::Backend;
use super::bridge::{BridgeError, Frontend};

pub const API_VERSION: u32 = 2;
pub const MAX_BODY_BYTES: usize = 64 * 1024;
/// Open connections at once. Anyone on the machine (any user) can connect before the token is
/// checked, so idle connections must not be able to use up the app's file descriptors (a Finder
/// launch has a soft limit of 256): extra connections are closed at once.
pub const MAX_CONNECTIONS: usize = 32;
/// A connection that does not send complete request headers in time (new or idle keep-alive) is
/// closed, so a stalled client cannot hold a slot.
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Ctx {
    pub token: String,
    pub port: u16,
    pub version: String,
    pub frontend: Arc<dyn Frontend>,
    pub backend: Arc<dyn Backend>,
    /// Folders the agent may export into (see `paths::export_roots_from_env`).
    pub export_roots: Vec<PathBuf>,
    /// Folders whose photos, sub-folders and LUTs the agent may name (see
    /// `paths::library_roots_from_env`).
    pub library_roots: Vec<PathBuf>,
    /// The user started the app with `RAPIDRAW_AGENT_EXPORT_KEEP_GPS=1` (see `export_privacy`).
    /// Off by default: agent exports lose GPS and serial numbers.
    pub export_keep_gps: bool,
    /// One agent render at a time, so the agent cannot starve the editor's GPU work.
    pub render_slot: Semaphore,
}

impl Ctx {
    pub fn new(
        token: String,
        port: u16,
        version: String,
        frontend: Arc<dyn Frontend>,
        backend: Arc<dyn Backend>,
        export_roots: Vec<PathBuf>,
        library_roots: Vec<PathBuf>,
    ) -> Self {
        Self {
            token,
            port,
            version,
            frontend,
            backend,
            export_roots,
            library_roots,
            export_keep_gps: false,
            render_slot: Semaphore::new(1),
        }
    }
}

/// Accepts connections until the listener fails. One task per connection.
pub async fn serve(listener: TcpListener, ctx: Arc<Ctx>) {
    serve_with_limits(listener, ctx, MAX_CONNECTIONS, HEADER_READ_TIMEOUT).await
}

/// `serve` with explicit limits (tests use small ones).
pub async fn serve_with_limits(
    listener: TcpListener,
    ctx: Arc<Ctx>,
    max_connections: usize,
    header_read_timeout: Duration,
) {
    let slots = Arc::new(Semaphore::new(max_connections));
    loop {
        let (stream, _) = match listener.accept().await {
            Ok(conn) => conn,
            Err(e) => {
                log::warn!("agent API: accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            log::warn!("agent API: too many connections, closing a new one");
            drop(stream);
            continue;
        };
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let service = service_fn(move |req| handle(ctx.clone(), req));
            if let Err(e) = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(header_read_timeout)
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                log::debug!("agent API: connection error: {e}");
            }
        });
    }
}

pub type HttpResponse = Response<Full<Bytes>>;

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
    Ok(super::routes::dispatch(&ctx, req).await)
}

/// Reads a JSON body (max `MAX_BODY_BYTES`). An empty body counts as `{}`; a non-empty body must be
/// `application/json`.
pub async fn read_json(req: Request<Incoming>) -> Result<Value, HttpResponse> {
    let declared_empty = header_value(req.headers(), &CONTENT_LENGTH)
        .map(|v| v.trim() == "0")
        .unwrap_or(false);
    let is_json = header_value(req.headers(), &CONTENT_TYPE)
        .map(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
        .unwrap_or(false);
    if !is_json && !declared_empty {
        // A body without a JSON content type (or of unknown length) is refused before reading it.
        let has_body = header_value(req.headers(), &CONTENT_LENGTH).is_some()
            || req.headers().contains_key("transfer-encoding");
        if has_body {
            return Err(error(
                415,
                "unsupported_media_type",
                "Content-Type must be application/json.",
            ));
        }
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
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    serde_json::from_slice(&bytes)
        .map_err(|e| error(400, "invalid_json", &format!("Invalid JSON: {e}")))
}

pub fn bridge_error(e: BridgeError) -> HttpResponse {
    match e {
        BridgeError::Timeout => error(
            504,
            "frontend_timeout",
            "The RapidRAW window did not answer in time. Is the main window open and responsive?",
        ),
        BridgeError::Unavailable(detail) => error(
            503,
            "frontend_unavailable",
            &format!("Could not reach the RapidRAW window: {detail}"),
        ),
        BridgeError::Frontend { code, message } => {
            let status = match code.as_str() {
                "no_image" | "image_not_ready" | "revision_conflict" | "busy" | "no_folder"
                | "nothing_copied" | "superseded" => 409,
                "invalid_args" | "unknown_adjustment" | "out_of_range" => 400,
                "not_found" => 404,
                "unknown_action" => 501,
                "ai_unavailable" => 503,
                "ai_failed" | "export_failed" | "render_failed" => 502,
                "load_timeout" | "ai_timeout" => 504,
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

pub fn ok(data: Value) -> HttpResponse {
    json_response(200, json!({ "ok": true, "data": data }))
}

pub fn error(status: u16, code: &str, message: &str) -> HttpResponse {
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

/// A JPEG with its size and source in headers (`X-Image-Width`, `X-Image-Height`, `X-Image-Path`).
pub fn jpeg_response(bytes: Vec<u8>, width: u32, height: u32, path: &str) -> HttpResponse {
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "image/jpeg")
        .header(CACHE_CONTROL, "no-store")
        .header("x-image-width", width)
        .header("x-image-height", height);
    // Non-ASCII paths are percent-free but may not be valid header values: send them only if valid.
    if let Ok(value) = hyper::header::HeaderValue::from_str(path) {
        builder = builder.header("x-image-path", value);
    }
    builder
        .body(Full::new(Bytes::from(bytes)))
        .expect("static response parts are valid")
}
