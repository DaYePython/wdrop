use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    sync::{Arc, Mutex},
};
use wdrop_agent::{
    AgentPolicySource, AgentService, AgentSettings, ApprovalCoordinator, CategoryNameSource,
    DefaultImagePreview, IdentityStrength, ImagePreview, PeerIdentity, SessionApproval,
    SystemClock,
};
use wdrop_agent_protocol::{
    AgentClientInfo, AgentTool, AgentToolCall, AgentToolError, AgentToolResult, CallToken,
};
use wdrop_domain::{AgentClientRecord, AgentDecision, Zone};
use wdrop_persistence::DatabaseWriter;

struct DynamicPolicy(Mutex<AgentSettings>);

impl AgentPolicySource for DynamicPolicy {
    fn settings(&self) -> AgentSettings {
        self.0.lock().unwrap().clone()
    }
}

struct Names(BTreeMap<String, Vec<String>>);

impl CategoryNameSource for Names {
    fn names(&self) -> BTreeMap<String, Vec<String>> {
        self.0.clone()
    }
}

fn default_settings() -> AgentSettings {
    AgentSettings {
        enabled: true,
        zones: [Zone::Shelf, Zone::Library].into_iter().collect(),
        clipboard_hours: 24,
        may_write: true,
        large_file_threshold: 1_073_741_824,
        converts_references_when_pinning: true,
        excluded_apps: BTreeSet::new(),
        excluded_collections: BTreeSet::new(),
    }
}

fn names() -> BTreeMap<String, Vec<String>> {
    BTreeMap::from([
        ("resume".into(), vec!["Résumé".into(), "简历".into()]),
        (
            "invoice_receipt".into(),
            vec!["Invoices & Receipts".into(), "发票票据".into()],
        ),
        ("other".into(), vec!["Other".into(), "其他".into()]),
    ])
}

fn call(
    service: &AgentService,
    peer: &PeerIdentity,
    tool: AgentTool,
    args: Value,
) -> AgentToolResult {
    service.handle(
        peer,
        AgentToolCall {
            tool,
            arguments: serde_json::from_value(args).unwrap(),
            client: AgentClientInfo::default(),
        },
        &CallToken::new(),
    )
}

fn setup_fixture() -> (
    tempfile::TempDir,
    Arc<DynamicPolicy>,
    AgentService,
    PeerIdentity,
) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&path).unwrap();
    let client = AgentClientRecord {
        client_key: "team:FIXTURE:test".into(),
        display_name: "Fixture".into(),
        signing_identifier: Some("test".into()),
        executable_path: None,
        decision: None,
        access: None,
        first_seen_at: 0.0,
        last_call_at: 0.0,
    };
    writer.note_agent_call(&client).unwrap();
    writer
        .set_agent_decision(AgentDecision::Allowed, &client.client_key)
        .unwrap();
    let policy = Arc::new(DynamicPolicy(Mutex::new(default_settings())));
    let service = AgentService::new(
        writer,
        policy.clone(),
        Arc::new(Names(names())),
        Arc::new(ApprovalCoordinator::new()),
        Arc::new(SystemClock),
        Arc::new(DefaultImagePreview) as Arc<dyn ImagePreview>,
    );
    let peer = PeerIdentity {
        key: client.client_key,
        strength: IdentityStrength::VerifiedSignature,
        signing_identifier: Some("test".into()),
        package_identity: None,
        executable_path: "/Applications/Test.app".into(),
        script_path: None,
        session: None,
    };
    (directory, policy, service, peer)
}

#[test]
fn search_rejects_malformed_arguments_and_respects_clipboard_age() {
    let (directory, policy, service, peer) = setup_fixture();
    for args in [
        json!({"limit": null}),
        json!({"query": null}),
        json!({"since": "123456789"}),
        json!({"until": "2025-01-01 00:00:00"}),
        json!({"collection_id": "00000000000000000000000000000000"}),
        json!({"cursor": "e30="}),
    ] {
        let result = call(&service, &peer, AgentTool::SearchItems, args.clone());
        assert_eq!(
            result.error,
            Some(AgentToolError::InvalidArgument),
            "{args}"
        );
    }
    let added = call(
        &service,
        &peer,
        AgentTool::AddToShelf,
        json!({"text": "过期记录"}),
    );
    let db = rusqlite::Connection::open(directory.path().join("wdrop.sqlite")).unwrap();
    db.execute(
        "UPDATE item SET zone = 'clipboard', addedAt = '2001-01-01 00:00:00.000'",
        [],
    )
    .unwrap();
    policy.0.lock().unwrap().zones.insert(Zone::Clipboard);
    for tool in [AgentTool::GetItem, AgentTool::SetCategory] {
        let result = call(
            &service,
            &peer,
            tool,
            json!({"id": added.data["id"], "category": "other"}),
        );
        assert_eq!(result.error, Some(AgentToolError::ZoneNotAllowed));
    }
}

