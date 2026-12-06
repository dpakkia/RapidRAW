//! Routes of the agent API.
//!
//! Rust checks the shape of every request, validates and resolves every path, then either calls an
//! existing Rust function (reads, preview) or asks the window through the bridge (anything that must
//! show up live: editor, library grid, history). The frontend owns the adjustment schema, so the
//! names and ranges of adjustments are checked there (`src/agentApi/schema.ts`).

use std::time::{Duration, Instant};

use hyper::body::Incoming;
use hyper::{Method, Request};
use serde_json::{Map, Value, json};

use super::backend::{library_entry, preset_summaries};
use super::bridge::BridgeError;
use super::export_privacy;
use super::paths::{self, PathError};
use super::preview;
use super::server::{Ctx, HttpResponse, bridge_error, error, jpeg_response, ok, read_json};

const QUICK: Duration = Duration::from_secs(2);
const EDIT: Duration = Duration::from_secs(10);
const OPEN_FOLDER: Duration = Duration::from_secs(60);
const OPEN_IMAGE: Duration = Duration::from_secs(120);
const AI_MASK: Duration = Duration::from_secs(300);
const EXPORT_WAIT: Duration = Duration::from_secs(600);

const MAX_PATHS: usize = 500;
const MAX_TAGS: usize = 32;
const MAX_TAG_LEN: usize = 64;
const MAX_PATCH_KEYS: usize = 64;
const MAX_KEY_LEN: usize = 100;
const MAX_LABEL_LEN: usize = 80;
const MAX_PROMPT_LEN: usize = 200;
const COLOR_LABELS: &[&str] = &["red", "yellow", "green", "blue", "purple"];
const EXPORT_FORMATS: &[(&str, &str)] = &[
    ("jpeg", "jpg"),
    ("jpg", "jpg"),
    ("png", "png"),
    ("tiff", "tiff"),
    ("webp", "webp"),
    ("jxl", "jxl"),
    ("avif", "avif"),
];

/// (method, path). The order is the order of the documentation.
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/v1/status"),
    ("GET", "/v1/schema"),
    ("POST", "/v1/flush"),
    ("POST", "/v1/library/open"),
    ("POST", "/v1/library/images"),
    ("POST", "/v1/library/select"),
    ("POST", "/v1/library/metadata"),
    ("GET", "/v1/adjustments"),
    ("POST", "/v1/adjustments"),
    ("POST", "/v1/adjustments/reset"),
    ("POST", "/v1/adjustments/copy"),
    ("POST", "/v1/undo"),
    ("POST", "/v1/redo"),
    ("POST", "/v1/preview"),
    ("GET", "/v1/masks"),
    ("POST", "/v1/masks/ai"),
    ("POST", "/v1/masks/update"),
    ("POST", "/v1/masks/delete"),
    ("GET", "/v1/presets"),
    ("POST", "/v1/presets/apply"),
    ("GET", "/v1/luts"),
    ("POST", "/v1/lut/apply"),
    ("POST", "/v1/export"),
    ("GET", "/v1/export/status"),
    ("POST", "/v1/export/cancel"),
];

type Args = Map<String, Value>;
type Res = Result<Value, HttpResponse>;

pub async fn dispatch(ctx: &Ctx, req: Request<Incoming>) -> HttpResponse {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    if !ROUTES.iter().any(|(_, p)| *p == path) {
        return error(404, "not_found", "Unknown route.");
    }
    if !ROUTES
        .iter()
        .any(|(m, p)| *p == path && *m == method.as_str())
    {
        return error(
            405,
            "method_not_allowed",
            "Method not allowed for this route.",
        );
    }
    let body = if method == Method::POST {
        match read_json(req).await {
            Ok(body) => body,
            Err(response) => return response,
        }
    } else {
        json!({})
    };
    let Some(args) = body.as_object() else {
        return error(400, "invalid_args", "Body must be a JSON object.");
    };
    let result = route(ctx, method.as_str(), &path, args).await;
    match result {
        Ok(Routed::Json(data)) => ok(data),
        Ok(Routed::Raw(response)) => response,
        Err(response) => response,
    }
}

