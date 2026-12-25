use std::io::Cursor;
use wdrop_platform_api::ImageTextWord;
use windows::{
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::{OcrEngine, OcrResult},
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
        let result = self.analyze(&pixels)?;
        Some(result.Text().ok()?.to_string())
    }

    pub fn preview_words(
        &self,
        width: u32,
        height: u32,
        gray: Vec<u8>,
    ) -> Option<Vec<ImageTextWord>> {
        let mut pixels = image::GrayImage::from_raw(width, height, gray)?;
        let limit = OcrEngine::MaxImageDimension().ok()?;
        if width.max(height) > limit {
            pixels = image::DynamicImage::ImageLuma8(pixels)
                .thumbnail(limit, limit)
                .into_luma8();
        }
        let result = self.analyze(&pixels)?;
        let mut words = Vec::new();
        for (line, row) in result.Lines().ok()?.into_iter().enumerate() {
            for word in row.Words().ok()? {
                let rect = word.BoundingRect().ok()?;
                words.push(ImageTextWord {
                    text: word.Text().ok()?.to_string(),
                    line,
                    left: rect.X / pixels.width() as f32,
                    top: rect.Y / pixels.height() as f32,
                    width: rect.Width / pixels.width() as f32,
                    height: rect.Height / pixels.height() as f32,
                });
            }
        }
        Some(words)
    }

    fn analyze(&self, pixels: &image::GrayImage) -> Option<OcrResult> {
        let writer = DataWriter::new().ok()?;
        writer.WriteBytes(pixels.as_raw()).ok()?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &writer.DetachBuffer().ok()?,
            BitmapPixelFormat::Gray8,
            pixels.width() as i32,
            pixels.height() as i32,
        )
        .ok()?;
        self.0.RecognizeAsync(&bitmap).ok()?.join().ok()
    }
}
