use crate::SheetCardSize;
use caseless::Caseless;
use std::ops::Range;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const PREVIEW_LIMIT: usize = 1_000;

pub(crate) fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    text.nfd().default_case_fold().nfc().collect()
}

/// Case folding and normalization may change byte lengths, e.g. ß → ss or é → é.
/// Only matches starting and ending on original grapheme boundaries are paintable.
struct FoldedText {
    text: String,
    boundaries: Vec<(usize, usize)>,
}

impl FoldedText {
    fn new(original: &str) -> Self {
        if original.is_ascii() {
            return Self {
                text: original.to_ascii_lowercase(),
                boundaries: Vec::new(),
            };
        }
        let mut text = String::with_capacity(original.len());
        let mut boundaries = Vec::new();
        for (byte, cluster) in original.grapheme_indices(true) {
            boundaries.push((text.len(), byte));
            if cluster.is_ascii() {
                text.extend(cluster.chars().map(|c| c.to_ascii_lowercase()));
            } else {
                text.extend(cluster.nfd().default_case_fold().nfc());
            }
        }
        boundaries.push((text.len(), original.len()));
        Self { text, boundaries }
    }

    fn original_offset(&self, folded: usize) -> Option<usize> {
        if self.boundaries.is_empty() {
            return Some(folded);
        }
        let index = self
            .boundaries
            .binary_search_by_key(&folded, |&(offset, _)| offset)
            .ok()?;
        Some(self.boundaries[index].1)
    }

    fn matches<'a>(&'a self, term: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
        let mut from = 0;
        std::iter::from_fn(move || {
            while let Some(relative) = self.text[from..].find(term) {
                let start = from + relative;
                let end = start + term.len();
                if let (Some(left), Some(right)) =
                    (self.original_offset(start), self.original_offset(end))
                {
                    from = end;
                    return Some(left..right);
                }
                // A match ending inside a folded grapheme must not hide the next
                // valid match. For example, searching “ss” in “sß” finds the ß.
                from = start + term.chars().next()?.len_utf8();
            }
            None
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchHighlight {
    terms: Vec<String>,
}

impl SearchHighlight {
    pub fn new(query: &str) -> Option<Self> {
        let terms: Vec<_> = query.split_whitespace().map(fold).collect();
        (!terms.is_empty()).then_some(Self { terms })
    }

    /// Sorted, disjoint UTF-8 byte ranges for GPUI's styled text runs.
    pub fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        let folded = FoldedText::new(text);
        let mut found: Vec<_> = self
            .terms
            .iter()
            .flat_map(|term| folded.matches(term))
            .collect();
        if self.terms.len() > 1 {
            found.sort_unstable_by_key(|range| range.start);
        }
        found.dedup_by(|next, previous| {
            if next.start > previous.end {
                return false;
            }
            previous.end = previous.end.max(next.end);
            true
        });
        found
    }

    pub fn first_range(&self, text: &str) -> Option<Range<usize>> {
        // A full clipboard record can span megabytes. Keep the byte offset map
        // bounded to one chunk plus enough overlap for a match crossing its end.
        // Every source grapheme folds to at least one byte.
        let overlap = self.terms.iter().map(String::len).max()?;
        let mut offset = 0;
        while offset < text.len() {
            let rest = &text[offset..];
            let mut graphemes = rest.grapheme_indices(true);
            let next = graphemes.nth(PREVIEW_LIMIT).map_or(rest.len(), |(i, _)| i);
            let end = graphemes.nth(overlap - 1).map_or(rest.len(), |(i, _)| i);
            let next = if end == rest.len() { end } else { next };
            let folded = FoldedText::new(&rest[..end]);
            if let Some(found) = self
                .terms
                .iter()
                .filter_map(|term| folded.matches(term).next())
                .filter(|r| r.start < next)
                .min_by_key(|r| r.start)
            {
                return Some(offset + found.start..offset + found.end);
            }
            offset += next;
        }
        None
    }

    pub fn preview<'a>(&self, text: &'a str) -> &'a str {
        self.preview_for_card(text, SheetCardSize::Medium)
    }

    /// Returns the original slice. The renderer adds “…” when the slice starts
    /// after the beginning of the text. Width in columns approximates TextKit
    /// wrapping at the card's 12.5 pt font, with the final line reserved for fade.
    pub fn preview_for_card<'a>(&self, text: &'a str, size: SheetCardSize) -> &'a str {
        let (width, lines) = match size {
            SheetCardSize::Small => (164, 5),
            SheetCardSize::Medium => (196, 7),
            SheetCardSize::Large => (236, 9),
        };
        let columns = (width - 20) * 2 / 13;
        let prefix = preview_prefix(text);
        let Some(first) = self.first_range(text) else {
            return prefix;
        };
        if first.end <= prefix.len() && visible(&prefix[..first.end], columns, lines - 1) {
            return prefix;
        }
        let before = &text[..first.start];
        let line_start = before
            .char_indices()
            .rev()
            .find(|&(_, c)| is_newline(c))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let line = preview_prefix(&text[line_start..]);
        let excerpt_width = columns * (lines - 1) - 1; // Reserve the leading ellipsis.
        if first.end <= line_start + line.len()
            && text[line_start..first.end].width() <= excerpt_width
        {
            return line;
        }
        let mut remaining = columns / 2;
        let mut start = first.start;
        for (offset, grapheme) in before[line_start..].grapheme_indices(true).rev().take(128) {
            let Some(rest) = remaining.checked_sub(grapheme.width()) else {
                break;
            };
            remaining = rest;
            start = line_start + offset;
        }
        if start > line_start
            && !before[..start].ends_with(char::is_whitespace)
            && let Some((i, space)) = before[start..]
                .char_indices()
                .find(|(_, c)| c.is_whitespace())
        {
            start += i + space.len_utf8();
        }
        if text[start..first.end].width() > excerpt_width {
            start = first.start;
        }
        preview_prefix(&text[start..])
    }
}

