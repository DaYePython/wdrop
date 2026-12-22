//! Lightweight syntax highlighting for code and configuration text.
//!
//! Mirrors the Swift `CodeHighlighting` palette and heuristics so the preview
//! window colours the same snippets on every platform.

use gpui::{HighlightStyle, rgb};
use std::ops::Range;

const MAX_HIGHLIGHT_CHARS: usize = 20_000;
const CODE_CATEGORIES: [&str; 2] = ["source_code", "config_command"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenKind {
    Keyword,
    String,
    Comment,
    Number,
    Tag,
    Attribute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Language {
    CFamily,
    Script,
    Sql,
    Json,
    Markup,
}

pub(crate) fn highlight(
    text: &str,
    category: Option<&str>,
    dark: bool,
) -> Option<Vec<(Range<usize>, HighlightStyle)>> {
    let limit = text
        .char_indices()
        .nth(MAX_HIGHLIGHT_CHARS)
        .map_or(text.len(), |(index, _)| index);
    let text = &text[..limit];
    let known = category.is_some_and(|category| CODE_CATEGORIES.contains(&category));
    let language = language_of(text, known)?;
    let tokens = tokens_in(text, language);
    if tokens.is_empty() {
        return None;
    }
    Some(
        tokens
            .into_iter()
            .map(|(range, kind)| (range, style(kind, dark)))
            .collect(),
    )
}

fn style(kind: TokenKind, dark: bool) -> HighlightStyle {
    let color = match (kind, dark) {
        (TokenKind::Keyword, false) => 0x9B2393,
        (TokenKind::Keyword, true) => 0xFF7AB2,
        (TokenKind::String, false) => 0xC41A16,
        (TokenKind::String, true) => 0xFF8170,
        (TokenKind::Comment, false) => 0x5D6C79,
        (TokenKind::Comment, true) => 0x7F8C98,
        (TokenKind::Number, false) => 0x1C00CF,
        (TokenKind::Number, true) => 0xD9C97C,
        (TokenKind::Tag, false) => 0x0B4F79,
        (TokenKind::Tag, true) => 0x5DD8FF,
        (TokenKind::Attribute, false) => 0x815F03,
        (TokenKind::Attribute, true) => 0xCC9768,
    };
    HighlightStyle {
        color: Some(rgb(color).into()),
        ..Default::default()
    }
}

fn language_of(text: &str, known: bool) -> Option<Language> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if known {
        return detect(trimmed).or(Some(Language::Script));
    }
    if !looks_like_code(text) {
        return None;
    }
    detect(trimmed).or(Some(Language::CFamily))
}

fn detect(trimmed: &str) -> Option<Language> {
    if (trimmed.starts_with('{') || trimmed.starts_with('[')) && looks_like_json(trimmed) {
        return Some(Language::Json);
    }
    if trimmed.starts_with('<') && trimmed.contains('>') && !trimmed.contains(" < ") {
        return Some(Language::Markup);
    }
    if looks_like_sql(trimmed) {
        return Some(Language::Sql);
    }
    if looks_like_c_family(trimmed) {
        return Some(Language::CFamily);
    }
    if looks_like_script(trimmed) {
        return Some(Language::Script);
    }
    None
}

fn looks_like_json(trimmed: &str) -> bool {
    let starts = trimmed.starts_with('{') || trimmed.starts_with('[');
    let ends = trimmed.ends_with('}') || trimmed.ends_with(']');
    starts
        && ends
        && trimmed.contains('"')
        && trimmed.contains(':')
        && !trimmed.contains("=>")
        && !trimmed.contains("function")
        && !trimmed.contains(";</")
}

fn looks_like_sql(trimmed: &str) -> bool {
    let first = trimmed
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or("");
    const STARTERS: [&str; 12] = [
        "select", "insert", "update", "delete", "create", "alter", "drop", "with", "pragma",
        "replace", "explain", "begin",
    ];
    STARTERS
        .iter()
        .any(|starter| first.eq_ignore_ascii_case(starter))
        && trimmed.split_whitespace().count() >= 2
}

fn looks_like_script(trimmed: &str) -> bool {
    const CUES: [&str; 12] = [
        "#!/",
        "\ndef ",
        "\nfrom ",
        "\nimport ",
        "function ",
        "=>",
        "const ",
        "let ",
        "var ",
        "console.log",
        "\necho ",
        "def ",
    ];
    CUES.iter().any(|cue| trimmed.contains(cue))
}

fn looks_like_c_family(trimmed: &str) -> bool {
    const CUES: [&str; 14] = [
        "fn ",
        "func ",
        "impl ",
        "struct ",
        "class ",
        "public ",
        "private ",
        "protected ",
        "return ",
        "#include",
        "#define",
        "std::",
        "->",
        "::",
    ];
    CUES.iter().any(|cue| trimmed.contains(cue))
        || trimmed.contains(";\n")
        || trimmed.contains(";\r\n")
        || trimmed.contains("{\n")
        || trimmed.contains("};")
}

fn looks_like_code(text: &str) -> bool {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return false;
    }
    if lines.len() == 1 {
        let line = lines[0].trim();
        return line.starts_with("//")
            || line.starts_with("/*")
            || line.starts_with("#!")
            || line.contains("();")
            || line.contains("=>")
            || line.contains("->")
            || line.contains("::")
            || looks_like_script(line)
            || looks_like_c_family(line)
            || looks_like_sql(line);
    }
    let mut code_lines = 0usize;
    for line in &lines {
        let trimmed = line.trim();
        let code_like = line.starts_with([' ', '\t'])
            || trimmed.ends_with([';', '{', '}', '(', ')', ',', '='])
            || trimmed.starts_with("//")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('#')
            || trimmed.contains("=>")
            || trimmed.contains("->")
            || trimmed.contains("::")
            || trimmed.contains("()")
            || trimmed.contains(" = ")
            || trimmed.contains(":\n");
        if code_like {
            code_lines += 1;
        }
    }
    code_lines * 2 >= lines.len()
}

