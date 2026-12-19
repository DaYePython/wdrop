use encoding_rs::Encoding;
use image::ImageEncoder;
use std::{
    io::{Cursor, Read},
    path::Path,
    time::Duration,
};
use unicode_segmentation::UnicodeSegmentation;
use url::Url;
use wdrop_persistence::{DatabaseWriter, PersistenceError};

const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_REDIRECTS: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedLinkMetadata {
    pub title: Option<String>,
    pub icon_urls: Vec<Url>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkBatchOutcome {
    Idle,
    Progressed(usize),
    Offline,
}

/// Parses `<title>` (with `og:title` / `twitter:title` fallback) and same-host `<link rel="icon">`
/// candidates from the `<head>` of an HTML document without executing scripts or loading subresources.
pub fn parse_link_head_metadata(raw_bytes: &[u8], final_url: &Url) -> ParsedLinkMetadata {
    parse_html(raw_bytes, final_url, None)
}

fn decode_page(bytes: &[u8], charset: Option<&str>) -> String {
    let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_ascii_lowercase();
    let declared = prefix.split_once("charset").and_then(|(_, tail)| {
        let label = tail
            .trim_start()
            .strip_prefix('=')?
            .trim_start()
            .trim_start_matches(['\'', '"']);
        label
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_')
            .next()
    });
    let encoding = charset
        .or(declared)
        .and_then(|label| Encoding::for_label(label.as_bytes()));
    for codec in encoding.into_iter().chain([encoding_rs::UTF_8]) {
        for dropped in 0..=3.min(bytes.len().saturating_sub(1)) {
            if let Some(text) = codec.decode_without_bom_handling_and_without_replacement(
                &bytes[..bytes.len() - dropped],
            ) {
                return text.into_owned();
            }
        }
    }
    bytes.iter().copied().map(char::from).collect()
}

fn parse_html(raw_bytes: &[u8], final_url: &Url, charset: Option<&str>) -> ParsedLinkMetadata {
    let html = decode_page(raw_bytes, charset);
    let head_slice =
        find_case_insensitive(&html, "</head>").map_or(html.as_ref(), |end| &html[..end]);

    let mut base_url = None;
    let mut doc_title = None;
    let mut meta_title = None;
    let mut icons = Vec::new();

    let mut rest = head_slice;
    while let Some(lt) = rest.find('<') {
        let after = &rest[lt..];
        if after.starts_with("<!--") {
            if let Some(end) = after.find("-->") {
                rest = &after[end + 3..];
                continue;
            } else {
                break;
            }
        }
        let Some(gt) = find_tag_end(after) else {
            break;
        };
        let tag_body = &after[1..gt];
        let tag_name = tag_body
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_end_matches('/')
            .to_ascii_lowercase();

        if !tag_body.starts_with('/') {
            match tag_name.as_str() {
                "body" => break,
                "script" | "style" | "template" => {
                    let body = &after[gt + 1..];
                    let closing = format!("</{tag_name}>");
                    let Some(end) = find_case_insensitive(body, &closing) else {
                        break;
                    };
                    rest = &body[end + closing.len()..];
                    continue;
                }
                "title" => {
                    let body_after = &after[gt + 1..];
                    if let Some(close_rel) = find_case_insensitive(body_after, "</title>") {
                        let raw_t = decode_html_entities(&body_after[..close_rel]);
                        let collapsed = collapse_whitespace(&raw_t);
                        if !collapsed.is_empty() && doc_title.is_none() {
                            doc_title = Some(collapsed);
                        }
                        rest = &body_after[close_rel + 8..];
                        continue;
                    }
                }
                "base" if base_url.is_none() => {
                    base_url = Some(
                        extract_attr(tag_body, "href")
                            .and_then(|href| final_url.join(&decode_html_entities(&href)).ok())
                            .unwrap_or_else(|| final_url.clone()),
                    );
                }
                "meta" => {
                    let prop = extract_attr(tag_body, "property")
                        .or_else(|| extract_attr(tag_body, "name"))
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    if matches!(prop.as_str(), "og:title" | "twitter:title")
                        && let Some(content) = extract_attr(tag_body, "content")
                    {
                        let collapsed = collapse_whitespace(&decode_html_entities(&content));
                        if !collapsed.is_empty() && meta_title.is_none() {
                            meta_title = Some(collapsed);
                        }
                    }
                }
                "link" => {
                    let rel = extract_attr(tag_body, "rel")
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let tokens: Vec<&str> = rel.split_whitespace().collect();
                    let is_apple = tokens
                        .iter()
                        .any(|token| token.starts_with("apple-touch-icon"));
                    if (is_apple || tokens.contains(&"icon"))
                        && !extract_attr(tag_body, "type")
                            .is_some_and(|mime| mime.to_ascii_lowercase().contains("svg"))
                        && let Some(href) = extract_attr(tag_body, "href")
                        && !href.trim().is_empty()
                    {
                        let size = extract_attr(tag_body, "sizes")
                            .and_then(|sizes| parse_icon_size(&sizes))
                            .unwrap_or(0);
                        icons.push((
                            !is_apple,
                            std::cmp::Reverse(size),
                            decode_html_entities(href.trim()),
                        ));
                    }
                }
                _ => {}
            }
        }
        rest = &after[gt + 1..];
    }

    icons.sort_by_key(|(regular, size, _)| (*regular, *size));
    let base = base_url.as_ref().unwrap_or(final_url);
    let mut icon_urls = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (_, _, href) in icons {
        let Ok(mut url) = base.join(&href) else {
            continue;
        };
        url.set_fragment(None);
        if is_same_host(&url, final_url)
            && !url.path().to_ascii_lowercase().ends_with(".svg")
            && seen.insert(url.clone())
        {
            icon_urls.push(url);
        }
    }
    if let Ok(favicon) = final_url.join("/favicon.ico")
        && is_same_host(&favicon, final_url)
        && !icon_urls.contains(&favicon)
    {
        icon_urls.push(favicon);
    }

    let chosen_title = doc_title
        .or(meta_title)
        .map(|title| title.graphemes(true).take(200).collect::<String>());

    ParsedLinkMetadata {
        title: chosen_title,
        icon_urls,
    }
}

/// 每次请求和写回前都重新确认本批次的隐私设置仍然有效。
pub fn process_link_metadata_batch(
    database: &Path,
    since_seconds: f64,
    ignored_apps: &[String],
    batch_size: usize,
    custom_agent: Option<ureq::Agent>,
    is_enabled: impl Fn() -> bool,
) -> Result<LinkBatchOutcome, PersistenceError> {
    if !is_enabled() || !since_seconds.is_finite() || since_seconds <= 0.0 || batch_size == 0 {
        return Ok(LinkBatchOutcome::Idle);
    }
    let writer = DatabaseWriter::open(database)?;
    let pending = writer.links_needing_metadata(since_seconds, ignored_apps, batch_size)?;
    if pending.is_empty() {
        return Ok(LinkBatchOutcome::Idle);
    }

    let agent = custom_agent.unwrap_or_else(|| {
        ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .timeout_per_read(Some(Duration::from_secs(10)))
            .build()
            .into()
    });

    let mut progressed = 0usize;
    'items: for item in pending {
        if !is_enabled() {
            break;
        }
        let eligible = || {
            Ok(is_enabled()
                && writer.link_still_eligible(
                    item.id,
                    &item.url_text,
                    since_seconds,
                    ignored_apps,
                )?)
        };
        let mut title = None;
        let mut icon = None;
        let parsed = Url::parse(item.url_text.trim()).ok();
        if let Some(page) = parsed.as_ref().filter(|url| is_same_host(url, url)) {
            let host = page.host_str().unwrap_or_default();
            let metadata = match fetch_same_host(&agent, page, Resource::Page, &eligible) {
                Ok(response) => {
                    parse_html(&response.bytes, &response.url, response.charset.as_deref())
                }
                Err(FetchError::Failed) => parse_link_head_metadata(&[], page),
                Err(FetchError::Offline) => return Ok(LinkBatchOutcome::Offline),
                Err(FetchError::Revoked) => continue,
                Err(FetchError::Database(error)) => return Err(error),
            };
            title = metadata.title;
            if writer.site_icon_needs_refresh(host).unwrap_or(true) {
                let mut data = Vec::new();
                for url in metadata.icon_urls {
                    match fetch_same_host(&agent, &url, Resource::Icon, &eligible) {
                        Ok(response) => {
                            if let Some(png) = downscale_site_icon(&response.bytes) {
                                data = png;
                                break;
                            }
                        }
                        Err(FetchError::Failed) => continue,
                        Err(FetchError::Offline) => return Ok(LinkBatchOutcome::Offline),
                        Err(FetchError::Revoked) => continue 'items,
                        Err(FetchError::Database(error)) => return Err(error),
                    }
                }
                icon = Some((host, data));
            }
        }
        if is_enabled()
            && writer.save_link_metadata_if_eligible(
                &item,
                since_seconds,
                ignored_apps,
                title.as_deref(),
                icon.as_ref().map(|(host, data)| (*host, data.as_slice())),
            )?
        {
            progressed += 1;
        }
    }

    if progressed == 0 {
        Ok(LinkBatchOutcome::Idle)
    } else {
        Ok(LinkBatchOutcome::Progressed(progressed))
    }
}

