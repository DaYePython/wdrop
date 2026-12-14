use crate::{DatabaseReader, ItemSummary, PersistenceError};
use rusqlite::{OptionalExtension, params};

impl DatabaseReader {
    /// Local-only text for the selected file or image. Keep OCR out of the
    /// clipboard payload, classification excerpt and scrolling card summaries.
    pub fn extracted_preview(
        &self,
        item: &ItemSummary,
    ) -> Result<Option<String>, PersistenceError> {
        if item.is_sensitive || item.is_stack {
            return Ok(None);
        }
        let text = if item.kind == "image" {
            if !self.query_schema.has_item_column("recognizedText") {
                return Ok(None);
            }
            let id = item.id.ok_or(PersistenceError::ItemUnavailable)?;
            self.connection.query_row(
                "SELECT recognizedText FROM item WHERE rowID=? AND id=? AND isSensitive=0 AND kind='image'",
                params![item.row_id, id.as_bytes()],
                |row| row.get::<_, Option<String>>(0),
            ).optional()?.ok_or(PersistenceError::ItemUnavailable)?
        } else if item.is_file {
            // Swift stores the original path on the first line of searchText.
            self.item_preview(item)?
                .split_once('\n')
                .map(|(_, body)| body.to_owned())
        } else {
            None
        };
        Ok(text.filter(|s| !s.is_empty()))
    }
}
