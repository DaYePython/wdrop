//! AppKit decoders for the persistence worker. This crate has Foundation but
//! no AppKit bindings, so keep the Objective-C ABI boundary local to this file.
use objc2_foundation::{NSData, NSString};
use std::{
    ffi::{CStr, c_char, c_void},
    ptr,
};

type Id = *mut c_void;
type Sel = *const c_void;

#[link(name = "AppKit", kind = "framework")]
#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_release(object: Id);
    fn objc_autoreleasePoolPush() -> Id;
    fn objc_autoreleasePoolPop(pool: Id);
}

struct Pool(Id);
impl Pool {
    fn new() -> Self {
        // SAFETY: The pool is scoped to this synchronous worker call.
        Self(unsafe { objc_autoreleasePoolPush() })
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        // SAFETY: Balances one push on the same thread.
        unsafe { objc_autoreleasePoolPop(self.0) };
    }
}

unsafe fn object(receiver: Id, name: &CStr) -> Id {
    // SAFETY: Callers pass a no-argument selector returning an object.
    unsafe {
        let send: unsafe extern "C" fn(Id, Sel) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        send(receiver, sel_registerName(name.as_ptr()))
    }
}

pub(super) fn rich_text(bytes: &[u8], rtfd: bool) -> Option<String> {
    let _pool = Pool::new();
    let data = NSData::with_bytes(bytes);
    let initializer = if rtfd {
        c"initWithRTFD:documentAttributes:"
    } else {
        c"initWithRTF:documentAttributes:"
    };
    // SAFETY: Both NSAttributedString initializers take NSData and a nullable
    // dictionary out pointer. Copy the borrowed NSString before releasing its owner.
    unsafe {
        let init: unsafe extern "C" fn(Id, Sel, &NSData, *mut Id) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let allocated = object(objc_getClass(c"NSAttributedString".as_ptr()), c"alloc");
        let attributed = init(
            allocated,
            sel_registerName(initializer.as_ptr()),
            &data,
            ptr::null_mut(),
        );
        if attributed.is_null() {
            return None;
        }
        let text = object(attributed, c"string")
            .cast::<NSString>()
            .as_ref()
            .map(ToString::to_string);
        objc_release(attributed);
        text
    }
}

pub(crate) fn color_hex(bytes: &[u8]) -> Option<String> {
    let _pool = Pool::new();
    let data = NSData::with_bytes(bytes);
    // SAFETY: Use the secure class-constrained unarchiver. The returned objects
    // are autoreleased in this scope. After conversion to sRGB, the component
    // getters return CGFloat (f64 on both supported macOS architectures).
    unsafe {
        let unarchive: unsafe extern "C" fn(Id, Sel, Id, &NSData, *mut Id) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let color = unarchive(
            objc_getClass(c"NSKeyedUnarchiver".as_ptr()),
            sel_registerName(c"unarchivedObjectOfClass:fromData:error:".as_ptr()),
            objc_getClass(c"NSColor".as_ptr()),
            &data,
            ptr::null_mut(),
        );
        if color.is_null() {
            return None;
        }
        let convert: unsafe extern "C" fn(Id, Sel, Id) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let space = object(objc_getClass(c"NSColorSpace".as_ptr()), c"sRGBColorSpace");
        let rgb = convert(
            color,
            sel_registerName(c"colorUsingColorSpace:".as_ptr()),
            space,
        );
        if rgb.is_null() {
            return None;
        }
        let value: unsafe extern "C" fn(Id, Sel) -> f64 =
            std::mem::transmute(objc_msgSend as *const ());
        let [red, green, blue] =
            [c"redComponent", c"greenComponent", c"blueComponent"].map(|name| {
                (value(rgb, sel_registerName(name.as_ptr())) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8
            });
        Some(format!("#{red:02X}{green:02X}{blue:02X}"))
    }
}
