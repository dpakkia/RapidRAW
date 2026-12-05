//! Maps RapidRAW adjustments to coarse C2PA actions for exported files.
//!
//! Actions carry no parameters: they say *what kind* of edit happened, never
//! the values, and never the text of generative prompts.

use serde_json::{Value, json};

const IPTC: &str = "http://cv.iptc.org/newscodes/digitalsourcetype/";
pub const SOURCE_TRAINED_COMPOSITE: &str = "compositeWithTrainedAlgorithmicMedia";
pub const SOURCE_ALGORITHMICALLY_ENHANCED: &str = "algorithmicallyEnhanced";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedAction {
    pub action: &'static str,
    /// Short IPTC digital source type name, e.g. `algorithmicallyEnhanced`.
    pub source_type: Option<&'static str>,
}

impl PlannedAction {
    pub fn to_json(&self) -> Value {
        match self.source_type {
            Some(source) => {
                json!({ "action": self.action, "digitalSourceType": format!("{IPTC}{source}") })
            }
            None => json!({ "action": self.action }),
        }
    }
}

/// Export-level facts that are not stored in the adjustments.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExportFacts {
    /// A watermark is applied.
    pub watermark: bool,
    /// Border or padding is added.
    pub framed: bool,
    /// Output format differs from the source format (e.g. RAW -> JPEG).
    pub converted: bool,
}

const ORIENTATION_KEYS: &[&str] = &[
    "rotation",
    "orientationSteps",
    "flipHorizontal",
    "flipVertical",
];
const PERSPECTIVE_KEYS: &[&str] = &[
    "transformDistortion",
    "transformVertical",
    "transformHorizontal",
    "transformRotate",
    "transformAspect",
    "transformScale",
    "transformXOffset",
    "transformYOffset",
];
const COLOR_KEYS: &[&str] = &[
    "brightness",
    "contrast",
    "highlights",
    "shadows",
    "whites",
    "blacks",
    "exposure",
    "toneMapper",
    "curves",
    "pointCurves",
    "parametricCurve",
    "saturation",
    "temperature",
    "tint",
    "whiteBalance",
    "vibrance",
    "hsl",
    "colorGrading",
    "colorCalibration",
    "hue",
    "monochromeEnabled",
    "lutPath",
    "lutName",
    "negativeConversionEnabled",
];
const FILTER_KEYS: &[&str] = &[
    "clarity",
    "dehaze",
    "structure",
    "centré",
    "sharpness",
    "lumaNoiseReduction",
    "colorNoiseReduction",
    "chromaticAberrationRedCyan",
    "chromaticAberrationBlueYellow",
    "grainAmount",
    "vignetteAmount",
    "glowAmount",
    "halationAmount",
    "flareAmount",
    "pixelateAmount",
    "motionBlurAmount",
];
const STAMP_SUBMASKS: &[&str] = &["clone", "heal", "liquify", "retouch"];

fn is_true(adjustments: &Value, key: &str) -> bool {
    adjustments.get(key).and_then(Value::as_bool) == Some(true)
}

fn visible(item: &Value) -> bool {
    item.get("visible").and_then(Value::as_bool) != Some(false)
}

/// Derives the C2PA actions for an export. `changed(key)` must return true when
/// the adjustment `key` differs from its default for this image.
/// The inception `c2pa.opened` action is added by the c2pa builder itself.
pub fn derive_actions(
    adjustments: &Value,
    facts: &ExportFacts,
    changed: &dyn Fn(&str) -> bool,
) -> Vec<PlannedAction> {
    let mut out: Vec<PlannedAction> = Vec::new();
    let mut push = |action: &'static str, source_type: Option<&'static str>| {
        let planned = PlannedAction {
            action,
            source_type,
        };
        if !out.contains(&planned) {
            out.push(planned);
        }
    };
    let any_changed = |keys: &[&str]| keys.iter().any(|k| changed(k));

    if changed("crop") {
        push("c2pa.cropped", None);
    }
    if any_changed(ORIENTATION_KEYS) {
        push("c2pa.orientation", None);
    }
    if any_changed(PERSPECTIVE_KEYS)
        || adjustments
            .pointer("/guidedPerspective/enabled")
            .and_then(Value::as_bool)
            == Some(true)
    {
        push("c2pa.edited", None);
    }

    let local_adjustments = adjustments
        .get("masks")
        .and_then(Value::as_array)
        .is_some_and(|masks| masks.iter().any(visible));
    if any_changed(COLOR_KEYS) || local_adjustments {
        push("c2pa.color_adjustments", None);
    }
    if any_changed(FILTER_KEYS) {
        push("c2pa.filtered", None);
    }

    for patch in adjustments
        .get("aiPatches")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|p| visible(p))
    {
        let is_stamp = patch
            .get("subMasks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|sm| sm.get("type").and_then(Value::as_str))
            .any(|t| STAMP_SUBMASKS.contains(&t));
        if is_stamp {
            push("c2pa.drawing", None);
        } else if patch.get("patchData").is_some_and(|d| !d.is_null()) {
            push("c2pa.edited", Some(SOURCE_TRAINED_COMPOSITE));
        }
    }

    // Fog always relies on an AI depth map; motion blur does when depth is enabled.
    let masks = adjustments.get("masks").and_then(Value::as_array);
    let depth_motion_blur = std::iter::once(adjustments)
        .chain(
            masks
                .into_iter()
                .flatten()
                .filter_map(|m| m.get("adjustments")),
        )
        .any(|adj| {
            is_true(adj, "motionBlurDepthEnabled")
                && adj
                    .get("motionBlurAmount")
                    .and_then(Value::as_f64)
                    .is_some_and(|v| v != 0.0)
        });
    if is_true(adjustments, "aiDenoiseEnabled")
        || is_true(adjustments, "lensBlurEnabled")
        || is_true(adjustments, "fogEnabled")
        || depth_motion_blur
    {
        push("c2pa.filtered", Some(SOURCE_ALGORITHMICALLY_ENHANCED));
    }
    if is_true(adjustments, "relightEnabled") {
        push(
            "c2pa.color_adjustments",
            Some(SOURCE_ALGORITHMICALLY_ENHANCED),
        );
    }
    if is_true(adjustments, "aiUpscaleEnabled") {
        push("c2pa.resized", Some(SOURCE_ALGORITHMICALLY_ENHANCED));
    }

    if facts.watermark || facts.framed {
        push("c2pa.edited", None);
    }
    if facts.converted {
        push("c2pa.converted", None);
    }
    out
}