#[test]
fn equal_scores_and_dates_page_in_reverse_row_order() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (directory, _, service, peer) = setup_fixture();
    let mut ids = Vec::new();
    for text in ["needle one", "needle two", "needle six"] {
        let result = call(
            &service,
            &peer,
            AgentTool::AddToShelf,
            json!({"text": text}),
        );
        ids.push(result.data["id"].clone());
    }
    let db = rusqlite::Connection::open(directory.path().join("wdrop.sqlite")).unwrap();
    db.execute("UPDATE item SET createdAt = '2025-01-01 00:00:00.125'", [])
        .unwrap();
    for query in ["", "needle"] {
        let first = call(
            &service,
            &peer,
            AgentTool::SearchItems,
            json!({"query": query, "limit": 2}),
        );
        assert_eq!(first.error, None, "{first:?}");
        assert_eq!(first.data["items"][0]["id"], ids[2]);
        assert_eq!(first.data["items"][1]["id"], ids[1]);
        let cursor = first.data["next_cursor"].as_str().unwrap();
        let decoded: Value = serde_json::from_slice(&STANDARD.decode(cursor).unwrap()).unwrap();
        if query.is_empty() {
            assert_eq!(decoded["before"]["date"], 757_382_400.125);
        } else {
            assert_eq!(decoded, json!({"offset": 2}));
        }
        let second = call(
            &service,
            &peer,
            AgentTool::SearchItems,
            json!({"query": query, "cursor": cursor}),
        );
        assert_eq!(second.data["items"].as_array().unwrap().len(), 1);
        assert_eq!(second.data["items"][0]["id"], ids[0]);
        assert!(!second.data.contains_key("next_cursor"));
    }
}

#[test]
fn audit_records_denials_and_required_audit_failure_blocks_success() {
    let (directory, policy, service, peer) = setup_fixture();
    policy.0.lock().unwrap().may_write = false;
    let add = || {
        call(
            &service,
            &peer,
            AgentTool::AddToShelf,
            json!({"text": "https://example.org/"}),
        )
    };
    assert_eq!(add().error, Some(AgentToolError::WriteNotAllowed));
    let activity = service.activity(1).unwrap();
    assert_eq!(
        activity[0].record.outcome,
        AgentToolError::WriteNotAllowed.code()
    );
    policy.0.lock().unwrap().may_write = true;
    assert_eq!(add().error, None);
    let db = rusqlite::Connection::open(directory.path().join("wdrop.sqlite")).unwrap();
    let handled: bool = db
        .query_row("SELECT linkFetchedAt = createdAt FROM item", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(handled);
    db.execute_batch("CREATE TRIGGER reject_audit BEFORE INSERT ON agentActivity BEGIN SELECT RAISE(ABORT, '拒绝审计'); END;").unwrap();
    let read = call(&service, &peer, AgentTool::SearchItems, json!({}));
    assert_eq!(read.error, Some(AgentToolError::Unavailable));
    assert_eq!(add().error, Some(AgentToolError::Unavailable));
    let count: i64 = db
        .query_row("SELECT COUNT(*) FROM item", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn settings_decision_resolves_pending_call_without_overwriting_grant() {
    let (_directory, _policy, service, mut peer) = setup_fixture();
    peer.key = "team:FIXTURE:pending".into();
    let events = service.approval().events();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| call(&service, &peer, AgentTool::ListCollections, json!({})));
        let wdrop_agent::ApprovalEvent::Show(card) = events.recv_blocking().unwrap() else {
            panic!("应显示审批卡片");
        };
        service
            .set_decision(&card.record.client_key, AgentDecision::Allowed)
            .unwrap();
        assert_eq!(worker.join().unwrap().error, None);
    });
    assert_eq!(
        call(&service, &peer, AgentTool::ListCollections, json!({})).error,
        None
    );
}

