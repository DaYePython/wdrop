use encoding_rs::{DecoderResult, Encoding, GB18030, UTF_8};
use html5gum::{DefaultEmitter, Token, Tokenizer};
use std::{fs::File, io::Read, path::Path};
use unicode_segmentation::UnicodeSegmentation;

const MARKUP_BYTES: u64 = 2 * 1024 * 1024;
const DOCUMENT_BYTES: u64 = 32 * 1024 * 1024;
const XML_BYTES: u64 = 16 * 1024 * 1024;
const PDF_STREAM_BYTES: usize = 4 * 1024 * 1024;

pub fn extract_local_file_text(path: &Path, file_name: &str, limit: usize) -> Option<String> {
    if limit == 0 {
        return None;
    }
    let extension = Path::new(file_name)
        .extension()
        .or_else(|| path.extension())?
        .to_str()?
        .to_ascii_lowercase();
    let text = match extension.as_str() {
        "pdf" => pdf(&read_document(path, DOCUMENT_BYTES)?)?,
        "html" | "htm" | "xhtml" => html(&decode(&read_document(path, MARKUP_BYTES)?, false)?)?,
        "rtf" => super::rtf::extract(&read_document(path, MARKUP_BYTES)?)?,
        "docx" => office(path, "word/document.xml")?,
        "odt" => office(path, "content.xml")?,
        "txt" | "md" | "markdown" | "csv" | "tsv" | "json" | "jsonl" | "yaml" | "yml" | "toml"
        | "xml" | "ini" | "cfg" | "conf" | "env" | "log" | "sql" | "sh" | "bash" | "zsh"
        | "ps1" | "bat" | "cmd" | "py" | "rs" | "swift" | "js" | "mjs" | "cjs" | "ts" | "tsx"
        | "jsx" | "c" | "h" | "cpp" | "hpp" | "cc" | "cs" | "go" | "java" | "kt" | "rb" | "php"
        | "lua" | "r" | "css" | "scss" | "vue" | "svelte" => {
            let budget = limit.saturating_mul(4).clamp(16_384, MARKUP_BYTES as usize);
            let mut bytes = Vec::new();
            File::open(path)
                .ok()?
                .take(budget as u64 + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            let truncated = bytes.len() > budget;
            bytes.truncate(budget);
            decode(&bytes, truncated)?
        }
        _ => return None,
    };
    tidy(&text, limit)
}

fn read_document(path: &Path, maximum: u64) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    if file.metadata().ok()?.len() > maximum {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(maximum + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= maximum).then_some(bytes)
}

fn decode(bytes: &[u8], truncated: bool) -> Option<String> {
    let decode_as = |encoding: &'static Encoding, input: &[u8]| {
        let mut decoder = encoding.new_decoder_without_bom_handling();
        let mut text = String::with_capacity(decoder.max_utf8_buffer_length(input.len())?);
        let (status, _) =
            decoder.decode_to_string_without_replacement(input, &mut text, !truncated);
        matches!(status, DecoderResult::InputEmpty).then_some(text)
    };
    let text = match Encoding::for_bom(bytes) {
        Some((encoding, length)) => decode_as(encoding, &bytes[length..])?,
        None => decode_as(UTF_8, bytes).or_else(|| decode_as(GB18030, bytes))?,
    };
    (!text.contains('\0')).then_some(text)
}

fn tidy(text: &str, mut remaining: usize) -> Option<String> {
    let mut output = String::new();
    let mut separator = None;
    for unit in text.graphemes(true) {
        if unit.chars().all(char::is_whitespace) {
            if unit.contains([
                '\r', '\n', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
            ]) {
                separator = Some('\n');
            } else if separator.is_none() {
                separator = Some(' ');
            }
            continue;
        }
        if let Some(space) = separator.take()
            && !output.is_empty()
        {
            if remaining < 2 {
                break;
            }
            output.push(space);
            remaining -= 1;
        }
        output.push_str(unit);
        remaining -= 1;
        if remaining == 0 {
            break;
        }
    }
    (!output.is_empty()).then_some(output)
}