enum Routed {
    Json(Value),
    Raw(HttpResponse),
}

async fn route(ctx: &Ctx, method: &str, path: &str, args: &Args) -> Result<Routed, HttpResponse> {
    let json = |v: Value| Ok(Routed::Json(v));
    match (method, path) {
        ("GET", "/v1/status") => json(status(ctx).await),
        ("GET", "/v1/schema") => json(ask(ctx, "schema", json!({}), EDIT).await?),
        ("POST", "/v1/flush") => {
            only_keys(args, &[])?;
            json(ask(ctx, "flush", json!({}), EDIT).await?)
        }
        ("POST", "/v1/library/open") => json(open_folder(ctx, args).await?),
        ("POST", "/v1/library/images") => json(list_images(ctx, args).await?),
        ("POST", "/v1/library/select") => json(select_image(ctx, args).await?),
        ("POST", "/v1/library/metadata") => json(set_metadata(ctx, args).await?),
        ("GET", "/v1/adjustments") => json(ask(ctx, "get_adjustments", json!({}), EDIT).await?),
        ("POST", "/v1/adjustments") => {
            let patch = adjustment_patch(args, &["label"])?;
            json(ask(ctx, "set_adjustments", patch, EDIT).await?)
        }
        ("POST", "/v1/adjustments/reset") => {
            only_keys(args, &["expectedRevision"])?;
            let revision = opt_revision(args)?;
            json(
                ask(
                    ctx,
                    "reset_adjustments",
                    json!({ "expectedRevision": revision }),
                    EDIT,
                )
                .await?,
            )
        }
        ("POST", "/v1/adjustments/copy") => json(copy_adjustments(ctx, args).await?),
        ("POST", "/v1/undo") => {
            only_keys(args, &[])?;
            json(ask(ctx, "undo", json!({}), EDIT).await?)
        }
        ("POST", "/v1/redo") => {
            only_keys(args, &[])?;
            json(ask(ctx, "redo", json!({}), EDIT).await?)
        }
        ("POST", "/v1/preview") => Ok(Routed::Raw(render_preview(ctx, args).await?)),
        ("GET", "/v1/masks") => json(ask(ctx, "list_masks", json!({}), EDIT).await?),
        ("POST", "/v1/masks/ai") => json(create_ai_mask(ctx, args).await?),
        ("POST", "/v1/masks/update") => {
            let mut patch =
                adjustment_patch(args, &["maskId", "name", "invert", "opacity", "visible"])?;
            let fields = patch.as_object_mut().expect("patch is an object");
            fields.insert("maskId".into(), json!(req_str(args, "maskId", 64)?));
            if let Some(name) = opt_str(args, "name", 64)? {
                fields.insert("name".into(), json!(name));
            }
            for key in ["invert", "visible"] {
                if let Some(value) = opt_bool(args, key)? {
                    fields.insert(key.into(), json!(value));
                }
            }
            if let Some(opacity) = opt_number(args, "opacity", 0.0, 100.0)? {
                fields.insert("opacity".into(), json!(opacity));
            }
            json(ask(ctx, "update_mask", patch, EDIT).await?)
        }
        ("POST", "/v1/masks/delete") => {
            only_keys(args, &["maskId", "expectedRevision"])?;
            let mask_id = req_str(args, "maskId", 64)?;
            let revision = opt_revision(args)?;
            json(
                ask(
                    ctx,
                    "delete_mask",
                    json!({ "maskId": mask_id, "expectedRevision": revision }),
                    EDIT,
                )
                .await?,
            )
        }
        ("GET", "/v1/presets") => {
            let items = ctx.backend.list_presets().await.map_err(internal)?;
            json(json!({ "presets": preset_summaries(&items) }))
        }
        ("POST", "/v1/presets/apply") => {
            only_keys(args, &["id", "name", "intensity", "expectedRevision"])?;
            let id = opt_str(args, "id", 128)?;
            let name = opt_str(args, "name", 128)?;
            if id.is_none() == name.is_none() {
                return Err(bad("Give exactly one of \"id\" or \"name\"."));
            }
            // Same range as the Amount slider of the Presets panel.
            let intensity = opt_number(args, "intensity", 0.0, 200.0)?;
            let revision = opt_revision(args)?;
            json(
                ask(
                    ctx,
                    "apply_preset",
                    json!({ "id": id, "name": name, "intensity": intensity, "expectedRevision": revision }),
                    // AI masks of the preset are regenerated; the window answers before this.
                    AI_MASK,
                )
                .await?,
            )
        }
        ("GET", "/v1/luts") => {
            let luts = ctx.backend.list_luts().await.map_err(internal)?;
            json(json!({ "luts": luts }))
        }
        ("POST", "/v1/lut/apply") => json(apply_lut(ctx, args).await?),
        ("POST", "/v1/export") => json(export(ctx, args).await?),
        ("GET", "/v1/export/status") => json(ask(ctx, "export_status", json!({}), EDIT).await?),
        ("POST", "/v1/export/cancel") => {
            only_keys(args, &[])?;
            json(ask(ctx, "export_cancel", json!({}), EDIT).await?)
        }
        _ => Err(error(404, "not_found", "Unknown route.")),
    }
}

