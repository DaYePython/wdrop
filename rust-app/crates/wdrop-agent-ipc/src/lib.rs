use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io,
    marker::PhantomData,
    path::Path,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
use wdrop_agent_protocol::{
    AgentBridgeFrame, AgentToolCall, AgentToolError, AgentToolResult, BRIDGE_VERSION, CallId,
    CallToken, FrameError, FrameReader, PeerKey, write_json_line,
};

#[cfg(unix)]
#[path = "unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

pub use platform::{LocalConnection, LocalListener};

pub fn location_file(standard: &Path) -> std::path::PathBuf {
    let name = standard.file_name().unwrap_or_default().to_string_lossy();
    standard.with_file_name(format!(".{name}-location.json"))
}

#[derive(Clone, Debug)]
pub struct Endpoint {
    name: String,
}

impl Endpoint {
    pub fn from_name(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }

    pub fn for_data_directory(root: &Path) -> Self {
        #[cfg(unix)]
        {
            let name = root.join("agent.sock").to_string_lossy().into_owned();
            if name.len() < 104 {
                return Self { name };
            }
            let digest = Sha256::digest(name.as_bytes());
            let suffix: String = digest[..16]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            let user = unsafe { libc::geteuid() };
            Self {
                name: format!("/tmp/wdrop-{user}-{suffix}.sock"),
            }
        }
        #[cfg(windows)]
        {
            let normalized = root
                .to_string_lossy()
                .replace('/', "\\")
                .to_ascii_lowercase();
            let trimmed = normalized.trim_end_matches('\\');
            let mut hasher = Sha256::new();
            hasher.update(trimmed.as_bytes());
            let digest = hasher.finalize();
            let mut suffix = String::with_capacity(32);
            for byte in &digest[..16] {
                use std::fmt::Write as _;
                let _ = write!(suffix, "{byte:02x}");
            }
            Self {
                name: format!(r"\\.\pipe\wdrop-agent-{suffix}"),
            }
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

pub trait PeerAuthorizer<P>: Send + Sync {
    fn authorize(&self, connection: &LocalConnection) -> Option<P>;
}

impl<P, T> PeerAuthorizer<P> for Arc<T>
where
    T: PeerAuthorizer<P> + ?Sized,
{
    fn authorize(&self, connection: &LocalConnection) -> Option<P> {
        (**self).authorize(connection)
    }
}

impl<P, T> PeerAuthorizer<P> for Box<T>
where
    T: PeerAuthorizer<P> + ?Sized,
{
    fn authorize(&self, connection: &LocalConnection) -> Option<P> {
        (**self).authorize(connection)
    }
}

pub trait CallHandler<P>: Send + Sync {
    fn handle(&self, peer: &P, call: AgentToolCall, token: &CallToken) -> AgentToolResult;
}

struct ActiveSession {
    peer_key: String,
    ready: bool,
    connection: LocalConnection,
    writer: Arc<Mutex<LocalConnection>>,
    calls: Arc<Mutex<HashMap<CallId, CallToken>>>,
}

pub struct BridgeServer<P, A, H>
where
    P: PeerKey + Clone + Send + Sync + 'static,
    A: PeerAuthorizer<P> + 'static,
    H: CallHandler<P> + 'static,
{
    listener: Arc<LocalListener>,
    running: Arc<AtomicBool>,
    suspended: Arc<AtomicBool>,
    drained: Arc<(Mutex<usize>, Condvar)>,
    sessions: Arc<Mutex<HashMap<Uuid, ActiveSession>>>,
    changed: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    peer: PhantomData<(P, A, H)>,
}

impl<P, A, H> BridgeServer<P, A, H>
where
    P: PeerKey + Clone + Send + Sync + 'static,
    A: PeerAuthorizer<P> + 'static,
    H: CallHandler<P> + 'static,
{
    pub fn start(
        endpoint: &Endpoint,
        authorizer: A,
        handler: H,
        changed: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    ) -> io::Result<Self> {
        let listener = Arc::new(LocalListener::bind(endpoint)?);
        let running = Arc::new(AtomicBool::new(true));
        let suspended = Arc::new(AtomicBool::new(false));
        let drained = Arc::new((Mutex::new(0), Condvar::new()));
        let sessions = Arc::new(Mutex::new(HashMap::new()));
        let authorizer = Arc::new(authorizer);
        let handler = Arc::new(handler);
        let thread_listener = listener.clone();
        let thread_running = running.clone();
        let thread_suspended = suspended.clone();
        let thread_drained = drained.clone();
        let thread_sessions = sessions.clone();
        let thread_handler = handler.clone();
        let thread_authorizer = authorizer.clone();
        let thread_changed = changed.clone();
        let thread = std::thread::spawn(move || {
            while thread_running.load(Ordering::SeqCst) {
                match thread_listener.accept() {
                    Ok(Some(connection)) => {
                        let authorizer = thread_authorizer.clone();
                        let handler = thread_handler.clone();
                        let running = thread_running.clone();
                        let suspended = thread_suspended.clone();
                        let drained = thread_drained.clone();
                        let sessions = thread_sessions.clone();
                        let changed = thread_changed.clone();
                        std::thread::spawn(move || {
                            let _ = serve_connection(
                                connection, authorizer, handler, running, suspended, drained,
                                sessions, changed,
                            );
                        });
                    }
                    Ok(None) => {
                        if thread_running.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                    }
                    Err(_) => {
                        if thread_running.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            }
        });
        Ok(Self {
            listener,
            running,
            suspended,
            drained,
            sessions,
            changed,
            thread: Mutex::new(Some(thread)),
            peer: PhantomData,
        })
    }

    pub fn connection_count(&self) -> usize {
        distinct_ready_peers(&self.sessions.lock().unwrap())
    }

    /// Cancels all in-flight calls belonging to `peer_key` and responds with `AccessDenied`
    /// immediately, discarding any late results produced by their worker threads.
    pub fn cancel_calls(&self, peer_key: &str) {
        let targets: Vec<(Arc<Mutex<LocalConnection>>, Vec<(CallId, CallToken)>)> = {
            let active = self.sessions.lock().unwrap();
            active
                .values()
                .filter(|session| session.peer_key == peer_key)
                .map(|session| {
                    let drained: Vec<_> = session.calls.lock().unwrap().drain().collect();
                    (session.writer.clone(), drained)
                })
                .collect()
        };
        for (writer, calls) in targets {
            for (id, token) in calls {
                token.cancel();
                let _ = write_result(
                    &writer,
                    id,
                    AgentToolResult::failure(AgentToolError::AccessDenied, None),
                );
            }
        }
    }

    /// Closes all active client connections (e.g. when Agent Access is turned off globally).
    pub fn close_connections(&self) {
        let active: Vec<(LocalConnection, Vec<CallToken>)> = {
            let mut map = self.sessions.lock().unwrap();
            let list = map
                .drain()
                .map(|(_, session)| {
                    let tokens = session
                        .calls
                        .lock()
                        .unwrap()
                        .drain()
                        .map(|(_, token)| token)
                        .collect();
                    (session.connection, tokens)
                })
                .collect();
            list
        };
        if let Some(changed) = &self.changed {
            changed(0);
        }
        for (connection, tokens) in active {
            for token in tokens {
                token.cancel();
            }
            connection.shutdown();
        }
    }

    pub fn suspend_and_drain(&self) {
        self.suspended.store(true, Ordering::SeqCst);
        let (lock, condition) = &*self.drained;
        let mut running = lock.lock().unwrap();
        while *running > 0 {
            running = condition.wait(running).unwrap();
        }
    }

    pub fn resume(&self) {
        self.suspended.store(false, Ordering::SeqCst);
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.listener.wake();
        self.close_connections();
    }
}

impl<P, A, H> Drop for BridgeServer<P, A, H>
where
    P: PeerKey + Clone + Send + Sync + 'static,
    A: PeerAuthorizer<P> + 'static,
    H: CallHandler<P> + 'static,
{
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
    }
}

fn distinct_ready_peers(sessions: &HashMap<Uuid, ActiveSession>) -> usize {
    sessions
        .values()
        .filter(|session| session.ready)
        .map(|session| session.peer_key.as_str())
        .collect::<HashSet<_>>()
        .len()
}

#[allow(clippy::too_many_arguments)]
fn serve_connection<P, A, H>(
    connection: LocalConnection,
    authorizer: Arc<A>,
    handler: Arc<H>,
    running: Arc<AtomicBool>,
    suspended: Arc<AtomicBool>,
    drained: Arc<(Mutex<usize>, Condvar)>,
    sessions: Arc<Mutex<HashMap<Uuid, ActiveSession>>>,
    changed: Option<Arc<dyn Fn(usize) + Send + Sync>>,
) -> io::Result<()>
where
    P: PeerKey + Clone + Send + Sync + 'static,
    A: PeerAuthorizer<P> + 'static,
    H: CallHandler<P> + 'static,
{
    let Some(peer) = authorizer.authorize(&connection) else {
        connection.shutdown();
        return Ok(());
    };
    let key = peer.agent_key();
    let session_id = Uuid::new_v4();
    let reader_connection = connection.try_clone()?;
    let control_connection = connection.try_clone()?;
    let writer = Arc::new(Mutex::new(connection));
    let calls: Arc<Mutex<HashMap<CallId, CallToken>>> = Arc::new(Mutex::new(HashMap::new()));

    let mut active = sessions.lock().unwrap();
    if !running.load(Ordering::SeqCst) || active.len() >= 32 {
        return Ok(());
    }
    active.insert(
        session_id,
        ActiveSession {
            peer_key: key,
            ready: false,
            connection: control_connection,
            writer: writer.clone(),
            calls: calls.clone(),
        },
    );
    drop(active);

    let result = (|| -> io::Result<()> {
        let mut reader = FrameReader::new(reader_connection);
        let Some(frame) = reader.read_frame().map_err(frame_error)? else {
            return Ok(());
        };
        let frame: AgentBridgeFrame = serde_json::from_slice(&frame)?;
        if !matches!(frame, AgentBridgeFrame::Hello { version } if version == BRIDGE_VERSION) {
            return Ok(());
        }
        write_frame(
            &writer,
            &AgentBridgeFrame::Ready {
                version: BRIDGE_VERSION,
            },
        )
        .map_err(frame_error)?;
        {
            let mut active = sessions.lock().unwrap();
            if let Some(entry) = active.get_mut(&session_id) {
                entry.ready = true;
            }
            let count = distinct_ready_peers(&active);
            drop(active);
            if let Some(changed) = &changed {
                changed(count);
            }
        }
        loop {
            if !running.load(Ordering::SeqCst) {
                break;
            }
            let frame = match reader.read_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(_) => break,
            };
            let frame: AgentBridgeFrame = match serde_json::from_slice(&frame) {
                Ok(frame) => frame,
                Err(_) => break,
            };
            match frame {
                AgentBridgeFrame::Call { id, request } => {
                    let active = sessions.lock().unwrap();
                    if !active.contains_key(&session_id) {
                        break;
                    }
                    let mut pending = calls.lock().unwrap();
                    if pending.contains_key(&id) {
                        continue;
                    }
                    let mut count = drained.0.lock().unwrap();
                    let rejection =
                        if suspended.load(Ordering::SeqCst) || !running.load(Ordering::SeqCst) {
                            Some(AgentToolResult::failure(AgentToolError::Unavailable, None))
                        } else if pending.len() >= 64 {
                            Some(AgentToolResult::failure(
                                AgentToolError::RateLimited,
                                Some(1),
                            ))
                        } else {
                            None
                        };
                    if let Some(response) = rejection {
                        drop(count);
                        drop(pending);
                        drop(active);
                        let _ = write_result(&writer, id, response);
                        continue;
                    }
                    *count += 1;
                    drop(count);
                    let token = CallToken::new();
                    pending.insert(id, token.clone());
                    drop(pending);
                    drop(active);
                    let handler = handler.clone();
                    let peer = peer.clone();
                    let writer = writer.clone();
                    let calls = calls.clone();
                    let drained = drained.clone();
                    std::thread::spawn(move || {
                        let response = handler.handle(&peer, request, &token);
                        let still_owned = {
                            let mut pending = calls.lock().unwrap();
                            pending
                                .get(&id)
                                .is_some_and(|current| current.same_call(&token))
                                && pending.remove(&id).is_some()
                        };
                        if still_owned {
                            let _ = write_result(&writer, id, response);
                        }
                        let mut count = drained.0.lock().unwrap();
                        *count -= 1;
                        if *count == 0 {
                            drained.1.notify_all();
                        }
                    });
                }
                AgentBridgeFrame::Cancel { id } => {
                    if let Some(token) = calls.lock().unwrap().remove(&id) {
                        token.cancel();
                    }
                }
                AgentBridgeFrame::Hello { .. }
                | AgentBridgeFrame::Ready { .. }
                | AgentBridgeFrame::Result { .. } => break,
            }
        }
        Ok(())
    })();

    for (_, token) in calls.lock().unwrap().drain() {
        token.cancel();
    }
    let count = {
        let mut active = sessions.lock().unwrap();
        let removed = active.remove(&session_id);
        removed.and_then(|s| s.ready.then(|| distinct_ready_peers(&active)))
    };
    if let (Some(count), Some(changed)) = (count, &changed) {
        changed(count);
    }
    result
}

fn write_frame(
    writer: &Arc<Mutex<LocalConnection>>,
    frame: &AgentBridgeFrame,
) -> Result<(), FrameError> {
    let mut writer = writer.lock().unwrap();
    write_json_line(&mut *writer, frame)
}

fn write_result(
    writer: &Arc<Mutex<LocalConnection>>,
    id: CallId,
    response: AgentToolResult,
) -> Result<(), FrameError> {
    match write_frame(&writer, &AgentBridgeFrame::Result { id, response }) {
        Err(FrameError::TooLarge) => write_frame(
            &writer,
            &AgentBridgeFrame::Result {
                id,
                response: AgentToolResult::failure(AgentToolError::TooLarge, None),
            },
        ),
        other => other,
    }
}

pub struct BridgeClient {
    endpoint: Endpoint,
    state: Arc<Mutex<ClientState>>,
}

#[derive(Default)]
struct ClientState {
    connection: Option<LocalConnection>,
    generation: u64,
    pending: HashMap<CallId, std::sync::mpsc::Sender<AgentToolResult>>,
}

impl ClientState {
    fn disconnect(&mut self) {
        if let Some(connection) = self.connection.take() {
            connection.shutdown();
        }
        for (_, sender) in self.pending.drain() {
            let _ = sender.send(AgentToolResult::failure(AgentToolError::Unavailable, None));
        }
    }
}

impl BridgeClient {
    pub fn new(endpoint: Endpoint) -> Self {
        Self {
            endpoint,
            state: Arc::new(Mutex::new(ClientState::default())),
        }
    }

    pub fn call(
        &self,
        request: AgentToolCall,
    ) -> (CallId, std::sync::mpsc::Receiver<AgentToolResult>) {
        let (sender, receiver) = std::sync::mpsc::channel();
        let id = CallId::new();
        let mut state = self.state.lock().unwrap();
        if state.pending.len() >= 64 {
            let _ = sender.send(AgentToolResult::failure(
                AgentToolError::RateLimited,
                Some(1),
            ));
            return (id, receiver);
        }
        if self.ensure_connection(&mut state).is_err() {
            let _ = sender.send(AgentToolResult::failure(AgentToolError::Unavailable, None));
            return (id, receiver);
        }
        let connection = state.connection.as_mut().expect("已连接到 Agent");
        match write_json_line(connection, &AgentBridgeFrame::Call { id, request }) {
            Ok(()) => {
                state.pending.insert(id, sender);
            }
            Err(FrameError::TooLarge) => {
                let _ = sender.send(AgentToolResult::failure(AgentToolError::TooLarge, None));
            }
            Err(_) => {
                state.disconnect();
                let _ = sender.send(AgentToolResult::failure(AgentToolError::Unavailable, None));
            }
        }
        (id, receiver)
    }

    pub fn cancel(&self, id: CallId) {
        let mut state = self.state.lock().unwrap();
        if state.pending.remove(&id).is_some()
            && let Some(connection) = state.connection.as_mut()
            && write_json_line(connection, &AgentBridgeFrame::Cancel { id }).is_err()
        {
            state.disconnect();
        }
    }

    pub fn close(&self) {
        self.state.lock().unwrap().disconnect();
    }

    fn ensure_connection(&self, state: &mut ClientState) -> io::Result<()> {
        if state.connection.is_some() {
            return Ok(());
        }
        let mut connection = None;
        for _ in 0..25 {
            match LocalConnection::connect(&self.endpoint) {
                Ok(value) => {
                    connection = Some(value);
                    break;
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => return Err(error),
            }
        }
        let mut connection = connection.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "agent endpoint is not listening")
        })?;
        write_json_line(
            &mut connection,
            &AgentBridgeFrame::Hello {
                version: BRIDGE_VERSION,
            },
        )
        .map_err(frame_error)?;
        let mut reader = FrameReader::new(connection.try_clone()?);
        let frame = reader
            .read_frame()
            .map_err(frame_error)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "bridge closed"))?;
        let frame: AgentBridgeFrame = serde_json::from_slice(&frame)?;
        if !matches!(frame, AgentBridgeFrame::Ready { version } if version == BRIDGE_VERSION) {
            connection.shutdown();
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bridge rejected version",
            ));
        }
        state.connection = Some(connection);
        state.generation = state.generation.wrapping_add(1);
        let generation = state.generation;
        let reader_state = self.state.clone();
        std::thread::spawn(move || {
            while let Ok(Some(frame)) = reader.read_frame() {
                let Ok(frame) = serde_json::from_slice::<AgentBridgeFrame>(&frame) else {
                    break;
                };
                match frame {
                    AgentBridgeFrame::Result { id, response } => {
                        let mut current = reader_state.lock().unwrap();
                        if current.generation != generation {
                            return;
                        }
                        if let Some(sender) = current.pending.remove(&id) {
                            let _ = sender.send(response);
                        }
                    }
                    _ => break,
                }
            }
            let mut current = reader_state.lock().unwrap();
            if current.generation == generation {
                current.disconnect();
            }
        });
        Ok(())
    }
}

impl Drop for BridgeClient {
    fn drop(&mut self) {
        self.close();
    }
}

fn frame_error(error: FrameError) -> io::Error {
    match error {
        FrameError::Io(error) => error,
        other => io::Error::new(io::ErrorKind::InvalidData, other),
    }
}

pub fn wait_result(
    receiver: std::sync::mpsc::Receiver<AgentToolResult>,
    timeout: Duration,
) -> AgentToolResult {
    receiver
        .recv_timeout(timeout)
        .unwrap_or_else(|_| AgentToolResult::failure(AgentToolError::Unavailable, None))
}

pub fn elapsed_since(start: Instant) -> Duration {
    start.elapsed()
}

pub fn text_id(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

pub fn uuid() -> Uuid {
    Uuid::new_v4()
}
