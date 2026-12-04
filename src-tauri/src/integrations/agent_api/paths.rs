//! Validation of every path that reaches the agent API.
//!
//! Inputs must be absolute, free of `..`/`.` components and NUL bytes, and point to something that
//! exists. Reads accept any existing photo or folder (the agent may open what the user could open);
//! writes (export) are confined to the export roots chosen when the app was started.

use std::path::{Component, Path, PathBuf};

pub const ENV_EXPORT_ROOTS: &str = "RAPIDRAW_AGENT_EXPORT_ROOTS";
/// Default export root under the user's home when `RAPIDRAW_AGENT_EXPORT_ROOTS` is not set.
pub const DEFAULT_EXPORT_SUBDIR: &str = "Pictures/RapidRAW Agent";
const MAX_PATH_LEN: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathError(pub String);

/// Absolute, normalised and without `..`; does not touch the file system.
pub fn clean_absolute(raw: &str) -> Result<PathBuf, PathError> {
    if raw.is_empty() || raw.len() > MAX_PATH_LEN || raw.contains('\0') {
        return Err(PathError("Invalid path.".into()));
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(PathError(format!("Path must be absolute: {raw}")));
    }
    // `components()` silently drops inner `.` segments, so check the raw segments too.
    let dotted = raw
        .split(['/', '\\'])
        .any(|segment| segment == "." || segment == "..");
    if dotted
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(PathError(format!(
            "Path must not contain '.' or '..': {raw}"
        )));
    }
    Ok(path.to_path_buf())
}

/// An existing directory. Returns the path as given (not canonicalised), so it matches the paths the
/// library lists.
pub fn existing_dir(raw: &str) -> Result<String, PathError> {
    let path = clean_absolute(raw)?;
    if !path.is_dir() {
        return Err(PathError(format!("Not a folder: {raw}")));
    }
    Ok(trim_trailing_separator(raw))
}

/// An existing photo the app can open. Virtual copies (`/a/b.nef?vc=2`) are accepted.
pub fn existing_image(raw: &str) -> Result<String, PathError> {
    let (base, copy) = match raw.split_once("?vc=") {
        Some((base, copy)) => (base, Some(copy)),
        None => (raw, None),
    };
    if let Some(copy) = copy
        && (copy.is_empty() || !copy.chars().all(|c| c.is_ascii_digit()))
    {
        return Err(PathError(format!("Invalid virtual copy suffix: {raw}")));
    }
    let path = clean_absolute(base)?;
    if !path.is_file() {
        return Err(PathError(format!("No such file: {base}")));
    }
    if !is_image(&path) {
        return Err(PathError(format!("Not a supported photo: {base}")));
    }
    Ok(raw.to_string())
}

/// An existing LUT file (`.cube`, `.3dl`, or a HALD `.png`/`.jpg`/`.tif`).
pub fn existing_lut(raw: &str) -> Result<String, PathError> {
    let path = clean_absolute(raw)?;
    if !path.is_file() {
        return Err(PathError(format!("No such file: {raw}")));
    }
    let ext = extension(&path);
    if !matches!(
        ext.as_str(),
        "cube" | "3dl" | "png" | "jpg" | "jpeg" | "tif" | "tiff"
    ) {
        return Err(PathError(format!("Not a LUT file: {raw}")));
    }
    Ok(raw.to_string())
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

#[cfg(not(test))]
fn is_image(path: &Path) -> bool {
    crate::decode::formats::is_supported_image_file(path)
}

#[cfg(test)]
fn is_image(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "jpg" | "jpeg" | "png" | "tif" | "tiff" | "nef" | "arw" | "cr2" | "cr3" | "dng" | "raf"
    )
}

fn trim_trailing_separator(raw: &str) -> String {
    if raw.len() > 1 {
        raw.trim_end_matches('/').to_string()
    } else {
        raw.to_string()
    }
}

/// Export roots from `RAPIDRAW_AGENT_EXPORT_ROOTS` (separated like `PATH`), else `~/Pictures/RapidRAW Agent`.
/// Relative or `..` entries are ignored.
pub fn export_roots_from_env(value: Option<&str>, home: Option<&Path>) -> Vec<PathBuf> {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(list) => std::env::split_paths(list)
            .filter_map(|p| clean_absolute(&p.to_string_lossy()).ok())
            .collect(),
        None => home
            .map(|h| vec![h.join(DEFAULT_EXPORT_SUBDIR)])
            .unwrap_or_default(),
    }
}

