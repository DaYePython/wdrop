use unicode_segmentation::UnicodeSegmentation;

/// Detects secret-like strings and payment card numbers before they are stored or displayed.
///
/// The recognized patterns intentionally match the Swift implementation. This stays conservative
/// because false positives cause the application to mask and expire otherwise ordinary content.
pub struct SensitiveContent;

impl SensitiveContent {
    /// Swift checks at most the first 100,000 extended characters.
    pub const MAXIMUM_LENGTH: usize = 100_000;

    pub fn contains(text: &str) -> bool {
        if text.len() <= Self::MAXIMUM_LENGTH {
            return scan(text.as_bytes());
        }
        let end = text
            .grapheme_indices(true)
            .nth(Self::MAXIMUM_LENGTH)
            .map_or(text.len(), |(offset, _)| offset);
        scan(&text.as_bytes()[..end])
    }

    pub fn is_card_number(digits: &str) -> bool {
        let bytes = digits.as_bytes();
        if !(13..=19).contains(&bytes.len())
            || !bytes
                .first()
                .is_some_and(|digit| (b'3'..=b'6').contains(digit))
            || !bytes.iter().all(u8::is_ascii_digit)
        {
            return false;
        }
        luhn(bytes)
    }
}

pub fn contains_sensitive_content(text: &str) -> bool {
    SensitiveContent::contains(text)
}

pub fn is_card_number(digits: &str) -> bool {
    SensitiveContent::is_card_number(digits)
}

fn scan(bytes: &[u8]) -> bool {
    if bytes.len() < 13 {
        return false;
    }

    let mut has_digit = false;
    for index in 0..bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_digit() {
            has_digit = true;
            continue;
        }

        let boundary = has_boundary_before(bytes, index);
        let matched = match byte {
            b'-' => match_pem(bytes, index),
            b's' if boundary => match_openai(bytes, index) || match_stripe(bytes, index),
            b'r' if boundary => match_stripe(bytes, index),
            b'g' if boundary => {
                match_github(bytes, index)
                    || match_github_pat(bytes, index)
                    || match_gitlab(bytes, index)
            }
            b'A' if boundary => match_aws(bytes, index) || match_google_api_key(bytes, index),
            b'x' if boundary => match_slack(bytes, index),
            b'e' if boundary => match_jwt(bytes, index),
            _ => false,
        };
        if matched {
            return true;
        }
    }

    has_digit && scan_card_numbers(bytes)
}

