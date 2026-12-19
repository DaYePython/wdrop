use encoding_rs::{Encoding, WINDOWS_1252};

#[derive(Clone, Copy)]
struct Group {
    hidden: bool,
    fallback: usize,
    encoding: &'static Encoding,
}

fn flush(bytes: &mut Vec<u8>, encoding: &'static Encoding, output: &mut Vec<u16>) -> Option<()> {
    if !bytes.is_empty() {
        let text = std::str::from_utf8(bytes)
            .ok()
            .map(std::borrow::Cow::Borrowed)
            .or_else(|| encoding.decode_without_bom_handling_and_without_replacement(bytes))?;
        output.extend(text.encode_utf16());
        bytes.clear();
    }
    Some(())
}

pub(super) fn extract(input: &[u8]) -> Option<String> {
    let mut data = input.trim_ascii();
    if !data.starts_with(br"{\rtf1") {
        return None;
    }
    let mut group = Group {
        hidden: false,
        fallback: 1,
        encoding: WINDOWS_1252,
    };
    let mut stack = Vec::new();
    let mut bytes = Vec::new();
    let mut output = Vec::new();
    let mut skip = 0;
    while let Some((&byte, rest)) = data.split_first() {
        data = rest;
        match byte {
            b'{' | b'}' => {
                flush(&mut bytes, group.encoding, &mut output)?;
                skip = 0;
                if byte == b'{' {
                    if stack.len() >= 256 {
                        return None;
                    }
                    stack.push(group);
                } else {
                    group = stack.pop()?;
                    if stack.is_empty() && !data.is_empty() {
                        return None;
                    }
                }
            }
            b'\n' | b'\r' => continue,
            b'\\' if data.first()?.is_ascii_alphabetic() => {
                flush(&mut bytes, group.encoding, &mut output)?;
                let end = data
                    .iter()
                    .take_while(|byte| byte.is_ascii_alphabetic())
                    .count();
                let word = &data[..end];
                data = &data[end..];
                let sign = usize::from(data.starts_with(b"-"));
                let digits = data[sign..]
                    .iter()
                    .take_while(|byte| byte.is_ascii_digit())
                    .count();
                let number = std::str::from_utf8(&data[..sign + digits])
                    .ok()?
                    .parse::<i32>()
                    .ok();
                data = data[sign + digits..]
                    .strip_prefix(b" ")
                    .unwrap_or(&data[sign + digits..]);
                if word == b"bin" {
                    data = data.get(usize::try_from(number?).ok()?..)?;
                } else if skip > 0 {
                    skip -= 1;
                } else if !group.hidden {
                    match word {
                        b"fonttbl" | b"colortbl" | b"stylesheet" | b"info" | b"pict"
                        | b"object" | b"header" | b"footer" | b"fldinst" | b"filetbl"
                        | b"datastore" => group.hidden = true,
                        b"ansicpg" => {
                            group.encoding = match number? {
                                936 => encoding_rs::GBK,
                                950 => encoding_rs::BIG5,
                                932 => encoding_rs::SHIFT_JIS,
                                65001 => encoding_rs::UTF_8,
                                code => Encoding::for_label(format!("cp{code}").as_bytes())?,
                            };
                        }
                        b"uc" => group.fallback = usize::try_from(number?).ok()?,
                        b"u" => {
                            let unit = number?;
                            if !(-32768..=65535).contains(&unit) {
                                return None;
                            }
                            output.push(unit as u16);
                            skip = group.fallback;
                        }
                        b"par" | b"line" | b"row" => output.push(10),
                        b"tab" | b"cell" => output.push(9),
                        b"emdash" => output.push(0x2014),
                        b"endash" => output.push(0x2013),
                        b"bullet" => output.push(0x2022),
                        _ => {}
                    }
                }
            }
            _ => {
                let literal = if byte == b'\\' {
                    let (&symbol, rest) = data.split_first()?;
                    data = rest;
                    match symbol {
                        b'\'' => {
                            let hex = std::str::from_utf8(data.get(..2)?).ok()?;
                            data = &data[2..];
                            u8::from_str_radix(hex, 16).ok()?
                        }
                        b'*' => {
                            group.hidden = true;
                            continue;
                        }
                        b'~' => b' ',
                        b'_' => b'-',
                        b'\\' | b'{' | b'}' | b'\n' | b'\r' => symbol,
                        _ => continue,
                    }
                } else {
                    byte
                };
                if skip > 0 {
                    skip -= 1;
                } else if !group.hidden {
                    bytes.push(literal);
                }
            }
        }
    }
    if !stack.is_empty() || output.contains(&0) {
        return None;
    }
    String::from_utf16(&output).ok()
}
