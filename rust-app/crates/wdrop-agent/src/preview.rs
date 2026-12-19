use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader};
use std::{
    io::{BufRead, Cursor, Seek},
    path::Path,
};
use wdrop_agent_protocol::AgentToolResultImage;

pub trait ImagePreview: Send + Sync {
    fn preview(&self, data: Option<&[u8]>, path: Option<&Path>) -> Option<AgentToolResultImage>;
}

#[derive(Clone, Copy, Default)]
pub struct DefaultImagePreview;

fn thumbnail(reader: ImageReader<impl BufRead + Seek>) -> Option<(DynamicImage, bool)> {
    let reader = reader.with_guessed_format().ok()?;
    let is_jpeg = reader.format() == Some(ImageFormat::Jpeg);
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let decoded = DynamicImage::from_decoder(decoder).ok()?;
    let mut resized = if decoded.width().max(decoded.height()) > 1_600 {
        decoded.thumbnail(1_600, 1_600)
    } else {
        decoded
    };
    if let Some(orientation) = orientation {
        resized.apply_orientation(orientation);
    }
    Some((resized, is_jpeg))
}

impl ImagePreview for DefaultImagePreview {
    fn preview(&self, data: Option<&[u8]>, path: Option<&Path>) -> Option<AgentToolResultImage> {
        let (resized, is_jpeg) = match (data, path) {
            (Some(bytes), _) => thumbnail(ImageReader::new(Cursor::new(bytes)))?,
            (None, Some(file_path)) => thumbnail(ImageReader::open(file_path).ok()?)?,
            _ => return None,
        };
        if is_jpeg && !resized.color().has_alpha() {
            let rgb = resized.to_rgb8();
            let mut jpeg = Vec::new();
            if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 88)
                .write_image(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    image::ExtendedColorType::Rgb8,
                )
                .is_ok()
            {
                return Some(AgentToolResultImage {
                    data: jpeg,
                    mime_type: "image/jpeg".into(),
                });
            }
        }
        let rgba = resized.to_rgba8();
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .ok()?;
        Some(AgentToolResultImage {
            data: png,
            mime_type: "image/png".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    #[test]
    fn file_and_clipboard_previews_apply_exif_orientation() {
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        encoder.set_exif_metadata(
            b"II\x2a\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00\x06\x00\x00\x00\x00\x00\x00\x00".to_vec(),
        ).unwrap();
        encoder
            .write_image(&[64; 12 * 6 * 3], 12, 6, image::ExtendedColorType::Rgb8)
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("blob");
        std::fs::write(&path, &bytes).unwrap();
        for preview in [
            DefaultImagePreview.preview(Some(&bytes), None),
            DefaultImagePreview.preview(None, Some(&path)),
        ] {
            let preview = preview.unwrap();
            assert_eq!(preview.mime_type, "image/jpeg");
            assert_eq!(
                image::load_from_memory(&preview.data).unwrap().dimensions(),
                (6, 12)
            );
        }
    }
}