fn is_alnum(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

fn is_word_dash(byte: u8) -> bool {
    is_alnum(byte) || byte == b'_' || byte == b'-'
}

fn has_boundary_before(bytes: &[u8], index: usize) -> bool {
    index == 0 || !is_word_dash(bytes[index - 1])
}

fn starts_with_at(bytes: &[u8], index: usize, literal: &[u8]) -> bool {
    bytes.get(index..index.saturating_add(literal.len())) == Some(literal)
}

fn match_pem(bytes: &[u8], start: usize) -> bool {
    const BEGIN: &[u8] = b"-----BEGIN ";
    const PRIVATE_KEY: &[u8] = b"PRIVATE KEY";
    const BLOCK: &[u8] = b" BLOCK";
    const DASHES: &[u8] = b"-----";

    if !starts_with_at(bytes, start, BEGIN) {
        return false;
    }
    let mut position = start + BEGIN.len();
    while position < bytes.len() {
        if starts_with_at(bytes, position, PRIVATE_KEY) {
            let mut after = position + PRIVATE_KEY.len();
            if starts_with_at(bytes, after, BLOCK) {
                after += BLOCK.len();
            }
            if starts_with_at(bytes, after, DASHES) {
                return true;
            }
        }

        let word_start = position;
        while position < bytes.len()
            && (bytes[position].is_ascii_uppercase() || bytes[position].is_ascii_digit())
        {
            position += 1;
        }
        if position == word_start || bytes.get(position) != Some(&b' ') {
            return false;
        }
        position += 1;
    }
    false
}

fn match_openai(bytes: &[u8], start: usize) -> bool {
    let Some(candidate) = bytes.get(start..start.saturating_add(23)) else {
        return false;
    };
    candidate.starts_with(b"sk-") && candidate[3..].iter().all(|byte| is_word_dash(*byte))
}

fn match_stripe(bytes: &[u8], start: usize) -> bool {
    let Some(prefix) = bytes.get(start..start.saturating_add(8)) else {
        return false;
    };
    let correct_key_prefix = prefix.starts_with(b"sk_live_")
        || prefix.starts_with(b"sk_test_")
        || prefix.starts_with(b"rk_live_")
        || prefix.starts_with(b"rk_test_");
    if !correct_key_prefix {
        return false;
    }
    bytes
        .get(start + 8..start + 24)
        .is_some_and(|suffix| suffix.iter().all(|byte| byte.is_ascii_alphanumeric()))
}

fn match_github(bytes: &[u8], start: usize) -> bool {
    let Some(token) = bytes.get(start..start.saturating_add(40)) else {
        return false;
    };
    token[0] == b'g'
        && token[1] == b'h'
        && matches!(token[2], b'p' | b'o' | b'u' | b's' | b'r')
        && token[3] == b'_'
        && token[4..].iter().all(|byte| byte.is_ascii_alphanumeric())
}

fn match_github_pat(bytes: &[u8], start: usize) -> bool {
    let Some(token) = bytes.get(start..start.saturating_add(33)) else {
        return false;
    };
    token.starts_with(b"github_pat_")
        && token[11..]
            .iter()
            .all(|byte| is_alnum(*byte) || *byte == b'_')
}

fn match_gitlab(bytes: &[u8], start: usize) -> bool {
    let Some(token) = bytes.get(start..start.saturating_add(26)) else {
        return false;
    };
    token.starts_with(b"glpat-") && token[6..].iter().all(|byte| is_word_dash(*byte))
}

fn match_aws(bytes: &[u8], start: usize) -> bool {
    let Some(token) = bytes.get(start..start.saturating_add(20)) else {
        return false;
    };
    (token.starts_with(b"AKIA") || token.starts_with(b"ASIA"))
        && token[4..]
            .iter()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        && bytes.get(start + 20).is_none_or(|byte| !is_alnum(*byte))
}

fn match_slack(bytes: &[u8], start: usize) -> bool {
    let Some(token) = bytes.get(start..start.saturating_add(15)) else {
        return false;
    };
    token.starts_with(b"xox")
        && matches!(token[3], b'a' | b'b' | b'p' | b'r' | b's')
        && token[4] == b'-'
        && token[5..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

fn match_google_api_key(bytes: &[u8], start: usize) -> bool {
    let Some(token) = bytes.get(start..start.saturating_add(39)) else {
        return false;
    };
    token.starts_with(b"AIza")
        && token[4..].iter().all(|byte| is_word_dash(*byte))
        && bytes
            .get(start + 39)
            .is_none_or(|byte| !is_word_dash(*byte))
}

fn match_jwt(bytes: &[u8], start: usize) -> bool {
    if !bytes
        .get(start..)
        .is_some_and(|tail| tail.starts_with(b"eyJ"))
    {
        return false;
    }
    let mut position = start + 3;
    let first_start = position;
    while bytes.get(position).is_some_and(|byte| is_word_dash(*byte)) {
        position += 1;
    }
    if position - first_start < 5
        || !bytes
            .get(position..)
            .is_some_and(|tail| tail.starts_with(b".eyJ"))
    {
        return false;
    }
    position += 4;
    let second_start = position;
    while bytes.get(position).is_some_and(|byte| is_word_dash(*byte)) {
        position += 1;
    }
    position - second_start >= 5 && bytes.get(position) == Some(&b'.')
}

fn scan_card_numbers(bytes: &[u8]) -> bool {
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        if index > 0 && bytes[index - 1].is_ascii_digit() {
            while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
            continue;
        }

        let start = index;
        let mut digit_positions = Vec::with_capacity(19);
        let mut end_positions = Vec::with_capacity(19);
        digit_positions.push(index);
        index += 1;
        end_positions.push(index);
        while digit_positions.len() < 19 && index < bytes.len() {
            if bytes[index].is_ascii_digit() {
                digit_positions.push(index);
                index += 1;
                end_positions.push(index);
            } else if matches!(bytes[index], b' ' | b'-')
                && bytes.get(index + 1).is_some_and(u8::is_ascii_digit)
            {
                digit_positions.push(index + 1);
                index += 2;
                end_positions.push(index);
            } else {
                break;
            }
        }

        // Swift's regular expression greedily matches an unseparated run of digits as one
        // candidate. If it exceeds 19 digits, the candidate fails its digit boundary and the
        // non-overlapping matcher does not retry inside that run.
        if digit_positions.len() == 19 && bytes.get(index).is_some_and(u8::is_ascii_digit) {
            while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
            continue;
        }

        let matched_length = (13..=digit_positions.len()).rev().find(|length| {
            let end = end_positions[length - 1];
            end == bytes.len() || !bytes[end].is_ascii_digit()
        });
        if let Some(length) = matched_length {
            let end = end_positions[length - 1];
            let number = digit_positions[..length]
                .iter()
                .map(|position| bytes[*position])
                .collect::<Vec<_>>();
            if (b'3'..=b'6').contains(&number[0]) && luhn(&number) {
                return true;
            }
            index = end;
        } else {
            index = start;
            while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
        }
    }
    false
}

fn luhn(digits: &[u8]) -> bool {
    let mut sum = 0;
    let mut double = false;
    for byte in digits.iter().rev() {
        let mut digit = usize::from(byte - b'0');
        if double {
            digit *= 2;
            if digit > 9 {
                digit -= 9;
            }
        }
        sum += digit;
        double = !double;
    }
    sum % 10 == 0
}

#[cfg(test)]
mod tests {
    use super::SensitiveContent;

    const OPENAI_KEY: &str = "sk-abcdefghijklmnopqrst";
    const VISA_TEST_NUMBER: &str = "4111111111111111";

    #[test]
    fn detects_secret_formats_and_pem_private_keys() {
        let github_classic = format!("ghp_{}", "a".repeat(36));
        let github_pat = format!("github_pat_{}", "a".repeat(22));
        let gitlab_pat = format!("glpat-{}", "a".repeat(20));
        let google_key = format!("AIza{}", "a".repeat(35));
        let jwt = format!("eyJ{}.eyJ{}.", "a".repeat(5), "b".repeat(5));
        for text in [
            OPENAI_KEY.to_owned(),
            "sk_live_abcdefghijklmnop".to_owned(),
            "rk_test_abcdefghijklmnop".to_owned(),
            github_classic,
            github_pat,
            gitlab_pat,
            "AKIA1234567890ABCDEF".to_owned(),
            google_key,
            "xoxb-abcdefghij".to_owned(),
            jwt,
            "-----BEGIN PRIVATE KEY-----".to_owned(),
            "-----BEGIN RSA PRIVATE KEY-----".to_owned(),
            "-----BEGIN PGP PRIVATE KEY BLOCK-----".to_owned(),
        ] {
            assert!(
                SensitiveContent::contains(&text),
                "expected detection for {text}"
            );
        }
    }

    #[test]
    fn secret_boundaries_and_ordinary_text_match_swift_behavior() {
        for text in [
            "ask-me-anything-about-this-project",
            "risk-assessment-template-2026-final",
            "-----BEGIN PUBLIC KEY-----",
            "-----BEGIN CERTIFICATE-----",
            "AKIA is only a prefix",
            "eyJ is only a prefix",
            "ordinary writing with no key material",
            "prefix_sk-abcdefghijklmnopqrst",
            "prefix-sk-abcdefghijklmnopqrst",
            "ghx_123456789012345678901234567890123456",
            "-----BEGIN lowercase PRIVATE KEY-----",
        ] {
            assert!(
                !SensitiveContent::contains(text),
                "unexpected detection for {text}"
            );
        }
        // The explicit Swift boundary class does not include combining marks.
        assert!(SensitiveContent::contains(&format!(
            "a\u{0301}{OPENAI_KEY}"
        )));
    }

    #[test]
    fn card_detection_uses_digit_bounds_brand_prefix_and_luhn() {
        assert!(SensitiveContent::contains(VISA_TEST_NUMBER));
        assert!(SensitiveContent::contains("4111 1111 1111 1111"));
        assert!(SensitiveContent::is_card_number(VISA_TEST_NUMBER));
        assert!(!SensitiveContent::contains("4111 1111 1111 1112"));
        assert!(!SensitiveContent::contains("1793000000123"));
        assert!(!SensitiveContent::contains("2026103012345678"));
        assert!(!SensitiveContent::contains("0411111111111111"));
        assert!(!SensitiveContent::contains("4111--1111-1111-1111"));
        assert!(!SensitiveContent::contains("4111 1111 1111"));
        assert!(!SensitiveContent::contains("41111111111111111111111"));
        assert!(!SensitiveContent::contains(
            "41111111111111114111111111111111"
        ));
        assert!(!SensitiveContent::is_card_number("4111111111111112"));
    }

    #[test]
    fn suffix_inside_swift_character_limit_is_detected() {
        let within_limit = format!("{} {OPENAI_KEY}", "a".repeat(99_970));
        let outside_limit = format!("{} {OPENAI_KEY}", "a".repeat(100_005));
        assert!(SensitiveContent::contains(&within_limit));
        assert!(!SensitiveContent::contains(&outside_limit));
    }

    #[test]
    fn unicode_prefix_counts_characters_instead_of_utf8_bytes() {
        let text = format!("{} {OPENAI_KEY}", "界".repeat(99_970));
        assert!(text.len() > SensitiveContent::MAXIMUM_LENGTH);
        assert!(SensitiveContent::contains(&text));
    }

    #[test]
    fn combining_marks_do_not_shorten_the_sensitive_scan() {
        let prefix = "e\u{301}".repeat(99_970);
        assert!(SensitiveContent::contains(&format!(
            "{prefix} {OPENAI_KEY}"
        )));
        assert!(!SensitiveContent::contains(&format!(
            "{prefix}{} {OPENAI_KEY}",
            "人".repeat(30)
        )));
    }
}
