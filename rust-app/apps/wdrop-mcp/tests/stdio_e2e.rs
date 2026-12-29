use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::Arc,
};
use wdrop_agent::{
    AgentPolicySource, AgentService, AgentSettings, ApprovalCoordinator, CategoryNameSource,
    DefaultImagePreview, IdentityStrength, ImagePreview, PeerIdentity, SystemClock,
    sync_helper_endpoint_metadata,
};
use wdrop_agent_ipc::{BridgeServer, CallHandler, Endpoint, LocalConnection, PeerAuthorizer};
use wdrop_agent_protocol::{MCP_LEGACY_VERSIONS, MCP_MODERN_VERSION};
use wdrop_domain::{AgentClientRecord, AgentDecision, Zone};
use wdrop_persistence::DatabaseWriter;

struct FixedPolicy;
impl AgentPolicySource for FixedPolicy {
    fn settings(&self) -> AgentSettings {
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
}

struct FixedCategories;
impl CategoryNameSource for FixedCategories {
    fn names(&self) -> BTreeMap<String, Vec<String>> {
        BTreeMap::from([("other".into(), vec!["Other".into(), "其他".into()])])
    }
}

struct LocalTestAuthorizer;
impl PeerAuthorizer<PeerIdentity> for LocalTestAuthorizer {
    fn authorize(&self, _connection: &LocalConnection) -> Option<PeerIdentity> {
        Some(PeerIdentity {
            key: "team:E2E:mcp".into(),
            strength: IdentityStrength::VerifiedSignature,
            signing_identifier: Some("mcp".into()),
            package_identity: None,
            executable_path: "e2e-test".into(),
            script_path: None,
            session: None,
        })
    }
}

struct Handler(Arc<AgentService>);
impl CallHandler<PeerIdentity> for Handler {
    fn handle(
        &self,
        peer: &PeerIdentity,
        call: wdrop_agent_protocol::AgentToolCall,
        token: &wdrop_agent_protocol::CallToken,
    ) -> wdrop_agent_protocol::AgentToolResult {
        if call.arguments.get("query").and_then(Value::as_str) == Some("large-response") {
            let mut data = serde_json::Map::new();
            data.insert("text".into(), json!("x".repeat(8 * 1024 * 1024)));
            return wdrop_agent_protocol::AgentToolResult::success(data, None);
        }
        if call.arguments.get("query").and_then(Value::as_str) == Some("await-cancel") {
            for _ in 0..200 {
                if token.is_cancelled() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            return wdrop_agent_protocol::AgentToolResult::failure(
                wdrop_agent_protocol::AgentToolError::Unavailable,
                None,
            );
        }
        self.0.handle(peer, call, token)
    }
}

#[test]
fn oversized_input_reports_one_parse_error_then_exits() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_wdrop-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(&vec![b'x'; wdrop_agent_protocol::MAX_FRAME_SIZE + 1])
        .unwrap();
    drop(input);
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["error"]["code"], -32700);
    let extra = output.read_line(&mut line).unwrap();
    if extra != 0 {
        let _ = child.kill();
    }
    assert!(child.wait().unwrap().success());
    assert_eq!(extra, 0);
}

#[test]
fn wdrop_mcp_binary_completes_mcp_stdio_handshake_and_tool_calls() {
    exercise_stdio(false, false);
}

#[test]
fn data_directory_overrides_installed_metadata() {
    exercise_stdio(true, true);
}

#[test]
fn user_location_overrides_stale_installed_metadata() {
    exercise_stdio(false, true);
}