async fn ask(ctx: &Ctx, action: &str, args: Value, timeout: Duration) -> Res {
    ctx.frontend
        .request(action, args, timeout)
        .await
        .map_err(bridge_error)
}

async fn status(ctx: &Ctx) -> Value {
    let (frontend, editor) = match ctx.frontend.request("status", json!({}), QUICK).await {
        Ok(data) => ("ok", data),
        Err(BridgeError::Timeout) => ("unreachable", Value::Null),
        Err(BridgeError::Unavailable(_)) => ("unavailable", Value::Null),
        Err(BridgeError::Frontend { .. }) => ("error", Value::Null),
    };
    let field = |name: &str| editor.get(name).cloned().unwrap_or(Value::Null);
    json!({
        "app": "RapidRAW",
        "version": ctx.version,
        "agentApi": {
            "enabled": true,
            "apiVersion": super::server::API_VERSION,
            "port": ctx.port,
            "exportRoots": ctx.export_roots,
            "libraryRoots": ctx.library_roots,
            "exportStripsGps": !ctx.export_keep_gps,
        },
        "frontend": frontend,
        "image": field("image"),
        "revision": field("revision"),
        "library": field("library"),
        "history": field("history"),
        "export": field("export"),
        "ai": field("ai"),
    })
}

async fn open_folder(ctx: &Ctx, args: &Args) -> Res {
    only_keys(args, &["folder"])?;
    let folder = paths::existing_dir(&req_str(args, "folder", 4096)?).map_err(path_error)?;
    let folder = in_library(ctx, &folder)?;
    ask(ctx, "open_folder", json!({ "folder": folder }), OPEN_FOLDER).await
}

async fn list_images(ctx: &Ctx, args: &Args) -> Res {
    only_keys(args, &["folder"])?;
    let folder = match opt_str(args, "folder", 4096)? {
        Some(folder) => {
            let folder = paths::existing_dir(&folder).map_err(path_error)?;
            in_library(ctx, &folder)?
        }
        // The folder the user opened in the window: listing it is allowed wherever it is.
        None => {
            let status = ask(ctx, "status", json!({}), QUICK).await?;
            status
                .pointer("/library/currentFolder")
                .and_then(Value::as_str)
                .filter(|f| !f.starts_with("Album: "))
                .map(str::to_string)
                .ok_or_else(|| {
                    error(
                        409,
                        "no_folder",
                        "No folder is open in the library. Pass \"folder\" or open one first.",
                    )
                })?
        }
    };
    let files = ctx
        .backend
        .list_images(folder.clone())
        .await
        .map_err(internal)?;
    let images: Vec<Value> = files.iter().map(library_entry).collect();
    Ok(json!({ "folder": folder, "count": images.len(), "images": images }))
}

