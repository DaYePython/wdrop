use crate::{
    AgentFileRules, AgentPolicySource, AgentSettings, ApprovalCoordinator, ApprovalOutcome,
    ApprovalScope, CategoryNameSource, Clock, ImagePreview, PeerIdentity, SessionApproval,
    rate_limit::RateLimiter,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;
use wdrop_agent_protocol::{AgentTool, AgentToolCall, AgentToolError, AgentToolResult, CallToken};
use wdrop_domain::{
    AgentActivityRecord, AgentClientAccess, AgentClientRecord, AgentDecision,
    AgentSearchConstraints, AgentVisibility, Item, ItemKind, StorageMode, Zone, fold_search_text,
};
use wdrop_persistence::{
    DatabaseReader, DatabaseWriter, ItemFilter, ManagementAction, PersistenceError, QueryScope,
    Representation,
};

pub struct AgentService {
    writer: Mutex<DatabaseWriter>,
    policy: Arc<dyn AgentPolicySource>,
    categories: Arc<dyn CategoryNameSource>,
    approval: Arc<ApprovalCoordinator>,
    clock: Arc<dyn Clock>,
    preview: Arc<dyn ImagePreview>,
    rate: Mutex<RateLimiter>,
    suspended: AtomicBool,
    sessions: Mutex<HashMap<String, Arc<SessionApproval>>>,
}

struct ToolOutcome {
    result: AgentToolResult,
    item_ids: Vec<Uuid>,
    audited: bool,
}

impl ToolOutcome {
    fn ok(data: Map<String, Value>, item_ids: Vec<Uuid>, audited: bool) -> Self {
        Self {
            result: AgentToolResult::success(data, None),
            item_ids,
            audited,
        }
    }

    fn error(error: AgentToolError) -> Self {
        Self {
            result: AgentToolResult::failure(error, None),
            item_ids: Vec::new(),
            audited: false,
        }
    }
}

impl AgentService {
    pub fn new(
        writer: DatabaseWriter,
        policy: Arc<dyn AgentPolicySource>,
        categories: Arc<dyn CategoryNameSource>,
        approval: Arc<ApprovalCoordinator>,
        clock: Arc<dyn Clock>,
        preview: Arc<dyn ImagePreview>,
    ) -> Self {
        Self {
            writer: Mutex::new(writer),
            policy,
            categories,
            approval,
            clock,
            preview,
            rate: Mutex::new(RateLimiter::default()),
            suspended: AtomicBool::new(false),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    pub fn approval(&self) -> &Arc<ApprovalCoordinator> {
        &self.approval
    }

    pub fn suspend(&self) {
        self.suspended.store(true, Ordering::SeqCst);
        self.approval.dismiss_all();
    }

    pub fn resume(&self) {
        self.suspended.store(false, Ordering::SeqCst);
    }

    pub fn set_decision(
        &self,
        key: &str,
        decision: AgentDecision,
    ) -> Result<bool, PersistenceError> {
        let result = (|| {
            let writer = self.writer.lock().unwrap();
            let previous = writer.agent_client(key)?.and_then(|record| record.decision);
            writer.set_agent_decision(decision, key)?;
            Ok(previous == Some(AgentDecision::Allowed) && decision == AgentDecision::Denied)
        })();
        self.approval.resolve(key);
        result
    }

    pub fn update_access(
        &self,
        key: &str,
        update: impl FnOnce(&mut AgentClientAccess),
    ) -> Result<(), PersistenceError> {
        self.writer.lock().unwrap().update_agent_access(key, update)
    }

    pub fn clients(&self) -> Result<Vec<AgentClientRecord>, PersistenceError> {
        self.writer.lock().unwrap().agent_clients()
    }

    pub fn activity(
        &self,
        limit: usize,
    ) -> Result<Vec<wdrop_domain::AgentActivityEntry>, PersistenceError> {
        self.writer.lock().unwrap().recent_agent_activity(limit)
    }

    pub fn clear_activity(&self) -> Result<(), PersistenceError> {
        self.writer.lock().unwrap().clear_agent_activity()
    }

    pub fn item_for_activity(&self, id: Uuid) -> Result<Option<Item>, PersistenceError> {
        self.writer.lock().unwrap().item_for_agent_activity(id)
    }

    pub fn revoke_session(&self, id: &str) {
        if let Some(session) = self.sessions.lock().unwrap().get(id) {
            session.decide(AgentDecision::Denied);
        }
        self.approval.resolve(id);
    }

    pub fn clear_sessions(&self) {
        for (_, session) in self.sessions.lock().unwrap().drain() {
            session.decide(AgentDecision::Denied);
        }
    }

    pub fn prune_exited_sessions(&self, is_alive: impl Fn(i32) -> bool) {
        self.sessions.lock().unwrap().retain(|id, session| {
            if is_alive(session.process_id) {
                return true;
            }
            session.decide(AgentDecision::Denied);
            self.approval.resolve(id);
            false
        });
    }

    pub fn active_sessions(&self) -> Vec<(String, String, i32)> {
        let mut sessions: Vec<_> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter_map(|session| {
                session
                    .granted_name()
                    .map(|name| (session.id.clone(), name, session.process_id))
            })
            .collect();
        sessions.sort_by_key(|entry| entry.2);
        sessions
    }

    pub fn handle(
        &self,
        peer: &PeerIdentity,
        call: AgentToolCall,
        token: &CallToken,
    ) -> AgentToolResult {
        match self.handle_inner(peer, call, token) {
            Ok(outcome) => outcome.result,
            Err(error) => AgentToolResult::failure(error, None),
        }
    }

    fn handle_inner(
        &self,
        peer: &PeerIdentity,
        call: AgentToolCall,
        token: &CallToken,
    ) -> Result<ToolOutcome, AgentToolError> {
        if token.is_cancelled() || self.suspended.load(Ordering::SeqCst) {
            return Err(AgentToolError::Unavailable);
        }
        let now = self.clock.now_seconds();
        let settings = self.policy.settings();
        if !settings.enabled {
            return Err(AgentToolError::Unavailable);
        }

        // Reuse any existing SessionApproval for the same session ID across reconnects.
        let active_session = if let Some(incoming_session) = &peer.session {
            let mut map = self.sessions.lock().unwrap();
            if incoming_session.id != peer.key {
                return Err(AgentToolError::AccessDenied);
            }
            let session = map
                .entry(incoming_session.id.clone())
                .or_insert_with(|| incoming_session.clone());
            if session.interpreter != incoming_session.interpreter
                || session.process_id != incoming_session.process_id
            {
                return Err(AgentToolError::AccessDenied);
            }
            Some(session.clone())
        } else {
            None
        };

        let mut incoming = peer.client_record(
            call.client.name.as_deref(),
            call.client.title.as_deref(),
            now,
        );
        if let Some(session) = &active_session {
            session.set_display_name(incoming.display_name.clone());
        }

        let client = if active_session.is_some() {
            incoming.decision = active_session.as_ref().and_then(|s| s.decision());
            incoming
        } else {
            self.writer
                .lock()
                .unwrap()
                .note_agent_call(&incoming)
                .map_err(map_error)?
        };

        let tool = call.tool;
        let outcome = self
            .execute(peer, call, token, &settings, &client, active_session)
            .unwrap_or_else(ToolOutcome::error);
        if !outcome.audited {
            let activity = AgentActivityRecord {
                row_id: None,
                client_key: client.client_key,
                client_name: Some(client.display_name),
                occurred_at: self.clock.now_seconds(),
                tool: tool.name().into(),
                outcome: outcome
                    .result
                    .error
                    .map(AgentToolError::code)
                    .unwrap_or("ok")
                    .into(),
                item_ids: outcome.item_ids.clone(),
            };
            if self
                .writer
                .lock()
                .unwrap()
                .record_agent_activity(&activity)
                .is_err()
                && outcome.result.error.is_none()
            {
                return Err(AgentToolError::Unavailable);
            }
        }
        Ok(outcome)
    }

    fn execute(
        &self,
        peer: &PeerIdentity,
        call: AgentToolCall,
        token: &CallToken,
        settings: &AgentSettings,
        client: &AgentClientRecord,
        active_session: Option<Arc<SessionApproval>>,
    ) -> Result<ToolOutcome, AgentToolError> {
        if let Some(retry) = self.rate.lock().unwrap().retry_after(
            &peer.key,
            call.tool == AgentTool::ExportItemFile,
            Instant::now(),
        ) {
            return Ok(ToolOutcome {
                result: AgentToolResult::failure(AgentToolError::RateLimited, Some(retry)),
                item_ids: Vec::new(),
                audited: false,
            });
        }

        let decision = active_session
            .as_ref()
            .map_or(client.decision, |session| session.decision());
        if decision.is_none() {
            let outcome = self.approval.request_until(
                client.clone(),
                ApprovalScope::from_settings(settings),
                active_session.is_some(),
                || token.is_cancelled() || self.suspended.load(Ordering::SeqCst),
            );
            check(token)?;
            if self.suspended.load(Ordering::SeqCst) || !self.policy.settings().enabled {
                return Err(AgentToolError::Unavailable);
            }
            let choice = match outcome {
                ApprovalOutcome::Allowed => Some(AgentDecision::Allowed),
                ApprovalOutcome::Denied => Some(AgentDecision::Denied),
                ApprovalOutcome::Resolved | ApprovalOutcome::TimedOut => None,
            };
            if let Some(choice) = choice {
                if let Some(session) = &active_session {
                    session.decide(choice);
                } else {
                    self.writer
                        .lock()
                        .unwrap()
                        .decide_pending_agent(choice, &peer.key)
                        .map_err(map_error)?;
                }
            }
        } else if decision == Some(AgentDecision::Denied) {
            return Err(AgentToolError::AccessDenied);
        }

        // Re-read current policy & record after potential 30s approval wait.
        check(token)?;
        if self.suspended.load(Ordering::SeqCst) {
            return Err(AgentToolError::Unavailable);
        }
        let current_settings = self.policy.settings();
        if !current_settings.enabled {
            return Err(AgentToolError::Unavailable);
        }

        let writer = self.writer.lock().unwrap();
        let (decision, access) = if let Some(session) = &active_session {
            (session.decision(), None)
        } else {
            let record = writer
                .agent_client(&peer.key)
                .map_err(map_error)?
                .ok_or(AgentToolError::AccessDenied)?;
            (record.decision, record.access)
        };
        match decision {
            Some(AgentDecision::Allowed) => {}
            Some(AgentDecision::Denied) => return Err(AgentToolError::AccessDenied),
            None => return Err(AgentToolError::ApprovalRequired),
        }
        let authorized = current_settings.limited_by(access.as_ref());
        if !authorized.enabled {
            return Err(AgentToolError::Unavailable);
        }
        if call.tool.is_write() && !authorized.may_write {
            return Err(AgentToolError::WriteNotAllowed);
        }

        check(token)?;
        let now = self.clock.now_seconds();
        let outcome = self.perform(
            &writer,
            &authorized,
            client,
            active_session.as_ref(),
            call.tool,
            call.arguments,
            token,
            now,
        )?;
        if !call.tool.is_write() {
            check(token)?;
            self.recheck_post_flight(
                &writer,
                &peer.key,
                active_session.as_ref(),
                &authorized,
                now,
            )?;
        }
        Ok(outcome)
    }

    fn recheck_post_flight(
        &self,
        writer: &DatabaseWriter,
        peer_key: &str,
        session: Option<&Arc<SessionApproval>>,
        initial: &AgentSettings,
        checked_at: f64,
    ) -> Result<(), AgentToolError> {
        if self.suspended.load(Ordering::SeqCst) {
            return Err(AgentToolError::Unavailable);
        }
        let latest_global = self.policy.settings();
        if !latest_global.enabled {
            return Err(AgentToolError::Unavailable);
        }
        let access = if let Some(session) = session {
            if session.decision() != Some(AgentDecision::Allowed) {
                return Err(AgentToolError::AccessDenied);
            }
            None
        } else {
            let Some(rec) = writer.agent_client(peer_key).map_err(map_error)? else {
                return Err(AgentToolError::AccessDenied);
            };
            if rec.decision != Some(AgentDecision::Allowed) {
                return Err(AgentToolError::AccessDenied);
            }
            rec.access
        };
        let latest = latest_global.limited_by(access.as_ref());
        if !latest.enabled {
            return Err(AgentToolError::Unavailable);
        }
        if initial.visibility(checked_at) != latest.visibility(checked_at) {
            return Err(AgentToolError::ZoneNotAllowed);
        }
        Ok(())
    }

    fn verify_write_policy(
        &self,
        session: Option<&Arc<SessionApproval>>,
        access: Option<&AgentClientAccess>,
        token: &CallToken,
    ) -> Result<AgentSettings, PersistenceError> {
        if token.is_cancelled() || self.suspended.load(Ordering::SeqCst) {
            return Err(PersistenceError::AgentUnavailable);
        }
        if let Some(session) = session
            && session.decision() != Some(AgentDecision::Allowed)
        {
            return Err(PersistenceError::AgentAccessDenied);
        }
        let latest = self.policy.settings().limited_by(access);
        if !latest.enabled {
            return Err(PersistenceError::AgentUnavailable);
        }
        if !latest.may_write {
            return Err(PersistenceError::AgentWriteDenied);
        }
        Ok(latest)
    }

    #[allow(clippy::too_many_arguments)]
    fn perform(
        &self,
        writer: &DatabaseWriter,
        settings: &AgentSettings,
        client: &AgentClientRecord,
        session: Option<&Arc<SessionApproval>>,
        tool: AgentTool,
        arguments: Map<String, Value>,
        token: &CallToken,
        now: f64,
    ) -> Result<ToolOutcome, AgentToolError> {
        let visibility = settings.visibility(now);
        match tool {
            AgentTool::SearchItems => self.search(writer, settings, &visibility, &arguments, token),
            AgentTool::GetItem => self.get(writer, &visibility, &arguments, token),
            AgentTool::ExportItemFile => self.export(writer, &visibility, &arguments, token),
            AgentTool::ListCollections => self.list_collections(writer, settings, &visibility),
            AgentTool::AddToShelf => {
                self.add_to_shelf(writer, settings, client, session, &arguments, token)
            }
            AgentTool::PinToLibrary => self.organize(
                writer,
                settings,
                &visibility,
                client,
                session,
                &arguments,
                ManagementAction::Pin,
                "pin_to_library",
                token,
                now,
            ),
            AgentTool::AddToCollection => self.add_to_collection(
                writer,
                settings,
                &visibility,
                client,
                session,
                &arguments,
                token,
                now,
            ),
            AgentTool::SetCategory => {
                self.set_category(writer, &visibility, client, session, &arguments, token, now)
            }
        }
    }

    fn search(
        &self,
        writer: &DatabaseWriter,
        settings: &AgentSettings,
        visibility: &AgentVisibility,
        arguments: &Map<String, Value>,
        token: &CallToken,
    ) -> Result<ToolOutcome, AgentToolError> {
        check(token)?;
        let query = argument_string(arguments, "query")?.unwrap_or_default();
        let query = query.trim().to_owned();
        if query.len() > 4_096 {
            return Err(AgentToolError::TooLarge);
        }
        let zones = visibility.zones.clone().unwrap_or_else(|| {
            [Zone::Clipboard, Zone::Shelf, Zone::Library]
                .into_iter()
                .collect()
        });
        let requested_zone = argument_zone(arguments, "zone")?;
        let collection = argument_uuid(arguments, "collection_id")?;
        if let Some(zone) = requested_zone
            && !zones.contains(&zone)
        {
            return Err(AgentToolError::ZoneNotAllowed);
        }
        if let Some(collection_id) = collection {
            if !zones.contains(&Zone::Library) {
                return Err(AgentToolError::ZoneNotAllowed);
            }
            if settings.excluded_collections.contains(&collection_id) {
                return Err(AgentToolError::NotFound);
            }
            if requested_zone.is_some_and(|zone| zone != Zone::Library) {
                return Err(AgentToolError::InvalidArgument);
            }
        }
        let scope = collection
            .map(QueryScope::Collection)
            .or_else(|| requested_zone.map(QueryScope::Zone))
            .unwrap_or_else(|| QueryScope::Zones(zones.iter().copied().collect()));
        let limit = argument_int_checked(arguments, "limit", 20, 1, i64::MAX)?.min(50) as u32;
        let cursor = decode_cursor(argument_string(arguments, "cursor")?.as_deref())?;
        let since = argument_date(arguments, "since")?;
        let until = argument_date(arguments, "until")?;
        let kind = argument_enum::<ItemKind>(arguments, "kind")?;
        let storage = argument_enum::<StorageMode>(arguments, "storage")?;
        let source_app = argument_string(arguments, "source_app")?;

        let names = self.categories.names();
        let mut category_keys = Vec::new();
        if let Some(category) = argument_string(arguments, "category")? {
            let folded_target = fold_search_text(&category);
            let mut matched: Vec<String> = names
                .iter()
                .filter(|(key, values)| {
                    *key == &category || values.iter().any(|v| fold_search_text(v) == folded_target)
                })
                .map(|(key, _)| key.clone())
                .collect();
            matched.sort();
            if matched.is_empty() {
                category_keys.push(category);
            } else {
                category_keys.extend(matched);
            }
        }

        let mut query_category_terms: BTreeMap<String, Vec<String>> = BTreeMap::new();
        if !query.is_empty() {
            for term in query.split_whitespace() {
                let needle = fold_search_text(term);
                if needle.is_empty() {
                    continue;
                }
                let mut matched_keys = Vec::new();
                for (key, display_names) in &names {
                    if display_names
                        .iter()
                        .any(|name| fold_search_text(name).contains(&needle))
                    {
                        matched_keys.push(key.clone());
                    }
                }
                if !matched_keys.is_empty() {
                    query_category_terms.insert(term.to_owned(), matched_keys);
                }
            }
        }

        let filter = ItemFilter {
            kind,
            storage,
            source_app: None,
            category: None,
            since: since.and_then(seconds_to_datetime),
        };
        let before = if query.is_empty() {
            cursor.as_ref().and_then(|cursor| cursor.before)
        } else {
            None
        };
        let offset = if query.is_empty() {
            0
        } else {
            cursor.as_ref().map_or(0, |cursor| cursor.offset)
        };
        let mut request = wdrop_persistence::ItemQuery::new(scope, query.clone(), limit + 1);
        request.offset = offset;
        request.filter = filter;
        request.category_keys = query_category_terms;
        request.agent = Some(AgentSearchConstraints {
            visibility: visibility.clone(),
            source_app,
            category_keys,
            until,
            before: before.map(|boundary| (boundary.date, boundary.row_id)),
            offset,
        });
        let page = writer.agent_search(&request).map_err(map_error)?;
        check(token)?;
        let rows = page.rows;
        let has_more = rows.len() > limit as usize;
        let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
        let item_ids: Vec<_> = page_rows.iter().filter_map(|row| row.id).collect();
        let items: Vec<Value> = page_rows
            .iter()
            .map(|row| {
                let summary = if row.is_stack {
                    row.title.as_str()
                } else {
                    wdrop_domain::item_excerpt(&row.search_text, row.is_file).unwrap_or_default()
                };
                let summary_body: String = summary.graphemes(true).take(200).collect();
                let mut meta = json!({
                    "id": row.id.map(|id| id.to_string().to_uppercase()),
                    "title": row.title,
                    "zone": row.zone.as_db_value(),
                    "kind": row.kind,
                    "storage": serde_json::to_value(row.storage).unwrap_or(Value::Null),
                    "category": row.category,
                    "source_app": row.source_app_name,
                    "created_at": summary_created_at(&row.created_at),
                    "size": row.display_size,
                    "is_preview_only": row.is_preview_only,
                    "is_stack": row.is_stack,
                });
                meta["summary"] = json!(summary_body);
                meta
            })
            .collect();
        let mut data = Map::new();
        data.insert("items".into(), Value::Array(items));
        if has_more && let Some(last) = page_rows.last() {
            let before = if query.is_empty() {
                Some(CursorBoundary {
                    date: parse_seconds(&last.created_at).unwrap_or(0.0),
                    row_id: last.row_id,
                })
            } else {
                None
            };
            let next = Cursor {
                before,
                offset: if query.is_empty() {
                    0
                } else {
                    cursor.map_or(limit, |cursor| cursor.offset + limit)
                },
            };
            data.insert("next_cursor".into(), json!(encode_cursor(&next)?));
        }
        Ok(ToolOutcome::ok(data, item_ids, false))
    }

    fn get(
        &self,
        writer: &DatabaseWriter,
        visibility: &AgentVisibility,
        arguments: &Map<String, Value>,
        token: &CallToken,
    ) -> Result<ToolOutcome, AgentToolError> {
        let id = argument_required_uuid(arguments, "id")?;
        let offset = argument_int_checked(arguments, "offset", 0, 0, i64::MAX)? as usize;
        let max_chars = argument_int_checked(arguments, "max_chars", 20_000, 1, 100_000)? as usize;
        let item = self.find_item(writer, id, visibility)?;
        check(token)?;
        let item_size = writer
            .agent_display_size(item.row_id, item.byte_size)
            .map_err(map_error)?;
        let mut data = metadata_with_size(&item, item_size);
        let mut item_ids = vec![id];
        if item.is_stack {
            let members = writer
                .agent_stack_members(item.row_id.unwrap_or_default())
                .map_err(map_error)?;
            data.insert(
                "members".into(),
                Value::Array(
                    members
                        .iter()
                        .map(|member| {
                            json!(metadata_with_size(member, member.byte_size.unwrap_or(0)))
                        })
                        .collect(),
                ),
            );
            item_ids.extend(members.iter().map(|member| member.id));
        }
        if let Some(text) = writer.agent_full_text(&item).map_err(map_error)? {
            let mut remainder = text.graphemes(true).skip(offset);
            let part: String = remainder.by_ref().take(max_chars).collect();
            let has_more = remainder.next().is_some();
            data.insert("text".into(), json!(part));
            data.insert("has_more".into(), json!(has_more));
            if has_more {
                data.insert("next_offset".into(), json!(offset + max_chars));
            }
        }
        let mut image = None;
        if item.kind == ItemKind::Image && !item.is_stack {
            if !item.is_file()
                && let Some((bytes, _)) = writer.agent_image_data(id).map_err(map_error)?
            {
                image = self.preview.preview(Some(&bytes), None);
            } else if item.is_file() {
                if let Ok(path) = writer.agent_file_path(&item)
                    && (item.storage != StorageMode::Reference
                        || !AgentFileRules::new(writer.root()).is_private(&path))
                {
                    image = self.preview.preview(None, Some(&path));
                }
            }
        }
        Ok(ToolOutcome {
            result: AgentToolResult::success(data, image),
            item_ids,
            audited: false,
        })
    }

    fn export(
        &self,
        writer: &DatabaseWriter,
        visibility: &AgentVisibility,
        arguments: &Map<String, Value>,
        token: &CallToken,
    ) -> Result<ToolOutcome, AgentToolError> {
        let id = argument_required_uuid(arguments, "id")?;
        let item = self.find_item(writer, id, visibility)?;
        if item.is_stack {
            return Err(AgentToolError::InvalidArgument);
        }
        check(token)?;
        let rules = AgentFileRules::new(writer.root());

        if item.storage == StorageMode::Reference {
            let raw_path = writer
                .agent_file_path(&item)
                .map_err(|_| AgentToolError::FileUnavailable)?;
            let validated = rules.validate_export_reference(&raw_path, token)?;
            check(token)?;
            let current = self.find_item(writer, id, visibility)?;
            if current.storage != StorageMode::Reference
                || current.bookmark != item.bookmark
                || current.last_known_path != item.last_known_path
            {
                return Err(AgentToolError::FileUnavailable);
            }
            let mut data = Map::new();
            data.insert("path".into(), json!(validated.to_string_lossy()));
            return Ok(ToolOutcome::ok(data, vec![id], false));
        }

        let (directory, exported_path) = if item.blob_hash.is_some() {
            writer
                .agent_export_copy(&item, None)
                .map_err(|_| AgentToolError::FileUnavailable)?
        } else if item.kind == ItemKind::Image
            && !item.is_file()
            && let Some((bytes, type_id)) = writer.agent_image_data(id).map_err(map_error)?
        {
            let extension = image_type_extension(&type_id);
            let name = if item
                .title
                .to_ascii_lowercase()
                .ends_with(&format!(".{extension}"))
            {
                item.title.clone()
            } else {
                format!("{}.{extension}", item.title)
            };
            writer
                .agent_export_copy(&item, Some((&name, &bytes)))
                .map_err(|_| AgentToolError::FileUnavailable)?
        } else {
            return Err(AgentToolError::InvalidArgument);
        };

        rules.validate_exported_directory(&exported_path, token)?;
        check(token)?;
        let current = self.find_item(writer, id, visibility)?;
        if current.storage != item.storage
            || current.blob_hash != item.blob_hash
            || current.last_known_path != item.last_known_path
        {
            return Err(AgentToolError::FileUnavailable);
        }
        let _ = directory.keep();

        let expires = seconds_to_iso(self.clock.now_seconds() + 86_400.0);
        let mut data = Map::new();
        data.insert("path".into(), json!(exported_path.to_string_lossy()));
        data.insert("expires_at".into(), json!(expires));
        Ok(ToolOutcome::ok(data, vec![id], false))
    }

    fn list_collections(
        &self,
        writer: &DatabaseWriter,
        settings: &AgentSettings,
        visibility: &AgentVisibility,
    ) -> Result<ToolOutcome, AgentToolError> {
        if !settings.zones.contains(&Zone::Library) {
            return Err(AgentToolError::ZoneNotAllowed);
        }
        let collections = writer.agent_collections(visibility).map_err(map_error)?;
        let values = collections
            .into_iter()
            .map(|collection| {
                json!({
                    "id": collection.id.to_string().to_uppercase(),
                    "name": collection.name,
                    "item_count": collection.item_count,
                })
            })
            .collect();
        let mut data = Map::new();
        data.insert("collections".into(), Value::Array(values));
        Ok(ToolOutcome::ok(data, Vec::new(), false))
    }

    fn add_to_shelf(
        &self,
        writer: &DatabaseWriter,
        settings: &AgentSettings,
        client: &AgentClientRecord,
        session: Option<&Arc<SessionApproval>>,
        arguments: &Map<String, Value>,
        token: &CallToken,
    ) -> Result<ToolOutcome, AgentToolError> {
        let text = argument_string(arguments, "text")?;
        let url = argument_string(arguments, "url")?;
        let paths = argument_strings(arguments, "file_paths")?;
        if [text.is_some(), url.is_some(), paths.is_some()]
            .into_iter()
            .filter(|present| *present)
            .count()
            != 1
        {
            return Err(AgentToolError::InvalidArgument);
        }
        let storage =
            argument_enum::<StorageMode>(arguments, "storage")?.unwrap_or(StorageMode::Copy);
        if storage == StorageMode::Moved {
            return Err(AgentToolError::InvalidArgument);
        }
        let title = match argument_string(arguments, "title")? {
            Some(raw) => {
                let trimmed = raw.trim().to_owned();
                if trimmed.is_empty() {
                    return Err(AgentToolError::InvalidArgument);
                }
                Some(trimmed)
            }
            None => None,
        };

        let source_key = session.map_or_else(
            || client.client_key.clone(),
            |s| format!("runtime:{}", s.interpreter),
        );
        let source = source_identifier(&source_key);
        let source_name =
            session.map_or_else(|| client.display_name.clone(), |s| s.interpreter.clone());

        if let Some(raw_paths) = paths {
            if raw_paths.is_empty() {
                return Err(AgentToolError::InvalidArgument);
            }
            let rules = AgentFileRules::new(writer.root());
            let mut validated_paths: Vec<PathBuf> = Vec::with_capacity(raw_paths.len());
            for raw in &raw_paths {
                validated_paths.push(rules.validate_import_path(raw, token)?);
            }
            if storage == StorageMode::Copy
                && writer
                    .drop_confirmation_size(
                        &validated_paths,
                        settings.large_file_threshold,
                        &|| token.is_cancelled(),
                    )
                    .map_err(map_error)?
                    .is_some()
            {
                return Err(AgentToolError::NeedsUser);
            }
            let (id, file_title_sensitive) = writer
                .agent_import_files(
                    &validated_paths,
                    storage,
                    &source,
                    &source_name,
                    title.as_deref(),
                    &client.client_key,
                    &client.display_name,
                    session.is_some(),
                    &|| token.is_cancelled(),
                    |access| self.verify_write_policy(session, access, token).map(|_| ()),
                )
                .map_err(map_error)?;
            let mut data = Map::new();
            data.insert("added".into(), json!(true));
            if !file_title_sensitive {
                data.insert("id".into(), json!(id.to_string().to_uppercase()));
            }
            return Ok(ToolOutcome {
                result: AgentToolResult::success(data, None),
                item_ids: vec![id],
                audited: true,
            });
        }

        if storage != StorageMode::Copy {
            return Err(AgentToolError::InvalidArgument);
        }
        let content = text
            .clone()
            .or_else(|| url.clone())
            .ok_or(AgentToolError::InvalidArgument)?;
        if content.len() > 1_048_576 {
            return Err(AgentToolError::TooLarge);
        }
        if content.trim().is_empty() {
            return Err(AgentToolError::InvalidArgument);
        }

        let formats = if let Some(url_str) = &url {
            let trimmed = url_str.trim();
            let parsed = url::Url::parse(trimmed).map_err(|_| AgentToolError::InvalidArgument)?;
            if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
                return Err(AgentToolError::InvalidArgument);
            }
            vec![
                Representation {
                    item_index: 0,
                    type_id: "public.url".into(),
                    data: trimmed.as_bytes().to_vec(),
                },
                Representation::plain_text(trimmed),
            ]
        } else {
            vec![Representation::plain_text(&content)]
        };
        check(token)?;
        let (id, sensitive) = writer
            .agent_add_content(
                &formats,
                &source,
                &source_name,
                title.as_deref(),
                true,
                &client.client_key,
                &client.display_name,
                "add_to_shelf",
                session.is_some(),
                |access| self.verify_write_policy(session, access, token).map(|_| ()),
            )
            .map_err(map_error)?;
        let mut data = Map::new();
        data.insert("added".into(), json!(true));
        if !sensitive {
            data.insert("id".into(), json!(id.to_string().to_uppercase()));
        }
        Ok(ToolOutcome {
            result: AgentToolResult::success(data, None),
            item_ids: vec![id],
            audited: true,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn organize(
        &self,
        writer: &DatabaseWriter,
        settings: &AgentSettings,
        visibility: &AgentVisibility,
        client: &AgentClientRecord,
        session: Option<&Arc<SessionApproval>>,
        arguments: &Map<String, Value>,
        action: ManagementAction,
        tool_name: &str,
        token: &CallToken,
        checked_at: f64,
    ) -> Result<ToolOutcome, AgentToolError> {
        let id = argument_required_uuid(arguments, "id")?;
        let item = self.find_item(writer, id, visibility)?;
        let row_id = item.row_id.ok_or(AgentToolError::NotFound)?;

        let targeting_collection = matches!(
            action,
            ManagementAction::AddToCollection(_) | ManagementAction::AddToNewCollection(_)
        );
        if targeting_collection && item.zone == Zone::Library && item.parent_row_id.is_some() {
            return Err(AgentToolError::NeedsUser);
        }

        let should_convert = settings.converts_references_when_pinning
            && item.storage == StorageMode::Reference
            && item.zone != Zone::Library;
        if should_convert {
            let rules = AgentFileRules::new(writer.root());
            let reader = DatabaseReader::open(&writer.database_path()).map_err(map_error)?;
            let paths = reader
                .file_paths(row_id)
                .map_err(|_| AgentToolError::FileUnavailable)?;
            for path in &paths {
                rules.validate_import(path, token)?;
            }
            if writer
                .pin_confirmation_sizes(&[(row_id, id)], settings.large_file_threshold)
                .map_err(map_error)?
                .into_iter()
                .any(|(_, size)| size > 0)
            {
                return Err(AgentToolError::NeedsUser);
            }
        }
        check(token)?;
        let assigned_collection = writer
            .agent_organize(
                row_id,
                id,
                action,
                should_convert,
                visibility,
                &client.client_key,
                &client.display_name,
                tool_name,
                session.is_some(),
                &|| token.is_cancelled(),
                |access| {
                    let latest = self.verify_write_policy(session, access, token)?;
                    if should_convert && !latest.converts_references_when_pinning {
                        return Err(PersistenceError::AgentNeedsUser);
                    }
                    Ok(latest.visibility(checked_at))
                },
            )
            .map_err(map_error)?;

        let mut data = Map::new();
        data.insert("id".into(), json!(id.to_string().to_uppercase()));
        data.insert("zone".into(), json!("library"));
        if let Some(collection_id) = assigned_collection {
            data.insert(
                "collection_id".into(),
                json!(collection_id.to_string().to_uppercase()),
            );
        }
        Ok(ToolOutcome::ok(data, vec![id], true))
    }

    #[allow(clippy::too_many_arguments)]
    fn add_to_collection(
        &self,
        writer: &DatabaseWriter,
        settings: &AgentSettings,
        visibility: &AgentVisibility,
        client: &AgentClientRecord,
        session: Option<&Arc<SessionApproval>>,
        arguments: &Map<String, Value>,
        token: &CallToken,
        checked_at: f64,
    ) -> Result<ToolOutcome, AgentToolError> {
        if !settings.zones.contains(&Zone::Library) {
            return Err(AgentToolError::ZoneNotAllowed);
        }
        let collection = argument_uuid(arguments, "collection_id")?;
        let name = match argument_string(arguments, "collection_name")? {
            Some(raw) => {
                let trimmed = raw.trim().to_owned();
                if trimmed.is_empty() {
                    return Err(AgentToolError::InvalidArgument);
                }
                Some(trimmed)
            }
            None => None,
        };
        match (collection, name) {
            (Some(collection_id), None) => {
                if visibility.excluded_collections.contains(&collection_id)
                    || !writer
                        .agent_collection_exists(collection_id)
                        .map_err(map_error)?
                {
                    return Err(AgentToolError::NotFound);
                }
                self.organize(
                    writer,
                    settings,
                    visibility,
                    client,
                    session,
                    arguments,
                    ManagementAction::AddToCollection(collection_id),
                    "add_to_collection",
                    token,
                    checked_at,
                )
            }
            (None, Some(collection_name)) => self.organize(
                writer,
                settings,
                visibility,
                client,
                session,
                arguments,
                ManagementAction::AddToNewCollection(collection_name),
                "add_to_collection",
                token,
                checked_at,
            ),
            _ => Err(AgentToolError::InvalidArgument),
        }
    }

    fn set_category(
        &self,
        writer: &DatabaseWriter,
        visibility: &AgentVisibility,
        client: &AgentClientRecord,
        session: Option<&Arc<SessionApproval>>,
        arguments: &Map<String, Value>,
        token: &CallToken,
        checked_at: f64,
    ) -> Result<ToolOutcome, AgentToolError> {
        let id = argument_required_uuid(arguments, "id")?;
        let name = argument_string(arguments, "category")?
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or(AgentToolError::InvalidArgument)?;
        let names = self.categories.names();
        let key = if names.contains_key(&name) {
            name
        } else {
            let folded = fold_search_text(&name);
            let matches: Vec<_> = names
                .iter()
                .filter(|(_, values)| values.iter().any(|v| fold_search_text(v) == folded))
                .map(|(key, _)| key.clone())
                .collect();
            if matches.len() != 1 {
                return Err(AgentToolError::InvalidArgument);
            }
            matches[0].clone()
        };
        writer
            .agent_set_category(
                id,
                visibility,
                &key,
                &client.client_key,
                &client.display_name,
                session.is_some(),
                |access| {
                    let latest = self.verify_write_policy(session, access, token)?;
                    Ok(latest.visibility(checked_at))
                },
            )
            .map_err(map_error)?;
        let mut data = Map::new();
        data.insert("id".into(), json!(id.to_string().to_uppercase()));
        data.insert("category".into(), json!(key));
        Ok(ToolOutcome::ok(data, vec![id], true))
    }

    fn find_item(
        &self,
        writer: &DatabaseWriter,
        id: Uuid,
        visibility: &AgentVisibility,
    ) -> Result<Item, AgentToolError> {
        if let Some(item) = writer.agent_item(id, visibility).map_err(map_error)? {
            return Ok(item);
        }
        // Check whether the item exists in an unauthorized zone (and isn't sensitive/deleted/stack-protected).
        let all_zones = AgentVisibility {
            zones: None,
            clipboard_since: None,
            excluded_apps: visibility.excluded_apps.clone(),
            excluded_collections: visibility.excluded_collections.clone(),
        };
        if writer
            .agent_item(id, &all_zones)
            .map_err(map_error)?
            .is_some()
        {
            return Err(AgentToolError::ZoneNotAllowed);
        }
        Err(AgentToolError::NotFound)
    }
}

fn check(token: &CallToken) -> Result<(), AgentToolError> {
    if token.is_cancelled() {
        Err(AgentToolError::Unavailable)
    } else {
        Ok(())
    }
}

fn map_error(error: PersistenceError) -> AgentToolError {
    match error {
        PersistenceError::AgentUnavailable | PersistenceError::Cancelled => {
            AgentToolError::Unavailable
        }
        PersistenceError::AgentAccessDenied => AgentToolError::AccessDenied,
        PersistenceError::AgentZoneNotAllowed => AgentToolError::ZoneNotAllowed,
        PersistenceError::AgentWriteDenied => AgentToolError::WriteNotAllowed,
        PersistenceError::AgentNotFound | PersistenceError::CollectionUnavailable => {
            AgentToolError::NotFound
        }
        PersistenceError::AgentFileUnavailable
        | PersistenceError::VolumeUnavailable(_)
        | PersistenceError::ItemUnavailable => AgentToolError::FileUnavailable,
        PersistenceError::AgentNeedsUser => AgentToolError::NeedsUser,
        PersistenceError::AgentTooLarge => AgentToolError::TooLarge,
        PersistenceError::AgentInvalidArgument => AgentToolError::InvalidArgument,
        PersistenceError::Io(io_err) => match io_err.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => {
                AgentToolError::FileUnavailable
            }
            std::io::ErrorKind::InvalidInput => AgentToolError::InvalidArgument,
            std::io::ErrorKind::StorageFull => AgentToolError::NeedsUser,
            _ => AgentToolError::Unavailable,
        },
        _ => AgentToolError::Unavailable,
    }
}

fn argument_string(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, AgentToolError> {
    match arguments.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(AgentToolError::InvalidArgument),
    }
}

fn argument_strings(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<String>>, AgentToolError> {
    match arguments.get(key) {
        None => Ok(None),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or(AgentToolError::InvalidArgument)
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(AgentToolError::InvalidArgument),
    }
}

fn argument_int_checked(
    arguments: &Map<String, Value>,
    key: &str,
    default: i64,
    min: i64,
    max: i64,
) -> Result<i64, AgentToolError> {
    match arguments.get(key) {
        None => Ok(default),
        Some(Value::Number(num)) => {
            let val = num.as_i64().ok_or(AgentToolError::InvalidArgument)?;
            if val < min || val > max {
                return Err(AgentToolError::InvalidArgument);
            }
            Ok(val)
        }
        Some(_) => Err(AgentToolError::InvalidArgument),
    }
}

fn argument_uuid(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Option<Uuid>, AgentToolError> {
    argument_string(arguments, key)?
        .map(|value| {
            if value.len() != 36 {
                return Err(AgentToolError::InvalidArgument);
            }
            Uuid::parse_str(&value).map_err(|_| AgentToolError::InvalidArgument)
        })
        .transpose()
}

fn argument_required_uuid(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Uuid, AgentToolError> {
    argument_uuid(arguments, key)?.ok_or(AgentToolError::InvalidArgument)
}

fn argument_zone(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Option<Zone>, AgentToolError> {
    argument_string(arguments, key)?
        .map(|value| serde_json::from_value(Value::String(value)))
        .transpose()
        .map_err(|_| AgentToolError::InvalidArgument)
}

fn argument_enum<T: serde::de::DeserializeOwned>(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Option<T>, AgentToolError> {
    argument_string(arguments, key)?
        .map(|value| serde_json::from_value(Value::String(value)))
        .transpose()
        .map_err(|_| AgentToolError::InvalidArgument)
}

fn argument_date(arguments: &Map<String, Value>, key: &str) -> Result<Option<f64>, AgentToolError> {
    argument_string(arguments, key)?
        .map(|value| {
            if value.as_bytes().get(10) != Some(&b'T') {
                return Err(AgentToolError::InvalidArgument);
            }
            DateTime::parse_from_rfc3339(&value)
                .map(|date| date.timestamp_millis() as f64 / 1000.0)
                .map_err(|_| AgentToolError::InvalidArgument)
        })
        .transpose()
}

fn parse_seconds(value: &str) -> Option<f64> {
    if let Ok(date) = DateTime::parse_from_rfc3339(value) {
        return Some(date.timestamp_millis() as f64 / 1000.0);
    }
    for format in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(date) = chrono::NaiveDateTime::parse_from_str(value, format) {
            return Some(date.and_utc().timestamp_millis() as f64 / 1000.0);
        }
    }
    value.parse().ok()
}

fn seconds_to_datetime(seconds: f64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis((seconds * 1000.0).round() as i64)
}

fn seconds_to_iso(seconds: f64) -> String {
    seconds_to_datetime(seconds)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn summary_created_at(value: &str) -> String {
    parse_seconds(value)
        .map(seconds_to_iso)
        .unwrap_or_else(|| value.to_owned())
}

fn metadata_with_size(item: &Item, size: i64) -> Map<String, Value> {
    let mut data = Map::new();
    data.insert("id".into(), json!(item.id.to_string().to_uppercase()));
    data.insert("title".into(), json!(item.title));
    data.insert("zone".into(), json!(item.zone.as_db_value()));
    data.insert(
        "kind".into(),
        serde_json::to_value(item.kind).unwrap_or(Value::Null),
    );
    data.insert(
        "storage".into(),
        serde_json::to_value(item.storage).unwrap_or(Value::Null),
    );
    data.insert("category".into(), json!(item.category));
    data.insert("source_app".into(), json!(item.source_app_name));
    data.insert("created_at".into(), json!(seconds_to_iso(item.created_at)));
    data.insert("size".into(), json!(size));
    data.insert("is_preview_only".into(), json!(item.is_preview_only));
    data.insert("is_stack".into(), json!(item.is_stack));
    data
}

fn source_identifier(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    let mut encoded = String::with_capacity(6 + digest.len() * 2);
    encoded.push_str("agent.");
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn image_type_extension(type_id: &str) -> &'static str {
    match type_id {
        "public.png" => "png",
        "public.tiff" => "tiff",
        "public.jpeg" => "jpg",
        "public.heic" => "heic",
        "public.gif" | "com.compuserve.gif" => "gif",
        "public.bmp" | "com.microsoft.bmp" => "bmp",
        "public.webp" | "org.webmproject.webp" => "webp",
        "public.svg-image" => "svg",
        _ => "png",
    }
}

const SWIFT_REFERENCE_DATE: f64 = 978_307_200.0;

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
struct CursorBoundary {
    date: f64,
    #[serde(rename = "rowID")]
    row_id: i64,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct Cursor {
    #[serde(skip_serializing_if = "Option::is_none")]
    before: Option<CursorBoundary>,
    offset: u32,
}

fn decode_cursor(raw: Option<&str>) -> Result<Option<Cursor>, AgentToolError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    if raw.len() > 512 {
        return Err(AgentToolError::InvalidArgument);
    }
    let bytes = BASE64
        .decode(raw)
        .map_err(|_| AgentToolError::InvalidArgument)?;
    let mut cursor: Cursor =
        serde_json::from_slice(&bytes).map_err(|_| AgentToolError::InvalidArgument)?;
    if cursor.offset > 1_000_000 {
        return Err(AgentToolError::InvalidArgument);
    }
    if let Some(before) = &mut cursor.before {
        before.date += SWIFT_REFERENCE_DATE;
    }
    Ok(Some(cursor))
}

fn encode_cursor(cursor: &Cursor) -> Result<String, AgentToolError> {
    let encoded = Cursor {
        before: cursor.before.map(|boundary| CursorBoundary {
            date: boundary.date - SWIFT_REFERENCE_DATE,
            ..boundary
        }),
        offset: cursor.offset,
    };
    Ok(BASE64.encode(serde_json::to_vec(&encoded).map_err(|_| AgentToolError::InvalidArgument)?))
}