fn tokens_in(text: &str, language: Language) -> Vec<(Range<usize>, TokenKind)> {
    match language {
        Language::Markup => markup_tokens(text),
        Language::Json => json_tokens(text),
        Language::Sql | Language::CFamily | Language::Script => general_tokens(text, language),
    }
}

fn is_word_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$')
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || byte >= 0x80
}

fn word_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len() && is_word_byte(bytes[end]) {
        end += 1;
    }
    end
}

fn line_end(bytes: &[u8], start: usize) -> usize {
    bytes[start..]
        .iter()
        .position(|&byte| byte == b'\n')
        .map_or(bytes.len(), |offset| start + offset)
}

fn string_end(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'\\' {
            i += 2;
            continue;
        }
        if byte == quote {
            if quote == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            return i + 1;
        }
        if byte == b'\n' && quote != b'`' {
            return i;
        }
        i += 1;
    }
    bytes.len()
}

fn number_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    if bytes.get(i) == Some(&b'-') {
        i += 1;
    }
    while i < bytes.len() {
        let byte = bytes[i];
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            i += 1;
            continue;
        }
        if byte == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            i += 1;
            continue;
        }
        if matches!(byte, b'+' | b'-') && matches!(bytes.get(i.wrapping_sub(1)), Some(b'e' | b'E'))
        {
            i += 1;
            continue;
        }
        break;
    }
    i
}

fn general_tokens(text: &str, language: Language) -> Vec<(Range<usize>, TokenKind)> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if language == Language::Sql && byte == b'-' && bytes.get(i + 1) == Some(&b'-') {
            let end = line_end(bytes, i);
            tokens.push((i..end, TokenKind::Comment));
            i = end;
            continue;
        }
        if byte == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let end = line_end(bytes, i);
            tokens.push((i..end, TokenKind::Comment));
            i = end;
            continue;
        }
        if byte == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let end = text[i + 2..]
                .find("*/")
                .map_or(bytes.len(), |offset| i + 2 + offset + 2);
            tokens.push((i..end, TokenKind::Comment));
            i = end;
            continue;
        }
        if byte == b'#' {
            if language == Language::CFamily {
                let start = i + 1;
                let end = word_end(bytes, start);
                let directive = &text[start..end];
                if matches!(
                    directive,
                    "include"
                        | "define"
                        | "ifdef"
                        | "ifndef"
                        | "endif"
                        | "pragma"
                        | "if"
                        | "else"
                        | "elif"
                        | "undef"
                ) {
                    tokens.push((i..end, TokenKind::Keyword));
                    i = end;
                    continue;
                }
            }
            if language == Language::Script && (i == 0 || bytes[i - 1] == b'\n') {
                let end = line_end(bytes, i);
                tokens.push((i..end, TokenKind::Comment));
                i = end;
                continue;
            }
            i += 1;
            continue;
        }
        if byte == b'"' || byte == b'\'' || (byte == b'`' && language == Language::Script) {
            let end = string_end(bytes, i, byte);
            tokens.push((i..end, TokenKind::String));
            i = end;
            continue;
        }
        if byte.is_ascii_digit() && (i == 0 || !is_word_byte(bytes[i - 1])) {
            let end = number_end(bytes, i);
            tokens.push((i..end, TokenKind::Number));
            i = end;
            continue;
        }
        if is_word_start(byte) {
            let end = word_end(bytes, i);
            let word = &text[i..end];
            if is_keyword(language, word) {
                tokens.push((i..end, TokenKind::Keyword));
            }
            i = end;
            continue;
        }
        i += 1;
    }
    tokens
}

