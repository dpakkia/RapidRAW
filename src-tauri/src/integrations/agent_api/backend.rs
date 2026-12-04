//! Direct calls to existing Rust functions, for reads and work that does not need the window
//! (listing a folder, rendering a preview, presets and LUT lists).
//!
//! A trait so the HTTP layer can be tested without a Tauri app.

use futures::future::BoxFuture;
use serde_json::{Value, json};
use tauri::AppHandle;
use tauri::ipc::IpcResponse;

pub trait Backend: Send + Sync + 'static {
    /// Images of one folder, as `ImageFile` JSON objects (path, rating, flag, tags, is_edited…).
    fn list_images(&self, folder: String) -> BoxFuture<'static, Result<Vec<Value>, String>>;
    /// Adjustments saved in the sidecar of `path`, or the app defaults when there are none.
    fn saved_adjustments(&self, path: String) -> BoxFuture<'static, Result<Value, String>>;
    /// Full-quality JPEG render of `path` with `adjustments` (masks and LUT included).
    fn render_jpeg(
        &self,
        path: String,
        adjustments: Value,
    ) -> BoxFuture<'static, Result<Vec<u8>, String>>;
    fn list_presets(&self) -> BoxFuture<'static, Result<Value, String>>;
    fn list_luts(&self) -> BoxFuture<'static, Result<Value, String>>;
}

pub struct TauriBackend {
    app: AppHandle,
}

impl TauriBackend {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl Backend for TauriBackend {
    fn list_images(&self, folder: String) -> BoxFuture<'static, Result<Vec<Value>, String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let files = crate::library::listing::list_images_in_dir(folder, app).await?;
            files
                .into_iter()
                .map(|f| serde_json::to_value(f).map_err(|e| e.to_string()))
                .collect()
        })
    }

    fn saved_adjustments(&self, path: String) -> BoxFuture<'static, Result<Value, String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let metadata = crate::library::sidecars::load_metadata(path.clone(), app).await?;
            let saved = metadata.adjustments;
            if saved.is_object() && saved.as_object().is_some_and(|o| !o.is_empty()) {
                return Ok(saved);
            }
            let (source, _) = crate::library::sidecars::parse_virtual_path(&path);
            Ok(crate::render::adjustment_utils::default_adjustments(
                &source,
            ))
        })
    }

    fn render_jpeg(
        &self,
        path: String,
        adjustments: Value,
    ) -> BoxFuture<'static, Result<Vec<u8>, String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let response =
                crate::render::commands::generate_preview_for_path(path, adjustments, app).await?;
            match response.body().map_err(|e| e.to_string())? {
                tauri::ipc::InvokeResponseBody::Raw(bytes) => Ok(bytes),
                tauri::ipc::InvokeResponseBody::Json(_) => {
                    Err("Unexpected JSON from the renderer.".into())
                }
            }
        })
    }

    fn list_presets(&self) -> BoxFuture<'static, Result<Value, String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let items = crate::library::presets::load_presets(app)?;
            serde_json::to_value(items).map_err(|e| e.to_string())
        })
    }

    fn list_luts(&self) -> BoxFuture<'static, Result<Value, String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let luts = crate::adjustments::lut_processing::list_luts(app)?;
            Ok(json!(luts))
        })
    }
}

/// `ImageFile` JSON → the agent's view: user tags without their `user:` prefix, colour label apart.
pub fn library_entry(file: &Value) -> Value {
    let tags: Vec<&str> = file
        .get("tags")
        .and_then(Value::as_array)
        .map(|t| t.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let color = tags
        .iter()
        .find_map(|t| t.strip_prefix("color:"))
        .map(str::to_string);
    let user_tags: Vec<&str> = tags
        .iter()
        .filter_map(|t| t.strip_prefix("user:"))
        .collect();
    let auto_tags: Vec<&str> = tags
        .iter()
        .copied()
        .filter(|t| !t.starts_with("user:") && !t.starts_with("color:"))
        .collect();
    let path = file.get("path").and_then(Value::as_str).unwrap_or("");
    json!({
        "path": path,
        "name": path.rsplit(['/', '\\']).next().unwrap_or(path),
        "rating": file.get("rating").cloned().unwrap_or(json!(0)),
        "flag": file.get("flag").cloned().unwrap_or(Value::Null),
        "colorLabel": color,
        "tags": user_tags,
        "autoTags": auto_tags,
        "edited": file.get("is_edited").and_then(Value::as_bool).unwrap_or(false),
        "isRaw": file.get("is_raw").and_then(Value::as_bool).unwrap_or(false),
        "isVirtualCopy": file.get("is_virtual_copy").and_then(Value::as_bool).unwrap_or(false),
        "isVideo": file.get("is_video").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// Flattens the preset tree (`[{preset: {...}} | {folder: {name, children}}]`) to
/// `[{id, name, folder}]`, without the adjustments.
pub fn preset_summaries(items: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for item in items.as_array().into_iter().flatten() {
        if let Some(preset) = item.get("preset") {
            out.push(preset_summary(preset, None));
        } else if let Some(folder) = item.get("folder") {
            let name = folder.get("name").and_then(Value::as_str);
            for preset in folder
                .get("children")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                out.push(preset_summary(preset, name));
            }
        }
    }
    out
}

fn preset_summary(preset: &Value, folder: Option<&str>) -> Value {
    json!({
        "id": preset.get("id").cloned().unwrap_or(Value::Null),
        "name": preset.get("name").cloned().unwrap_or(Value::Null),
        "folder": folder,
        "type": preset.get("presetType").cloned().unwrap_or(Value::Null),
        "keys": preset
            .get("adjustments")
            .and_then(Value::as_object)
            .map(|a| a.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_entry_splits_tags() {
        let entry = library_entry(&json!({
            "path": "/p/a.nef", "rating": 3, "flag": "pick", "is_edited": true, "is_raw": true,
            "tags": ["color:red", "user:sunset", "user:beach", "sky"]
        }));
        assert_eq!(entry["name"], "a.nef");
        assert_eq!(entry["colorLabel"], "red");
        assert_eq!(entry["tags"], json!(["sunset", "beach"]));
        assert_eq!(entry["autoTags"], json!(["sky"]));
        assert_eq!(entry["edited"], true);
        assert_eq!(entry["flag"], "pick");

        let bare = library_entry(&json!({"path": "/p/b.jpg", "tags": null}));
        assert_eq!(bare["rating"], 0);
        assert_eq!(bare["tags"], json!([]));
        assert_eq!(bare["colorLabel"], Value::Null);
    }

    #[test]
    fn presets_are_flattened() {
        let items = json!([
            {"preset": {"id": "1", "name": "Warm", "adjustments": {"temperature": 20}}},
            {"folder": {"id": "f", "name": "Film", "children": [
                {"id": "2", "name": "Mono", "presetType": "style", "adjustments": {"monochromeEnabled": true}}
            ]}}
        ]);
        let list = preset_summaries(&items);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["folder"], Value::Null);
        assert_eq!(list[1]["folder"], "Film");
        assert_eq!(list[1]["keys"], json!(["monochromeEnabled"]));
    }
}
