use gpui::RenderImage;
use image::{Frame, RgbaImage};
use std::sync::Arc;
use windows::{
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat,
        BitmapTransform, ColorManagementMode, ExifOrientationMode,
    },
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream},
};

pub fn image_thumbnail(data: &[u8], edge: u32) -> Option<(Arc<RenderImage>, (usize, usize))> {
    let stream = InMemoryRandomAccessStream::new().ok()?;
    let writer = DataWriter::CreateDataWriter(&stream).ok()?;
    writer.WriteBytes(data).ok()?;
    writer.StoreAsync().ok()?.join().ok()?;
    writer.DetachStream().ok()?;
    stream.Seek(0).ok()?;
    let decoder = BitmapDecoder::CreateAsync(&stream).ok()?.join().ok()?;
    let width = decoder.PixelWidth().ok()?;
    let height = decoder.PixelHeight().ok()?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 64 * 1024 * 1024 {
        return None;
    }
    let scale = (f64::from(edge) / f64::from(width.max(height))).min(1.);
    let scaled = |length| ((f64::from(length) * scale).round() as u32).max(1);
    let transform = BitmapTransform::new().ok()?;
    transform.SetScaledWidth(scaled(width)).ok()?;
    transform.SetScaledHeight(scaled(height)).ok()?;
    transform
        .SetInterpolationMode(BitmapInterpolationMode::Fant)
        .ok()?;
    let pixels = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Straight,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .ok()?
        .join()
        .ok()?
        .DetachPixelData()
        .ok()?;
    let buffer = RgbaImage::from_raw(scaled(width), scaled(height), pixels.to_vec())?;
    let image = RenderImage::new(vec![Frame::new(buffer)]);
    Some((Arc::new(image), (width as usize, height as usize)))
}
