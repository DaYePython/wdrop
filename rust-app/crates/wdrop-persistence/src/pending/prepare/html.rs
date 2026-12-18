//! Read only the local HTML tree. A web renderer can fetch images and stylesheets.
#[cfg(target_os = "macos")]
use std::ffi::{CStr, c_char, c_int, c_void};
#[cfg(target_os = "macos")]
use std::ptr;

#[cfg(target_os = "macos")]
#[link(name = "xml2")]
unsafe extern "C" {
    fn htmlReadMemory(
        input: *const c_char,
        size: c_int,
        url: *const c_char,
        encoding: *const c_char,
        options: c_int,
    ) -> *mut c_void;
    fn xmlFreeDoc(doc: *mut c_void);
    fn xmlReaderWalker(doc: *mut c_void) -> *mut c_void;
    fn xmlFreeTextReader(reader: *mut c_void);
    fn xmlTextReaderRead(reader: *mut c_void) -> c_int;
    fn xmlTextReaderNodeType(reader: *mut c_void) -> c_int;
    fn xmlTextReaderDepth(reader: *mut c_void) -> c_int;
    fn xmlTextReaderConstLocalName(reader: *mut c_void) -> *const c_char;
    fn xmlTextReaderConstValue(reader: *mut c_void) -> *const c_char;
}

#[derive(Default)]
struct Text {
    body: String,
    pending_break: bool,
}

impl Text {
    fn flush_break(&mut self) {
        if self.pending_break && !self.body.is_empty() && !self.body.ends_with('\n') {
            self.body.push('\n');
        }
        self.pending_break = false;
    }

    fn append(&mut self, value: &str, pre: bool) {
        if !pre
            && (self.body.is_empty() || self.pending_break)
            && value.bytes().all(|b| b.is_ascii_whitespace())
        {
            return;
        }
        self.flush_break();
        self.body.push_str(value);
    }
}

#[cfg(target_os = "macos")]
pub(super) fn plain_text(html: &str) -> Option<String> {
    // HTML_PARSE_RECOVER | NOERROR | NOWARNING | NONET. The HTML parser handles
    // built-in entities, with no DTD loading or external entity substitution.
    const OPTIONS: c_int = 1 | 32 | 64 | 2048;
    let len = c_int::try_from(html.len()).ok()?;
    // SAFETY: libxml2 borrows the UTF-8 input during parsing. The walker borrows
    // the resulting document and its node strings until the next read.
    unsafe {
        let doc = htmlReadMemory(
            html.as_ptr().cast(),
            len,
            ptr::null(),
            c"UTF-8".as_ptr(),
            OPTIONS,
        );
        if doc.is_null() {
            return None;
        }
        let reader = xmlReaderWalker(doc);
        let result = if reader.is_null() {
            None
        } else {
            let result = collect(reader);
            xmlFreeTextReader(reader);
            result
        };
        xmlFreeDoc(doc);
        result
    }
}

