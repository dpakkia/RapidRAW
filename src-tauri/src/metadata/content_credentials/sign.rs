//! Signs an encoded JPEG with a C2PA manifest (no time-stamp authority, no network).

use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::Path;

use c2pa::{Builder, BuilderIntent, ClaimGeneratorInfo, Ingredient, Reader, SigningAlg};
use image::DynamicImage;
use image::codecs::jpeg::JpegEncoder;

use super::actions::PlannedAction;
use super::reader::{mime_for_path, shared_context};
use super::signer::SignerMaterial;

/// Fallback claim generator name when the app name is unknown.
pub const CLAIM_GENERATOR_FALLBACK: &str = "RapidRAW";

/// Claim generator name derived from the running app's product name
/// (e.g. "RapidRAW C2PA", "RapidRAW VF"). A name without "RapidRAW" is kept but
/// marked as based on RapidRAW; an empty name falls back to "RapidRAW".
pub fn claim_generator_name(product_name: &str) -> String {
    let name = product_name.trim();
    if name.is_empty() {
        CLAIM_GENERATOR_FALLBACK.to_string()
    } else if name.to_ascii_lowercase().contains("rapidraw") {
        name.to_string()
    } else {
        format!("{name} (RapidRAW)")
    }
}
const THUMBNAIL_EDGE: u32 = 1024;
const THUMBNAIL_QUALITY: u8 = 80;

/// Encodes a JPEG thumbnail (long edge 1024 px) of the exported result.
pub fn thumbnail_jpeg(image: &DynamicImage) -> Result<Vec<u8>, String> {
    let thumb = image.thumbnail(THUMBNAIL_EDGE, THUMBNAIL_EDGE).to_rgb8();
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, THUMBNAIL_QUALITY)
        .encode_image(&thumb)
        .map_err(|e| format!("Could not encode the Content Credentials thumbnail: {e}"))?;
    Ok(out)
}

fn raw_mime(ext: &str) -> &'static str {
    match ext {
        "cr2" => "image/x-canon-cr2",
        "cr3" => "image/x-canon-cr3",
        "raf" => "image/x-fuji-raf",
        "orf" => "image/x-olympus-orf",
        "rw2" => "image/x-panasonic-rw2",
        "pef" => "image/x-pentax-pef",
        _ => "application/octet-stream",
    }
}

/// Adds the source file as the `parentOf` ingredient. Readable formats bring
/// their own manifest along (camera -> RapidRAW chain); other formats become a
/// metadata-only ingredient. The title is neutral: no original file name.
fn add_source_ingredient(builder: &mut Builder, source_path: &Path) -> Result<(), String> {
    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let title = if ext.is_empty() {
        "source".to_string()
    } else {
        format!("source.{ext}")
    };

    if let Some(mime) = mime_for_path(source_path) {
        let json = serde_json::json!({ "title": title, "relationship": "parentOf" }).to_string();
        match File::open(source_path) {
            Ok(file) => {
                let mut stream = BufReader::new(file);
                match builder.add_ingredient_from_stream(json, mime, &mut stream) {
                    Ok(_) => return Ok(()),
                    Err(e) => log::warn!(
                        "C2PA: source not readable as ingredient ({e}); using metadata only"
                    ),
                }
            }
            Err(e) => {
                log::warn!("C2PA: cannot open source for ingredient ({e}); using metadata only")
            }
        }
    }

    let format = mime_for_path(source_path).unwrap_or_else(|| raw_mime(&ext));
    let json = serde_json::json!({ "title": title, "format": format, "relationship": "parentOf" })
        .to_string();
    let ingredient =
        Ingredient::from_json(&json).map_err(|e| format!("Invalid ingredient: {e}"))?;
    builder.add_ingredient(ingredient);
    Ok(())
}

/// Assertion label prefixes that can carry EXIF/GPS or other personal metadata.
const METADATA_ASSERTIONS: &[&str] = &["stds.exif", "c2pa.metadata", "cawg.metadata"];

