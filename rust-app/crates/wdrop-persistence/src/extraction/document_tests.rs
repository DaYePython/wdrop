use super::{DEFAULT_EXCERPT_LIMIT, extract_local_file_text};
use lopdf::{Document, Object, Stream, dictionary};
use std::io::{Cursor, Write};

fn excerpt(name: &str, bytes: impl AsRef<[u8]>, limit: usize) -> Option<String> {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("blob");
    std::fs::write(&path, bytes).unwrap();
    extract_local_file_text(&path, name, limit)
}

#[test]
fn text_decodes_boms_gbk_and_partial_characters() {
    assert_eq!(
        excerpt("a.TXT", "汉".repeat(6000), 5).unwrap(),
        "汉汉汉汉汉"
    );
    assert_eq!(excerpt("a.txt", [0xff, 0xfe, 0x2d, 0x4e], 1).unwrap(), "中");
    assert_eq!(excerpt("a.txt", [0xfe, 0xff, 0x4e, 0x2d], 1).unwrap(), "中");
    assert_eq!(
        excerpt("a.txt", [0xd6, 0xd0, 0xce, 0xc4], 10).unwrap(),
        "中文"
    );
    assert_eq!(excerpt("a.txt", "\u{feff}👩‍💻好", 1).unwrap(), "👩‍💻");
    assert_eq!(
        excerpt("a.log", " a \t b\r\n\n c ", usize::MAX).unwrap(),
        "a b\nc"
    );
    assert_eq!(
        excerpt("a.md", "日志报错 ".repeat(1000), 100)
            .unwrap()
            .chars()
            .count(),
        99
    );
}

#[test]
fn html_decodes_entities_once_and_ignores_raw_scripts() {
    let html = "<head><title>隐藏</title></head><script>if(a<b) x()</script><p title='>'>会&#x8bae;&nbsp;&amp;lt;</p><!--注释--><div>正文</div>";
    assert_eq!(excerpt("a.html", html, 100).unwrap(), "会议 &lt;\n正文");
}

#[test]
fn rtf_handles_scoped_fallback_surrogates_and_ansi() {
    let rtf = br"{\rtf1\ansi\ansicpg1252{\fonttbl Times;}{\*\private skip}{\uc2\u20013\'d6\'d0}\u-10179?\u-8704?\par caf\'e9}";
    assert_eq!(excerpt("a.rtf", rtf, 100).unwrap(), "中😀\ncafé");
    assert_eq!(
        excerpt("a.rtf", br"{\rtf1\ansicpg936 \'d6\'d0}", 1).unwrap(),
        "中"
    );
}

fn docx(xml: &str) -> Vec<u8> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive.start_file("word/document.xml", options).unwrap();
    archive.write_all(xml.as_bytes()).unwrap();
    archive.finish().unwrap().into_inner()
}

#[test]
fn docx_reads_only_body_text_and_checks_xml_size() {
    let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:instrText>隐藏</w:instrText><w:t>合</w:t><w:t>同&amp;&#x7532;</w:t><w:tab/><w:t>乙</w:t></w:r></w:p><w:p><w:r><w:t>正文</w:t></w:r></w:p></w:body></w:document>"#;
    assert_eq!(
        excerpt("a.docx", docx(xml), 100).unwrap(),
        "合同&甲 乙\n正文"
    );
    assert_eq!(excerpt("a.docx", docx(&xml[..xml.len() - 1]), 10), None);
    assert_eq!(
        excerpt(
            "a.docx",
            docx(&format!("{xml}{}", " ".repeat(16 * 1024 * 1024))),
            20
        ),
        None
    );
}

#[test]
fn pdf_follows_page_order_including_blank_pages() {
    let mut document = Document::with_version("1.5");
    let pages = document.new_object_id();
    let font = document.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding"
    });
    let mut kids = Vec::new();
    for text in ["excluded", "third", "", "first"] {
        let stream = format!("BT /F1 12 Tf ({text}) Tj ET");
        let contents = document.add_object(Stream::new(dictionary! {}, stream.into_bytes()));
        let page = document.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => contents,
            "Resources" => dictionary! {"Font" => dictionary! {"F1" => font}},
        });
        kids.push(Object::Reference(page));
    }
    kids.reverse();
    document.objects.insert(
        pages,
        dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => 4,
            "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()]
        }
        .into(),
    );
    document.add_object(dictionary! {"Type" => "Page", "Parent" => pages});
    let catalog = document.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages});
    document.trailer.set("Root", catalog);
    document.compress();
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("test.pdf");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(super::pdf_page_count(&path), Some(4));
    std::fs::write(&path, b"%PDF-1.5\n/Type /Page").unwrap();
    assert_eq!(super::pdf_page_count(&path), None);
    assert_eq!(
        excerpt("a.pdf", bytes, DEFAULT_EXCERPT_LIMIT).unwrap(),
        "first\nthird"
    );
}

#[test]
fn invalid_empty_oversized_and_unsupported_inputs_return_none() {
    for (name, input) in [
        ("a.txt", " \n"),
        ("a.txt", "text\0binary"),
        ("a.png", "text"),
        ("a.rtf", r"{\rtf1 partial"),
        ("a.rtf", r"{\rtf1\bin999 data}"),
        ("a.pdf", "%PDF-1.4\nstream\nBT (fake) Tj ET\nendstream"),
        ("a.docx", "PK"),
        ("a.html", "<script>hidden</script>"),
    ] {
        assert_eq!(excerpt(name, input, 100), None, "{name}");
    }
    assert_eq!(excerpt("a.txt", "test", 0), None);
    assert_eq!(excerpt("a.html", "x".repeat(2 * 1024 * 1024 + 1), 10), None);
}