async fn select_image(ctx: &Ctx, args: &Args) -> Res {
    only_keys(args, &["path"])?;
    let path = library_image(ctx, &req_str(args, "path", 4096)?)?;
    ask(ctx, "open_image", json!({ "path": path }), OPEN_IMAGE).await
}

async fn set_metadata(ctx: &Ctx, args: &Args) -> Res {
    only_keys(
        args,
        &[
            "paths",
            "rating",
            "flag",
            "colorLabel",
            "addTags",
            "removeTags",
        ],
    )?;
    let paths = image_paths(ctx, args, "paths")?.ok_or_else(|| bad("\"paths\" is required."))?;
    let mut out = Map::new();
    out.insert("paths".into(), json!(paths));
    if let Some(value) = args.get("rating") {
        let rating = value
            .as_u64()
            .filter(|r| *r <= 5)
            .ok_or_else(|| bad("\"rating\" must be an integer from 0 to 5."))?;
        out.insert("rating".into(), json!(rating));
    }
    if let Some(value) = args.get("flag") {
        match value {
            Value::Null => {}
            Value::String(s) if s == "pick" || s == "reject" => {}
            _ => return Err(bad("\"flag\" must be \"pick\", \"reject\" or null.")),
        }
        out.insert("flag".into(), value.clone());
    }
    if let Some(value) = args.get("colorLabel") {
        match value {
            Value::Null => {}
            Value::String(s) if COLOR_LABELS.contains(&s.as_str()) => {}
            _ => {
                return Err(bad(&format!(
                    "\"colorLabel\" must be one of {} or null.",
                    COLOR_LABELS.join(", ")
                )));
            }
        }
        out.insert("colorLabel".into(), value.clone());
    }
    for key in ["addTags", "removeTags"] {
        if let Some(tags) = tag_list(args, key)? {
            out.insert(key.into(), json!(tags));
        }
    }
    if out.len() == 1 {
        return Err(bad("Nothing to change."));
    }
    ask(ctx, "set_metadata", Value::Object(out), EDIT).await
}

