//! Read-only C2PA (Content Credentials) inspection.
//!
//! This file has no dependency on Tauri or on the rest of the crate, so it can be
//! compiled and tested on its own. It never touches the network: the `c2pa` crate is
//! built without HTTP features, remote manifests are reported and not fetched, and
//! OCSP fetching is disabled. Trust anchors are compiled into the binary.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use c2pa::settings::{TrustAnchor, TrustListKind};
use c2pa::{Context, Error as C2paError, Manifest, Reader, Settings, ValidationState};
use serde::Serialize;
use serde_json::Value;

/// Official C2PA conformance trust list (claim signers), from
/// github.com/c2pa-org/conformance-public, trust-list/C2PA-TRUST-LIST.pem.
const C2PA_TRUST_LIST: &str = include_str!("../c2pa_trust/C2PA-TRUST-LIST.pem");
/// Official C2PA time-stamping authority trust list (same repository).
const C2PA_TSA_TRUST_LIST: &str = include_str!("../c2pa_trust/C2PA-TSA-TRUST-LIST.pem");
/// Legacy Interim Trust List (contentcredentials.org/trust/anchors.pem), frozen on
/// 2026-01-01. Still needed to recognise C2PA 1.x camera signers (Sony, Nikon, Leica,
/// Canon, Fujifilm...) that are not on the official list yet.
const INTERIM_TRUST_LIST: &str = include_str!("../c2pa_trust/interim-anchors.pem");
/// EKU configuration published with the Interim Trust List.
const INTERIM_TRUST_CONFIG: &str = include_str!("../c2pa_trust/interim-store.cfg");

pub const TRUST_URI_OFFICIAL: &str =
    "https://github.com/c2pa-org/conformance-public/trust-list/C2PA-TRUST-LIST.pem";
pub const TRUST_URI_INTERIM: &str = "https://contentcredentials.org/trust/anchors.pem";

const MAX_CODES: usize = 8;
const MAX_INGREDIENT_TITLES: usize = 10;

/// Overall status shown in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CredentialStatus {
    /// Valid signature from a signer on one of the embedded trust lists.
    Trusted,
    /// Cryptographically valid, but the signer is not on any trust list.
    Valid,
    /// Present but failed validation (tampered, bad hash, broken signature...).
    Invalid,
    /// The file only points to a remote manifest, which was not downloaded.
    Remote,
    /// No Content Credentials in the file.
    None,
    /// File format not supported by the C2PA reader (e.g. CR3, RAF, ORF, RW2).
    Unsupported,
    /// The manifest could not be read at all.
    Error,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentCredentials {
    pub status: CredentialStatus,
    pub present: bool,
    pub supported: bool,
    /// "Invalid" | "Valid" | "Trusted" as reported by c2pa-rs.
    pub validation_state: Option<String>,
    /// Which embedded trust list recognised the signer ("official" | "interim").
    pub trust_list: Option<String>,
    /// Main failure codes (deduplicated), e.g. "assertion.dataHash.mismatch".
    pub failure_codes: Vec<String>,
    /// Signing certificate issuer (organisation) and common name.
    pub signer: Option<String>,
    pub signer_common_name: Option<String>,
    pub signed_at: Option<String>,
    pub signature_alg: Option<String>,
    pub claim_generator: Option<String>,
    pub claim_version: Option<u8>,
    pub title: Option<String>,
    pub format: Option<String>,
    /// Action names of the active manifest, in order (e.g. "c2pa.created").
    pub actions: Vec<String>,
    /// IPTC digitalSourceType URIs found in actions (short name, e.g. "trainedAlgorithmicMedia").
    pub digital_source_types: Vec<String>,
    /// True when a digitalSourceType indicates generative AI content.
    pub ai_generated: bool,
    pub ingredient_count: usize,
    pub ingredient_titles: Vec<String>,
    pub manifest_count: usize,
    /// URL of a remote manifest (dcterms:provenance). Never fetched.
    pub remote_manifest_url: Option<String>,
    pub error: Option<String>,
}

impl ContentCredentials {
    fn empty(status: CredentialStatus) -> Self {
        Self {
            status,
            present: false,
            supported: status != CredentialStatus::Unsupported,
            validation_state: None,
            trust_list: None,
            failure_codes: Vec::new(),
            signer: None,
            signer_common_name: None,
            signed_at: None,
            signature_alg: None,
            claim_generator: None,
            claim_version: None,
            title: None,
            format: None,
            actions: Vec::new(),
            digital_source_types: Vec::new(),
            ai_generated: false,
            ingredient_count: 0,
            ingredient_titles: Vec::new(),
            manifest_count: 0,
            remote_manifest_url: None,
            error: None,
        }
    }
}

