use crate::search_highlight::fold;
use std::collections::BTreeMap;

// CategoryName.builtInTitle and the category.* entries in Localizable.xcstrings.
pub const BUILT_IN: &[(&str, &str, &str)] = &[
    ("invoice_receipt", "Invoices & Receipts", "发票票据"),
    ("contract_legal", "Contracts & Legal", "合同协议"),
    ("id_document", "IDs & Certificates", "证件"),
    ("resume", "Résumés", "简历"),
    ("report_doc", "Reports & Docs", "报告文档"),
    ("meeting_notes", "Meeting Notes", "会议纪要"),
    ("presentation_deck", "Slides", "演示稿"),
    ("paper_book", "Papers & Books", "论文书籍"),
    ("data_table", "Data", "数据表格"),
    ("source_code", "Code", "代码"),
    ("log_error", "Logs & Errors", "日志报错"),
    ("config_command", "Config & Commands", "配置命令"),
    ("screenshot_chat", "Chat Screenshots", "聊天截图"),
    ("screenshot_ui", "UI Screenshots", "界面截图"),
    ("design_asset", "Design Assets", "设计素材"),
    ("photo", "Photos", "照片"),
    ("article_link", "Articles", "文章资讯"),
    ("media", "Media", "影音"),
    ("shopping", "Shopping", "购物"),
    ("travel", "Travel", "出行"),
    ("contact_address", "Contacts", "联系方式"),
    ("software", "Software", "软件安装"),
    ("other", "Other", "其他"),
];

pub fn category_title(key: &str, chinese: bool) -> &str {
    BUILT_IN
        .iter()
        .find(|&&(id, _, _)| id == key)
        .map(|&(_, en, zh)| if chinese { zh } else { en })
        .unwrap_or(key)
}

/// Preserve the original term as the key. ItemQuery uses it to replace that
/// term's text-only constraint with a text-or-category constraint.
pub fn category_keys_for_query(query: &str) -> BTreeMap<String, Vec<String>> {
    let mut matches = BTreeMap::new();
    for term in query.split_whitespace() {
        let needle = fold(term);
        let keys: Vec<_> = BUILT_IN
            .iter()
            .filter(|&&(_, en, zh)| fold(en).contains(&needle) || zh.contains(&needle))
            .map(|&(id, _, _)| id.to_owned())
            .collect();
        if !keys.is_empty() {
            matches.insert(term.to_owned(), keys);
        }
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_unknown_keys_use_the_same_fallback_as_swift() {
        assert_eq!(category_title("data_table", false), "Data");
        assert_eq!(category_title("data_table", true), "数据表格");
        assert_eq!(category_title("custom_2026", true), "custom_2026");
    }

    #[test]
    fn each_original_term_matches_both_languages_independent_of_display_language() {
        let keys = category_keys_for_query("发票\u{3000}INVOICES  截图\tQ4 发票");
        assert_eq!(keys["发票"], ["invoice_receipt"]);
        assert_eq!(keys["INVOICES"], ["invoice_receipt"]);
        assert_eq!(keys["截图"], ["screenshot_chat", "screenshot_ui"]);
        assert_eq!(keys.len(), 3);
        assert_eq!(
            category_keys_for_query("RE\u{301}SUMÉ")["RE\u{301}SUMÉ"],
            ["resume"]
        );
        assert!(category_keys_for_query("invoice_receipt resume").is_empty());
    }
}