async fn copy_adjustments(ctx: &Ctx, args: &Args) -> Res {
    only_keys(args, &["from", "to", "keys"])?;
    let from = match opt_str(args, "from", 4096)? {
        Some(p) => Some(library_image(ctx, &p)?),
        None => None,
    };
    let to = image_paths(ctx, args, "to")?.ok_or_else(|| bad("\"to\" is required."))?;
    let keys = match args.get("keys") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) if items.len() <= 200 => Some(
            items
                .iter()
                .map(|k| {
                    k.as_str()
                        .filter(|k| valid_key(k))
                        .map(str::to_string)
                        .ok_or_else(|| bad("\"keys\" must be adjustment names."))
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
        _ => return Err(bad("\"keys\" must be a list of adjustment names.")),
    };
    ask(
        ctx,
        "copy_adjustments",
        json!({ "from": from, "to": to, "keys": keys }),
        OPEN_FOLDER,
    )
    .await
}

async fn render_preview(ctx: &Ctx, args: &Args) -> Result<HttpResponse, HttpResponse> {
    only_keys(args, &["path", "maxSize", "quality"])?;
    let max_size = opt_number(
        args,
        "maxSize",
        preview::MIN_MAX_SIZE as f64,
        preview::MAX_MAX_SIZE as f64,
    )?
    .map(|v| v as u32)
    .unwrap_or(preview::DEFAULT_MAX_SIZE);
    let quality = opt_number(args, "quality", 30.0, 100.0)?
        .map(|v| v as u8)
        .unwrap_or(preview::DEFAULT_QUALITY);
    let requested = match opt_str(args, "path", 4096)? {
        Some(p) => Some(library_image(ctx, &p)?),
        None => None,
    };

    // The open image renders with the live adjustments (unsaved changes and AI masks included);
    // any other photo with what is saved in its sidecar.
    let open = ctx.frontend.request("render_input", json!({}), EDIT).await;
    let (path, adjustments) = match (requested, open) {
        (None, Ok(input)) => (
            input["path"].as_str().unwrap_or_default().to_string(),
            input["adjustments"].clone(),
        ),
        (None, Err(e)) => return Err(bridge_error(e)),
        (Some(path), Ok(input)) if same_photo(input["path"].as_str(), &path) => {
            (path, input["adjustments"].clone())
        }
        (Some(path), _) => {
            let saved = ctx
                .backend
                .saved_adjustments(path.clone())
                .await
                .map_err(internal)?;
            (path, saved)
        }
    };
    if path.is_empty() {
        return Err(error(409, "no_image", "No image is open in the editor."));
    }

    let _slot = ctx
        .render_slot
        .acquire()
        .await
        .map_err(|_| internal("render slot closed".into()))?;
    let rendered = ctx
        .backend
        .render_jpeg(path.clone(), adjustments)
        .await
        .map_err(|e| error(502, "render_failed", &e))?;
    let jpeg = tokio::task::spawn_blocking(move || preview::fit_jpeg(&rendered, max_size, quality))
        .await
        .map_err(|e| internal(e.to_string()))?
        .map_err(|e| error(502, "render_failed", &e))?;
    Ok(jpeg_response(jpeg.bytes, jpeg.width, jpeg.height, &path))
}

async fn create_ai_mask(ctx: &Ctx, args: &Args) -> Res {
    let mut patch = adjustment_patch(args, &["kind", "prompt", "rect", "name", "invert"])?;
    let fields = patch.as_object_mut().expect("patch is an object");
    let kind = req_str(args, "kind", 16)?;
    if !["sky", "subject", "foreground", "text"].contains(&kind.as_str()) {
        return Err(bad(
            "\"kind\" must be \"sky\", \"subject\", \"foreground\" or \"text\".",
        ));
    }
    let prompt = opt_str(args, "prompt", MAX_PROMPT_LEN)?;
    if kind == "text" && prompt.as_deref().is_none_or(|p| p.trim().is_empty()) {
        return Err(bad("A text mask needs a \"prompt\", e.g. \"the red car\"."));
    }
    if let Some(rect) = args.get("rect") {
        if kind != "subject" {
            return Err(bad("\"rect\" is only used by subject masks."));
        }
        let r = rect
            .as_object()
            .ok_or_else(|| bad("\"rect\" must be {x, y, width, height} in 0..1."))?;
        let mut clean = Map::new();
        for key in ["x", "y", "width", "height"] {
            let v = r
                .get(key)
                .and_then(Value::as_f64)
                .filter(|v| (0.0..=1.0).contains(v))
                .ok_or_else(|| bad("\"rect\" must be {x, y, width, height} in 0..1."))?;
            clean.insert(key.into(), json!(v));
        }
        if clean["width"].as_f64() == Some(0.0) || clean["height"].as_f64() == Some(0.0) {
            return Err(bad("\"rect\" must not be empty."));
        }
        fields.insert("rect".into(), Value::Object(clean));
    }
    fields.insert("kind".into(), json!(kind));
    fields.insert("prompt".into(), json!(prompt));
    fields.insert("name".into(), json!(opt_str(args, "name", 64)?));
    fields.insert(
        "invert".into(),
        json!(opt_bool(args, "invert")?.unwrap_or(false)),
    );
    ask(ctx, "create_ai_mask", patch, AI_MASK).await
}

async fn apply_lut(ctx: &Ctx, args: &Args) -> Res {
    only_keys(args, &["path", "intensity", "expectedRevision"])?;
    let path = match args.get("path") {
        Some(Value::Null) => None,
        Some(Value::String(p)) => {
            let lut = paths::existing_lut(p).map_err(path_error)?;
            // The LUTs RapidRAW lists (built-in and imported) are always allowed. Either way the
            // canonical path is passed on (see `paths`), and it must still be a LUT file.
            let resolved = match paths::inside_roots(&lut, &ctx.library_roots) {
                Ok(resolved) => resolved,
                Err(_) => {
                    let known = ctx.backend.list_luts().await.map_err(internal)?;
                    let listed =
                        known.as_array().into_iter().flatten().any(|item| {
                            item.get("path").and_then(Value::as_str) == Some(lut.as_str())
                        });
                    if listed {
                        paths::canonical(&lut).map_err(path_error)?
                    } else {
                        in_library(ctx, &lut)?
                    }
                }
            };
            Some(paths::existing_lut(&resolved).map_err(path_error)?)
        }
        _ => {
            return Err(bad(
                "\"path\" must be a LUT file path, or null to remove the LUT.",
            ));
        }
    };
    let intensity = opt_number(args, "intensity", 0.0, 100.0)?;
    let revision = opt_revision(args)?;
    ask(
        ctx,
        "apply_lut",
        json!({ "path": path, "intensity": intensity, "expectedRevision": revision }),
        EDIT,
    )
    .await
}

async fn export(ctx: &Ctx, args: &Args) -> Res {
    only_keys(
        args,
        &[
            "paths",
            "folder",
            "format",
            "quality",
            "longEdge",
            "keepMetadata",
            "stripGps",
            "onConflict",
            "wait",
        ],
    )?;
    // Every check that can refuse the request comes before `export_folder`, which creates the
    // folder: a refused export must not leave an empty folder behind.
    let paths = image_paths(ctx, args, "paths")?;
    let folder = req_str(args, "folder", 4096)?;
    let format = opt_str(args, "format", 8)?.unwrap_or_else(|| "jpeg".into());
    let extension = EXPORT_FORMATS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(&format))
        .map(|(_, ext)| *ext)
        .ok_or_else(|| bad("\"format\" must be jpeg, png, tiff, webp, jxl or avif."))?;
    let quality = opt_number(args, "quality", 1.0, 100.0)?.map(|q| q.round() as u8);
    let long_edge = opt_number(args, "longEdge", 16.0, 30000.0)?.map(|v| v.round() as u32);
    let on_conflict = match opt_str(args, "onConflict", 16)?.as_deref() {
        None | Some("unique") => "createUnique",
        Some("overwrite") => "overwrite",
        Some("skip") => "skip",
        Some(_) => return Err(bad("\"onConflict\" must be unique, overwrite or skip.")),
    };
    let strip_gps = export_privacy::strip_gps(opt_bool(args, "stripGps")?, ctx.export_keep_gps)
        .map_err(|e| error(403, "metadata_locked", &e))?;
    let keep_metadata = opt_bool(args, "keepMetadata")?.unwrap_or(true);
    let wait = opt_bool(args, "wait")?.unwrap_or(false);
    let folder = paths::export_folder(&folder, &ctx.export_roots)
        .map_err(|e| error(403, "export_folder_not_allowed", &e.0))?;
    let request = json!({
        "paths": paths,
        "folder": folder,
        "format": extension,
        "quality": quality.unwrap_or(90),
        "longEdge": long_edge,
        "keepMetadata": keep_metadata,
        "stripGps": strip_gps,
        "onConflict": on_conflict,
    });
    let started = ask(ctx, "export", request, Duration::from_secs(30)).await?;
    if !wait {
        return Ok(started);
    }
    let deadline = Instant::now() + EXPORT_WAIT;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let state = ask(ctx, "export_status", json!({}), EDIT).await?;
        let status = state["status"].as_str().unwrap_or("");
        if !matches!(status, "exporting" | "cancelling") {
            return Ok(json!({ "started": started, "result": state }));
        }
        if Instant::now() > deadline {
            return Err(error(
                504,
                "export_timeout",
                "Export still running; poll GET /v1/export/status.",
            ));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Argument helpers

/// `{ set?, delta?, expectedRevision? }` plus the extra keys the route allows. For compatibility
/// with API v1, other top-level keys are values to set (`{"exposure": 0.7}`).
/// Only the shape is checked here; names and ranges are checked by the frontend schema.
pub fn adjustment_patch(args: &Args, extra: &[&str]) -> Result<Value, HttpResponse> {
    let mut set = Map::new();
    let mut delta = Map::new();
    let mut label = None;
    for (key, value) in args {
        match key.as_str() {
            "set" => {
                let values = value
                    .as_object()
                    .ok_or_else(|| bad("\"set\" must be an object, e.g. {\"exposure\": 0.5}."))?;
                for (k, v) in values {
                    set.insert(checked_key(k)?, checked_value(k, v)?);
                }
            }
            "delta" => {
                let values = value
                    .as_object()
                    .ok_or_else(|| bad("\"delta\" must be an object, e.g. {\"exposure\": 0.3}."))?;
                for (k, v) in values {
                    let n = v
                        .as_f64()
                        .filter(|n| n.is_finite())
                        .ok_or_else(|| bad(&format!("delta \"{k}\" must be a number.")))?;
                    delta.insert(checked_key(k)?, json!(n));
                }
            }
            "expectedRevision" => {}
            "label" if extra.contains(&"label") => {
                let text = value
                    .as_str()
                    .filter(|s| s.chars().count() <= MAX_LABEL_LEN && !s.contains(char::is_control))
                    .ok_or_else(|| bad("\"label\" must be a short single-line string."))?;
                label = Some(text.to_string());
            }
            k if extra.contains(&k) => {}
            k => {
                set.insert(checked_key(k)?, checked_value(k, value)?);
            }
        }
    }
    if set.len() + delta.len() > MAX_PATCH_KEYS {
        return Err(bad("Too many adjustments in one request."));
    }
    if let Some(key) = set.keys().find(|k| delta.contains_key(*k)) {
        return Err(bad(&format!(
            "\"{key}\" is given both as a value and as a delta."
        )));
    }
    let revision = opt_revision(args)?;
    Ok(json!({ "set": set, "delta": delta, "expectedRevision": revision, "label": label }))
}

fn checked_key(key: &str) -> Result<String, HttpResponse> {
    if valid_key(key) {
        Ok(key.to_string())
    } else {
        Err(bad(&format!("Invalid adjustment name \"{key}\".")))
    }
}

/// `exposure`, `hsl.blues.saturation`, `centré`: letters, digits, `_` and dots between segments.
fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY_LEN
        && key
            .split('.')
            .all(|seg| !seg.is_empty() && seg.chars().all(|c| c.is_alphanumeric() || c == '_'))
}

fn checked_value(key: &str, value: &Value) -> Result<Value, HttpResponse> {
    match value {
        Value::Number(n) if n.as_f64().is_some_and(f64::is_finite) => Ok(value.clone()),
        Value::Bool(_) => Ok(value.clone()),
        Value::String(s) if s.chars().count() <= 64 => Ok(value.clone()),
        _ => Err(bad(&format!(
            "\"{key}\" must be a number, a boolean or a short string."
        ))),
    }
}

fn only_keys(args: &Args, allowed: &[&str]) -> Result<(), HttpResponse> {
    match args.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(key) => Err(bad(&format!(
            "Unknown field \"{key}\". Allowed: {}.",
            if allowed.is_empty() {
                "none".to_string()
            } else {
                allowed.join(", ")
            }
        ))),
        None => Ok(()),
    }
}