fn pdf_document(bytes: &[u8]) -> Option<lopdf::Document> {
    if !bytes.starts_with(b"%PDF-") {
        return None;
    }
    let options = lopdf::LoadOptions {
        strict: true,
        max_decompressed_size: Some(PDF_STREAM_BYTES),
        ..Default::default()
    };
    let document = lopdf::Document::load_mem_with_options(bytes, options).ok()?;
    if document.is_encrypted() {
        return None;
    }
    Some(document)
}

pub(crate) fn pdf_page_count(path: &Path) -> Option<usize> {
    if !path.is_file() || super::is_cloud_placeholder_dataless(path) {
        return None;
    }
    let document = pdf_document(&read_document(path, 64 * 1024 * 1024)?)?;
    let count = document.page_iter().count();
    (count > 0).then_some(count)
}

fn pdf(bytes: &[u8]) -> Option<String> {
    let document = pdf_document(bytes)?;
    let count = document.page_iter().take(3).count();
    document
        .extract_text_with_limit(&[1, 2, 3][..count], PDF_STREAM_BYTES)
        .ok()
}

fn html(source: &str) -> Option<String> {
    let mut emitter = DefaultEmitter::default();
    emitter.naively_switch_states(true);
    let mut output = String::new();
    let mut hidden: Vec<html5gum::HtmlString> = Vec::new();
    for token in Tokenizer::new_with_emitter(source, emitter) {
        let (name, opening) = match token.ok()? {
            Token::StartTag(tag) => (tag.name, true),
            Token::EndTag(tag) => (tag.name, false),
            Token::String(value) if hidden.is_empty() => {
                output.push_str(std::str::from_utf8(&value.value).ok()?);
                continue;
            }
            _ => continue,
        };
        let tag = name.as_slice();
        if tag == b"body" && opening && hidden.last().is_some_and(|last| last.as_slice() == b"head")
        {
            hidden.pop();
        }
        if matches!(
            tag,
            b"head" | b"title" | b"script" | b"style" | b"template" | b"noscript"
        ) {
            if opening {
                hidden.push(name);
            } else if hidden.last().is_some_and(|last| last.as_slice() == tag) {
                hidden.pop();
            }
        } else if hidden.is_empty() {
            match tag {
                b"br" | b"p" | b"div" | b"li" | b"tr" | b"h1" | b"h2" | b"h3" | b"h4" | b"h5"
                | b"h6" | b"section" | b"article" | b"blockquote" | b"pre" | b"hr" => {
                    output.push('\n')
                }
                b"td" | b"th" if opening => output.push(' '),
                _ => {}
            }
        }
    }
    Some(output)
}

fn office(path: &Path, member: &str) -> Option<String> {
    let bytes = read_document(path, DOCUMENT_BYTES)?;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let entry = archive.by_name(member).ok()?;
    let size = entry.size();
    if size > XML_BYTES || entry.encrypted() {
        return None;
    }
    let mut xml = String::new();
    if entry.take(XML_BYTES + 1).read_to_string(&mut xml).ok()? as u64 != size {
        return None;
    }
    let options = roxmltree::ParsingOptions {
        nodes_limit: 250_000,
        ..Default::default()
    };
    let document = roxmltree::Document::parse_with_options(&xml, options).ok()?;
    let word = member == "word/document.xml";
    let root = document.root_element();
    let body = root.children().find(|node| node.has_tag_name("body"))?;
    let mut output = String::new();
    for node in body.descendants() {
        if node.is_text() {
            let parent = node.parent_element()?;
            if (word && parent.has_tag_name("t"))
                || (!word
                    && node
                        .ancestors()
                        .any(|ancestor| ancestor.has_tag_name("p") || ancestor.has_tag_name("h")))
            {
                output.push_str(node.text()?);
            }
        } else if node.is_element() {
            match node.tag_name().name() {
                "p" | "h" | "br" | "cr" | "line-break" => output.push('\n'),
                "tab" | "s" => output.push(' '),
                _ => {}
            }
        }
    }
    Some(output)
}
