use crate::QUESTION;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use wdrop_domain::{BUILT_IN, category_keys_for_query, category_title, fold_search_text};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Custom {
    pub key: String,
    pub name: String,
    pub description: String,
    pub is_enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub custom: Vec<Custom>,
    disabled: BTreeSet<String>,
    pub renamed: BTreeMap<String, String>,
}

pub fn manual_only(key: &str) -> bool {
    matches!(key, "screenshot_chat" | "screenshot_ui" | "photo")
}

impl Catalog {
    pub fn from_preference(data: Option<&[u8]>) -> Self {
        data.and_then(|data| serde_json::from_slice(data).ok())
            .unwrap_or_default()
    }

    pub fn to_preference(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("category catalog contains only JSON values")
    }

    pub fn name(&self, key: &str, chinese: bool) -> String {
        self.custom
            .iter()
            .find(|category| category.key == key)
            .map(|category| &category.name)
            .or_else(|| self.renamed.get(key))
            .cloned()
            .unwrap_or_else(|| category_title(key, chinese).to_owned())
    }

    pub fn enabled(&self, key: &str) -> bool {
        self.custom
            .iter()
            .find(|category| category.key == key)
            .map_or_else(
                || key == "other" || !self.disabled.contains(key),
                |category| category.is_enabled,
            )
    }

    pub fn toggle(&mut self, key: &str) {
        if let Some(custom) = self.custom.iter_mut().find(|category| category.key == key) {
            custom.is_enabled = !custom.is_enabled;
        } else if key != "other" && !self.disabled.remove(key) {
            self.disabled.insert(key.to_owned());
        }
    }

    pub fn rename_builtin(&mut self, key: &str, new_name: &str) {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            self.renamed.remove(key);
        } else {
            self.renamed.insert(key.to_owned(), trimmed.to_owned());
        }
    }

    pub fn update_custom(&mut self, key: &str, name: &str, description: &str) -> bool {
        let name = name.trim();
        let description = description.trim();
        if name.is_empty() || description.is_empty() {
            return false;
        }
        if let Some(custom) = self.custom.iter_mut().find(|c| c.key == key) {
            custom.name = name.to_owned();
            custom.description = description.to_owned();
            return true;
        }
        false
    }

    pub fn remove_custom(&mut self, key: &str) -> bool {
        let before = self.custom.len();
        self.custom.retain(|category| category.key != key);
        self.custom.len() != before
    }

    pub fn searchable_names(&self) -> BTreeMap<String, Vec<String>> {
        let mut names: BTreeMap<_, _> = BUILT_IN
            .iter()
            .map(|&(key, english, chinese)| {
                (key.to_owned(), vec![english.to_owned(), chinese.to_owned()])
            })
            .collect();
        for (key, name) in self
            .renamed
            .iter()
            .chain(self.custom.iter().map(|item| (&item.key, &item.name)))
        {
            names.entry(key.clone()).or_default().push(name.clone());
        }
        names
    }

    pub fn selectable(&self) -> Vec<String> {
        BUILT_IN
            .iter()
            .map(|&(key, _, _)| key)
            .filter(|&key| key != "other" && self.enabled(key))
            .chain(
                self.custom
                    .iter()
                    .filter(|category| category.is_enabled)
                    .map(|category| category.key.as_str()),
            )
            .chain(["other"])
            .map(str::to_owned)
            .collect()
    }

    pub fn can_add(&self) -> bool {
        BUILT_IN.len() + self.custom.len() < 255
    }

    pub fn add(&mut self, name: &str, description: &str, source: &str) -> Option<String> {
        if !self.can_add() || name.trim().is_empty() || description.trim().is_empty() {
            return None;
        }
        let words = source
            .split(|character: char| !character.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .take(4)
            .collect::<Vec<_>>();
        let base = if words.is_empty() {
            "custom_category".to_owned()
        } else {
            format!("custom_{}", words.join("_").to_ascii_lowercase())
        };
        let mut key = base.clone();
        let mut suffix = 2;
        while BUILT_IN.iter().any(|&(k, _, _)| k == key)
            || self.custom.iter().any(|category| category.key == key)
        {
            key = format!("{base}_{suffix}");
            suffix += 1;
        }
        self.custom.push(Custom {
            key: key.clone(),
            name: name.trim().into(),
            description: description.trim().into(),
            is_enabled: true,
        });
        Some(key)
    }

    pub fn automatic(&self) -> Vec<(String, String)> {
        self.selectable()
            .into_iter()
            .filter(|key| !manual_only(key))
            .map(|key| {
                let description = match key.as_str() {
                    "invoice_receipt" => "Invoice, receipt, bill or payment record",
                    "contract_legal" => "Contract, agreement, terms or other legal document",
                    "id_document" => {
                        "ID card, passport, license, certificate or other identity document"
                    }
                    "resume" => "Résumé, CV or personal profile",
                    "report_doc" => {
                        "Report, proposal, specification, analysis or other work document"
                    }
                    "meeting_notes" => "Meeting notes, minutes or to-do list",
                    "presentation_deck" => "Presentation slides or pitch deck",
                    "paper_book" => {
                        "Academic paper, e-book, manual or long reading material"
                    }
                    "data_table" => "Spreadsheet, CSV, dataset or structured data export",
                    "source_code" => "Source code, script or code snippet",
                    "log_error" => {
                        "Log output, stack trace, terminal output or error message, including screenshots of errors"
                    }
                    "config_command" => {
                        "Configuration file, environment settings or shell command"
                    }
                    "design_asset" => {
                        "Icon, logo, illustration, mockup or design source file"
                    }
                    "article_link" => {
                        "Article, blog post, news or documentation page"
                    }
                    "media" => "Video, music, podcast or link to media content",
                    "shopping" => "Product page, order, shipping or shopping information",
                    "travel" => "Ticket, booking, itinerary or map location",
                    "contact_address" => {
                        "Phone number, email address, postal address or contact card"
                    }
                    "software" => "App, installer or software download",
                    "other" => "Anything that does not fit the other categories",
                    _ => self
                        .custom
                        .iter()
                        .find(|category| category.key == key)
                        .map_or(key.as_str(), |category| category.description.as_str()),
                }
                .to_owned();
                (key, description)
            })
            .collect()
    }

    /// Computes the fixed per-request prompt token overhead for `ClassificationPlan`.
    pub fn plan_token_overhead(&self) -> usize {
        100 + estimate_tokens(QUESTION)
            + self
                .automatic()
                .iter()
                .map(|(key, description)| estimate_tokens(&format!("{key}{description}")) + 8)
                .sum::<usize>()
    }

    /// Builds search-term -> category-key mappings across built-in, renamed, and custom categories
    /// using Unicode case/diacritic folding (`fold_search_text`).
    pub fn category_keys_for_query(&self, query: &str) -> BTreeMap<String, Vec<String>> {
        if query.trim().is_empty() {
            return BTreeMap::new();
        }
        let mut matches = category_keys_for_query(query);
        for term in query.split_whitespace() {
            let needle = fold_search_text(term);
            if needle.is_empty() {
                continue;
            }
            for (key, name) in self
                .renamed
                .iter()
                .chain(self.custom.iter().map(|c| (&c.key, &c.name)))
            {
                if fold_search_text(name).contains(&needle) {
                    let keys = matches.entry(term.to_owned()).or_default();
                    if !keys.contains(key) {
                        keys.push(key.clone());
                    }
                }
            }
        }
        matches
    }
}