#[derive(Debug)]
enum FetchError {
    Offline,
    Failed,
    Revoked,
    Database(PersistenceError),
}

#[derive(Clone, Copy, PartialEq)]
enum Resource {
    Page,
    Icon,
}

struct ResponseData {
    url: Url,
    bytes: Vec<u8>,
    charset: Option<String>,
}

fn fetch_same_host(
    agent: &ureq::Agent,
    initial: &Url,
    kind: Resource,
    eligible: &impl Fn() -> Result<bool, PersistenceError>,
) -> Result<ResponseData, FetchError> {
    let check = || {
        if eligible().map_err(FetchError::Database)? {
            Ok(())
        } else {
            Err(FetchError::Revoked)
        }
    };
    let mut current = initial.clone();
    for _ in 0..=MAX_REDIRECTS {
        if !is_same_host(&current, initial) {
            return Err(FetchError::Failed);
        }
        check()?;
        current.set_fragment(None);
        let mut response = agent
            .get(current.as_str())
            .config()
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .header(
                "accept",
                match kind {
                    Resource::Page => "text/html,application/xhtml+xml",
                    Resource::Icon => "image/*",
                },
            )
            .call()
            .map_err(map_fetch_error)?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            current = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .and_then(|location| current.join(location).ok())
                .ok_or(FetchError::Failed)?;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(FetchError::Failed);
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut parts = content_type.split(';').map(str::trim);
        let mime = parts.next().unwrap_or_default();
        let accepted = match kind {
            Resource::Page => matches!(mime, "text/html" | "application/xhtml+xml"),
            Resource::Icon => {
                mime.starts_with("image/") || matches!(mime, "" | "application/octet-stream")
            }
        };
        if !accepted {
            return Err(FetchError::Failed);
        }
        let charset = parts.find_map(|part| {
            let (key, value) = part.split_once('=')?;
            (key.trim() == "charset").then(|| value.trim().trim_matches(['\'', '"']).to_owned())
        });
        let bytes = read_response(response.body_mut().as_reader(), kind)?;
        check()?;
        return Ok(ResponseData {
            url: current,
            bytes,
            charset,
        });
    }
    Err(FetchError::Failed)
}

