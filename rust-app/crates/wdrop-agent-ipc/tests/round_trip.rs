use serde_json::{Map, Value, json};
use std::{
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use wdrop_agent_ipc::{
    BridgeClient, BridgeServer, CallHandler, Endpoint, LocalConnection, PeerAuthorizer, wait_result,
};
use wdrop_agent_protocol::{
    AgentBridgeFrame, AgentClientInfo, AgentTool, AgentToolCall, AgentToolError, AgentToolResult,
    CallToken, MAX_FRAME_SIZE, PeerKey, write_json_line,
};

#[derive(Clone)]
struct TestPeer(&'static str);

impl PeerKey for TestPeer {
    fn agent_key(&self) -> String {
        self.0.into()
    }
}

struct TestAuthorizer {
    allow: bool,
}

impl PeerAuthorizer<TestPeer> for TestAuthorizer {
    fn authorize(&self, _connection: &LocalConnection) -> Option<TestPeer> {
        self.allow.then_some(TestPeer("test-peer"))
    }
}

struct TestHandler;

impl CallHandler<TestPeer> for TestHandler {
    fn handle(&self, _peer: &TestPeer, call: AgentToolCall, token: &CallToken) -> AgentToolResult {
        if let Some(mode) = call.arguments.get("mode").and_then(Value::as_str) {
            match mode {
                "wait_cancel" => {
                    for _ in 0..200 {
                        if token.is_cancelled() {
                            return AgentToolResult::failure(AgentToolError::Unavailable, None);
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                "oversized_result" => {
                    let mut data = Map::new();
                    data.insert("blob".into(), json!("r".repeat(MAX_FRAME_SIZE + 64)));
                    return AgentToolResult::success(data, None);
                }
                "slow" => {
                    std::thread::sleep(Duration::from_millis(150));
                }
                _ => {}
            }
        }
        let mut data = Map::new();
        data.insert("tool".into(), json!(call.tool.name()));
        if let Some(seq) = call.arguments.get("seq") {
            data.insert("seq".into(), seq.clone());
        }
        AgentToolResult::success(data, None)
    }
}

fn call_with(mode: Option<&str>, seq: Option<usize>) -> AgentToolCall {
    let mut arguments = Map::new();
    if let Some(mode) = mode {
        arguments.insert("mode".into(), json!(mode));
    }
    if let Some(seq) = seq {
        arguments.insert("seq".into(), json!(seq));
    }
    AgentToolCall {
        tool: AgentTool::SearchItems,
        arguments,
        client: AgentClientInfo::default(),
    }
}

#[test]
fn bridge_round_trips_concurrent_calls_over_the_platform_transport() {
    let directory = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::for_data_directory(directory.path());
    let server = BridgeServer::start(
        &endpoint,
        TestAuthorizer { allow: true },
        TestHandler,
        Some(Arc::new(|_| {})),
    )
    .unwrap();

    // Verify duplicate bind on the same active endpoint is rejected (AddrInUse).
    assert!(
        BridgeServer::start(&endpoint, TestAuthorizer { allow: true }, TestHandler, None).is_err()
    );

    let client_a = Arc::new(BridgeClient::new(endpoint.clone()));
    let client_b = Arc::new(BridgeClient::new(endpoint));

    // Concurrent calls on the same full-duplex connection (verifies no read/write deadlock)
    // plus a second connection from the same peer key (verifies distinct peer connection_count).
    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();
    for index in 0..4 {
        let client = if index < 3 {
            client_a.clone()
        } else {
            client_b.clone()
        };
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            let (_, receiver) = client.call(call_with(None, Some(index)));
            let result = wait_result(receiver, Duration::from_secs(5));
            assert_eq!(result.error, None);
            assert_eq!(result.data["seq"], json!(index));
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(server.connection_count(), 1);

    // Closing one of two connections from the same peer keeps connection_count == 1.
    client_b.close();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(server.connection_count(), 1);

    client_a.close();
    server.stop();
}

#[test]
fn duplicate_and_cancelled_bridge_ids_do_not_claim_the_replacement() {
    use wdrop_agent_protocol::{BRIDGE_VERSION, CallId, FrameReader};

    let directory = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::for_data_directory(directory.path());
    let server =
        BridgeServer::start(&endpoint, TestAuthorizer { allow: true }, TestHandler, None).unwrap();
    let mut connection = LocalConnection::connect(&endpoint).unwrap();
    let mut reader = FrameReader::new(connection.try_clone().unwrap());
    let mut receive = || -> AgentBridgeFrame {
        serde_json::from_slice(&reader.read_frame().unwrap().unwrap()).unwrap()
    };
    write_json_line(
        &mut connection,
        &AgentBridgeFrame::Hello {
            version: BRIDGE_VERSION,
        },
    )
    .unwrap();
    assert!(matches!(receive(), AgentBridgeFrame::Ready { .. }));
    let id = CallId::new();
    for frame in [
        AgentBridgeFrame::Call {
            id,
            request: call_with(Some("wait_cancel"), Some(1)),
        },
        AgentBridgeFrame::Call {
            id,
            request: call_with(None, Some(2)),
        },
        AgentBridgeFrame::Cancel { id },
        AgentBridgeFrame::Call {
            id,
            request: call_with(Some("slow"), Some(3)),
        },
    ] {
        write_json_line(&mut connection, &frame).unwrap();
    }
    let AgentBridgeFrame::Result {
        id: received,
        response,
    } = receive()
    else {
        panic!()
    };
    assert_eq!(received, id);
    assert_eq!(response.data.get("seq"), Some(&json!(3)));
    server.stop();
}

#[cfg(unix)]
#[test]
fn socket_cleanup_preserves_replaced_paths_and_reclaims_stale_sockets() {
    use std::{fs, os::unix::net::UnixListener};
    use wdrop_agent_ipc::LocalListener;

    let directory = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::for_data_directory(directory.path());
    let path = endpoint.name();
    drop(UnixListener::bind(path).unwrap());
    let listener = LocalListener::bind(&endpoint).unwrap();
    assert!(LocalListener::bind(&endpoint).is_err());
    fs::remove_file(path).unwrap();
    fs::write(path, b"keep").unwrap();
    drop(listener);
    assert!(LocalListener::bind(&endpoint).is_err());
    assert_eq!(fs::read(path).unwrap(), b"keep");
}

#[test]
fn rejects_unauthenticated_peers_and_incompatible_versions() {
    let directory = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::for_data_directory(directory.path());
    let dispatched = Arc::new(AtomicBool::new(false));

    struct SpyHandler(Arc<AtomicBool>);
    impl CallHandler<TestPeer> for SpyHandler {
        fn handle(&self, _: &TestPeer, _: AgentToolCall, _: &CallToken) -> AgentToolResult {
            self.0.store(true, Ordering::SeqCst);
            AgentToolResult::success(Map::new(), None)
        }
    }

    let server = BridgeServer::start(
        &endpoint,
        TestAuthorizer { allow: false },
        SpyHandler(dispatched.clone()),
        None,
    )
    .unwrap();
    let client = BridgeClient::new(endpoint.clone());
    let (_, rx) = client.call(call_with(None, None));
    assert_eq!(
        wait_result(rx, Duration::from_secs(3)).error,
        Some(AgentToolError::Unavailable)
    );
    assert!(!dispatched.load(Ordering::SeqCst));
    drop(server);

    // Now start an authorized server, send an incompatible Hello version first, then valid client.
    let server =
        BridgeServer::start(&endpoint, TestAuthorizer { allow: true }, TestHandler, None).unwrap();
    let mut raw = LocalConnection::connect(&endpoint).unwrap();
    write_json_line(&mut raw, &AgentBridgeFrame::Hello { version: 999 }).unwrap();
    drop(raw);

    let valid = BridgeClient::new(endpoint);
    let (_, rx) = valid.call(call_with(None, Some(42)));
    let res = wait_result(rx, Duration::from_secs(5));
    assert_eq!(res.error, None);
    assert_eq!(res.data["seq"], json!(42));
    valid.close();
    server.stop();
}

#[test]
fn reconnect_keeps_pending_calls_isolated_from_the_previous_reader() {
    let directory = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::for_data_directory(directory.path());
    let server =
        BridgeServer::start(&endpoint, TestAuthorizer { allow: true }, TestHandler, None).unwrap();
    let client = BridgeClient::new(endpoint);
    for sequence in 0..5 {
        let (_, old) = client.call(call_with(Some("wait_cancel"), None));
        client.close();
        let (_, new) = client.call(call_with(None, Some(sequence)));
        assert_eq!(
            wait_result(old, Duration::from_secs(2)).error,
            Some(AgentToolError::Unavailable)
        );
        assert_eq!(
            wait_result(new, Duration::from_secs(2)).data["seq"],
            json!(sequence)
        );
    }
    client.close();
    server.stop();
}

#[test]
fn cancel_revoke_drain_and_oversized_frames_keep_other_calls_healthy() {
    let directory = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::for_data_directory(directory.path());
    let server =
        BridgeServer::start(&endpoint, TestAuthorizer { allow: true }, TestHandler, None).unwrap();
    let client = BridgeClient::new(endpoint);

    // 1. Cancel one call keeps connection usable.
    let (cancel_id, cancel_rx) = client.call(call_with(Some("wait_cancel"), None));
    std::thread::sleep(Duration::from_millis(40));
    client.cancel(cancel_id);
    assert_eq!(
        wait_result(cancel_rx, Duration::from_secs(3)).error,
        Some(AgentToolError::Unavailable)
    );

    let (_, ok_rx) = client.call(call_with(None, Some(7)));
    assert_eq!(
        wait_result(ok_rx, Duration::from_secs(3)).data["seq"],
        json!(7)
    );

    // 2. Oversized request and oversized response only fail their own call with TooLarge.
    let mut huge_call = call_with(None, None);
    huge_call
        .arguments
        .insert("payload".into(), json!("x".repeat(MAX_FRAME_SIZE + 64)));
    let (_, huge_req_rx) = client.call(huge_call);
    assert_eq!(
        wait_result(huge_req_rx, Duration::from_secs(3)).error,
        Some(AgentToolError::TooLarge)
    );

    let (_, huge_res_rx) = client.call(call_with(Some("oversized_result"), None));
    assert_eq!(
        wait_result(huge_res_rx, Duration::from_secs(3)).error,
        Some(AgentToolError::TooLarge)
    );

    let (_, after_huge_rx) = client.call(call_with(None, Some(8)));
    assert_eq!(
        wait_result(after_huge_rx, Duration::from_secs(3)).data["seq"],
        json!(8)
    );

    // 3. Revoking access cancels in-flight call with AccessDenied and discards late result.
    let (_, revoked_rx) = client.call(call_with(Some("slow"), None));
    std::thread::sleep(Duration::from_millis(30));
    server.cancel_calls("test-peer");
    assert_eq!(
        wait_result(revoked_rx, Duration::from_secs(3)).error,
        Some(AgentToolError::AccessDenied)
    );

    // 4. Suspend & drain waits for in-flight calls and rejects new calls while suspended.
    let (_, drain_rx) = client.call(call_with(Some("slow"), Some(9)));
    std::thread::sleep(Duration::from_millis(30));
    let completed = Arc::new(AtomicUsize::new(0));
    let completed_check = completed.clone();
    let drain_waiter = std::thread::spawn(move || {
        let res = wait_result(drain_rx, Duration::from_secs(3));
        assert_eq!(res.error, None);
        completed_check.store(1, Ordering::SeqCst);
    });
    server.suspend_and_drain();
    drain_waiter.join().unwrap();
    assert_eq!(completed.load(Ordering::SeqCst), 1);

    let (_, while_suspended_rx) = client.call(call_with(None, None));
    assert_eq!(
        wait_result(while_suspended_rx, Duration::from_secs(3)).error,
        Some(AgentToolError::Unavailable)
    );

    server.resume();
    let (_, resumed_rx) = client.call(call_with(None, Some(10)));
    assert_eq!(
        wait_result(resumed_rx, Duration::from_secs(3)).data["seq"],
        json!(10)
    );

    client.close();
    server.stop();
}