/// Maps a file extension to the MIME type passed to c2pa-rs. Only formats that
/// c2pa-rs 0.92 can read are listed; anything else is reported as unsupported
/// without opening the file (CR3, RAF, ORF, RW2, ...).
pub fn mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "png" => "image/png",
        "tif" | "tiff" => "image/tiff",
        "dng" => "image/dng",
        "arw" => "image/x-sony-arw",
        "nef" => "image/x-nikon-nef",
        "webp" => "image/webp",
        "jxl" => "image/jxl",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        _ => return None,
    })
}

fn build_settings() -> Settings {
    let mut settings = Settings::default();
    settings.trust.anchors = Some(vec![
        TrustAnchor {
            trust_anchors: C2PA_TRUST_LIST.to_string(),
            trust_uri: Some(TRUST_URI_OFFICIAL.to_string()),
            trust_kind: TrustListKind::Manifest,
            ..Default::default()
        },
        TrustAnchor {
            trust_anchors: INTERIM_TRUST_LIST.to_string(),
            trust_uri: Some(TRUST_URI_INTERIM.to_string()),
            trust_kind: TrustListKind::Manifest,
            trust_config: Some(INTERIM_TRUST_CONFIG.to_string()),
            ..Default::default()
        },
        TrustAnchor {
            trust_anchors: C2PA_TSA_TRUST_LIST.to_string(),
            trust_uri: Some(
                "https://github.com/c2pa-org/conformance-public/trust-list/C2PA-TSA-TRUST-LIST.pem"
                    .to_string(),
            ),
            trust_kind: TrustListKind::TSA,
            ..Default::default()
        },
    ]);
    // No network, ever: no remote manifests, no OCSP.
    settings.verify.remote_manifest_fetch = false;
    settings.verify.ocsp_fetch = false;
    settings.verify.ocsp_fetch_should_override = false;
    settings
}

static CONTEXT: LazyLock<Arc<Context>> =
    LazyLock::new(|| match Context::new().with_settings(build_settings()) {
        Ok(ctx) => ctx.into_shared(),
        Err(e) => {
            log::error!("C2PA: invalid trust settings, falling back to defaults: {e}");
            Context::new().into_shared()
        }
    });

/// Shared c2pa context (embedded trust lists, no network), also used for signing.
pub(crate) fn shared_context() -> Arc<Context> {
    Arc::clone(&CONTEXT)
}

/// Reads and validates the Content Credentials of `path`. Never panics on bad input
/// and never performs network I/O.
pub fn read_content_credentials_from_path(path: &Path) -> ContentCredentials {
    let Some(mime) = mime_for_path(path) else {
        return ContentCredentials::empty(CredentialStatus::Unsupported);
    };

    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) => {
            let mut out = ContentCredentials::empty(CredentialStatus::Error);
            out.error = Some(format!("Cannot open file: {e}"));
            return out;
        }
    };

    let result = Reader::from_shared_context(&CONTEXT).with_stream(mime, BufReader::new(file));

    match result {
        Ok(reader) => summarize(&reader),
        Err(C2paError::JumbfNotFound) | Err(C2paError::ProvenanceMissing) => {
            ContentCredentials::empty(CredentialStatus::None)
        }
        Err(C2paError::RemoteManifestUrl(url)) => {
            let mut out = ContentCredentials::empty(CredentialStatus::Remote);
            out.present = true;
            out.remote_manifest_url = Some(url);
            out
        }
        Err(C2paError::UnsupportedType) => ContentCredentials::empty(CredentialStatus::Unsupported),
        Err(e) => {
            let mut out = ContentCredentials::empty(CredentialStatus::Error);
            out.present = true;
            out.error = Some(e.to_string());
            out
        }
    }
}

fn summarize(reader: &Reader) -> ContentCredentials {
    let Some(manifest) = reader.active_manifest() else {
        return ContentCredentials::empty(CredentialStatus::None);
    };

    let state = reader.validation_state();
    let mut out = ContentCredentials::empty(match state {
        ValidationState::Trusted => CredentialStatus::Trusted,
        ValidationState::Valid => CredentialStatus::Valid,
        ValidationState::Invalid => CredentialStatus::Invalid,
    });
    out.present = true;
    out.validation_state = Some(format!("{state:?}"));
    out.manifest_count = reader.manifests().len();

    collect_validation(reader, &mut out);

    if let Some(sig) = manifest.signature_info() {
        out.signer = sig.issuer.clone();
        out.signer_common_name = sig.common_name.clone();
        out.signed_at = sig.time.clone();
        out.signature_alg = sig.alg.map(|a| a.to_string());
    }

    out.claim_generator = claim_generator_label(manifest);
    out.claim_version = manifest.claim_version();
    out.title = manifest.title().map(str::to_string);
    out.format = manifest.format().map(str::to_string);
    out.remote_manifest_url = manifest
        .remote_manifest_url()
        .map(str::to_string)
        .or_else(|| reader.remote_url().map(str::to_string));

    collect_actions(manifest, &mut out);

    let ingredients = manifest.ingredients();
    out.ingredient_count = ingredients.len();
    out.ingredient_titles = ingredients
        .iter()
        .take(MAX_INGREDIENT_TITLES)
        .map(|i| i.title().unwrap_or("(untitled)").to_string())
        .collect();

    out
}