/// Resolves the export folder: absolute, no `..`, inside one of `roots` (after resolving symlinks).
/// Missing folders inside an existing root are created.
pub fn export_folder(raw: &str, roots: &[PathBuf]) -> Result<String, PathError> {
    let folder = clean_absolute(raw)?;
    if roots.is_empty() {
        return Err(PathError(format!(
            "No export folder is allowed. Start the app with {ENV_EXPORT_ROOTS}=<folder>."
        )));
    }
    let root = roots
        .iter()
        .find(|root| folder.starts_with(root))
        .ok_or_else(|| {
            PathError(format!(
                "Export folder must be inside: {}",
                roots
                    .iter()
                    .map(|r| r.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?;
    let canonical_root = root.canonicalize().map_err(|_| {
        PathError(format!(
            "Export root does not exist: {}. Create it first.",
            root.display()
        ))
    })?;
    // Check the deepest existing ancestor before creating anything, so a link cannot make us create
    // folders outside the root.
    let existing_ancestor = folder
        .ancestors()
        .find(|a| a.exists())
        .and_then(|a| a.canonicalize().ok())
        .ok_or_else(|| PathError(format!("Cannot resolve {raw}")))?;
    if !existing_ancestor.starts_with(&canonical_root) {
        return Err(PathError(format!(
            "Export folder escapes its root through a link: {raw}"
        )));
    }
    std::fs::create_dir_all(&folder).map_err(|e| PathError(format!("Cannot create {raw}: {e}")))?;
    let canonical = folder
        .canonicalize()
        .map_err(|e| PathError(format!("Cannot resolve {raw}: {e}")))?;
    if !canonical.starts_with(&canonical_root) || !canonical.is_dir() {
        return Err(PathError(format!(
            "Export folder escapes its root through a link: {raw}"
        )));
    }
    Ok(canonical.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("agent-api-paths-{name}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn rejects_relative_traversal_and_nul() {
        assert!(clean_absolute("photos/a.jpg").is_err());
        assert!(clean_absolute("/photos/../etc/passwd").is_err());
        assert!(clean_absolute("/photos/./a.jpg").is_err());
        assert!(clean_absolute("/photos/a\0.jpg").is_err());
        assert!(clean_absolute("").is_err());
        assert!(clean_absolute(&format!("/{}", "a".repeat(5000))).is_err());
        assert!(clean_absolute("/photos/a.jpg").is_ok());
    }

    #[test]
    fn images_folders_and_luts_must_exist_with_the_right_kind() {
        let dir = temp_dir("kinds");
        let photo = dir.join("a.jpg");
        fs::write(&photo, b"x").unwrap();
        let text = dir.join("notes.txt");
        fs::write(&text, b"x").unwrap();
        let lut = dir.join("look.cube");
        fs::write(&lut, b"x").unwrap();
        let photo_str = photo.to_string_lossy().to_string();

        assert_eq!(existing_image(&photo_str).unwrap(), photo_str);
        assert!(existing_image(&format!("{photo_str}?vc=2")).is_ok());
        assert!(existing_image(&format!("{photo_str}?vc=x")).is_err());
        assert!(existing_image(&text.to_string_lossy()).is_err());
        assert!(existing_image(&dir.join("missing.jpg").to_string_lossy()).is_err());
        assert!(existing_image(&dir.to_string_lossy()).is_err());

        let dir_str = dir.to_string_lossy().to_string();
        assert_eq!(existing_dir(&format!("{dir_str}/")).unwrap(), dir_str);
        assert!(existing_dir(&photo_str).is_err());

        assert!(existing_lut(&lut.to_string_lossy()).is_ok());
        assert!(existing_lut(&text.to_string_lossy()).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn export_roots_come_from_env_or_home() {
        let home = Path::new("/Users/me");
        assert_eq!(
            export_roots_from_env(None, Some(home)),
            vec![PathBuf::from("/Users/me/Pictures/RapidRAW Agent")]
        );
        assert_eq!(
            export_roots_from_env(Some("/a:relative:/b/../c:/d"), Some(home)),
            vec![PathBuf::from("/a"), PathBuf::from("/d")]
        );
        assert!(export_roots_from_env(None, None).is_empty());
    }

    #[test]
    fn export_folder_stays_inside_its_root() {
        let root = temp_dir("root");
        let outside = temp_dir("outside");
        let roots = vec![root.clone()];

        let nested = root.join("2026/day1");
        let resolved = export_folder(&nested.to_string_lossy(), &roots).unwrap();
        assert_eq!(PathBuf::from(&resolved), nested);
        assert!(nested.is_dir());

        assert!(export_folder(&outside.to_string_lossy(), &roots).is_err());
        assert!(export_folder(&format!("{}/../x", root.display()), &roots).is_err());
        assert!(export_folder("relative/x", &roots).is_err());
        assert!(export_folder(&nested.to_string_lossy(), &[]).is_err());

        // A link inside the root that points outside is refused.
        #[cfg(unix)]
        {
            let link = root.join("escape");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            let err = export_folder(&link.join("deeper").to_string_lossy(), &roots).unwrap_err();
            assert!(err.0.contains("escapes"), "{err:?}");
            assert!(
                !outside.join("deeper").exists(),
                "nothing may be created outside"
            );
        }
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }
}