#[cfg(target_os = "macos")]
fn collect(reader: *mut c_void) -> Option<String> {
    let mut text = Text::default();
    let mut hidden = None;
    let mut pre = false;
    let mut cells = Vec::new();
    let mut column = 0;
    // SAFETY: Only called while the document and walker are live. Borrowed
    // strings are checked for null and consumed before the next read.
    unsafe {
        while xmlTextReaderRead(reader) == 1 {
            let depth = xmlTextReaderDepth(reader);
            if hidden.is_some_and(|parent| depth > parent) {
                continue;
            }
            hidden = None;
            let kind = xmlTextReaderNodeType(reader);
            if matches!(kind, 3 | 4 | 13 | 14) {
                let value = xmlTextReaderConstValue(reader);
                if !value.is_null() {
                    text.append(CStr::from_ptr(value).to_str().ok()?, pre);
                }
                continue;
            }
            if !matches!(kind, 1 | 15) {
                continue;
            }
            let name = xmlTextReaderConstLocalName(reader);
            if name.is_null() {
                continue;
            }
            let name = CStr::from_ptr(name).to_str().ok()?;
            let opening = kind == 1;
            match name {
                "head" | "script" | "style" | "template" if opening => hidden = Some(depth),
                "br" if opening => {
                    text.pending_break = false;
                    text.body.push('\n');
                }
                "td" | "th" if opening => {
                    cells.push((std::mem::take(&mut text), column));
                }
                "td" | "th" => {
                    if let Some((mut row, index)) = cells.pop() {
                        row.flush_break();
                        if index > 0 {
                            row.body.push('\t');
                        }
                        row.body.push_str(&text.body);
                        text = row;
                        column = index + 1;
                    }
                }
                "address" | "article" | "aside" | "blockquote" | "dd" | "div" | "dl" | "dt"
                | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2" | "h3"
                | "h4" | "h5" | "h6" | "header" | "hr" | "li" | "main" | "nav" | "ol" | "p"
                | "pre" | "section" | "table" | "tr" | "ul" => {
                    if name == "pre" {
                        pre = opening;
                    }
                    if name == "tr" {
                        column = 0;
                    }
                    text.pending_break = !text.body.is_empty();
                }
                _ => {}
            }
        }
    }
    Some(text.body)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn plain_text(html: &str) -> Option<String> {
    let mut text = Text::default();
    let mut hidden = 0usize;
    let mut pre = false;
    let mut cells = Vec::new();
    let mut column = 0usize;
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        if hidden == 0 {
            text.append(&decode_entities(&rest[..start]), pre);
        }
        let after = &rest[start..];
        if after.starts_with("<!--") {
            let end = after.find("-->")?;
            rest = &after[end + 3..];
            continue;
        }
        let end = tag_end(after)?;
        let tag = &after[1..end];
        let closing = tag.starts_with('/');
        let self_closing = tag.trim_end().ends_with('/');
        let name = tag
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches('/')
            .to_ascii_lowercase();
        match name.as_str() {
            "head" | "script" | "style" | "template" => {
                if closing {
                    hidden = hidden.saturating_sub(1);
                } else if !self_closing {
                    hidden += 1;
                }
            }
            _ if hidden > 0 => {}
            "br" if !closing => {
                text.pending_break = false;
                text.body.push('\n');
            }
            "td" | "th" if !closing => {
                cells.push((std::mem::take(&mut text), column));
            }
            "td" | "th" => {
                if let Some((mut row, index)) = cells.pop() {
                    row.flush_break();
                    if index > 0 {
                        row.body.push('\t');
                    }
                    row.body.push_str(&text.body);
                    text = row;
                    column = index + 1;
                }
            }
            "address" | "article" | "aside" | "blockquote" | "dd" | "div" | "dl" | "dt"
            | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2" | "h3"
            | "h4" | "h5" | "h6" | "header" | "hr" | "li" | "main" | "nav" | "ol" | "p" | "pre"
            | "section" | "table" | "tr" | "ul" => {
                if name == "pre" {
                    pre = !closing;
                }
                if name == "tr" {
                    column = 0;
                }
                text.pending_break = !text.body.is_empty();
            }
            _ => {}
        }
        rest = &after[end + 1..];
    }
    if hidden == 0 {
        text.append(&decode_entities(rest), pre);
    }
    Some(text.body)
}

#[cfg(not(target_os = "macos"))]
fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (index, ch) in tag.char_indices() {
        match quote {
            Some(value) if ch == value => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '>' => return Some(index),
            None => {}
        }
    }
    None
}

#[cfg(not(target_os = "macos"))]
fn decode_entities(text: &str) -> String {
    let mut output = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '&' {
            output.push(ch);
            continue;
        }
        let mut entity = String::new();
        while let Some(&next) = chars.peek() {
            chars.next();
            if next == ';' || entity.len() > 12 {
                break;
            }
            entity.push(next);
        }
        match entity.as_str() {
            "amp" => output.push('&'),
            "lt" => output.push('<'),
            "gt" => output.push('>'),
            "quot" => output.push('"'),
            "apos" => output.push('\''),
            "nbsp" => output.push(' '),
            entity if entity.starts_with('#') => {
                let value = entity[1..]
                    .strip_prefix('x')
                    .or_else(|| entity[1..].strip_prefix('X'))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| entity[1..].parse().ok())
                    .and_then(char::from_u32);
                if let Some(value) = value {
                    output.push(value);
                } else {
                    output.push('&');
                    output.push_str(&entity);
                    output.push(';');
                }
            }
            _ => {
                output.push('&');
                output.push_str(&entity);
                output.push(';');
            }
        }
    }
    output
}
