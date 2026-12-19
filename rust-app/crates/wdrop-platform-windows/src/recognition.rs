use std::io::Cursor;
use windows::{
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
};

pub struct TextRecognizer(OcrEngine);

impl TextRecognizer {
    pub fn new() -> Option<Self> {
        OcrEngine::TryCreateFromUserProfileLanguages()
            .ok()
            .map(Self)
    }

    pub fn recognize(&self, data: &[u8]) -> Option<String> {
        let mut reader = image::ImageReader::new(Cursor::new(data))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let image = reader.decode().ok()?;
        let limit = OcrEngine::MaxImageDimension().ok()?;
        let pixels = if image.width().max(image.height()) > limit {
            image.thumbnail(limit, limit).into_luma8()
        } else {
            image.into_luma8()
        };
        let writer = DataWriter::new().ok()?;
        writer.WriteBytes(pixels.as_raw()).ok()?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &writer.DetachBuffer().ok()?,
            BitmapPixelFormat::Gray8,
            pixels.width() as i32,
            pixels.height() as i32,
        )
        .ok()?;
        let result = self.0.RecognizeAsync(&bitmap).ok()?.join().ok()?;
        Some(result.Text().ok()?.to_string())
    }
}
