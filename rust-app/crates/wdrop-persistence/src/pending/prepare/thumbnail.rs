//! ImageIO applies orientation while downsampling, as in ClipboardEntry.previewPNG.
use objc2_foundation::{NSData, NSDictionary, NSMutableData, NSNumber, NSString};
use std::{
    ffi::c_void,
    ptr::{self, NonNull},
};

type Object = *const c_void;

#[link(name = "ImageIO", kind = "framework")]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCGImageSourceCreateThumbnailFromImageAlways: *const NSString;
    static kCGImageSourceCreateThumbnailWithTransform: *const NSString;
    static kCGImageSourceThumbnailMaxPixelSize: *const NSString;
    fn CGImageSourceCreateWithData(data: Object, options: Object) -> Object;
    fn CGImageSourceCreateThumbnailAtIndex(source: Object, index: usize, options: Object)
    -> Object;
    fn CGImageDestinationCreateWithData(
        data: Object,
        kind: Object,
        count: usize,
        options: Object,
    ) -> Object;
    fn CGImageDestinationAddImage(destination: Object, image: Object, options: Object);
    fn CGImageDestinationFinalize(destination: Object) -> bool;
    fn CFRelease(object: Object);
}

struct Owned(NonNull<c_void>);
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: Each value owns one non-null result of an ImageIO Create call.
        unsafe { CFRelease(self.0.as_ptr()) };
    }
}

pub(crate) fn preview_png(bytes: &[u8], remaining: usize) -> Option<Vec<u8>> {
    let data = NSData::with_bytes(bytes);
    let yes = NSNumber::numberWithBool(true);
    let size = NSNumber::numberWithInt(1024);
    let png = NSString::from_str("public.png");
    let output = NSMutableData::new();
    let owned = |obj: Object| NonNull::new(obj.cast_mut()).map(Owned);
    // SAFETY: Foundation strings, data and dictionaries are toll-free bridged
    // to the ImageIO CF types. Inputs stay alive through finalization. Only
    // read the destination after the encoder has finished writing to it.
    unsafe {
        let options = NSDictionary::from_slices(
            &[
                &*kCGImageSourceCreateThumbnailFromImageAlways,
                &*kCGImageSourceCreateThumbnailWithTransform,
                &*kCGImageSourceThumbnailMaxPixelSize,
            ],
            &[&*yes, &*yes, &*size],
        );
        let source = owned(CGImageSourceCreateWithData(
            ptr::from_ref(&*data).cast(),
            ptr::null(),
        ))?;
        let image = owned(CGImageSourceCreateThumbnailAtIndex(
            source.0.as_ptr(),
            0,
            ptr::from_ref(&*options).cast(),
        ))?;
        let destination = owned(CGImageDestinationCreateWithData(
            ptr::from_ref(&*output).cast(),
            ptr::from_ref(&*png).cast(),
            1,
            ptr::null(),
        ))?;
        CGImageDestinationAddImage(destination.0.as_ptr(), image.0.as_ptr(), ptr::null());
        if !CGImageDestinationFinalize(destination.0.as_ptr()) || output.len() > remaining {
            return None;
        }
        Some(output.to_vec())
    }
}