/// Adds `c2pa.resized` for an export resize that actually changed the pixel
/// dimensions (decided after rendering), before `c2pa.converted` if present.
pub fn add_export_resize(actions: &mut Vec<PlannedAction>) {
    let resized = PlannedAction {
        action: "c2pa.resized",
        source_type: None,
    };
    if actions.contains(&resized) {
        return;
    }
    let at = actions
        .iter()
        .position(|a| a.action == "c2pa.converted")
        .unwrap_or(actions.len());
    actions.insert(at, resized);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(actions: &[PlannedAction]) -> Vec<String> {
        actions
            .iter()
            .map(|a| match a.source_type {
                Some(s) => format!("{}[{}]", a.action, s),
                None => a.action.to_string(),
            })
            .collect()
    }

    #[test]
    fn untouched_raw_is_only_converted() {
        let adj = json!({});
        let facts = ExportFacts {
            converted: true,
            ..Default::default()
        };
        assert_eq!(
            names(&derive_actions(&adj, &facts, &|_| false)),
            ["c2pa.converted"]
        );
    }

    #[test]
    fn edits_map_to_coarse_actions_without_prompts() {
        let adj = json!({
            "crop": {"x": 0, "y": 0, "width": 10, "height": 10},
            "exposure": 1.0,
            "masks": [{"visible": true}],
            "aiDenoiseEnabled": true,
            "aiPatches": [
                {"visible": true, "prompt": "secret prompt", "patchData": {"x": 1}, "subMasks": [{"type": "brush"}]},
                {"visible": true, "patchData": null, "subMasks": [{"type": "heal"}]},
                {"visible": false, "patchData": {"x": 1}, "subMasks": []}
            ]
        });
        let changed = |k: &str| matches!(k, "crop" | "exposure");
        let facts = ExportFacts {
            watermark: true,
            converted: true,
            framed: false,
        };
        let mut actions = derive_actions(&adj, &facts, &changed);
        add_export_resize(&mut actions);
        add_export_resize(&mut actions);
        assert_eq!(
            names(&actions),
            [
                "c2pa.cropped",
                "c2pa.color_adjustments",
                "c2pa.edited[compositeWithTrainedAlgorithmicMedia]",
                "c2pa.drawing",
                "c2pa.filtered[algorithmicallyEnhanced]",
                "c2pa.edited",
                "c2pa.resized",
                "c2pa.converted",
            ]
        );
        let serialized = serde_json::to_string(
            &actions
                .iter()
                .map(PlannedAction::to_json)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(!serialized.contains("secret prompt"));
    }

    #[test]
    fn depth_effects_are_algorithmically_enhanced() {
        let facts = ExportFacts::default();
        let fog = json!({ "fogEnabled": true });
        let blur = json!({ "masks": [{"visible": true, "adjustments": {"motionBlurDepthEnabled": true, "motionBlurAmount": 20}}] });
        let flat_blur = json!({ "motionBlurDepthEnabled": true, "motionBlurAmount": 0 });
        let ai = "c2pa.filtered[algorithmicallyEnhanced]".to_string();
        assert!(names(&derive_actions(&fog, &facts, &|_| false)).contains(&ai));
        assert!(names(&derive_actions(&blur, &facts, &|_| false)).contains(&ai));
        assert!(!names(&derive_actions(&flat_blur, &facts, &|_| false)).contains(&ai));
    }
}
