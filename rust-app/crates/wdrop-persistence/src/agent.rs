use crate::query::{agent_visibility_condition, agent_visibility_condition_including_parent};
use crate::reader::QuerySchema;
use crate::{
    CollectionSummary, DatabaseWriter, ItemQuery, ItemQueryPage, PersistenceError, Representation,
};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params, types::ValueRef};
use serde::de::DeserializeOwned;
use serde_json::Value;
use uuid::Uuid;
use wdrop_domain::{
    AgentActivityEntry, AgentActivityItem, AgentActivityItemStatus, AgentActivityRecord,
    AgentClientAccess, AgentClientRecord, AgentDecision, AgentVisibility, Item, Zone,
    contains_sensitive_content,
};

impl DatabaseWriter {
    pub fn query_items(&self, query: &ItemQuery) -> Result<ItemQueryPage, PersistenceError> {
        crate::reader::register_query_functions(&self.connection)?;
        let schema = QuerySchema::inspect(&self.connection)?;
        crate::query::query_items(&self.connection, &schema, query)
    }

    pub fn agent_search(&self, query: &ItemQuery) -> Result<ItemQueryPage, PersistenceError> {
        self.query_items(query)
    }

    pub fn agent_item(
        &self,
        id: Uuid,
        visibility: &AgentVisibility,
    ) -> Result<Option<Item>, PersistenceError> {
        let (condition, arguments) =
            agent_visibility_condition_including_parent("item", visibility);
        let mut statement = self
            .connection
            .prepare(&format!("SELECT * FROM item WHERE id = ? AND {condition}"))?;
        let mut values = vec![rusqlite::types::Value::Blob(id.as_bytes().to_vec())];
        values.extend(arguments);
        let mut rows = statement.query(rusqlite::params_from_iter(values))?;
        Ok(rows.next()?.map(read_item).transpose()?)
    }

    pub fn agent_item_unrestricted(&self, id: Uuid) -> Result<Option<Item>, PersistenceError> {
        let mut statement = self
            .connection
            .prepare("SELECT * FROM item WHERE id = ? AND deletedAt IS NULL AND isSensitive = 0")?;
        let mut rows = statement.query([id.as_bytes()])?;
        Ok(rows.next()?.map(read_item).transpose()?)
    }

    pub fn agent_stack_members(&self, parent_row_id: i64) -> Result<Vec<Item>, PersistenceError> {
        let mut statement = self.connection.prepare(
            "SELECT * FROM item WHERE parentRowID = ? AND deletedAt IS NULL ORDER BY rowID",
        )?;
        let members = statement
            .query_map([parent_row_id], read_item)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(members)
    }