/// Redacts metadata assertions (EXIF, GPS...) from every manifest carried by the
/// source, so "strip GPS" / "don't keep metadata" also apply to a camera manifest.
fn redact_source_metadata(builder: &mut Builder, source_path: &Path) -> Result<usize, String> {
    let Some(mime) = mime_for_path(source_path) else {
        return Ok(0);
    };
    let Ok(file) = File::open(source_path) else {
        return Ok(0);
    };
    let Ok(reader) =
        Reader::from_shared_context(&shared_context()).with_stream(mime, BufReader::new(file))
    else {
        return Ok(0);
    };
    let mut uris = Vec::new();
    for (label, manifest) in reader.manifests() {
        for assertion in manifest.assertions() {
            if METADATA_ASSERTIONS
                .iter()
                .any(|p| assertion.label().starts_with(p))
            {
                uris.push(format!(
                    "self#jumbf=/c2pa/{label}/c2pa.assertions/{}",
                    assertion.label_with_instance()
                ));
            }
        }
    }
    for uri in &uris {
        builder
            .add_action(serde_json::json!({
                "action": "c2pa.redacted",
                "reason": "c2pa.PII.present",
                "parameters": { "redacted": uri },
            }))
            .map_err(|e| format!("Content Credentials redaction failed: {e}"))?;
    }
    if !uris.is_empty() {
        builder.definition.redactions = Some(uris.clone());
    }
    Ok(uris.len())
}

/// Trims the optional author name; empty means "no author assertion".
pub fn normalize_author(author: Option<&str>) -> Option<String> {
    let trimmed = author.map(str::trim).unwrap_or_default();
    (!trimmed.is_empty()).then(|| trimmed.chars().take(128).collect())
}

/// What the manifest says about the exported file.
pub struct ManifestInfo<'a> {
    /// Claim generator name and version (from the running app).
    pub generator_name: &'a str,
    pub generator_version: Option<&'a str>,
    /// `dc:title` of the manifest: the exported file name.
    pub title: Option<&'a str>,
    /// Author, written as `dc:creator` in a `cawg.metadata` assertion. This is a
    /// declaration, not a verified identity.
    pub author: Option<&'a str>,
    pub actions: &'a [PlannedAction],
    /// Remove EXIF/GPS assertions from the source's own manifests.
    pub redact_metadata: bool,
}

/// Returns `jpeg` with an embedded, signed C2PA manifest.
pub fn sign_jpeg(
    jpeg: &[u8],
    thumbnail: Option<&[u8]>,
    source_path: &Path,
    info: &ManifestInfo,
    material: &SignerMaterial,
) -> Result<Vec<u8>, String> {
    let fail = |e: c2pa::Error| format!("Content Credentials signing failed: {e}");

    let mut builder = Builder::from_shared_context(&shared_context());
    builder.set_intent(BuilderIntent::Edit);
    let mut generator = ClaimGeneratorInfo::new(info.generator_name);
    if let Some(version) = info.generator_version.filter(|v| !v.is_empty()) {
        generator.set_version(version);
    }
    builder.set_claim_generator_info(generator);
    builder.definition.title = info.title.map(str::to_string);

    add_source_ingredient(&mut builder, source_path)?;
    for action in info.actions {
        builder.add_action(action.to_json()).map_err(fail)?;
    }
    if info.redact_metadata {
        redact_source_metadata(&mut builder, source_path)?;
    }
    // Keep every action in the single "created" actions assertion that also holds
    // the automatic c2pa.opened: validators such as Verify show only that one.
    for assertion in builder
        .definition
        .assertions
        .iter_mut()
        .filter(|a| a.label.starts_with("c2pa.actions"))
    {
        assertion.created = true;
    }
    if let Some(author) = info.author {
        let metadata = serde_json::json!({
            "@context": { "dc": "http://purl.org/dc/elements/1.1/" },
            "dc:creator": [author],
        });
        builder
            .add_assertion_json("cawg.metadata", &metadata)
            .map_err(fail)?;
    }
    if let Some(thumb) = thumbnail {
        builder
            .set_thumbnail("image/jpeg", &mut Cursor::new(thumb))
            .map_err(fail)?;
    }

    let signer = c2pa::create_signer::from_keys(
        material.chain_pem.as_bytes(),
        material.key_pem.as_bytes(),
        SigningAlg::Es256,
        None,
    )
    .map_err(fail)?;

    let mut source = Cursor::new(jpeg);
    let mut dest = Cursor::new(Vec::with_capacity(jpeg.len() + 64 * 1024));
    builder
        .sign(signer.as_ref(), "image/jpeg", &mut source, &mut dest)
        .map_err(fail)?;
    Ok(dest.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generator_name_comes_from_the_app() {
        assert_eq!(claim_generator_name("RapidRAW C2PA"), "RapidRAW C2PA");
        assert_eq!(claim_generator_name(" RapidRAW VF "), "RapidRAW VF");
        assert_eq!(claim_generator_name("PhotoTool"), "PhotoTool (RapidRAW)");
        assert_eq!(claim_generator_name(""), "RapidRAW");
    }

    #[test]
    fn author_is_trimmed() {
        assert_eq!(normalize_author(Some("  Ada ")), Some("Ada".to_string()));
        assert_eq!(normalize_author(Some("   ")), None);
        assert_eq!(normalize_author(None), None);
    }
}
