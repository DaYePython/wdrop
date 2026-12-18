use base64::Engine;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum TextTransform {
    Trim,
    Upper,
    Lower,
    FormatJson,
    MinifyJson,
    EncodeBase64,
    DecodeBase64,
    EncodeUrl,
    DecodeUrl,
    Timestamp,
}

impl TextTransform {
    pub(crate) const MENU: [(&'static str, Self); 10] = [
        ("Trim Whitespace", Self::Trim),
        ("UPPERCASE", Self::Upper),
        ("lowercase", Self::Lower),
        ("Format JSON", Self::FormatJson),
        ("Minify JSON", Self::MinifyJson),
        ("Base64 Encode", Self::EncodeBase64),
        ("Base64 Decode", Self::DecodeBase64),
        ("URL Encode", Self::EncodeUrl),
        ("URL Decode", Self::DecodeUrl),
        ("Timestamp ↔ Date", Self::Timestamp),
    ];

    pub(super) fn failure(self) -> &'static str {
        match self {
            Self::FormatJson | Self::MinifyJson => "This text isn't valid JSON",
            Self::DecodeBase64 => "This text isn't valid Base64",
            Self::DecodeUrl => "This text isn't valid URL encoding",
            Self::Timestamp => "This text isn't a timestamp or a date",
            _ => "This text can't be transformed",
        }
    }

    pub(super) fn apply(self, text: &str) -> Option<String> {
        match self {
            Self::Trim => Some(text.trim().to_owned()),
            Self::Upper => Some(text.to_uppercase()),
            Self::Lower => Some(text.to_lowercase()),
            Self::FormatJson | Self::MinifyJson => json(text, self == Self::FormatJson),
            Self::EncodeBase64 => {
                Some(base64::engine::general_purpose::STANDARD.encode(text.as_bytes()))
            }
            Self::DecodeBase64 => {
                let mut input = text
                    .split_whitespace()
                    .collect::<String>()
                    .replace('-', "+")
                    .replace('_', "/");
                if input.is_empty() || !input.is_ascii() {
                    return None;
                }
                while !input.len().is_multiple_of(4) {
                    input.push('=');
                }
                let data = base64::engine::general_purpose::STANDARD
                    .decode(input.as_bytes())
                    .ok()?;
                String::from_utf8(data).ok()
            }
            Self::EncodeUrl => {
                const SET: percent_encoding::AsciiSet = percent_encoding::NON_ALPHANUMERIC
                    .remove(b'-')
                    .remove(b'.')
                    .remove(b'_')
                    .remove(b'~');
                Some(percent_encoding::utf8_percent_encode(text, &SET).to_string())
            }
            Self::DecodeUrl => {
                let bytes = text.as_bytes();
                let mut index = 0;
                while index < bytes.len() {
                    if bytes[index] == b'%' {
                        if index + 2 >= bytes.len()
                            || !bytes[index + 1].is_ascii_hexdigit()
                            || !bytes[index + 2].is_ascii_hexdigit()
                        {
                            return None;
                        }
                        index += 3;
                    } else {
                        index += 1;
                    }
                }
                percent_encoding::percent_decode_str(text)
                    .decode_utf8()
                    .ok()
                    .map(|text| text.into_owned())
            }
            Self::Timestamp => timestamp(text.trim()),
        }
    }
}

// Reformat the validated source to retain key order, number spelling and escapes.
fn json(text: &str, pretty: bool) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    let mut out = String::with_capacity(text.len());
    let mut quoted = false;
    let mut escaped = false;
    let mut depth = 0usize;
    let mut newline = false;
    for ch in text.chars() {
        if quoted {
            out.push(ch);
            if !escaped && ch == '"' {
                quoted = false;
            }
            escaped = !escaped && ch == '\\';
            continue;
        }
        if ch.is_ascii_whitespace() {
            continue;
        }
        if matches!(ch, '}' | ']') {
            depth -= 1;
            newline = !out.ends_with(['{', '[']);
        }
        if pretty && newline {
            out.push('\n');
            out.extend(std::iter::repeat_n(' ', depth * 2));
        }
        out.push(ch);
        quoted = ch == '"';
        newline = matches!(ch, '{' | '[' | ',');
        if matches!(ch, '{' | '[') {
            depth += 1;
        }
        if pretty && ch == ':' {
            out.push(' ');
        }
    }
    Some(out)
}

fn timestamp(text: &str) -> Option<String> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if (1..=16).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) {
        let value = text.parse().ok()?;
        if digits.len() >= 12 {
            return Some(
                Local
                    .timestamp_millis_opt(value)
                    .single()?
                    .format("%Y-%m-%d %H:%M:%S%.3f")
                    .to_string(),
            );
        }
        return Some(
            Local
                .timestamp_opt(value, 0)
                .single()?
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
        );
    }
    if let Ok(date) = DateTime::parse_from_rfc3339(text) {
        return Some(date.timestamp().to_string());
    }
    let text = text.replace('/', "-").replace('T', " ");
    let date = NaiveDateTime::parse_from_str(&text, "%Y-%m-%d %H:%M:%S%.f")
        .ok()
        .or_else(|| NaiveDateTime::parse_from_str(&text, "%Y-%m-%d %H:%M").ok())
        .or_else(|| {
            NaiveDate::parse_from_str(&text, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
        })?;
    Some(
        Local
            .from_local_datetime(&date)
            .earliest()?
            .timestamp()
            .to_string(),
    )
}

#[test]
fn swift_transform_examples_preserve_source_spelling_and_unicode() {
    use TextTransform::*;
    for (action, source, expected) in [
        (Trim, "\n  中文  ", "中文"),
        (Upper, "Straße", "STRASSE"),
        (Lower, "ÉCOLE", "école"),
        (
            FormatJson,
            r#"{"z":1.10,"a":[ ]}"#,
            "{\n  \"z\": 1.10,\n  \"a\": []\n}",
        ),
        (MinifyJson, r#"[ "a \" b", -1e+3 ]"#, r#"["a \" b",-1e+3]"#),
        (EncodeBase64, "🦀", "8J+mgA=="),
        (DecodeBase64, "8J-m\ngA", "🦀"),
        (EncodeUrl, "中 +", "%E4%B8%AD%20%2B"),
        (DecodeUrl, "%E4%B8%AD+", "中+"),
        (Timestamp, "1969-12-31T23:59:59.500Z", "-1"),
    ] {
        assert_eq!(action.apply(source).as_deref(), Some(expected), "{source}");
    }
    assert!(DecodeBase64.apply("/w==").is_none());
    assert!(DecodeUrl.apply("%ZZ").is_none());
}