pub fn estimate_tokens(text: &str) -> usize {
    let ascii = text.bytes().filter(u8::is_ascii).count();
    ascii.div_ceil(4) + text.chars().count() - ascii
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_round_trips_mutations_and_folded_query_matches() {
        let mut catalog: Catalog = serde_json::from_value(json!({
            "custom":[{"key":"custom_demo","name":"食谱","description":"Cooking recipes","isEnabled":true}],
            "disabled":["media"],"renamed":{"resume":"Curriculum Vitae"}
        }))
        .unwrap();
        assert_eq!(catalog.name("resume", true), "Curriculum Vitae");
        let names = catalog.searchable_names();
        assert_eq!(names["resume"], ["Résumés", "简历", "Curriculum Vitae"]);
        assert_eq!(names["custom_demo"], ["食谱"]);
        assert_eq!(catalog.name("custom_demo", false), "食谱");
        assert!(catalog.selectable().contains(&"photo".to_string()));
        assert!(!catalog.automatic().iter().any(|(key, _)| key == "media"));

        // Folded search matches custom and renamed categories
        let m = catalog.category_keys_for_query("食谱 curriculum");
        assert_eq!(m["食谱"], ["custom_demo"]);
        assert_eq!(m["curriculum"], ["resume"]);

        // "other" is always enabled
        catalog.toggle("other");
        assert!(catalog.enabled("other"));

        // Blank rejection
        assert!(catalog.add("   ", "desc", "src").is_none());
        assert!(catalog.add("name", "  ", "src").is_none());

        // CJK fallback key generation
        assert_eq!(
            catalog.add("旅行计划", "Trips", "旅行").as_deref(),
            Some("custom_category")
        );
        assert_eq!(
            catalog.add("Second", "New examples", "demo").as_deref(),
            Some("custom_demo_2")
        );
        assert!(catalog.update_custom("custom_demo", "美食食谱", "Recipes and menus"));
        assert_eq!(catalog.name("custom_demo", false), "美食食谱");
        assert!(catalog.remove_custom("custom_demo_2"));

        catalog.rename_builtin("resume", "");
        assert!(!catalog.renamed.contains_key("resume"));

        assert_eq!(
            Catalog::from_preference(Some(&catalog.to_preference())),
            catalog
        );
    }
}