fn req_str(args: &Args, key: &str, max: usize) -> Result<String, HttpResponse> {
    opt_str(args, key, max)?.ok_or_else(|| bad(&format!("\"{key}\" is required.")))
}

fn opt_str(args: &Args, key: &str, max: usize) -> Result<Option<String>, HttpResponse> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() && s.chars().count() <= max => Ok(Some(s.clone())),
        _ => Err(bad(&format!(
            "\"{key}\" must be a non-empty string (max {max} characters)."
        ))),
    }
}

fn opt_bool(args: &Args, key: &str) -> Result<Option<bool>, HttpResponse> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        _ => Err(bad(&format!("\"{key}\" must be true or false."))),
    }
}

fn opt_number(args: &Args, key: &str, min: f64, max: f64) -> Result<Option<f64>, HttpResponse> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite() && (min..=max).contains(n))
            .map(Some)
            .ok_or_else(|| bad(&format!("\"{key}\" must be a number from {min} to {max}."))),
    }
}

fn opt_revision(args: &Args) -> Result<Option<u64>, HttpResponse> {
    match args.get("expectedRevision") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| bad("\"expectedRevision\" must be the integer revision from a read.")),
    }
}

fn image_paths(ctx: &Ctx, args: &Args, key: &str) -> Result<Option<Vec<String>>, HttpResponse> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) if !items.is_empty() && items.len() <= MAX_PATHS => items
            .iter()
            .map(|item| {
                let raw = item
                    .as_str()
                    .ok_or_else(|| bad(&format!("\"{key}\" must be a list of paths.")))?;
                library_image(ctx, raw)
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        _ => Err(bad(&format!(
            "\"{key}\" must be a list of 1 to {MAX_PATHS} photo paths."
        ))),
    }
}

