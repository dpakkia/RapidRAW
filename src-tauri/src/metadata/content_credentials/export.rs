//! Export integration: decides whether to sign, derives the actions and loads
//! (or creates) the local signing identity. Desktop only; JPEG only.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use image::DynamicImage;
use serde_json::Value;

use super::actions::PlannedAction;
use super::signer::SignerMaterial;
use crate::export::settings::ExportSettings;

/// Everything needed to sign one exported JPEG.
pub struct ExportCredentials {
    material: Arc<SignerMaterial>,
    actions: Vec<PlannedAction>,
    source_path: PathBuf,
    redact_metadata: bool,
    author: Option<String>,
    generator_name: String,
    generator_version: String,
    include_source_thumbnail: bool,
    source_thumbnail: Option<Vec<u8>>,
}

impl ExportCredentials {
    /// Records whether the export resize actually changed the pixel dimensions.
    pub fn set_export_resized(&mut self, resized: bool) {
        if resized {
            super::actions::add_export_resize(&mut self.actions);
        }
    }

    /// Signs the final JPEG bytes (after metadata and gain map are attached).
    /// The manifest title is the exported file name.
    pub fn sign(
        &self,
        jpeg: &[u8],
        result: &DynamicImage,
        output_path: &Path,
    ) -> Result<Vec<u8>, String> {
        let start = std::time::Instant::now();
        let thumbnail = super::sign::thumbnail_jpeg(result)?;
        let info = super::sign::ManifestInfo {
            generator_name: &self.generator_name,
            generator_version: Some(&self.generator_version),
            title: output_path.file_name().and_then(|n| n.to_str()),
            author: self.author.as_deref(),
            actions: &self.actions,
            include_source_thumbnail: self.include_source_thumbnail,
            source_thumbnail: self.source_thumbnail.as_deref(),
            redact_metadata: self.redact_metadata,
        };
        let sign = |bytes: &[u8]| {
            super::sign::sign_jpeg(
                bytes,
                Some(&thumbnail),
                &self.source_path,
                &info,
                &self.material,
            )
        };
        let mut signed = sign(jpeg)?;
        // HDR gain-map JPEG: the manifest lands before the MPF index, so the primary
        // image grows. Record the growth in the MPF index and sign again, so the
        // signed file has a consistent index (the manifest size does not change).
        if super::mpf::has_mpf(jpeg) {
            for _ in 0..3 {
                let delta = (signed.len() - jpeg.len()) as u32;
                let mut patched = jpeg.to_vec();
                if !super::mpf::grow_primary_image(&mut patched, delta) {
                    break;
                }
                signed = sign(&patched)?;
                if signed.len() - patched.len() == delta as usize {
                    break;
                }
                log::warn!("Content Credentials: manifest size changed between passes, retrying");
            }
        }
        log::info!(
            "Content Credentials: signed export in {} ms (+{} bytes)",
            start.elapsed().as_millis(),
            signed.len().saturating_sub(jpeg.len())
        );
        Ok(signed)
    }
}

impl ExportCredentials {
    /// Only JPEG output is signed in this phase.
    pub fn applies_to(extension: &str) -> bool {
        is_jpeg(extension)
    }
}

pub fn is_jpeg(extension: &str) -> bool {
    matches!(extension.to_ascii_lowercase().as_str(), "jpg" | "jpeg")
}

#[cfg(target_os = "android")]
pub fn prepare(
    _app: &tauri::AppHandle,
    _settings: &ExportSettings,
    _adjustments: &Value,
    _source_path: &Path,
    _output_extension: &str,
) -> Result<Option<ExportCredentials>, String> {
    Ok(None)
}

/// Returns signing data when Content Credentials are enabled for a JPEG export.
#[cfg(not(target_os = "android"))]
pub fn prepare(
    app: &tauri::AppHandle,
    settings: &ExportSettings,
    adjustments: &Value,
    source_path: &Path,
    output_extension: &str,
) -> Result<Option<ExportCredentials>, String> {
    use super::actions::{ExportFacts, derive_actions};

    if !settings.content_credentials || !is_jpeg(output_extension) {
        return Ok(None);
    }
    let material = identity::load_or_create(app)?;

    let source_is_jpeg = source_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(is_jpeg);
    // Export resize is decided after rendering (see `set_export_resized`).
    let facts = ExportFacts {
        watermark: settings.watermark.is_some(),
        framed: settings
            .border
            .as_ref()
            .is_some_and(|b| b.horizontal_percent > 0.0 || b.vertical_percent > 0.0)
            || settings.pad.is_some(),
        converted: !source_is_jpeg,
    };
    let changed = |key: &str| {
        crate::render::adjustment_utils::differs_from_default(adjustments, key, source_path)
    };
    Ok(Some(ExportCredentials {
        material,
        actions: derive_actions(adjustments, &facts, &changed),
        source_path: source_path.to_path_buf(),
        redact_metadata: settings.strip_gps || !settings.keep_metadata,
        author: super::sign::normalize_author(settings.content_credentials_author.as_deref()),
        generator_name: super::sign::claim_generator_name(&app.package_info().name),
        generator_version: app.package_info().version.to_string(),
        include_source_thumbnail: settings.content_credentials_source_thumbnail,
        source_thumbnail: settings
            .content_credentials_source_thumbnail
            .then(|| source_thumbnail(app, source_path))
            .flatten(),
    }))
}