    pub fn agent_full_text(&self, item: &Item) -> Result<Option<String>, PersistenceError> {
        if item.is_stack || item.kind == wdrop_domain::ItemKind::Image {
            return Ok(None);
        }
        if !item.is_file()
            && matches!(
                item.kind,
                wdrop_domain::ItemKind::Text | wdrop_domain::ItemKind::RichText
            )
        {
            let text: Option<Vec<u8>> = self
                .connection
                .query_row(
                    "SELECT data FROM representation
                     WHERE itemRowID = (SELECT rowID FROM item WHERE id = ?)
                       AND type = 'public.utf8-plain-text'
                     ORDER BY itemIndex, position LIMIT 1",
                    [item.id.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(text) = text
                && let Ok(text) = String::from_utf8(text)
            {
                return Ok(Some(text));
            }
        }
        Ok(wdrop_domain::item_excerpt(&item.search_text, item.is_file()).map(str::to_owned))
    }

    pub fn agent_display_size(
        &self,
        row_id: Option<i64>,
        byte_size: Option<i64>,
    ) -> Result<i64, PersistenceError> {
        if let Some(size) = byte_size {
            return Ok(size);
        }
        let Some(row_id) = row_id else {
            return Ok(0);
        };
        let size: i64 = self.connection.query_row(
            "SELECT COALESCE(
                (SELECT totalBytes FROM itemRepSize WHERE itemRowID = ?1),
                (SELECT SUM(length(data)) FROM representation WHERE itemRowID = ?1),
                0
            )",
            [row_id],
            |row| row.get(0),
        )?;
        Ok(size)
    }

    pub fn agent_file_path(&self, item: &Item) -> Result<std::path::PathBuf, PersistenceError> {
        crate::DatabaseReader::preview_file_path(
            &self.connection,
            self.root(),
            item.row_id.ok_or(PersistenceError::AgentFileUnavailable)?,
        )
    }

    pub fn agent_export_copy(
        &self,
        item: &Item,
        image: Option<(&str, &[u8])>,
    ) -> Result<(tempfile::TempDir, std::path::PathBuf), PersistenceError> {
        let _guard = self.file_operation_guard()?;
        let mut name = image
            .map_or(item.title.as_str(), |(name, _)| name)
            .replace(['/', '\\', ':'], "-");
        if image.is_none()
            && item.is_renamed
            && let Some(original) = item
                .original_path
                .as_ref()
                .or(item.last_known_path.as_ref())
            && let Some(extension) = std::path::Path::new(original)
                .extension()
                .and_then(|value| value.to_str())
            && !extension.is_empty()
            && !name
                .to_lowercase()
                .ends_with(&format!(".{}", extension.to_lowercase()))
        {
            name.push('.');
            name.push_str(extension);
        }
        let (directory, destination) =
            crate::files::export_destination(&self.root().join("outbox"), &name)?;
        if let Some((_, bytes)) = image {
            std::fs::write(&destination, bytes)?;
        } else {
            let hash = item
                .blob_hash
                .as_deref()
                .ok_or(PersistenceError::AgentFileUnavailable)?;
            crate::content::copy(&crate::content::blob_path(self.root(), hash)?, &destination)?;
        }
        Ok((directory, destination))
    }

    pub fn agent_image_data(
        &self,
        id: Uuid,
    ) -> Result<Option<(Vec<u8>, String)>, PersistenceError> {
        self.connection
            .query_row(
                "SELECT r.data, r.type FROM representation r
                 JOIN item ON item.rowID = r.itemRowID
                 WHERE item.id = ? AND r.type IN (
                    'public.png','public.tiff','public.jpeg','public.heic',
                    'public.gif','com.compuserve.gif',
                    'public.bmp','com.microsoft.bmp',
                    'public.webp','org.webmproject.webp',
                    'public.svg-image'
                 )
                 ORDER BY r.itemIndex, r.position LIMIT 1",
                [id.as_bytes()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn agent_collections(
        &self,
        visibility: &AgentVisibility,
    ) -> Result<Vec<CollectionSummary>, PersistenceError> {
        let mut scoped = visibility.clone();
        scoped.zones = Some([Zone::Library].into_iter().collect());
        let (condition, arguments) = agent_visibility_condition("item", &scoped);
        let sql = format!(
            "SELECT c.id, c.name, COUNT(item.rowID)
             FROM itemCollection c
             LEFT JOIN collectionItem link ON link.collectionRowID = c.rowID
             LEFT JOIN item ON item.rowID = link.itemRowID
                AND item.zone = 'library' AND item.parentRowID IS NULL AND {condition}
             GROUP BY c.rowID ORDER BY c.rowID"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query(rusqlite::params_from_iter(arguments))?;
        let mut collections = Vec::new();
        while let Some(row) = rows.next()? {
            let id = Uuid::from_bytes(row.get(0)?);
            if visibility.excluded_collections.contains(&id) {
                continue;
            }
            let count: i64 = row.get(2)?;
            collections.push(CollectionSummary {
                id,
                name: row.get(1)?,
                item_count: u64::try_from(count).unwrap_or(0),
            });
        }
        Ok(collections)
    }

    pub fn agent_client(&self, key: &str) -> Result<Option<AgentClientRecord>, PersistenceError> {
        agent_client(&self.connection, key)
    }

    pub fn agent_clients(&self) -> Result<Vec<AgentClientRecord>, PersistenceError> {
        let mut statement = self
            .connection
            .prepare("SELECT * FROM agentClient ORDER BY lastCallAt DESC, clientKey")?;
        Ok(statement
            .query_map([], read_agent_client)?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn note_agent_call(
        &self,
        incoming: &AgentClientRecord,
    ) -> Result<AgentClientRecord, PersistenceError> {
        let tx = self.transaction()?;
        if let Some(mut existing) = agent_client(&tx, &incoming.client_key)? {
            if incoming.last_call_at > existing.last_call_at {
                existing.last_call_at = incoming.last_call_at;
                tx.execute(
                    "UPDATE agentClient SET lastCallAt = ? WHERE clientKey = ?",
                    params![timestamp(existing.last_call_at), existing.client_key],
                )?;
            }
            tx.commit()?;
            return Ok(existing);
        }
        tx.execute(
            "INSERT INTO agentClient
                (clientKey, displayName, signingIdentifier, executablePath, decision, access,
                 firstSeenAt, lastCallAt)
             VALUES (?1,?2,?3,?4,NULL,NULL,?5,?6)",
            params![
                incoming.client_key,
                incoming.display_name,
                incoming.signing_identifier,
                incoming.executable_path,
                timestamp(incoming.first_seen_at),
                timestamp(incoming.last_call_at)
            ],
        )?;
        tx.commit()?;
        Ok(incoming.clone())
    }

    pub fn set_agent_decision(
        &self,
        decision: AgentDecision,
        key: &str,
    ) -> Result<(), PersistenceError> {
        self.connection.execute(
            "UPDATE agentClient SET decision = ? WHERE clientKey = ?",
            params![decision.as_db_value(), key],
        )?;
        Ok(())
    }

    pub fn decide_pending_agent(
        &self,
        decision: AgentDecision,
        key: &str,
    ) -> Result<(), PersistenceError> {
        self.connection.execute(
            "UPDATE agentClient SET decision = ? WHERE clientKey = ? AND decision IS NULL",
            params![decision.as_db_value(), key],
        )?;
        Ok(())
    }

    pub fn update_agent_access(
        &self,
        key: &str,
        update: impl FnOnce(&mut AgentClientAccess),
    ) -> Result<(), PersistenceError> {
        let Some(mut record) = self.agent_client(key)? else {
            return Ok(());
        };
        let mut access = record.access.clone().unwrap_or_default();
        update(&mut access);
        record.access = (access != AgentClientAccess::default()).then_some(access);
        let value = record
            .access
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        self.connection.execute(
            "UPDATE agentClient SET access = ? WHERE clientKey = ?",
            params![value, key],
        )?;
        Ok(())
    }

    pub fn record_agent_activity(
        &self,
        activity: &AgentActivityRecord,
    ) -> Result<(), PersistenceError> {
        let tx = self.transaction()?;
        insert_activity(&tx, activity)?;
        prune_agent_activity(&tx, activity.occurred_at)?;
        tx.commit()?;
        Ok(())
    }

    pub fn clear_agent_activity(&self) -> Result<(), PersistenceError> {
        self.connection.execute("DELETE FROM agentActivity", [])?;
        Ok(())
    }

    pub fn recent_agent_activity(
        &self,
        limit: usize,
    ) -> Result<Vec<AgentActivityEntry>, PersistenceError> {
        agent_activity_entries(&self.connection, limit)
    }

    pub fn item_for_agent_activity(&self, id: Uuid) -> Result<Option<Item>, PersistenceError> {
        let snapshot = self.connection.unchecked_transaction()?;
        let statuses = activity_targets(&snapshot, &[id])?;
        if !matches!(
            statuses.get(&id),
            Some(AgentActivityItemStatus::Available(_))
        ) {
            return Ok(None);
        }
        let item = snapshot
            .query_row(
                "SELECT * FROM item WHERE id = ? AND deletedAt IS NULL",
                [id.as_bytes()],
                read_item,
            )
            .optional()?;
        snapshot.commit()?;
        Ok(item)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn agent_add_content(
        &self,
        formats: &[Representation],
        source_app: &str,
        source_app_name: &str,
        title: Option<&str>,
        link_handled: bool,
        client_key: &str,
        client_name: &str,
        tool: &str,
        session_allowed: bool,
        verify: impl Fn(Option<&AgentClientAccess>) -> Result<(), PersistenceError>,
    ) -> Result<(Uuid, bool), PersistenceError> {
        let tx = self.transaction()?;
        let access = require_grant_with_access(&tx, client_key, session_allowed)?;
        verify(access.as_ref())?;
        let entry = crate::representations::Entry::new(formats)
            .ok_or(PersistenceError::AgentInvalidArgument)?;
        let capture = crate::writer::Capture::new(Some(source_app), Some(source_app_name));
        let row = entry.insert(&tx, Zone::Shelf, capture)?;
        let mut sensitive = entry.sensitive;
        if let Some(title) = title.map(str::trim).filter(|title| !title.is_empty()) {
            sensitive |= contains_sensitive_content(title);
            let title: String = unicode_segmentation::UnicodeSegmentation::graphemes(title, true)
                .take(200)
                .collect();
            tx.execute(
                "UPDATE item SET title = ?, isRenamed = 1, isSensitive = ? WHERE rowID = ?",
                params![title, sensitive, row],
            )?;
        }
        if link_handled {
            tx.execute(
                "UPDATE item SET linkFetchedAt = createdAt WHERE rowID = ? AND kind = 'link'",
                [row],
            )?;
        }
        let now = now_seconds();
        insert_activity(
            &tx,
            &AgentActivityRecord {
                row_id: None,
                client_key: client_key.into(),
                client_name: Some(client_name.into()),
                occurred_at: now,
                tool: tool.into(),
                outcome: "ok".into(),
                item_ids: vec![capture.id],
            },
        )?;
        prune_agent_activity(&tx, now)?;
        let latest_access = require_grant_with_access(&tx, client_key, session_allowed)?;
        verify(latest_access.as_ref())?;
        tx.commit()?;
        Ok((capture.id, sensitive))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn agent_set_category(
        &self,
        id: Uuid,
        visibility: &AgentVisibility,
        category: &str,
        client_key: &str,
        client_name: &str,
        session_allowed: bool,
        verify: impl Fn(Option<&AgentClientAccess>) -> Result<AgentVisibility, PersistenceError>,
    ) -> Result<(), PersistenceError> {
        let tx = self.transaction()?;
        let access = require_grant_with_access(&tx, client_key, session_allowed)?;
        let current = verify(access.as_ref())?;
        if current != *visibility {
            return Err(PersistenceError::AgentZoneNotAllowed);
        }
        let Some(item) = self.agent_item(id, &current)? else {
            let unrestricted = AgentVisibility {
                zones: None,
                clipboard_since: None,
                ..current
            };
            return Err(if self.agent_item(id, &unrestricted)?.is_some() {
                PersistenceError::AgentZoneNotAllowed
            } else {
                PersistenceError::AgentNotFound
            });
        };
        let source: Option<String> = tx.query_row(
            "SELECT categorySource FROM item WHERE id = ?",
            [item.id.as_bytes()],
            |row| row.get(0),
        )?;
        if source.as_deref() == Some("manual") {
            return Err(PersistenceError::AgentNeedsUser);
        }
        tx.execute(
            "UPDATE item SET category = ?, categorySource = 'agent',
                classifiedAt = strftime('%Y-%m-%d %H:%M:%f','now'),
                categoryConfidence = NULL, categoryModel = NULL, categorySuggestion = NULL,
                classificationRequest = NULL, classificationForcesRequest = 0
             WHERE (id = ?2 OR parentRowID = (SELECT rowID FROM item WHERE id = ?2))
               AND categorySource IS NOT 'manual'",
            params![category, id.as_bytes()],
        )?;
        let now = now_seconds();
        insert_activity(
            &tx,
            &AgentActivityRecord {
                row_id: None,
                client_key: client_key.into(),
                client_name: Some(client_name.into()),
                occurred_at: now,
                tool: "set_category".into(),
                outcome: "ok".into(),
                item_ids: vec![id],
            },
        )?;
        prune_agent_activity(&tx, now)?;
        let latest_access = require_grant_with_access(&tx, client_key, session_allowed)?;
        let latest_visibility = verify(latest_access.as_ref().or(access.as_ref()))?;
        if latest_visibility != *visibility {
            return Err(PersistenceError::AgentZoneNotAllowed);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn agent_update_item_provenance(
        &self,
        id: Uuid,
        source_app: &str,
        source_app_name: &str,
    ) -> Result<(), PersistenceError> {
        self.connection.execute(
            "UPDATE item SET sourceApp = ?, sourceAppName = ? WHERE id = ?",
            params![source_app, source_app_name, id.as_bytes()],
        )?;
        Ok(())
    }

    pub fn agent_item_id(&self, row_id: i64) -> Result<Uuid, PersistenceError> {
        self.connection
            .query_row("SELECT id FROM item WHERE rowID = ?", [row_id], |row| {
                Ok(Uuid::from_bytes(row.get(0)?))
            })
            .map_err(Into::into)
    }

    pub fn agent_set_title(&self, row_id: i64, title: &str) -> Result<(), PersistenceError> {
        let title: String = title.chars().take(200).collect();
        let sensitive = contains_sensitive_content(&title);
        self.connection.execute(
            "UPDATE item SET title = ?, isRenamed = 1,
                isSensitive = CASE WHEN ? THEN 1 ELSE isSensitive END
             WHERE rowID = ?",
            params![title, sensitive, row_id],
        )?;
        Ok(())
    }

    pub fn agent_collection_exists(&self, id: Uuid) -> Result<bool, PersistenceError> {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM itemCollection WHERE id = ?)",
                [id.as_bytes()],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub fn agent_collection_id_by_name(
        &self,
        name: &str,
    ) -> Result<Option<Uuid>, PersistenceError> {
        self.connection
            .query_row(
                "SELECT id FROM itemCollection WHERE name = ? COLLATE NOCASE LIMIT 1",
                [name],
                |row| Ok(Uuid::from_bytes(row.get(0)?)),
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn agent_record_activity(
        &self,
        activity: &AgentActivityRecord,
    ) -> Result<(), PersistenceError> {
        self.record_agent_activity(activity)
    }
}

pub(crate) fn require_grant_with_access(
    connection: &Connection,
    client_key: &str,
    session_allowed: bool,
) -> Result<Option<AgentClientAccess>, PersistenceError> {
    if session_allowed {
        return Ok(None);
    }
    let Some(record) = agent_client(connection, client_key)? else {
        return Err(PersistenceError::AgentAccessDenied);
    };
    match record.decision {
        Some(AgentDecision::Allowed) => Ok(record.access),
        _ => Err(PersistenceError::AgentAccessDenied),
    }
}

pub(crate) fn insert_activity(
    connection: &Connection,
    activity: &AgentActivityRecord,
) -> Result<(), PersistenceError> {
    let ids: Vec<String> = activity
        .item_ids
        .iter()
        .map(|id| id.to_string().to_uppercase())
        .collect();
    connection.execute(
        "INSERT INTO agentActivity
            (clientKey, clientName, occurredAt, tool, outcome, itemIDs)
         VALUES (?1,?2,?3,?4,?5,?6)",
        params![
            activity.client_key,
            activity.client_name,
            timestamp(activity.occurred_at),
            activity.tool,
            activity.outcome,
            serde_json::to_string(&ids)?
        ],
    )?;
    Ok(())
}

pub(crate) fn prune_agent_activity(
    connection: &Connection,
    now: f64,
) -> Result<(), PersistenceError> {
    connection.execute(
        "DELETE FROM agentActivity WHERE occurredAt < ?",
        [timestamp(now - 30.0 * 24.0 * 60.0 * 60.0)],
    )?;
    if let Some(cutoff) = connection
        .query_row(
            "SELECT rowID FROM agentActivity WHERE outcome = 'ok'
             ORDER BY rowID DESC LIMIT 1 OFFSET ?",
            [4_500_i64],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    {
        connection.execute(
            "DELETE FROM agentActivity WHERE outcome = 'ok' AND rowID <= ?",
            [cutoff],
        )?;
    }
    if let Some(cutoff) = connection
        .query_row(
            "SELECT rowID FROM agentActivity WHERE outcome != 'ok'
             ORDER BY rowID DESC LIMIT 1 OFFSET ?",
            [500_i64],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    {
        connection.execute(
            "DELETE FROM agentActivity WHERE outcome != 'ok' AND rowID <= ?",
            [cutoff],
        )?;
    }
    Ok(())
}

fn agent_activity_entries(
    connection: &Connection,
    limit: usize,
) -> Result<Vec<AgentActivityEntry>, PersistenceError> {
    let cutoff = timestamp(now_seconds() - 30.0 * 24.0 * 60.0 * 60.0);
    let mut statement = connection.prepare(
        "SELECT rowID, clientKey, clientName, occurredAt, tool, outcome, itemIDs
         FROM agentActivity WHERE occurredAt >= ?
         ORDER BY occurredAt DESC, rowID DESC LIMIT ?",
    )?;
    let records = statement
        .query_map(params![cutoff, limit as i64], read_activity)?
        .collect::<Result<Vec<_>, _>>()?;
    let ids = records
        .iter()
        .flat_map(|record| record.item_ids.iter().copied())
        .collect::<std::collections::BTreeSet<_>>();
    let targets = activity_targets(connection, &ids.into_iter().collect::<Vec<_>>())?;
    Ok(records
        .into_iter()
        .map(|record| AgentActivityEntry {
            items: record
                .item_ids
                .iter()
                .map(|id| AgentActivityItem {
                    id: *id,
                    status: targets
                        .get(id)
                        .cloned()
                        .unwrap_or(AgentActivityItemStatus::Deleted),
                })
                .collect(),
            record,
        })
        .collect())
}

fn activity_targets(
    connection: &Connection,
    ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, AgentActivityItemStatus>, PersistenceError> {
    let mut targets = std::collections::HashMap::new();
    for batch in ids.chunks(400) {
        let placeholders = std::iter::repeat_n("?", batch.len())
            .collect::<Vec<_>>()
            .join(",");
        let mut statement = connection.prepare(&format!(
            "WITH targets AS (
                SELECT item.id, item.title,
                    item.deletedAt IS NOT NULL OR parent.deletedAt IS NOT NULL AS deleted,
                    item.isSensitive = 1 OR COALESCE(parent.isSensitive, 0) = 1 OR EXISTS (
                        SELECT 1 FROM item member
                        WHERE member.parentRowID = COALESCE(parent.rowID, item.rowID)
                          AND member.isSensitive = 1
                    ) AS sensitive
                FROM item LEFT JOIN item parent ON parent.rowID = item.parentRowID
                WHERE item.id IN ({placeholders})
            )
            SELECT id, deleted, sensitive,
                CASE WHEN deleted OR sensitive THEN NULL ELSE title END AS title
            FROM targets"
        ))?;
        let mut rows = statement.query(rusqlite::params_from_iter(
            batch.iter().map(|id| id.as_bytes().to_vec()),
        ))?;
        while let Some(row) = rows.next()? {
            let id = Uuid::from_bytes(row.get(0)?);
            let deleted: bool = row.get(1)?;
            let sensitive: bool = row.get(2)?;
            let title: Option<String> = row.get(3)?;
            let status = if deleted {
                AgentActivityItemStatus::Deleted
            } else if sensitive {
                AgentActivityItemStatus::Sensitive
            } else {
                AgentActivityItemStatus::Available(title.unwrap_or_default())
            };
            targets.insert(id, status);
        }
    }
    Ok(targets)
}

fn read_activity(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentActivityRecord> {
    let ids: String = row.get(6)?;
    let item_ids = serde_json::from_str::<Vec<String>>(&ids)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| Uuid::parse_str(&id).ok())
        .collect();
    Ok(AgentActivityRecord {
        row_id: Some(row.get(0)?),
        client_key: row.get(1)?,
        client_name: row.get(2)?,
        occurred_at: timestamp_ref(row.get_ref(3)?),
        tool: row.get(4)?,
        outcome: row.get(5)?,
        item_ids,
    })
}

fn agent_client(
    connection: &Connection,
    key: &str,
) -> Result<Option<AgentClientRecord>, PersistenceError> {
    let mut statement = connection.prepare(
        "SELECT clientKey, displayName, signingIdentifier, executablePath, decision, access,
                firstSeenAt, lastCallAt
         FROM agentClient WHERE clientKey = ?",
    )?;
    let mut rows = statement.query([key])?;
    Ok(rows.next()?.map(read_agent_client).transpose()?)
}

fn read_agent_client(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentClientRecord> {
    let decision: Option<String> = row.get(4)?;
    let access: Option<String> = row.get(5)?;
    Ok(AgentClientRecord {
        client_key: row.get(0)?,
        display_name: row.get(1)?,
        signing_identifier: row.get(2)?,
        executable_path: row.get(3)?,
        decision: decision.as_deref().and_then(AgentDecision::parse),
        access: access
            .as_deref()
            .and_then(|value| serde_json::from_str(value).ok()),
        first_seen_at: timestamp_ref(row.get_ref(6)?),
        last_call_at: timestamp_ref(row.get_ref(7)?),
    })
}

fn read_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<Item> {
    let id = Uuid::from_bytes(row.get("id")?);
    Ok(Item {
        row_id: Some(row.get("rowID")?),
        id,
        zone: parse_enum(row, "zone")?,
        storage: parse_enum(row, "storage")?,
        kind: parse_enum(row, "kind")?,
        title: row.get("title")?,
        search_text: row.get("searchText")?,
        category: row.get("category")?,
        category_source: optional_enum(row, "categorySource")?,
        category_confidence: row.get("categoryConfidence")?,
        category_model: row.get("categoryModel")?,
        bookmark: row.get("bookmark")?,
        last_known_path: row.get("lastKnownPath")?,
        blob_hash: row.get("blobHash")?,
        byte_size: row.get("byteSize")?,
        original_path: row.get("originalPath")?,
        parent_row_id: row.get("parentRowID")?,
        source_app: row.get("sourceApp")?,
        source_app_name: row.get("sourceAppName")?,
        source_url: row.get("sourceURL")?,
        health: optional_enum(row, "health")?,
        is_sensitive: row.get("isSensitive")?,
        sensitivity_override: row.get("sensitivityOverride")?,
        content_hash: row.get("contentHash")?,
        is_preview_only: row.get("isPreviewOnly")?,
        is_stack: row.get("isStack")?,
        extracted_at: optional_timestamp(row, "extractedAt")?,
        recognized_text: row.get("recognizedText")?,
        recognized_at: optional_timestamp(row, "recognizedAt")?,
        classified_at: optional_timestamp(row, "classifiedAt")?,
        category_suggestion: row.get("categorySuggestion")?,
        classification_request: row.get("classificationRequest")?,
        classification_forces_request: row.get("classificationForcesRequest")?,
        link_fetched_at: optional_timestamp(row, "linkFetchedAt")?,
        is_renamed: row.get("isRenamed")?,
        created_at: timestamp_ref(row.get_ref("createdAt")?),
        added_at: optional_timestamp(row, "addedAt")?,
        last_used_at: timestamp_ref(row.get_ref("lastUsedAt")?),
        use_count: row.get("useCount")?,
        expires_at: optional_timestamp(row, "expiresAt")?,
        deleted_at: optional_timestamp(row, "deletedAt")?,
        sync_version: row.get("syncVersion")?,
    })
}

fn parse_enum<T: DeserializeOwned>(row: &rusqlite::Row<'_>, column: &str) -> rusqlite::Result<T> {
    let raw: String = row.get(column)?;
    serde_json::from_value(Value::String(raw)).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })
}

fn optional_enum<T: DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    column: &str,
) -> rusqlite::Result<Option<T>> {
    let raw: Option<String> = row.get(column)?;
    raw.map(|raw| {
        serde_json::from_value(Value::String(raw)).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })
    })
    .transpose()
}

fn optional_timestamp(row: &rusqlite::Row<'_>, column: &str) -> rusqlite::Result<Option<f64>> {
    match row.get_ref(column)? {
        ValueRef::Null => Ok(None),
        value => Ok(Some(timestamp_ref(value))),
    }
}

fn timestamp_ref(value: ValueRef<'_>) -> f64 {
    match value {
        ValueRef::Integer(value) => value as f64,
        ValueRef::Real(value) => value,
        ValueRef::Text(bytes) => {
            let text = String::from_utf8_lossy(bytes);
            parse_timestamp(&text).unwrap_or(0.0)
        }
        _ => 0.0,
    }
}

fn parse_timestamp(value: &str) -> Option<f64> {
    if let Ok(date) = DateTime::parse_from_rfc3339(value) {
        return Some(date.timestamp_millis() as f64 / 1000.0);
    }
    for format in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(date) = chrono::NaiveDateTime::parse_from_str(value, format) {
            return Some(date.and_utc().timestamp_millis() as f64 / 1000.0);
        }
    }
    value.parse::<f64>().ok()
}

fn timestamp(seconds: f64) -> String {
    DateTime::<Utc>::from_timestamp_millis((seconds * 1000.0).round() as i64)
        .unwrap_or_default()
        .format("%Y-%m-%d %H:%M:%S%.3f")
        .to_string()
}

pub(crate) fn now_seconds() -> f64 {
    Utc::now().timestamp_millis() as f64 / 1000.0
}