fn tag_list(args: &Args, key: &str) -> Result<Option<Vec<String>>, HttpResponse> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) if items.len() <= MAX_TAGS => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(|t| t.trim().to_lowercase())
                    .filter(|t| {
                        !t.is_empty()
                            && t.chars().count() <= MAX_TAG_LEN
                            && !t.contains(char::is_control)
                            && !t.contains(':')
                    })
                    .ok_or_else(|| {
                        bad(&format!(
                            "\"{key}\" must be a list of tags (no ':', max {MAX_TAG_LEN} characters)."
                        ))
                    })
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        _ => Err(bad(&format!("\"{key}\" must be a list of tags."))),
    }
}

/// `open` (the photo open in the window, as the window names it) and `requested` (canonical) are the
/// same photo, also when the window opened it through a link.
fn same_photo(open: Option<&str>, requested: &str) -> bool {
    let Some(open) = open.filter(|p| !p.is_empty()) else {
        return false;
    };
    if open == requested {
        return true;
    }
    let (base, copy) = open
        .split_once("?vc=")
        .map_or((open, None), |(b, c)| (b, Some(c)));
    let canonical = match (paths::canonical(base), copy) {
        (Ok(c), Some(copy)) => format!("{c}?vc={copy}"),
        (Ok(c), None) => c,
        (Err(_), _) => return false,
    };
    canonical == requested
}

fn bad(message: &str) -> HttpResponse {
    error(400, "invalid_args", message)
}

/// An existing photo inside the library roots, as its canonical path. The kind is checked again on
/// the resolved path: a link named `a.jpg` may point to something that is not a photo.
fn library_image(ctx: &Ctx, raw: &str) -> Result<String, HttpResponse> {
    let path = paths::existing_image(raw).map_err(path_error)?;
    let resolved = in_library(ctx, &path)?;
    paths::existing_image(&resolved).map_err(path_error)
}

/// The canonical path of `path` if it is inside the library roots (see `paths::inside_roots`).
fn in_library(ctx: &Ctx, path: &str) -> Result<String, HttpResponse> {
    paths::inside_roots(path, &ctx.library_roots).map_err(|e| error(403, "path_not_allowed", &e.0))
}

fn path_error(e: PathError) -> HttpResponse {
    error(400, "invalid_path", &e.0)
}

fn internal(message: String) -> HttpResponse {
    error(500, "internal_error", &message)
}