fn preview_prefix(text: &str) -> &str {
    match text.grapheme_indices(true).nth(PREVIEW_LIMIT) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

fn is_newline(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

fn visible(through_match: &str, columns: usize, max_lines: usize) -> bool {
    let mut lines = 1;
    let mut used = 0;
    for cluster in through_match.graphemes(true) {
        if cluster.starts_with(is_newline) {
            used = 0;
            lines += 1;
        } else {
            let width = cluster.width();
            if used + width > columns {
                lines += 1;
                used = 0;
            }
            used += width;
        }
        if lines > max_lines {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn highlighted<'a>(text: &'a str, query: &str) -> Vec<&'a str> {
        SearchHighlight::new(query)
            .unwrap()
            .ranges(text)
            .into_iter()
            .map(|r| &text[r])
            .collect()
    }

    #[test]
    fn literals_case_and_original_byte_offsets_follow_swift() {
        assert!(SearchHighlight::new(" \n\u{3000}").is_none());
        assert_eq!(
            highlighted("👋 Invoice 和 INVOICE：预算表", "invoice\t预算"),
            ["Invoice", "INVOICE", "预算"]
        );
        assert_eq!(
            highlighted("100% \"done\"", "0% \"done\""),
            ["0%", "\"done\""]
        );
        assert_eq!(
            highlighted("👋 Re\u{301}sume\u{301} Straße", "RÉSUMÉ ss"),
            ["Re\u{301}sume\u{301}", "ß"]
        );
        assert!(highlighted("👨‍👩‍👧‍👦", "👨").is_empty());
        assert_eq!(highlighted("sß", "ss"), ["ß"]);
    }

    #[test]
    fn merged_ranges_do_not_repeat_or_split_touching_terms() {
        assert_eq!(
            highlighted("第四季度预算草稿", "预算 算草 草稿"),
            ["预算草稿"]
        );
        assert_eq!(highlighted("aaaa", "aa"), ["aaaa"]);
        assert_eq!(highlighted("aaa", "aa aa"), ["aa"]);
        let text = "👋 预算在前，invoice 在后";
        let first = SearchHighlight::new("invoice 预算")
            .unwrap()
            .first_range(text)
            .unwrap();
        assert_eq!(&text[first], "预算");
    }

    #[test]
    fn preview_spans_the_end_of_the_first_thousand_characters() {
        let text = format!("{}needle and more\nsecond match", "👋\n".repeat(499));
        let search = SearchHighlight::new("second needle").unwrap();
        assert_eq!(search.preview(&text), "needle and more\nsecond match");
        assert_eq!(&text[search.first_range(&text).unwrap()], "needle");
        let search = SearchHighlight::new("second").unwrap();
        assert_eq!(search.preview(&text), "second match");
    }

    #[test]
    fn preview_keeps_visible_matches_and_starts_at_late_matching_lines() {
        let search = SearchHighlight::new("needle").unwrap();
        for size in [
            SheetCardSize::Small,
            SheetCardSize::Medium,
            SheetCardSize::Large,
        ] {
            let visible = "first line\nneedle is here";
            assert_eq!(search.preview_for_card(visible, size), visible);
            for separator in ["\n", "\r\n", "\u{2028}"] {
                let late = format!(
                    "{}prefix needle here",
                    format!("earlier line{separator}").repeat(20)
                );
                assert_eq!(search.preview_for_card(&late, size), "prefix needle here");
            }
            for prefix in [
                "WARNING ".repeat(28),
                "W".repeat(5000),
                "👨‍👩‍👧‍👦 ".repeat(100),
                "这是较长的内容，".repeat(50),
            ] {
                let long = format!("{prefix}needle {}", "字".repeat(2_000));
                let preview = search.preview_for_card(&long, size);
                assert!(preview.contains("needle"));
                assert_eq!(preview.graphemes(true).count(), 1_000);
            }
        }
        let paragraph = format!("{}the needle here", "lorem ipsum dolor ".repeat(300));
        assert!(matches!(
            search.preview(&paragraph).split_whitespace().next(),
            Some("lorem" | "ipsum" | "dolor" | "the")
        ));
        assert_eq!(search.preview("original body"), "original body");
    }
}