fn read_response(mut reader: impl Read, kind: Resource) -> Result<Vec<u8>, FetchError> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    while bytes.len() < MAX_RESPONSE_BYTES {
        let available = buffer.len().min(MAX_RESPONSE_BYTES - bytes.len());
        let count = reader
            .read(&mut buffer[..available])
            .map_err(|error| map_fetch_error(ureq::Error::Io(error)))?;
        if count == 0 {
            break;
        }
        let start = bytes.len().saturating_sub(6);
        bytes.extend_from_slice(&buffer[..count]);
        if kind == Resource::Page
            && let Some(end) = bytes[start..]
                .windows(7)
                .position(|window| window.eq_ignore_ascii_case(b"</head>"))
        {
            bytes.truncate(start + end + 7);
            break;
        }
    }
    Ok(bytes)
}

fn map_fetch_error(error: ureq::Error) -> FetchError {
    use std::io::ErrorKind;
    match error {
        ureq::Error::Io(error)
            if matches!(
                error.kind(),
                ErrorKind::NetworkUnreachable
                    | ErrorKind::NetworkDown
                    | ErrorKind::NotConnected
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
            ) =>
        {
            FetchError::Offline
        }
        _ => FetchError::Failed,
    }
}

fn downscale_site_icon(raw: &[u8]) -> Option<Vec<u8>> {
    let mut reader = image::ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    let thumb = decoded.thumbnail(64, 64).to_rgba8();
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            thumb.as_raw(),
            thumb.width(),
            thumb.height(),
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(png)
}