fn json_tokens(text: &str) -> Vec<(Range<usize>, TokenKind)> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'"' {
            let end = string_end(bytes, i, byte);
            let mut next = end;
            while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                next += 1;
            }
            let kind = if bytes.get(next) == Some(&b':') {
                TokenKind::Attribute
            } else {
                TokenKind::String
            };
            tokens.push((i..end, kind));
            i = end;
            continue;
        }
        if byte == b'-' || byte.is_ascii_digit() {
            if byte.is_ascii_digit() || bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                let end = number_end(bytes, i);
                tokens.push((i..end, TokenKind::Number));
                i = end;
                continue;
            }
        }
        if byte.is_ascii_alphabetic() {
            let end = word_end(bytes, i);
            if matches!(&text[i..end], "true" | "false" | "null") {
                tokens.push((i..end, TokenKind::Keyword));
            }
            i = end;
            continue;
        }
        i += 1;
    }
    tokens
}

fn markup_tokens(text: &str) -> Vec<(Range<usize>, TokenKind)> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if text[i..].starts_with("<!--") {
            let end = text[i + 4..]
                .find("-->")
                .map_or(bytes.len(), |offset| i + 4 + offset + 3);
            tokens.push((i..end, TokenKind::Comment));
            i = end;
            continue;
        }
        let Some(close) = text[i + 1..].find('>') else {
            break;
        };
        let end = i + 1 + close + 1;
        let mut j = i + 1;
        if j < end && matches!(bytes[j], b'/' | b'!' | b'?') {
            j += 1;
        }
        let name_start = j;
        while j < end
            && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'-' | b':' | b'_' | b'.'))
        {
            j += 1;
        }
        if j > name_start {
            tokens.push((name_start..j, TokenKind::Tag));
        }
        let limit = end.saturating_sub(1);
        let tag_text = &text[..end];
        while j < limit {
            let byte = bytes[j];
            if byte.is_ascii_whitespace() || byte == b'/' || byte == b'=' {
                j += 1;
                continue;
            }
            if byte == b'"' || byte == b'\'' {
                let stop = string_end(tag_text.as_bytes(), j, byte).min(end);
                tokens.push((j..stop, TokenKind::String));
                j = stop;
                continue;
            }
            if byte.is_ascii_alphabetic() || matches!(byte, b'_' | b':' | b'@') {
                let start = j;
                j += 1;
                while j < limit
                    && (bytes[j].is_ascii_alphanumeric()
                        || matches!(bytes[j], b'-' | b':' | b'_' | b'.' | b'@'))
                {
                    j += 1;
                }
                tokens.push((start..j, TokenKind::Attribute));
                continue;
            }
            j += 1;
        }
        i = end;
    }
    tokens
}

fn is_keyword(language: Language, word: &str) -> bool {
    match language {
        Language::CFamily => CFAMILY_KEYWORDS.contains(&word),
        Language::Script => SCRIPT_KEYWORDS.contains(&word),
        Language::Sql => SQL_KEYWORDS
            .iter()
            .any(|keyword| word.eq_ignore_ascii_case(keyword)),
        Language::Json => matches!(word, "true" | "false" | "null"),
        Language::Markup => false,
    }
}

const CFAMILY_KEYWORDS: &[&str] = &[
    "let",
    "const",
    "var",
    "fn",
    "func",
    "function",
    "return",
    "if",
    "else",
    "for",
    "while",
    "loop",
    "match",
    "switch",
    "case",
    "break",
    "continue",
    "struct",
    "enum",
    "class",
    "interface",
    "trait",
    "impl",
    "pub",
    "public",
    "private",
    "protected",
    "static",
    "mut",
    "use",
    "import",
    "include",
    "define",
    "namespace",
    "package",
    "using",
    "new",
    "delete",
    "this",
    "self",
    "super",
    "async",
    "await",
    "try",
    "catch",
    "throw",
    "true",
    "false",
    "null",
    "nil",
    "none",
    "void",
    "int",
    "char",
    "float",
    "double",
    "bool",
    "string",
    "auto",
    "template",
    "typename",
    "sizeof",
    "goto",
    "extern",
    "inline",
    "virtual",
    "override",
    "final",
    "defer",
    "guard",
    "yield",
    "where",
    "type",
    "in",
    "is",
    "as",
    "and",
    "or",
    "not",
    "undefined",
    "export",
    "default",
    "extends",
    "implements",
    "from",
    "unsafe",
    "dyn",
    "mod",
    "crate",
];

