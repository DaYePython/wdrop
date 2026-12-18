use super::{Platform, Pref};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use wdrop_domain::{BUILT_IN, category_title};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Custom {
    pub key: String,
    pub name: String,
    pub description: String,
    pub is_enabled: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Catalog {
    pub custom: Vec<Custom>,
    disabled: BTreeSet<String>,
    pub renamed: BTreeMap<String, String>,
}

pub(super) fn manual_only(key: &str) -> bool {
    matches!(key, "screenshot_chat" | "screenshot_ui" | "photo")
}

impl Catalog {
    pub fn load() -> Self {
        Platform::preference_data(Pref::CLASSIFICATION_CATEGORIES)
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let data = serde_json::to_vec(self).expect("category catalog contains only JSON values");
        Platform::set_preference_data(Pref::CLASSIFICATION_CATEGORIES, &data);
    }

    pub fn name(&self, key: &str, chinese: bool) -> String {
        self.custom
            .iter()
            .find(|c| c.key == key)
            .map(|c| &c.name)
            .or_else(|| self.renamed.get(key))
            .cloned()
            .unwrap_or_else(|| category_title(key, chinese).to_owned())
    }

    pub fn enabled(&self, key: &str) -> bool {
        self.custom.iter().find(|c| c.key == key).map_or_else(
            || key == "other" || !self.disabled.contains(key),
            |c| c.is_enabled,
        )
    }

    pub fn toggle(&mut self, key: &str) {
        if let Some(custom) = self.custom.iter_mut().find(|c| c.key == key) {
            custom.is_enabled = !custom.is_enabled;
        } else if key != "other" && !self.disabled.remove(key) {
            self.disabled.insert(key.to_owned());
        }
    }

    pub fn selectable(&self) -> Vec<String> {
        BUILT_IN
            .iter()
            .map(|&(key, _, _)| key)
            .filter(|&key| key != "other" && self.enabled(key))
            .chain(
                self.custom
                    .iter()
                    .filter(|c| c.is_enabled)
                    .map(|c| c.key.as_str()),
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
            .split(|c: char| !c.is_ascii_alphanumeric())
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
        while self.custom.iter().any(|c| c.key == key) {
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
        // The decision service uses the English definitions from Classification/Categories.swift.
        self.selectable().into_iter().filter(|key| !manual_only(key)).map(|key| {
            let description = match key.as_str() {
                "invoice_receipt" => "Invoice, receipt, bill or payment record",
                "contract_legal" => "Contract, agreement, terms or other legal document",
                "id_document" => "ID card, passport, license, certificate or other identity document",
                "resume" => "Résumé, CV or personal profile",
                "report_doc" => "Report, proposal, specification, analysis or other work document",
                "meeting_notes" => "Meeting notes, minutes or to-do list",
                "presentation_deck" => "Presentation slides or pitch deck",
                "paper_book" => "Academic paper, e-book, manual or long reading material",
                "data_table" => "Spreadsheet, CSV, dataset or structured data export",
                "source_code" => "Source code, script or code snippet",
                "log_error" => "Log output, stack trace, terminal output or error message, including screenshots of errors",
                "config_command" => "Configuration file, environment settings or shell command",
                "design_asset" => "Icon, logo, illustration, mockup or design source file",
                "article_link" => "Article, blog post, news or documentation page",
                "media" => "Video, music, podcast or link to media content",
                "shopping" => "Product page, order, shipping or shopping information",
                "travel" => "Ticket, booking, itinerary or map location",
                "contact_address" => "Phone number, email address, postal address or contact card",
                "software" => "App, installer or software download",
                "other" => "Anything that does not fit the other categories",
                _ => self.custom.iter().find(|c| c.key == key).map_or(key.as_str(), |c| c.description.as_str()),
            }.to_owned();
            (key, description)
        }).collect()
    }
}
