//! Downscaling of the rendered preview before it goes to the agent.

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;

pub const DEFAULT_MAX_SIZE: u32 = 1600;
pub const MIN_MAX_SIZE: u32 = 64;
pub const MAX_MAX_SIZE: u32 = 4096;
pub const DEFAULT_QUALITY: u8 = 85;

pub struct Jpeg {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Decodes a rendered JPEG and re-encodes it with its long edge at most `max_size` (never enlarged).
pub fn fit_jpeg(rendered: &[u8], max_size: u32, quality: u8) -> Result<Jpeg, String> {
    let image =
        image::load_from_memory(rendered).map_err(|e| format!("Cannot decode render: {e}"))?;
    let (width, height) = (image.width(), image.height());
    let long_edge = width.max(height);
    let image = if long_edge > max_size {
        let scale = max_size as f64 / long_edge as f64;
        let w = ((width as f64 * scale).round() as u32).max(1);
        let h = ((height as f64 * scale).round() as u32).max(1);
        image.resize_exact(w, h, FilterType::Triangle)
    } else {
        image
    };
    let rgb = image.to_rgb8();
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality.clamp(1, 100))
        .encode_image(&rgb)
        .map_err(|e| format!("Cannot encode preview: {e}"))?;
    Ok(Jpeg {
        bytes,
        width: rgb.width(),
        height: rgb.height(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(width, height, |x, y| Rgb([x as u8, y as u8, 128]));
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, 90)
            .encode_image(&img)
            .unwrap();
        out
    }

    #[test]
    fn shrinks_long_edge_and_keeps_aspect() {
        let out = fit_jpeg(&jpeg(400, 200), 100, 80).unwrap();
        assert_eq!((out.width, out.height), (100, 50));
        let decoded = image::load_from_memory(&out.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (100, 50));

        let portrait = fit_jpeg(&jpeg(120, 300), 150, 80).unwrap();
        assert_eq!((portrait.width, portrait.height), (60, 150));
    }

    #[test]
    fn never_enlarges_and_rejects_garbage() {
        let out = fit_jpeg(&jpeg(80, 60), 1600, 80).unwrap();
        assert_eq!((out.width, out.height), (80, 60));
        assert!(fit_jpeg(b"not a jpeg", 100, 80).is_err());
    }
}