fn collect_validation(reader: &Reader, out: &mut ContentCredentials) {
    let mut failures: Vec<String> = Vec::new();
    let mut push = |code: &str| {
        if failures.len() < MAX_CODES && !failures.iter().any(|c| c == code) {
            failures.push(code.to_string());
        }
    };

    if let Some(results) = reader.validation_results() {
        if let Some(active) = results.active_manifest() {
            for s in active.failure() {
                push(s.code());
            }
            for s in active.success() {
                if s.code() == "signingCredential.trusted" {
                    out.trust_list = s.trust_list_uri().map(trust_list_name);
                }
            }
        }
        if let Some(deltas) = results.ingredient_deltas() {
            for d in deltas {
                for s in d.validation_deltas().failure() {
                    push(s.code());
                }
            }
        }
    } else if let Some(statuses) = reader.validation_status() {
        for s in statuses {
            if !s.passed() {
                push(s.code());
            }
        }
    }
    if out.status == CredentialStatus::Trusted && out.trust_list.is_none() {
        out.trust_list = Some("unknown".to_string());
    }
    out.failure_codes = failures;
}

fn trust_list_name(uri: &str) -> String {
    match uri {
        TRUST_URI_OFFICIAL => "official".to_string(),
        TRUST_URI_INTERIM => "interim".to_string(),
        other => other.to_string(),
    }
}

fn claim_generator_label(manifest: &Manifest) -> Option<String> {
    if let Some(info) = manifest
        .claim_generator_info
        .as_ref()
        .and_then(|v| v.first())
    {
        if !info.name.is_empty() {
            return Some(match &info.version {
                Some(v) if !v.is_empty() => format!("{} {}", info.name, v),
                _ => info.name.clone(),
            });
        }
    }
    manifest.claim_generator().map(str::to_string)
}

fn collect_actions(manifest: &Manifest, out: &mut ContentCredentials) {
    for assertion in manifest.assertions() {
        if !assertion.label().starts_with("c2pa.actions") {
            continue;
        }
        let Ok(value) = assertion.value() else {
            continue;
        };
        let Some(actions) = value.get("actions").and_then(Value::as_array) else {
            continue;
        };
        for action in actions {
            if let Some(name) = action.get("action").and_then(Value::as_str) {
                out.actions.push(name.to_string());
            }
            if let Some(dst) = action.get("digitalSourceType").and_then(Value::as_str) {
                let short = dst.rsplit('/').next().unwrap_or(dst).to_string();
                if is_ai_source_type(&short) {
                    out.ai_generated = true;
                }
                if !out.digital_source_types.contains(&short) {
                    out.digital_source_types.push(short);
                }
            }
        }
    }
}

/// IPTC digital source types that denote generative-AI content.
fn is_ai_source_type(short: &str) -> bool {
    matches!(
        short,
        "trainedAlgorithmicMedia" | "compositeWithTrainedAlgorithmicMedia"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_extensions_are_not_errors() {
        for name in ["a.CR3", "b.raf", "c.ORF", "d.rw2", "e"] {
            let r = read_content_credentials_from_path(Path::new(name));
            assert_eq!(r.status, CredentialStatus::Unsupported, "{name}");
            assert!(!r.supported);
        }
    }

    #[test]
    fn trust_settings_load() {
        // Forces CONTEXT initialisation and checks that the PEM bundles parse.
        let ctx = Context::new().with_settings(build_settings());
        assert!(ctx.is_ok());
    }

    /// Prints the JSON summary for every file in $C2PA_SAMPLES_DIR (skipped if unset).
    /// `C2PA_SAMPLES_DIR=../../samples cargo test content_credentials -- --nocapture`
    #[test]
    fn print_samples() {
        let Ok(dir) = std::env::var("C2PA_SAMPLES_DIR") else {
            return;
        };
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .expect("samples dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file())
            .collect();
        entries.sort();
        for path in entries {
            let start = std::time::Instant::now();
            let r = read_content_credentials_from_path(&path);
            println!(
                "== {} ({} ms)\n{}",
                path.file_name().unwrap().to_string_lossy(),
                start.elapsed().as_millis(),
                serde_json::to_string(&r).unwrap()
            );
            assert_ne!(r.status, CredentialStatus::Error, "{}", path.display());
        }
    }
}
