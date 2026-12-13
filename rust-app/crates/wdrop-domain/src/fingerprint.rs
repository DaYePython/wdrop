use sha2::{Digest, Sha256};

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

pub fn sha256_hex(bytes: &[u8]) -> String {
    encode_hex(&Sha256::digest(bytes))
}

/// Matches Swift's historical representation fingerprint encoding.
pub fn representation_fingerprint(formats: &[(usize, &str, &[u8])]) -> String {
    let mut digest = Sha256::new();
    for (item_index, kind, bytes) in formats {
        digest.update(item_index.to_string().as_bytes());
        digest.update([0]);
        digest.update(kind.as_bytes());
        digest.update([0]);
        digest.update(bytes.len().to_string().as_bytes());
        digest.update([0]);
        digest.update(bytes);
    }
    encode_hex(&digest.finalize())
}

/// Matches the file URL representation used by existing Swift clipboard records.
pub fn file_paths_fingerprint(paths: &[&str], file_url_type: &str) -> String {
    let text_length =
        paths.iter().map(|path| path.len()).sum::<usize>() + paths.len().saturating_sub(1);
    let mut digest = Sha256::new();
    digest.update(b"0");
    digest.update([0]);
    digest.update(file_url_type.as_bytes());
    digest.update([0]);
    digest.update(text_length.to_string().as_bytes());
    digest.update([0]);
    for (index, path) in paths.iter().enumerate() {
        if index > 0 {
            digest.update([b'\n']);
        }
        digest.update(path.as_bytes());
    }
    encode_hex(&digest.finalize())
}

fn encode_hex(digest: &[u8]) -> String {
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        output.push(HEX_DIGITS[(byte >> 4) as usize] as char);
        output.push(HEX_DIGITS[(byte & 0x0f) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_uses_lowercase_hex() {
        assert_eq!(
            sha256_hex(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn preserves_swift_fingerprint_encoding() {
        assert_eq!(
            file_paths_fingerprint(
                &["/Documents/alpha.txt", "/Documents/beta.txt"],
                "public.file-url"
            ),
            "57bb14e68968e65dcce4daff596d575108dc9911961913d6b549f2619b71461f"
        );
        assert_eq!(
            representation_fingerprint(&[(0, "public.utf8-plain-text", b"hello")]),
            "539adcd0b42dce6ff6dd76d7ee11948ae553eaf4ab265ed05a4f6e4c3bdb03c3"
        );
    }
}
