use serde_json::Value;
use std::{
    collections::HashMap,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use wdrop_agent_ipc::{BridgeClient, Endpoint};
use wdrop_agent_protocol::{
    AgentToolError, AgentToolResult, FrameError, FrameReader, McpAction, McpSession,
    write_json_line,
};

fn main() {
    let endpoint = endpoint();
    let client = Arc::new(BridgeClient::new(endpoint));
    let output = Arc::new(Mutex::new(io::stdout()));
    let pending: Arc<Mutex<HashMap<String, wdrop_agent_protocol::CallId>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let mut session = McpSession::new(env!("CARGO_PKG_VERSION"));
    let mut input = FrameReader::new(io::stdin());
    loop {
        match input.read_frame() {
            Ok(Some(frame)) => match session.receive(&frame) {
                McpAction::Reply(reply) => {
                    if write_line(&output, &reply).is_err() {
                        break;
                    }
                }
                McpAction::Call { id, modern, call } => {
                    let key = id_key(&id);
                    if pending.lock().unwrap().contains_key(&key) {
                        continue;
                    }
                    let (call_id, receiver) = client.call(call);
                    pending.lock().unwrap().insert(key.clone(), call_id);
                    let client = client.clone();
                    let output = output.clone();
                    let pending = pending.clone();
                    std::thread::spawn(move || {
                        let result = receiver
                            .recv_timeout(Duration::from_secs(120))
                            .unwrap_or_else(|_| {
                                client.cancel(call_id);
                                AgentToolResult::failure(AgentToolError::Unavailable, None)
                            });
                        let mut requests = pending.lock().unwrap();
                        if requests.get(&key) != Some(&call_id) {
                            return;
                        }
                        requests.remove(&key);
                        drop(requests);
                        let mut writer = output.lock().unwrap();
                        let reply = McpSession::reply(id.clone(), modern, &result);
                        if matches!(
                            write_json_line(&mut *writer, &reply),
                            Err(FrameError::TooLarge)
                        ) {
                            let failure = AgentToolResult::failure(AgentToolError::TooLarge, None);
                            let _ = write_json_line(
                                &mut *writer,
                                &McpSession::reply(id, modern, &failure),
                            );
                        }
                    });
                }
                McpAction::Cancel(id) => {
                    if let Some(call_id) = pending.lock().unwrap().remove(&id_key(&id)) {
                        client.cancel(call_id);
                    }
                }
                McpAction::Ignore => {}
            },
            Ok(None) => break,
            Err(FrameError::TooLarge) => {
                let _ = write_line(
                    &output,
                    &McpSession::rpc_error(Value::Null, -32700, "Message exceeds 16 MiB", None),
                );
                break;
            }
            Err(FrameError::Truncated) => {
                let _ = write_line(
                    &output,
                    &McpSession::rpc_error(Value::Null, -32700, "Incomplete message", None),
                );
                break;
            }
            Err(FrameError::Json(_)) => {
                let _ = write_line(
                    &output,
                    &McpSession::rpc_error(Value::Null, -32700, "Parse error", None),
                );
            }
            Err(FrameError::Io(_)) => {
                break;
            }
        }
    }
    client.close();
}

fn write_line(output: &Arc<Mutex<io::Stdout>>, value: &Value) -> io::Result<()> {
    let mut output = output.lock().unwrap();
    let res = write_json_line(&mut *output, value).map_err(|error| match error {
        FrameError::Io(error) => error,
        other => io::Error::new(io::ErrorKind::InvalidData, other),
    });
    let _ = output.flush();
    res
}

fn id_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

fn endpoint() -> Endpoint {
    if let Ok(value) = std::env::var("WDROP_AGENT_ENDPOINT")
        && !value.is_empty()
    {
        return Endpoint::from_name(value);
    }
    if let Some(value) = std::env::var_os("WDROP_DATA_DIRECTORY")
        && !value.is_empty()
    {
        return Endpoint::for_data_directory(&PathBuf::from(value));
    }
    if let Some(standard) = standard_data_directory()
        && let Some(directory) = read_metadata_directory(&wdrop_agent_ipc::location_file(&standard))
    {
        return Endpoint::for_data_directory(&directory);
    }
    if let Ok(executable) = std::env::current_exe()
        && let Some(directory) = executable.parent()
    {
        let metadata = directory.join("wdrop-mcp.json");
        if let Some(dir) = read_metadata_directory(&metadata) {
            return Endpoint::for_data_directory(&dir);
        }
        if directory.ends_with("Contents/MacOS")
            && let Some(parent) = directory.parent()
        {
            let bundled = parent.join("Resources").join("wdrop-mcp.json");
            if let Some(dir) = read_metadata_directory(&bundled) {
                return Endpoint::for_data_directory(&dir);
            }
        }
    }
    if let Some(standard) = standard_data_directory() {
        return Endpoint::for_data_directory(&standard);
    }
    Endpoint::from_name("wdrop-agent-unconfigured")
}

fn read_metadata_directory(path: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(path).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    let directory = PathBuf::from(value["dataDirectory"].as_str()?);
    directory.is_absolute().then_some(directory)
}

fn standard_data_directory() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join("Library").join("Application Support"));

    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|home| home.join("AppData").join("Local"))
        });

    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .map(|home| home.join(".local").join("share"))
        });

    #[cfg(not(any(unix, windows)))]
    let base = std::env::var_os("HOME").map(PathBuf::from);

    let name = option_env!("WDROP_APP_DATA_DIRECTORY").unwrap_or("wdrop-rust-dev");
    base.map(|dir| dir.join(name))
}
