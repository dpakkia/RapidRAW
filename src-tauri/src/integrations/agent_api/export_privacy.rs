//! GPS position and camera/lens serial numbers in agent exports.
//!
//! Agent exports always use the export's `stripGps`, which (in this fork) drops the GPS data, the
//! source XMP, the MakerNote and the body/lens/camera serial numbers, while keeping date, camera,
//! lens, exposure and author/copyright. Only the user can keep them, by starting the app with
//! `RAPIDRAW_AGENT_EXPORT_KEEP_GPS=1`: the agent cannot turn them back on.

/// `1`, `true`, `yes` or `on`: agent exports keep GPS and serial numbers unless the agent asks
/// for `stripGps: true`. Anything else (or unset): they are always removed.
pub const ENV_KEEP_GPS: &str = "RAPIDRAW_AGENT_EXPORT_KEEP_GPS";

/// The `stripGps` value sent to the export, from what the agent asked and what the user allowed.
pub fn strip_gps(requested: Option<bool>, keep_allowed: bool) -> Result<bool, String> {
    match (requested, keep_allowed) {
        (Some(false), false) => Err(format!(
            "GPS and serial numbers are always removed from agent exports; only the user can keep \
             them (by starting RapidRAW with {ENV_KEEP_GPS}=1). Leave \"stripGps\" out."
        )),
        (Some(strip), _) => Ok(strip),
        (None, keep) => Ok(!keep),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::export_metadata::collect_metadata_from_source;
    use little_exif::exif_tag::ExifTag;
    use little_exif::filetype::FileExtension;
    use little_exif::metadata::Metadata;
    use little_exif::rational::uR64;

    #[test]
    fn the_agent_cannot_keep_gps_unless_the_user_allowed_it() {
        assert_eq!(strip_gps(None, false), Ok(true));
        assert_eq!(strip_gps(Some(true), false), Ok(true));
        assert!(strip_gps(Some(false), false).is_err());
        assert_eq!(strip_gps(None, true), Ok(false));
        assert_eq!(strip_gps(Some(true), true), Ok(true));
        assert_eq!(strip_gps(Some(false), true), Ok(false));
    }

    fn tags_of(metadata: &Metadata) -> Vec<u16> {
        metadata
            .get_ifds()
            .iter()
            .flat_map(|ifd| ifd.get_tags().iter().map(|t| t.as_u16()))
            .collect()
    }

    /// The export metadata of a JPEG source (copied tag by tag) loses GPS and serial numbers
    /// with `strip_gps`, and keeps the rest.
    #[test]
    fn strip_gps_also_removes_serial_numbers() {
        let dir = std::env::temp_dir().join(format!("agent-api-privacy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("source.jpg");
        let mut bytes = Vec::new();
        image::DynamicImage::new_rgb8(8, 8)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let mut exif = Metadata::new();
        let r = |n| uR64 {
            nominator: n,
            denominator: 1,
        };
        exif.set_tag(ExifTag::Make("Maker".into()));
        exif.set_tag(ExifTag::Model("Body".into()));
        exif.set_tag(ExifTag::LensModel("Lens 50mm".into()));
        exif.set_tag(ExifTag::Artist("Author".into()));
        exif.set_tag(ExifTag::Copyright("(c) Author".into()));
        exif.set_tag(ExifTag::DateTimeOriginal("2026:12:05 10:00:00".into()));
        exif.set_tag(ExifTag::FNumber(vec![r(4)]));
        exif.set_tag(ExifTag::SerialNumber("BODY123".into()));
        exif.set_tag(ExifTag::LensSerialNumber("LENS456".into()));
        exif.set_tag(ExifTag::MakerNote(b"maker note with serial".to_vec()));
        exif.set_tag(ExifTag::GPSLatitudeRef("N".into()));
        exif.set_tag(ExifTag::GPSLatitude(vec![r(45), r(30), r(0)]));
        exif.write_to_vec(&mut bytes, FileExtension::JPEG).unwrap();
        std::fs::write(&source, &bytes).unwrap();
        let source = source.to_str().unwrap();

        // Serial numbers and GPS. (little_exif 0.6 does not read back this test MakerNote; with
        // camera files it is copied, see docs/agent-api.md.)
        const PRIVATE: [u16; 4] = [0xa431, 0xa435, 0x0001, 0x0002];
        const KEPT: [u16; 7] = [0x010f, 0x0110, 0xa434, 0x013b, 0x8298, 0x9003, 0x829d];

        let kept = tags_of(&collect_metadata_from_source(source, false, None, true).unwrap());
        for tag in PRIVATE.iter().chain(&KEPT) {
            assert!(kept.contains(tag), "0x{tag:04x} missing without strip_gps");
        }
        let stripped = tags_of(&collect_metadata_from_source(source, true, None, true).unwrap());
        for tag in PRIVATE.iter().chain(&[0x927c]) {
            assert!(!stripped.contains(tag), "0x{tag:04x} kept with strip_gps");
        }
        for tag in KEPT {
            assert!(stripped.contains(&tag), "0x{tag:04x} lost with strip_gps");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
