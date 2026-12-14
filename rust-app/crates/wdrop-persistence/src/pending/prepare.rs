//! Decode pasteboard content for direct saves and pending Clipboard captures.
use crate::Representation;
use std::borrow::Cow;

mod html;
#[cfg(target_os = "macos")]
mod thumbnail;
#[cfg(target_os = "macos")]
pub(crate) use thumbnail::preview_png;

#[cfg(not(target_os = "macos"))]
pub(crate) fn preview_png(_bytes: &[u8], _remaining: usize) -> Option<Vec<u8>> {
    None
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::color_hex;

#[cfg(not(target_os = "macos"))]
pub(crate) fn color_hex(_bytes: &[u8]) -> Option<String> {
    None
}

pub(crate) fn fallback_text(item: &[Cow<'_, Representation>]) -> Option<String> {
    let data = |kind| {
        item.iter()
            .find(|format| format.type_id == kind)
            .map(|format| format.data.as_slice())
    };
    data("public.utf16-plain-text")
        .and_then(|bytes| utf16(bytes, cfg!(target_endian = "big")))
        .or_else(|| data("public.utf16-external-plain-text").and_then(|bytes| utf16(bytes, true)))
        .or_else(|| data("public.plain-text").and_then(decode_text))
        .or_else(|| {
            let text = std::str::from_utf8(data("public.url")?).ok()?.trim();
            (!text.is_empty()
                && !text
                    .get(..5)
                    .is_some_and(|s| s.eq_ignore_ascii_case("file:")))
            .then(|| text.to_owned())
        })
        .or_else(|| {
            #[cfg(target_os = "macos")]
            {
                data("public.rtf")
                    .and_then(|rtf| macos::rich_text(rtf, false))
                    .or_else(|| {
                        let text = macos::rich_text(data("com.apple.flat-rtfd")?, true)?
                            .replace('\u{fffc}', "");
                        (!text.trim().is_empty()).then_some(text)
                    })
            }
            #[cfg(not(target_os = "macos"))]
            {
                None
            }
        })
        .or_else(|| html::plain_text(&decode_text(data("public.html")?)?))
}

fn utf16(bytes: &[u8], big_endian: bool) -> Option<String> {
    let (bytes, big_endian) = match bytes {
        [0xff, 0xfe, rest @ ..] => (rest, false),
        [0xfe, 0xff, rest @ ..] => (rest, true),
        _ => (bytes, big_endian),
    };
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let decode = if big_endian {
        u16::from_be_bytes
    } else {
        u16::from_le_bytes
    };
    char::decode_utf16(pairs.iter().copied().map(decode))
        .collect::<Result<_, _>>()
        .ok()
}

fn decode_text(bytes: &[u8]) -> Option<String> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some(text.to_owned());
    }
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSData, NSString};
        let mut text = None;
        // SAFETY: Foundation defaults to lossless detection. Both optional
        // parameters are null and the converted string is retained for this call.
        unsafe {
            NSString::stringEncodingForData_encodingOptions_convertedString_usedLossyConversion(
                &NSData::with_bytes(bytes),
                None,
                Some(&mut text),
                std::ptr::null_mut(),
            );
        }
        text.map(|s| s.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        utf16(bytes, false)
    }
}
