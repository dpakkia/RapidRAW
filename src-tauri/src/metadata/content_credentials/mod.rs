//! C2PA Content Credentials, phase 1: read-only inspection of the opened file.
//!
//! `read_content_credentials` validates the manifest embedded in the source file
//! (virtual copies resolve to their source) on a blocking thread and caches the
//! result per path + mtime + size, so moving back and forth in the filmstrip does
//! not re-validate.

pub mod actions;
pub mod export;
pub mod mpf;
pub mod reader;
pub mod sign;
pub mod signer;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

pub use reader::ContentCredentials;

const CACHE_LIMIT: usize = 512;

type CacheKey = (PathBuf, Option<SystemTime>, u64);

static CACHE: LazyLock<Mutex<HashMap<PathBuf, (CacheKey, ContentCredentials)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn cache_key(path: &PathBuf) -> CacheKey {
    let meta = std::fs::metadata(path).ok();
    (
        path.clone(),
        meta.as_ref().and_then(|m| m.modified().ok()),
        meta.map(|m| m.len()).unwrap_or(0),
    )
}

fn read_cached(path: PathBuf) -> ContentCredentials {
    let key = cache_key(&path);
    if let Ok(cache) = CACHE.lock()
        && let Some((cached_key, value)) = cache.get(&path)
        && *cached_key == key
    {
        return value.clone();
    }

    let value = reader::read_content_credentials_from_path(&path);

    if let Ok(mut cache) = CACHE.lock() {
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(path, (key, value.clone()));
    }
    value
}

#[tauri::command]
pub async fn read_content_credentials(path: String) -> Result<ContentCredentials, String> {
    let (source_path, _) = crate::library::sidecars::parse_virtual_path(&path);
    tauri::async_runtime::spawn_blocking(move || read_cached(source_path))
        .await
        .map_err(|e| format!("Content Credentials task failed: {e}"))
}