#[test]
fn decision_changes_only_cancel_previously_allowed_clients() {
    let (_directory, _policy, service, peer) = setup_fixture();
    assert!(
        service
            .set_decision(&peer.key, AgentDecision::Denied)
            .unwrap()
    );
    assert!(
        !service
            .set_decision(&peer.key, AgentDecision::Denied)
            .unwrap()
    );
    assert_eq!(
        call(&service, &peer, AgentTool::ListCollections, json!({})).error,
        Some(AgentToolError::AccessDenied)
    );
    assert!(
        !service
            .set_decision(&peer.key, AgentDecision::Allowed)
            .unwrap()
    );
    assert_eq!(
        call(&service, &peer, AgentTool::ListCollections, json!({})).error,
        None
    );
}

#[test]
fn failed_settings_grant_closes_the_card_without_granting_access() {
    let (directory, _policy, service, mut peer) = setup_fixture();
    peer.key = "team:FIXTURE:failed".into();
    let db = rusqlite::Connection::open(directory.path().join("wdrop.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_decision BEFORE UPDATE OF decision ON agentClient BEGIN SELECT RAISE(ABORT, '拒绝保存'); END;").unwrap();
    let events = service.approval().events();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| call(&service, &peer, AgentTool::ListCollections, json!({})));
        let wdrop_agent::ApprovalEvent::Show(card) = events.recv_blocking().unwrap() else {
            panic!("应显示审批卡片");
        };
        assert!(
            service
                .set_decision(&peer.key, AgentDecision::Allowed)
                .is_err()
        );
        assert!(
            matches!(events.try_recv(), Ok(wdrop_agent::ApprovalEvent::Hide { id }) if id == card.id)
        );
        assert_eq!(
            worker.join().unwrap().error,
            Some(AgentToolError::ApprovalRequired)
        );
    });
}

#[test]
fn cancelled_approval_dismisses_card_without_granting_access() {
    let (_directory, _policy, service, mut peer) = setup_fixture();
    peer.key = "team:FIXTURE:cancel".into();
    let events = service.approval().events();
    let token = CallToken::new();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            service.handle(
                &peer,
                AgentToolCall {
                    tool: AgentTool::ListCollections,
                    arguments: Default::default(),
                    client: AgentClientInfo::default(),
                },
                &token,
            )
        });
        let wdrop_agent::ApprovalEvent::Show(card) = events.recv_blocking().unwrap() else {
            panic!("应显示审批卡片");
        };
        token.cancel();
        assert_eq!(
            worker.join().unwrap().error,
            Some(AgentToolError::Unavailable)
        );
        assert!(matches!(
            events.try_recv(),
            Ok(wdrop_agent::ApprovalEvent::Hide { id }) if id == card.id
        ));
        service.approval().submit(card.id, AgentDecision::Allowed);
    });
    assert_eq!(
        call(&service, &peer, AgentTool::ListCollections, json!({})).error,
        Some(AgentToolError::ApprovalRequired)
    );
}

