//! Keeps the MPF (multi-picture) index of HDR gain-map JPEGs consistent after
//! signing. c2pa-rs inserts the manifest (APP11) right after APP0, i.e. before
//! the MPF APP2 segment: the secondary images keep their MPF-relative offsets,
//! but the primary image grows. We therefore enlarge the primary image size in
//! the MPF index *before* signing, so the signed bytes are already consistent.

const SOI: [u8; 2] = [0xFF, 0xD8];
const APP2: u8 = 0xE2;
const SOS: u8 = 0xDA;
const MPF_ID: &[u8; 4] = b"MPF\0";
const TAG_NUMBER_OF_IMAGES: u16 = 0xB001;
const TAG_MP_ENTRY: u16 = 0xB002;

/// Returns the byte offset of the MPF TIFF header (`II*\0` / `MM\0*`), if any.
fn mpf_header(jpeg: &[u8]) -> Option<usize> {
    if jpeg.get(..2)? != SOI {
        return None;
    }
    let mut i = 2;
    while i + 4 <= jpeg.len() && jpeg[i] == 0xFF {
        let marker = jpeg[i + 1];
        if marker == SOS {
            return None;
        }
        let len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
        if marker == APP2 && jpeg.get(i + 4..i + 8) == Some(MPF_ID) {
            return Some(i + 8);
        }
        i += 2 + len;
    }
    None
}

pub fn has_mpf(jpeg: &[u8]) -> bool {
    mpf_header(jpeg).is_some()
}

/// Adds `delta` to the size of the primary image (MP entry 0). Returns false if
/// the file has no well-formed MPF index.
pub fn grow_primary_image(jpeg: &mut [u8], delta: u32) -> bool {
    let Some(base) = mpf_header(jpeg) else {
        return false;
    };
    let little = match jpeg.get(base..base + 2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return false,
    };
    let read_u16 = |b: &[u8], at: usize| -> Option<u16> {
        let s: [u8; 2] = b.get(at..at + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(s)
        } else {
            u16::from_be_bytes(s)
        })
    };
    let read_u32 = |b: &[u8], at: usize| -> Option<u32> {
        let s: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(s)
        } else {
            u32::from_be_bytes(s)
        })
    };

    let Some(ifd) = read_u32(jpeg, base + 4).map(|v| base + v as usize) else {
        return false;
    };
    let Some(count) = read_u16(jpeg, ifd) else {
        return false;
    };
    let mut images = 0;
    let mut entries = None;
    for k in 0..count as usize {
        let e = ifd + 2 + 12 * k;
        let (Some(tag), Some(value)) = (read_u16(jpeg, e), read_u32(jpeg, e + 8)) else {
            return false;
        };
        match tag {
            TAG_NUMBER_OF_IMAGES => images = value,
            TAG_MP_ENTRY => entries = Some(base + value as usize),
            _ => {}
        }
    }
    let Some(entry0) = entries.filter(|_| images >= 1) else {
        return false;
    };
    // MP entry: attribute (4), size (4), offset (4), dependent 1 (2), dependent 2 (2)
    let size_at = entry0 + 4;
    let Some(size) = read_u32(jpeg, size_at) else {
        return false;
    };
    let Some(new_size) = size.checked_add(delta) else {
        return false;
    };
    let bytes = if little {
        new_size.to_le_bytes()
    } else {
        new_size.to_be_bytes()
    };
    jpeg[size_at..size_at + 4].copy_from_slice(&bytes);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_jpeg_has_no_mpf() {
        let mut jpeg = vec![
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0, 0, 0xFF, 0xDA, 0, 2, 0xFF, 0xD9,
        ];
        assert!(!has_mpf(&jpeg));
        assert!(!grow_primary_image(&mut jpeg, 10));
    }
}