fn exercise_stdio(override_directory: bool, user_location: bool) {
    let dir = tempfile::tempdir().unwrap();
    let store = if user_location {
        dir.path().join("自定义资料库 ".repeat(6).trim_end())
    } else {
        dir.path().to_owned()
    };
    let db_path = store.join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db_path).unwrap();
    let client_rec = AgentClientRecord {
        client_key: "team:E2E:mcp".into(),
        display_name: "E2E MCP Client".into(),
        signing_identifier: Some("mcp".into()),
        executable_path: None,
        decision: None,
        access: None,
        first_seen_at: 0.0,
        last_call_at: 0.0,
    };
    writer.note_agent_call(&client_rec).unwrap();
    writer
        .set_agent_decision(AgentDecision::Allowed, &client_rec.client_key)
        .unwrap();

    let service = Arc::new(AgentService::new(
        writer,
        Arc::new(FixedPolicy),
        Arc::new(FixedCategories),
        Arc::new(ApprovalCoordinator::new()),
        Arc::new(SystemClock),
        Arc::new(DefaultImagePreview) as Arc<dyn ImagePreview>,
    ));
    let endpoint = Endpoint::for_data_directory(&store);
    let server =
        BridgeServer::start(&endpoint, LocalTestAuthorizer, Handler(service), None).unwrap();

    let installation = dir.path().join("安装目录 MCP");
    std::fs::create_dir(&installation).unwrap();
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_wdrop-mcp"));
    let helper = installation.join(bin.file_name().unwrap());
    std::fs::copy(bin, &helper).unwrap();
    let mut command = Command::new(&helper);
    command.env("HOME", dir.path());
    command.env("LOCALAPPDATA", dir.path());
    command.env("XDG_DATA_HOME", dir.path());
    command.env_remove("WDROP_AGENT_ENDPOINT");
    if user_location {
        let base = if cfg!(target_os = "macos") {
            dir.path().join("Library/Application Support")
        } else {
            dir.path().to_owned()
        };
        std::fs::create_dir_all(&base).unwrap();
        let standard =
            base.join(option_env!("WDROP_APP_DATA_DIRECTORY").unwrap_or("wdrop-rust-dev"));
        let location = if override_directory {
            &installation
        } else {
            &store
        };
        std::fs::write(
            wdrop_agent_ipc::location_file(&standard),
            json!({"dataDirectory": location}).to_string(),
        )
        .unwrap();
    }
    if override_directory {
        sync_helper_endpoint_metadata(&helper, &installation);
        command.env("WDROP_DATA_DIRECTORY", &store);
    } else {
        sync_helper_endpoint_metadata(&helper, if user_location { &installation } else { &store });
        command.env_remove("WDROP_DATA_DIRECTORY");
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut send_rpc = |req: Value| -> Value {
        writeln!(stdin, "{}", req).unwrap();
        stdin.flush().unwrap();
        if req.get("id").is_none() {
            return Value::Null;
        }
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };

    // 1. Ping works even before initialize
    let ping = send_rpc(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}));
    assert_eq!(ping["result"], json!({}));

    let client_info = json!({"name": "codex-e2e", "version": "1.0"});
    let init = send_rpc(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "initialize",
        "params": {
            "protocolVersion": MCP_MODERN_VERSION,
            "capabilities": {},
            "clientInfo": client_info
        }
    }));
    assert_eq!(init["result"]["protocolVersion"], MCP_LEGACY_VERSIONS[0]);
    send_rpc(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    // 3. Call add_to_shelf and search_items over real stdio -> IPC -> SQLite
    let added = send_rpc(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "add_to_shelf",
            "arguments": {"text": "End-to-end Rust MCP note"}
        }
    }));
    assert_eq!(added["result"]["isError"], false, "{added}");
    assert_eq!(added["result"]["structuredContent"]["added"], true);

    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": MCP_MODERN_VERSION,
        "io.modelcontextprotocol/clientInfo": client_info,
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let discovered = send_rpc(json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "server/discover",
        "params": {"_meta": meta}
    }));
    assert_eq!(
        discovered["result"]["supportedVersions"],
        json!([MCP_MODERN_VERSION])
    );
    if !override_directory {
        let oversized = send_rpc(json!({
            "jsonrpc":"2.0", "id":"large", "method":"tools/call",
            "params":{"_meta":meta,"name":"search_items","arguments":{"query":"large-response"}}
        }));
        assert_eq!(oversized["id"], "large");
        assert_eq!(oversized["result"]["resultType"], "complete");
        assert_eq!(
            oversized["result"]["structuredContent"]["error"]["code"],
            "too_large"
        );
    }
    let searched = send_rpc(json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "_meta": meta,
            "name": "search_items",
            "arguments": {"query": "End-to-end"}
        }
    }));
    assert_eq!(searched["result"]["isError"], false, "{searched}");
    assert_eq!(
        searched["result"]["structuredContent"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let pending = json!({
        "jsonrpc": "2.0", "id": 6, "method": "tools/call",
        "params": {"name": "search_items", "arguments": {"query": "await-cancel"}}
    });
    let cancel = json!({
        "jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 6}
    });
    let replacement = json!({
        "jsonrpc": "2.0", "id": 6, "method": "tools/call",
        "params": {"name": "search_items", "arguments": {"query": "End-to-end"}}
    });
    for request in [&pending, &pending, &cancel, &replacement] {
        writeln!(stdin, "{request}").unwrap();
    }
    stdin.flush().unwrap();
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], 6);
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(
        reply["result"]["structuredContent"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success());
    server.stop();
}