fn is_same_host(candidate: &Url, origin: &Url) -> bool {
    matches!(candidate.scheme(), "http" | "https")
        && candidate.username().is_empty()
        && candidate.password().is_none()
        && candidate.host_str().is_some()
        && candidate.host_str().map(str::to_ascii_lowercase)
            == origin.host_str().map(str::to_ascii_lowercase)
}

fn find_case_insensitive(haystack: &str, needle_lower: &str) -> Option<usize> {
    let nlen = needle_lower.len();
    if haystack.len() < nlen {
        return None;
    }
    haystack
        .as_bytes()
        .windows(nlen)
        .position(|w| w.eq_ignore_ascii_case(needle_lower.as_bytes()))
}

fn find_tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (idx, ch) in tag.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '>' => return Some(idx),
            None => {}
        }
    }
    None
}

fn extract_attr(tag_body: &str, wanted: &str) -> Option<String> {
    let bytes = tag_body.as_bytes();
    let mut i = 0usize;
    // Skip tag name
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
        i += 1;
    }
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if i == name_start {
            break;
        }
        let attr_name = &tag_body[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            i += 1;
            let v_start = i;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            let slice = &tag_body[v_start..i];
            if i < bytes.len() {
                i += 1;
            }
            slice
        } else {
            let v_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            &tag_body[v_start..i]
        };
        if attr_name.eq_ignore_ascii_case(wanted) {
            return Some(val.to_owned());
        }
    }
    None
}

fn parse_icon_size(sizes: &str) -> Option<u32> {
    sizes
        .split_whitespace()
        .filter_map(|token| {
            let (w, _) = token.split_once(['x', 'X'])?;
            w.parse::<u32>().ok()
        })
        .max()
}