#[test]
fn approved_agent_can_search_read_write_and_audit() {
    let (directory, _policy, service, peer) = setup_fixture();
    let db_path = directory.path().join("wdrop.sqlite");

    let add = call(
        &service,
        &peer,
        AgentTool::AddToShelf,
        json!({"text": "A long enough note about a resume"}),
    );
    assert_eq!(add.error, None, "{add:?}");
    let id_str = add.data["id"].as_str().unwrap().to_owned();

    // Set category using Unicode diacritic-insensitive localized name ("résumé")
    let category = call(
        &service,
        &peer,
        AgentTool::SetCategory,
        json!({"id": id_str, "category": "résumé"}),
    );
    assert_eq!(category.error, None, "{category:?}");
    assert_eq!(category.data["category"], "resume");

    // Search by category filter ("简历") and natural-language category query ("简历")
    let filtered = call(
        &service,
        &peer,
        AgentTool::SearchItems,
        json!({"category": "简历"}),
    );
    assert_eq!(filtered.error, None);
    assert_eq!(filtered.data["items"].as_array().unwrap().len(), 1);

    let uncategorized = call(
        &service,
        &peer,
        AgentTool::SearchItems,
        json!({"category": "invoice_receipt"}),
    );
    assert_eq!(uncategorized.error, None);
    assert!(uncategorized.data["items"].as_array().unwrap().is_empty());

    let nl_query = call(
        &service,
        &peer,
        AgentTool::SearchItems,
        json!({"query": "简历"}),
    );
    assert_eq!(nl_query.error, None);
    assert_eq!(nl_query.data["items"].as_array().unwrap().len(), 1);

    // Invalid integer limit/offset/max_chars are rejected with InvalidArgument
    assert_eq!(
        call(&service, &peer, AgentTool::SearchItems, json!({"limit": 0})).error,
        Some(AgentToolError::InvalidArgument)
    );
    assert_eq!(
        call(
            &service,
            &peer,
            AgentTool::GetItem,
            json!({"id": id_str, "max_chars": 200_000})
        )
        .error,
        Some(AgentToolError::InvalidArgument)
    );

    // Manual categories cannot be overwritten by set_category (NeedsUser)
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "UPDATE item SET categorySource = 'manual' WHERE category = 'resume'",
            [],
        )
        .unwrap();
    }
    let blocked_manual = call(
        &service,
        &peer,
        AgentTool::SetCategory,
        json!({"id": id_str, "category": "other"}),
    );
    assert_eq!(blocked_manual.error, Some(AgentToolError::NeedsUser));
}

#[test]
fn grapheme_paging_collection_audit_and_sensitive_stack_protection() {
    let (directory, _policy, service, peer) = setup_fixture();
    let db_path = directory.path().join("wdrop.sqlite");

    // 1. Grapheme cluster slicing does not split multi-scalar ZWJ emoji ("A👩‍💻BCD")
    let emoji_add = call(
        &service,
        &peer,
        AgentTool::AddToShelf,
        json!({"text": "A👩‍💻BCD"}),
    );
    let emoji_id = emoji_add.data["id"].as_str().unwrap().to_owned();
    let sliced = call(
        &service,
        &peer,
        AgentTool::GetItem,
        json!({"id": emoji_id, "offset": 1, "max_chars": 2}),
    );
    assert_eq!(sliced.error, None);
    assert_eq!(sliced.data["text"], "👩‍💻B");
    assert_eq!(sliced.data["has_more"], true);
    assert_eq!(sliced.data["next_offset"], 3);

    // 2. add_to_collection creates collection atomically, returns collection_id, and audits "add_to_collection"
    let col_res = call(
        &service,
        &peer,
        AgentTool::AddToCollection,
        json!({"id": emoji_id, "collection_name": "Work Notes"}),
    );
    assert_eq!(col_res.error, None, "{col_res:?}");
    let col_id = col_res.data["collection_id"].as_str().unwrap().to_owned();
    assert_eq!(col_res.data["zone"], "library");

    // Adding another item to existing collection_id also returns collection_id
    let second = call(
        &service,
        &peer,
        AgentTool::AddToShelf,
        json!({"text": "Second note for existing collection"}),
    );
    let second_id = second.data["id"].as_str().unwrap().to_owned();
    let col_existing = call(
        &service,
        &peer,
        AgentTool::AddToCollection,
        json!({"id": second_id, "collection_id": col_id}),
    );
    assert_eq!(col_existing.error, None);
    assert_eq!(col_existing.data["collection_id"], json!(col_id));

    let activity = service.activity(10).unwrap();
    assert_eq!(activity[0].record.tool, "add_to_collection");

    // 3. Stack with one sensitive sibling hides ALL siblings from direct ID reads/exports
    let ext_dir = tempfile::tempdir().unwrap();
    let f1 = ext_dir.path().join("visible.txt");
    let f2 = ext_dir.path().join("restricted.txt");
    fs::write(&f1, "public content").unwrap();
    fs::write(&f2, "restricted content").unwrap();
    let stack_add = call(
        &service,
        &peer,
        AgentTool::AddToShelf,
        json!({
            "file_paths": [f1.to_string_lossy(), f2.to_string_lossy()],
            "storage": "reference"
        }),
    );
    assert_eq!(stack_add.error, None, "{stack_add:?}");
    let stack_id = stack_add.data["id"].as_str().unwrap().to_owned();
    let stack_read = call(&service, &peer, AgentTool::GetItem, json!({"id": stack_id}));
    let members = stack_read.data["members"].as_array().unwrap();
    let visible_child_id = members[0]["id"].as_str().unwrap().to_owned();
    let restricted_child_id = members[1]["id"].as_str().unwrap().to_owned();

    let db = rusqlite::Connection::open(&db_path).unwrap();
    let child = uuid::Uuid::parse_str(&restricted_child_id).unwrap();
    db.execute("UPDATE item SET kind = 'image', category = 'other', categorySource = 'manual' WHERE id = ?", [child.as_bytes()]).unwrap();
    let assigned = call(
        &service,
        &peer,
        AgentTool::SetCategory,
        json!({"id": stack_id, "category": "resume"}),
    );
    assert_eq!(assigned.error, None);
    let updated = call(&service, &peer, AgentTool::GetItem, json!({"id": stack_id}));
    assert_eq!(updated.data["members"][0]["category"], "resume");
    assert_eq!(updated.data["members"][1]["category"], "other");
    for (category, count) in [("other", 1), ("resume", 0)] {
        let filtered = call(
            &service,
            &peer,
            AgentTool::SearchItems,
            json!({"kind": "image", "category": category}),
        );
        assert_eq!(filtered.data["items"].as_array().unwrap().len(), count);
    }
    // Mark second child sensitive in DB
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let restricted_uuid = uuid::Uuid::parse_str(&restricted_child_id).unwrap();
        conn.execute(
            "UPDATE item SET isSensitive = 1 WHERE id = ?",
            [restricted_uuid.as_bytes()],
        )
        .unwrap();
    }

    // Neither the stack nor the non-sensitive sibling can be read or exported by ID!
    assert_eq!(
        call(&service, &peer, AgentTool::GetItem, json!({"id": stack_id})).error,
        Some(AgentToolError::NotFound)
    );
    assert_eq!(
        call(
            &service,
            &peer,
            AgentTool::GetItem,
            json!({"id": visible_child_id})
        )
        .error,
        Some(AgentToolError::NotFound)
    );
    assert_eq!(
        call(
            &service,
            &peer,
            AgentTool::ExportItemFile,
            json!({"id": visible_child_id})
        )
        .error,
        Some(AgentToolError::NotFound)
    );
}