const SCRIPT_KEYWORDS: &[&str] = &[
    "def",
    "class",
    "import",
    "from",
    "return",
    "if",
    "elif",
    "else",
    "for",
    "while",
    "break",
    "continue",
    "pass",
    "try",
    "except",
    "finally",
    "raise",
    "with",
    "as",
    "lambda",
    "yield",
    "None",
    "True",
    "False",
    "and",
    "or",
    "not",
    "in",
    "is",
    "global",
    "nonlocal",
    "assert",
    "del",
    "async",
    "await",
    "function",
    "var",
    "let",
    "const",
    "new",
    "this",
    "typeof",
    "instanceof",
    "null",
    "undefined",
    "true",
    "false",
    "switch",
    "case",
    "default",
    "throw",
    "do",
    "of",
    "export",
    "require",
    "self",
    "end",
    "then",
    "fi",
    "done",
    "esac",
    "echo",
    "local",
    "set",
    "unset",
];

const SQL_KEYWORDS: &[&str] = &[
    "select",
    "from",
    "where",
    "join",
    "inner",
    "left",
    "right",
    "outer",
    "on",
    "group",
    "by",
    "order",
    "having",
    "limit",
    "offset",
    "insert",
    "into",
    "values",
    "update",
    "set",
    "delete",
    "create",
    "table",
    "index",
    "view",
    "drop",
    "alter",
    "add",
    "column",
    "primary",
    "key",
    "foreign",
    "references",
    "not",
    "null",
    "default",
    "unique",
    "distinct",
    "as",
    "and",
    "or",
    "in",
    "is",
    "like",
    "between",
    "exists",
    "case",
    "when",
    "then",
    "else",
    "end",
    "union",
    "all",
    "asc",
    "desc",
    "with",
    "returning",
    "conflict",
    "do",
    "nothing",
    "begin",
    "commit",
    "rollback",
    "transaction",
    "pragma",
    "if",
    "integer",
    "text",
    "real",
    "blob",
    "numeric",
    "boolean",
    "timestamp",
    "autoincrement",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn colored(text: &str, category: Option<&str>) -> Vec<(String, HighlightStyle)> {
        highlight(text, category, false)
            .unwrap()
            .into_iter()
            .map(|(range, style)| (text[range].to_owned(), style))
            .collect()
    }

    #[test]
    fn plain_prose_is_not_highlighted() {
        assert!(highlight("hello world", None, false).is_none());
        assert!(highlight("今日はいい天気です。買い物に行く。", None, false).is_none());
    }

    #[test]
    fn rust_function_highlights_keywords_strings_and_numbers() {
        let source = "fn main() {\n    let name = \"wdrop\";\n    // note\n    let n = 42;\n}\n";
        let tokens = colored(source, None);
        let words: Vec<&str> = tokens.iter().map(|(word, _)| word.as_str()).collect();
        assert!(words.contains(&"fn"));
        assert!(words.contains(&"let"));
        assert!(words.contains(&"\"wdrop\""));
        assert!(words.contains(&"// note"));
        assert!(words.contains(&"42"));
        assert!(tokens.iter().all(|(_, style)| style.color.is_some()));
    }

    #[test]
    fn json_keys_attributes_values_strings() {
        let json = "{\n  \"name\": \"wdrop\",\n  \"count\": 3,\n  \"ok\": true\n}";
        let tokens = colored(json, Some("config_command"));
        let words: Vec<&str> = tokens.iter().map(|(word, _)| word.as_str()).collect();
        assert!(words.contains(&"\"name\""));
        assert!(words.contains(&"\"wdrop\""));
        assert!(words.contains(&"3"));
        assert!(words.contains(&"true"));
        assert_ne!(
            tokens[0].1.color,
            tokens
                .iter()
                .find(|(word, _)| word == "\"wdrop\"")
                .unwrap()
                .1
                .color
        );
    }

    #[test]
    fn html_tags_and_attributes_are_colored() {
        let html = "<a href=\"/docs\">Docs</a><!-- note -->";
        let tokens = colored(html, None);
        let words: Vec<&str> = tokens.iter().map(|(word, _)| word.as_str()).collect();
        assert!(words.contains(&"a"));
        assert!(words.contains(&"href"));
        assert!(words.contains(&"\"/docs\""));
        assert!(words.contains(&"<!-- note -->"));
    }

    #[test]
    fn sql_is_case_insensitive() {
        let sql = "select id, name from users where id = 7 -- lookup";
        let tokens = colored(sql, None);
        let words: Vec<&str> = tokens.iter().map(|(word, _)| word.as_str()).collect();
        assert!(words.contains(&"select"));
        assert!(words.contains(&"from"));
        assert!(words.contains(&"where"));
        assert!(words.contains(&"7"));
        assert!(words.contains(&"-- lookup"));
    }

    #[test]
    fn dark_palette_differs_from_light() {
        let text = "let value = 1;";
        let light = highlight(text, Some("source_code"), false).unwrap();
        let dark = highlight(text, Some("source_code"), true).unwrap();
        assert_eq!(light.len(), dark.len());
        assert_ne!(light[0].1.color, dark[0].1.color);
    }
}