fn collapse_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_html_entities(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((prefix, tail)) = rest.split_once('&') {
        output.push_str(prefix);
        rest = tail;
        let Some(end) = tail
            .as_bytes()
            .iter()
            .take(16)
            .position(|byte| *byte == b';')
        else {
            output.push('&');
            continue;
        };
        let entity = &tail[..end];
        if entity.contains('&') {
            output.push('&');
            continue;
        }
        rest = &tail[end + 1..];
        match entity {
            "amp" => output.push('&'),
            "lt" => output.push('<'),
            "gt" => output.push('>'),
            "quot" => output.push('"'),
            "apos" | "#39" => output.push('\''),
            "nbsp" => output.push(' '),
            "mdash" => output.push('—'),
            "ndash" => output.push('–'),
            e if e.starts_with('#') => {
                let code = e[1..]
                    .strip_prefix(['x', 'X'])
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| e[1..].parse::<u32>().ok())
                    .and_then(char::from_u32);
                if let Some(c) = code {
                    output.push(c);
                } else {
                    output.push('&');
                    output.push_str(entity);
                    output.push(';');
                }
            }
            _ => {
                output.push('&');
                output.push_str(entity);
                output.push(';');
            }
        }
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use ureq::{
        Body, SendBody,
        http::{Request, Response},
        middleware::MiddlewareNext,
    };

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        writer.add_text("https://example.com/page", None).unwrap();
        let database = Connection::open(&path).unwrap();
        database.execute("UPDATE item SET kind='link', title='https://example.com/page', searchText='https://example.com/page'", []).unwrap();
        (dir, path, database)
    }

    #[test]
    fn parses_declared_charset_base_and_title_boundaries() {
        let page = Url::parse("https://example.com/").unwrap();
        let (bytes, _, _) = encoding_rs::GBK.encode(
            r#"<meta charset=gbk><script>'<title>忽略</title>'</script>
            <title>中文 & 原文 &amp; 标题</title><base href='https://other.example/'>
            <link rel=icon href='relative.png'><link rel=icon href='https://example.com/a.svg'>"#,
        );
        let parsed = parse_link_head_metadata(&bytes, &page);
        assert_eq!(parsed.title.as_deref(), Some("中文 & 原文 & 标题"));
        assert_eq!(parsed.icon_urls, vec![page.join("favicon.ico").unwrap()]);
        let title = "👩‍💻".repeat(201);
        let html = format!("<title>{title}</title>");
        assert_eq!(
            parse_link_head_metadata(html.as_bytes(), &page).title,
            Some("👩‍💻".repeat(200))
        );
    }

    #[test]
    fn stops_at_split_head_and_limits_images() {
        let bytes = [vec![b' '; 8190], b"</HeAD>body".to_vec()].concat();
        assert_eq!(
            read_response(&bytes[..], Resource::Page).unwrap().len(),
            8197
        );
        assert_eq!(
            read_response(std::io::repeat(0), Resource::Icon)
                .unwrap()
                .len(),
            MAX_RESPONSE_BYTES
        );
    }

    #[test]
    fn respects_preference_and_rechecks_url_in_transaction() {
        let (_dir, path, database) = fixture();
        let writer = DatabaseWriter::open(&path).unwrap();
        for since in [0.0, f64::NAN, f64::INFINITY, f64::MAX] {
            assert!(
                writer
                    .links_needing_metadata(since, &[], 10)
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(
            writer
                .links_needing_metadata(1.0, &[], 0)
                .unwrap()
                .is_empty()
        );
        let item = writer
            .links_needing_metadata(1.0, &[], 1)
            .unwrap()
            .pop()
            .unwrap();
        database
            .execute("UPDATE item SET sourceApp='com.example.ignored'", [])
            .unwrap();
        assert!(
            writer
                .links_needing_metadata(1.0, &["com.example.ignored".into()], 10)
                .unwrap()
                .is_empty()
        );
        database
            .execute(
                "UPDATE item SET searchText='https://example.com/changed'",
                [],
            )
            .unwrap();
        assert!(
            !writer
                .save_link_metadata_if_eligible(
                    &item,
                    1.0,
                    &[],
                    Some("旧标题"),
                    Some(("example.com", &[]))
                )
                .unwrap()
        );
        assert!(writer.site_icon_needs_refresh("example.com").unwrap());
    }

    #[test]
    fn revocation_during_redirect_or_icon_discards_results() {
        for redirect in [true, false] {
            let (_dir, path, database) = fixture();
            let enabled = Arc::new(AtomicBool::new(true));
            let switch = enabled.clone();
            let agent = ureq::Agent::config_builder()
                .middleware(move |request: Request<SendBody>, _: MiddlewareNext| {
                    assert!(switch.load(Ordering::SeqCst));
                    if redirect {
                        switch.store(false, Ordering::SeqCst);
                        return Ok(Response::builder()
                            .status(302)
                            .header("location", "/redirect")
                            .body(Body::builder().data(""))
                            .unwrap());
                    }
                    if request.uri().path() == "/page" {
                        return Ok(Response::builder()
                            .header("content-type", "text/html")
                            .body(Body::builder().data("<title>页面</title>"))
                            .unwrap());
                    }
                    switch.store(false, Ordering::SeqCst);
                    let mut png = Vec::new();
                    image::codecs::png::PngEncoder::new(&mut png)
                        .write_image(&[255; 4], 1, 1, image::ExtendedColorType::Rgba8)
                        .unwrap();
                    Ok(Response::new(Body::builder().data(png)))
                })
                .build()
                .into();
            let outcome = process_link_metadata_batch(&path, 1.0, &[], 10, Some(agent), || {
                enabled.load(Ordering::SeqCst)
            })
            .unwrap();
            assert_eq!(outcome, LinkBatchOutcome::Idle);
            assert!(!enabled.load(Ordering::SeqCst));
            let writes: i64 = database
                .query_row(
                    "SELECT count(linkFetchedAt) + (SELECT count(*) FROM siteIcon) FROM item",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(writes, 0);
        }
    }

    #[test]
    fn offline_retries_and_missing_icon_is_cached() {
        let (_dir, path, database) = fixture();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .middleware(move |request: Request<SendBody>, _: MiddlewareNext| {
                if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Err(ureq::Error::Io(std::io::ErrorKind::NetworkDown.into()));
                }
                if request.uri().path() == "/page" {
                    return Ok(Response::builder()
                        .header("content-type", "text/html; charset=utf-8")
                        .body(Body::builder().data("<title>标题</title>"))
                        .unwrap());
                }
                Ok(Response::builder()
                    .status(404)
                    .body(Body::builder().data(""))
                    .unwrap())
            })
            .build()
            .into();
        let run = || {
            process_link_metadata_batch(&path, 1.0, &[], 10, Some(agent.clone()), || true).unwrap()
        };
        assert_eq!(run(), LinkBatchOutcome::Offline);
        assert_eq!(run(), LinkBatchOutcome::Progressed(1));
        let title: String = database
            .query_row("SELECT title FROM item", [], |row| row.get(0))
            .unwrap();
        assert_eq!(title, "标题");
        database
            .execute(
                "UPDATE item SET linkFetchedAt=NULL, title='自定义', isRenamed=1",
                [],
            )
            .unwrap();
        assert_eq!(run(), LinkBatchOutcome::Progressed(1));
        assert_eq!(run(), LinkBatchOutcome::Idle);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        let title: String = database
            .query_row("SELECT title FROM item", [], |row| row.get(0))
            .unwrap();
        assert_eq!(title, "自定义");
    }

    #[test]
    fn parses_head_title_and_orders_same_host_icons() {
        let html = br#"
        <!doctype html>
        <html>
        <head>
            <title>  Rust &amp; GPUI   Guide  </title>
            <link rel="icon" sizes="32x32" href="/icon-32.png">
            <link rel="apple-touch-icon" sizes="180x180" href="/apple-180.png">
            <link rel="icon" sizes="512x512" href="https://cdn.other-host.example/leak.png">
        </head>
        <body><title>Ignored body title</title></body>
        </html>"#;
        let page = Url::parse("https://docs.example.com/guide/intro").unwrap();
        let meta = parse_link_head_metadata(html, &page);
        assert_eq!(meta.title.as_deref(), Some("Rust & GPUI Guide"));
        let urls: Vec<String> = meta.icon_urls.iter().map(Url::to_string).collect();
        assert_eq!(
            urls,
            vec![
                "https://docs.example.com/apple-180.png",
                "https://docs.example.com/icon-32.png",
                "https://docs.example.com/favicon.ico",
            ],
            "cross-host icon URLs must be rejected (D-37)"
        );
    }
}