#[test]
fn file_rules_reference_exports_and_session_approvals_enforce_boundaries() {
    let (directory, _policy, service, peer) = setup_fixture();

    // 1. Relative paths, private wdrop store paths, and whitespace-only text/titles are rejected
    assert_eq!(
        call(
            &service,
            &peer,
            AgentTool::AddToShelf,
            json!({"file_paths": ["relative.txt"]})
        )
        .error,
        Some(AgentToolError::InvalidArgument)
    );
    let private_db = directory.path().join("wdrop.sqlite");
    assert_eq!(
        call(
            &service,
            &peer,
            AgentTool::AddToShelf,
            json!({"file_paths": [private_db.to_string_lossy()]})
        )
        .error,
        Some(AgentToolError::InvalidArgument)
    );
    assert_eq!(
        call(
            &service,
            &peer,
            AgentTool::AddToShelf,
            json!({"text": "   \n\t "})
        )
        .error,
        Some(AgentToolError::InvalidArgument)
    );
    assert_eq!(
        call(
            &service,
            &peer,
            AgentTool::AddToShelf,
            json!({"text": "valid", "title": "   "})
        )
        .error,
        Some(AgentToolError::InvalidArgument)
    );

    // 2. Reference file export omits expires_at; get_item on unextracted file omits text (no path leak);
    //    copy file export includes expires_at; plain text export returns InvalidArgument.
    let ext_dir = tempfile::tempdir().unwrap();
    let sample = ext_dir.path().join("report.txt");
    fs::write(&sample, "hello external world").unwrap();

    let ref_add = call(
        &service,
        &peer,
        AgentTool::AddToShelf,
        json!({
            "file_paths": [sample.to_string_lossy()],
            "storage": "reference"
        }),
    );
    let ref_id = ref_add.data["id"].as_str().unwrap().to_owned();
    let ref_get = call(&service, &peer, AgentTool::GetItem, json!({"id": ref_id}));
    assert_eq!(ref_get.error, None);
    assert!(
        !ref_get.data.contains_key("text"),
        "unextracted file must not leak path as text"
    );

    let ref_export = call(
        &service,
        &peer,
        AgentTool::ExportItemFile,
        json!({"id": ref_id}),
    );
    assert_eq!(ref_export.error, None);
    assert!(!ref_export.data.contains_key("expires_at"));

    let database = rusqlite::Connection::open(directory.path().join("wdrop.sqlite")).unwrap();
    database.execute(
        "UPDATE item SET searchText=char(10)||'/private/report.txt'||char(10)||'文档摘录' WHERE storage='reference'",
        [],
    ).unwrap();
    let read = call(&service, &peer, AgentTool::GetItem, json!({"id": ref_id}));
    assert_eq!(read.data["text"], "文档摘录");
    let search = call(
        &service,
        &peer,
        AgentTool::SearchItems,
        json!({"storage": "reference"}),
    );
    assert_eq!(search.data["items"][0]["summary"], "文档摘录");

    let copy_add = call(
        &service,
        &peer,
        AgentTool::AddToShelf,
        json!({
            "file_paths": [sample.to_string_lossy()],
            "storage": "copy"
        }),
    );
    let copy_id = copy_add.data["id"].as_str().unwrap().to_owned();
    let copy_export = call(
        &service,
        &peer,
        AgentTool::ExportItemFile,
        json!({"id": copy_id}),
    );
    assert_eq!(copy_export.error, None);
    assert!(copy_export.data.contains_key("expires_at"));
    let exported = copy_export.data["path"].as_str().unwrap();
    fs::write(exported, "改动导出文件").unwrap();
    let second = call(
        &service,
        &peer,
        AgentTool::ExportItemFile,
        json!({"id": copy_id}),
    );
    assert_eq!(second.error, None);
    assert_eq!(
        fs::read_to_string(second.data["path"].as_str().unwrap()).unwrap(),
        "hello external world"
    );
    assert_eq!(fs::read_to_string(&sample).unwrap(), "hello external world");

    let text_add = call(
        &service,
        &peer,
        AgentTool::AddToShelf,
        json!({"text": "just plain text"}),
    );
    let text_id = text_add.data["id"].as_str().unwrap().to_owned();
    assert_eq!(
        call(
            &service,
            &peer,
            AgentTool::ExportItemFile,
            json!({"id": text_id})
        )
        .error,
        Some(AgentToolError::InvalidArgument)
    );

    // 3. Session approval reuse across fresh PeerIdentity reconnects & revocation
    let session_1 = Arc::new(SessionApproval::new(
        "helper:999:12345".into(),
        "python3".into(),
        999,
    ));
    session_1.decide(AgentDecision::Allowed);
    let session_peer_1 = PeerIdentity {
        key: "helper:999:12345".into(),
        strength: IdentityStrength::SessionOnly,
        signing_identifier: None,
        package_identity: None,
        executable_path: "/usr/bin/python3".into(),
        script_path: None,
        session: Some(session_1),
    };
    assert_eq!(
        call(
            &service,
            &session_peer_1,
            AgentTool::ListCollections,
            json!({})
        )
        .error,
        None
    );

    // Reconnect constructs a new SessionApproval with decision = None for the same session ID;
    // AgentService must reuse the stored granted session!
    let reconnect_session = Arc::new(SessionApproval::new(
        "helper:999:12345".into(),
        "python3".into(),
        999,
    ));
    let session_peer_2 = PeerIdentity {
        session: Some(reconnect_session),
        ..session_peer_1.clone()
    };
    assert_eq!(
        call(
            &service,
            &session_peer_2,
            AgentTool::ListCollections,
            json!({})
        )
        .error,
        None
    );
    assert_eq!(service.active_sessions().len(), 1);

    // Revoking the session blocks future calls immediately
    service.revoke_session("helper:999:12345");
    assert!(service.active_sessions().is_empty());
    session_peer_1
        .session
        .as_ref()
        .unwrap()
        .decide(AgentDecision::Allowed);
    assert_eq!(
        call(
            &service,
            &session_peer_2,
            AgentTool::ListCollections,
            json!({})
        )
        .error,
        Some(AgentToolError::AccessDenied)
    );
}