/// Metadata-free JPEG (long edge ~1024 px) of the untouched source shot: the
/// camera's embedded preview for RAW files, otherwise a default render without
/// crop. Re-encoded from pixels, so no EXIF/XMP/GPS is carried over.
#[cfg(not(target_os = "android"))]
fn source_thumbnail(app: &tauri::AppHandle, source_path: &Path) -> Option<Vec<u8>> {
    let start = std::time::Instant::now();
    let image = crate::library::thumbnails::generate_untouched_thumbnail(
        &source_path.to_string_lossy(),
        app,
    )
    .map_err(|e| log::warn!("Content Credentials: no source thumbnail ({e})"))
    .ok()?;
    let jpeg = super::sign::thumbnail_jpeg(&image)
        .map_err(|e| log::warn!("Content Credentials: {e}"))
        .ok()?;
    log::info!(
        "Content Credentials: source thumbnail in {} ms ({} bytes)",
        start.elapsed().as_millis(),
        jpeg.len()
    );
    Some(jpeg)
}

/// Persistent signing identity, one per installation: certificate chain in the
/// app data folder, private key in the platform credential store (macOS
/// Keychain). A stored chain with another subject (e.g. from an earlier build
/// that put a person's name in the certificate) is replaced.
#[cfg(not(target_os = "android"))]
mod identity {
    use std::sync::{Arc, LazyLock, Mutex};

    use serde::{Deserialize, Serialize};
    use tauri::Manager;

    use super::super::signer::{
        IdentityPlan, SIGNER_NAME, SignerMaterial, StoredKey, generate, plan_identity,
    };

    const FOLDER: &str = "content_credentials";
    const CHAIN_FILE: &str = "signer.json";
    const KEY_ACCOUNT: &str = "signing-key";

    #[derive(Serialize, Deserialize)]
    struct StoredChain {
        name: String,
        chain_pem: String,
    }

    static CACHE: LazyLock<Mutex<Option<Arc<SignerMaterial>>>> = LazyLock::new(|| Mutex::new(None));

    fn key_entry(app: &tauri::AppHandle) -> Result<keyring_core::Entry, String> {
        if !crate::integrations::immich::secrets::credential_store_ready() {
            return Err(
                "No credential store available for the Content Credentials key".to_string(),
            );
        }
        let service = format!("{}.content-credentials", app.config().identifier);
        keyring_core::Entry::new(&service, KEY_ACCOUNT)
            .map_err(|e| format!("Credential store error: {e}"))
    }

    pub fn load_or_create(app: &tauri::AppHandle) -> Result<Arc<SignerMaterial>, String> {
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(material) = cache.as_ref() {
            return Ok(Arc::clone(material));
        }

        let dir = app
            .path()
            .app_data_dir()
            .map_err(|e| format!("No app data folder: {e}"))?
            .join(FOLDER);
        let chain_path = dir.join(CHAIN_FILE);
        let entry = key_entry(app)?;

        let stored = std::fs::read(&chain_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<StoredChain>(&bytes).ok())
            .filter(|stored| stored.name == SIGNER_NAME);
        // Only a missing key creates a new identity. Any other credential-store
        // error (access denied, locked keychain) fails the signed export and
        // leaves the existing key untouched.
        let key = match entry.get_password() {
            Ok(key_pem) => StoredKey::Found(key_pem),
            Err(keyring_core::Error::NoEntry) => StoredKey::Missing,
            Err(e) => StoredKey::Unavailable(e.to_string()),
        };
        let plan = plan_identity(stored.is_some(), key)?;
        let material = match (plan, stored) {
            (IdentityPlan::Reuse(key_pem), Some(stored)) => SignerMaterial {
                name: stored.name,
                chain_pem: stored.chain_pem,
                key_pem,
            },
            _ => {
                let material = generate()?;
                entry
                    .set_password(&material.key_pem)
                    .map_err(|e| format!("Could not store the signing key: {e}"))?;
                std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("Could not create '{}': {e}", dir.display()))?;
                let json = serde_json::to_vec_pretty(&StoredChain {
                    name: material.name.clone(),
                    chain_pem: material.chain_pem.clone(),
                })
                .map_err(|e| e.to_string())?;
                std::fs::write(&chain_path, json)
                    .map_err(|e| format!("Could not write '{}': {e}", chain_path.display()))?;
                log::info!(
                    "Content Credentials: created local signing certificate '{}'",
                    material.name
                );
                material
            }
        };
        let material = Arc::new(material);
        *cache = Some(Arc::clone(&material));
        Ok(material)
    }
}
