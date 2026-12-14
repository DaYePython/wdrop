//! Read only the local HTML tree. A web renderer can fetch images and stylesheets.
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;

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
