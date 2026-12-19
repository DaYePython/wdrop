use crc32fast::Hasher as Crc32;
use flate2::{Compression, write::DeflateEncoder};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum AgentSetupClient {
    ClaudeCode,
    Codex,
}

impl AgentSetupClient {
    pub const ALL: [Self; 2] = [Self::ClaudeCode, Self::Codex];

    pub const fn id(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "claude" => Some(Self::ClaudeCode),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    pub fn add_arguments(self, name: &str, helper: &str) -> Vec<String> {
        let mut args = vec!["mcp".to_owned(), "add".to_owned()];
        if self == Self::ClaudeCode {
            args.extend(["--scope", "user", "--transport", "stdio"].map(str::to_owned));
        }
        args.push(name.to_owned());
        args.push("--".to_owned());
        args.push(helper.to_owned());
        args
    }

    pub fn remove_arguments(self, name: &str) -> Vec<String> {
        let mut args = vec!["mcp".to_owned(), "remove".to_owned()];
        if self == Self::ClaudeCode {
            args.extend(["--scope", "user"].map(str::to_owned));
        }
        args.push(name.to_owned());
        args
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentSetupState {
    Unconfigured,
    Configured,
    Moved,
    Conflict,
    MissingCli,
    Failed,
}

impl AgentSetupState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unconfigured => "unconfigured",
            Self::Configured => "configured",
            Self::Moved => "moved",
            Self::Conflict => "conflict",
            Self::MissingCli => "missingCLI",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentSetupStatus {
    pub state: AgentSetupState,
    pub project_override: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum SavedEntry {
    Missing,
    Helper(String),
    Custom,
}

#[derive(Clone, Debug)]
struct FoundExecutable {
    path: PathBuf,
    search_path: String,
}

/// Manages MCP client discovery, configuration verification, non-destructive updates,
/// generic stdio command generation, and `.mcpb` desktop installer creation.
#[derive(Clone, Debug)]
pub struct AgentCliConfiguration {
    home: PathBuf,
    environment: HashMap<String, String>,
    codex_app: Option<PathBuf>,
}

impl Default for AgentCliConfiguration {
    fn default() -> Self {
        Self::from_env()
    }
}

impl AgentCliConfiguration {
    pub fn from_env() -> Self {
        let environment = std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        let home = std::env::home_dir().unwrap_or_default();
        Self::new(home, environment, default_codex_app_path())
    }

    pub fn new(
        home: PathBuf,
        environment: HashMap<String, String>,
        codex_app: Option<PathBuf>,
    ) -> Self {
        #[cfg(windows)]
        let environment = environment
            .into_iter()
            .map(|(key, value)| (key.to_ascii_uppercase(), value))
            .collect();
        Self {
            home,
            environment,
            codex_app,
        }
    }

    pub fn status(
        &self,
        client: AgentSetupClient,
        name: &str,
        helper: &Path,
        previous_helper: Option<&str>,
    ) -> AgentSetupStatus {
        if !is_usable_helper(helper) {
            return AgentSetupStatus {
                state: AgentSetupState::Failed,
                project_override: false,
            };
        }
        let executable = self.find_executable(client);
        if client == AgentSetupClient::Codex && executable.is_none() {
            return AgentSetupStatus {
                state: AgentSetupState::MissingCli,
                project_override: false,
            };
        }
        match self.inspect_entry(client, executable.as_ref(), name, helper, previous_helper) {
            Ok((_, mut saved)) => {
                if executable.is_none()
                    && matches!(
                        saved.state,
                        AgentSetupState::Unconfigured | AgentSetupState::Moved
                    )
                {
                    saved.state = AgentSetupState::MissingCli;
                }
                saved
            }
            Err(()) => AgentSetupStatus {
                state: AgentSetupState::Failed,
                project_override: false,
            },
        }
    }

    pub fn configure(
        &self,
        client: AgentSetupClient,
        name: &str,
        helper: &Path,
        previous_helper: Option<&str>,
        update: bool,
    ) -> AgentSetupStatus {
        if !is_usable_helper(helper) {
            return AgentSetupStatus {
                state: AgentSetupState::Failed,
                project_override: false,
            };
        }
        let Some(executable) = self.find_executable(client) else {
            return AgentSetupStatus {
                state: AgentSetupState::MissingCli,
                project_override: false,
            };
        };
        let helper_str = helper.to_string_lossy().into_owned();
        let Ok((entry, before)) =
            self.inspect_entry(client, Some(&executable), name, helper, previous_helper)
        else {
            return AgentSetupStatus {
                state: AgentSetupState::Failed,
                project_override: false,
            };
        };

        let run_result = match before.state {
            AgentSetupState::Unconfigured => self.add_entry(client, &executable, name, &helper_str),
            AgentSetupState::Moved if update => {
                if client == AgentSetupClient::ClaudeCode
                    && let SavedEntry::Helper(old_helper) = entry
                {
                    self.move_claude_entry(&executable, name, &old_helper, &helper_str)
                } else {
                    self.add_entry(client, &executable, name, &helper_str)
                }
            }
            _ => return before,
        };
        if run_result.is_err() {
            return AgentSetupStatus {
                state: AgentSetupState::Failed,
                project_override: false,
            };
        }

        match self.inspect_entry(client, Some(&executable), name, helper, previous_helper) {
            Ok((_, after)) if after.state == AgentSetupState::Configured => after,
            _ => AgentSetupStatus {
                state: AgentSetupState::Failed,
                project_override: false,
            },
        }
    }

    pub fn remove(&self, client: AgentSetupClient, name: &str, helper: &Path) -> AgentSetupStatus {
        let Some(executable) = self.find_executable(client) else {
            return AgentSetupStatus {
                state: AgentSetupState::MissingCli,
                project_override: false,
            };
        };
        let Ok((entry, before)) = self.inspect_entry(client, Some(&executable), name, helper, None)
        else {
            return AgentSetupStatus {
                state: AgentSetupState::Failed,
                project_override: false,
            };
        };
        let SavedEntry::Helper(saved_path) = entry else {
            return before;
        };
        if before.state != AgentSetupState::Configured {
            return before;
        }
        if client == AgentSetupClient::Codex
            && !self
                .can_move_codex_entry(&executable, name, &saved_path)
                .unwrap_or(false)
        {
            return AgentSetupStatus {
                state: AgentSetupState::Conflict,
                project_override: false,
            };
        }
        let args = client.remove_arguments(name);
        let Ok((code, _)) = self.run_cli(client, &executable, &args) else {
            return AgentSetupStatus {
                state: AgentSetupState::Failed,
                project_override: false,
            };
        };
        match self.inspect_entry(client, Some(&executable), name, helper, None) {
            Ok((SavedEntry::Missing, after)) if code == 0 => after,
            _ => AgentSetupStatus {
                state: AgentSetupState::Failed,
                project_override: false,
            },
        }
    }

    fn inspect_entry(
        &self,
        client: AgentSetupClient,
        executable: Option<&FoundExecutable>,
        name: &str,
        helper: &Path,
        previous: Option<&str>,
    ) -> Result<(SavedEntry, AgentSetupStatus), ()> {
        let mut project_override = false;
        let entry = match client {
            AgentSetupClient::ClaudeCode => {
                let config = self.read_claude_configuration()?;
                let user_entry = claude_entry_in(&config, name)?;
                if let Some(projects) = config.get("projects").and_then(Value::as_object) {
                    project_override = projects.values().any(|proj| {
                        let Some(obj) = proj.as_object() else {
                            return false;
                        };
                        match claude_entry_in(obj, name) {
                            Ok(SavedEntry::Missing) | Err(()) => false,
                            Ok(SavedEntry::Helper(path)) => {
                                normalize_path_key(Path::new(&path)) != normalize_path_key(helper)
                            }
                            Ok(SavedEntry::Custom) => true,
                        }
                    });
                }
                user_entry
            }
            AgentSetupClient::Codex => {
                let exe = executable.ok_or(())?;
                self.read_codex_entry(exe, name)?
            }
        };

        let helper_norm = normalize_path_key(helper);
        let state = match &entry {
            SavedEntry::Missing => AgentSetupState::Unconfigured,
            SavedEntry::Helper(path) if normalize_path_key(Path::new(path)) == helper_norm => {
                AgentSetupState::Configured
            }
            SavedEntry::Helper(path) if previous == Some(path.as_str()) => {
                if client == AgentSetupClient::Codex
                    && let Some(exe) = executable
                {
                    if self.can_move_codex_entry(exe, name, path)? {
                        AgentSetupState::Moved
                    } else {
                        AgentSetupState::Conflict
                    }
                } else {
                    AgentSetupState::Moved
                }
            }
            _ => AgentSetupState::Conflict,
        };

        Ok((
            entry,
            AgentSetupStatus {
                state,
                project_override,
            },
        ))
    }

    fn read_claude_configuration(&self) -> Result<Map<String, Value>, ()> {
        let dir = if let Some(custom) = self
            .environment
            .get("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
        {
            let path = PathBuf::from(custom);
            if !path.is_absolute() {
                return Err(());
            }
            path
        } else {
            self.home.clone()
        };
        let config_path = dir.join(".claude.json");
        match fs::read(&config_path) {
            Ok(bytes) => {
                let val: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
                val.as_object().cloned().ok_or(())
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
            Err(_) => Err(()),
        }
    }

    fn read_codex_entry(&self, executable: &FoundExecutable, name: &str) -> Result<SavedEntry, ()> {
        let args = ["mcp", "list", "--json"].map(str::to_owned);
        let (code, output) = self.run_cli(AgentSetupClient::Codex, executable, &args)?;
        if code != 0 {
            return Err(());
        }
        let entries: Vec<Value> = serde_json::from_slice(&output).map_err(|_| ())?;
        if !entries.iter().all(|item| item["name"].is_string()) {
            return Err(());
        }
        let matches: Vec<&Value> = entries
            .iter()
            .filter(|item| item["name"].as_str() == Some(name))
            .collect();
        let Some(first) = matches.first() else {
            return Ok(SavedEntry::Missing);
        };
        if matches.len() != 1 {
            return Ok(SavedEntry::Custom);
        }
        let Some(transport) = enabled_codex_transport(first) else {
            return Ok(SavedEntry::Custom);
        };
        let Some(command) = transport.get("command").and_then(Value::as_str) else {
            return Ok(SavedEntry::Custom);
        };
        if !Path::new(command).is_absolute()
            || !["args", "env", "env_vars", "cwd"]
                .iter()
                .all(|k| transport.get(*k).is_none_or(json_value_is_empty))
        {
            return Ok(SavedEntry::Custom);
        }
        Ok(SavedEntry::Helper(command.to_owned()))
    }

    fn can_move_codex_entry(
        &self,
        executable: &FoundExecutable,
        name: &str,
        expected_path: &str,
    ) -> Result<bool, ()> {
        let args = [
            "mcp".to_owned(),
            "get".to_owned(),
            name.to_owned(),
            "--json".to_owned(),
        ];
        let (code, output) = self.run_cli(AgentSetupClient::Codex, executable, &args)?;
        if code != 0 {
            return Ok(false);
        }
        let entry = serde_json::from_slice(&output).map_err(|_| ())?;
        Ok(is_managed_codex_entry(&entry, name, expected_path))
    }

    fn add_entry(
        &self,
        client: AgentSetupClient,
        executable: &FoundExecutable,
        name: &str,
        helper: &str,
    ) -> Result<(), ()> {
        let args = client.add_arguments(name, helper);
        let (code, _) = self.run_cli(client, executable, &args)?;
        (code == 0).then_some(()).ok_or(())
    }

    fn move_claude_entry(
        &self,
        executable: &FoundExecutable,
        name: &str,
        old_helper: &str,
        new_helper: &str,
    ) -> Result<(), ()> {
        let remove_args = AgentSetupClient::ClaudeCode.remove_arguments(name);
        let result = (|| -> Result<(), ()> {
            let (code, _) = self.run_cli(AgentSetupClient::ClaudeCode, executable, &remove_args)?;
            if code != 0
                || claude_entry_in(&self.read_claude_configuration()?, name)? != SavedEntry::Missing
            {
                return Err(());
            }
            self.add_entry(AgentSetupClient::ClaudeCode, executable, name, new_helper)?;
            match claude_entry_in(&self.read_claude_configuration()?, name)? {
                SavedEntry::Helper(saved)
                    if normalize_path_key(Path::new(&saved))
                        == normalize_path_key(Path::new(new_helper)) =>
                {
                    Ok(())
                }
                _ => Err(()),
            }
        })();
        if result.is_err()
            && let Ok(cfg) = self.read_claude_configuration()
            && claude_entry_in(&cfg, name) == Ok(SavedEntry::Missing)
        {
            let _ = self.add_entry(AgentSetupClient::ClaudeCode, executable, name, old_helper);
        }
        result
    }

    fn search_directories(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(path_var) = self.environment.get("PATH") {
            dirs.extend(std::env::split_paths(path_var));
        }
        for rel in [
            ".local/bin",
            ".volta/bin",
            ".bun/bin",
            ".cargo/bin",
            ".asdf/bin",
        ] {
            dirs.push(self.home.join(rel));
        }
        #[cfg(target_os = "macos")]
        dirs.push(self.home.join("Library/pnpm"));
        #[cfg(windows)]
        {
            if let Some(appdata) = self.environment.get("APPDATA") {
                dirs.push(PathBuf::from(appdata).join("npm"));
            }
            if let Some(localappdata) = self.environment.get("LOCALAPPDATA") {
                let local = PathBuf::from(localappdata);
                dirs.push(local.join("pnpm"));
                dirs.push(local.join("Microsoft/WinGet/Links"));
            }
            dirs.push(self.home.join("scoop/shims"));
        }
        if let Some(pnpm) = self.environment.get("PNPM_HOME") {
            dirs.push(PathBuf::from(pnpm));
        }
        if let Some(nvm_bin) = self.environment.get("NVM_BIN") {
            dirs.push(PathBuf::from(nvm_bin));
        }
        let directory = |key: &str, fallback: PathBuf| {
            self.environment
                .get(key)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .unwrap_or(fallback)
        };
        let data = directory("XDG_DATA_HOME", self.home.join(".local/share"));
        let config = directory("XDG_CONFIG_HOME", self.home.join(".config"));
        dirs.push(data.join("pnpm"));
        dirs.push(directory("ASDF_DATA_DIR", self.home.join(".asdf")).join("shims"));
        dirs.push(directory("MISE_DATA_DIR", data.join("mise")).join("shims"));
        for root in [
            directory("NVM_DIR", self.home.join(".nvm")),
            config.join("nvm"),
        ] {
            let versions = root.join("versions/node");
            let Ok(read) = fs::read_dir(&versions) else {
                continue;
            };
            let mut node_versions: Vec<String> = read
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.starts_with('v'))
                .collect();
            node_versions.sort_by_cached_key(|name| descending_version(name));
            for ver in node_versions {
                dirs.push(versions.join(ver).join("bin"));
            }
        }

        #[cfg(target_os = "macos")]
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        #[cfg(unix)]
        dirs.extend(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
        let mut seen = HashSet::new();
        dirs.into_iter()
            .filter(|d| d.is_absolute() && seen.insert(normalize_path_key(d)))
            .collect()
    }

    fn find_executable(&self, client: AgentSetupClient) -> Option<FoundExecutable> {
        let dirs = self.search_directories();
        let base_name = client.id();
        let mut candidates = Vec::new();
        for dir in &dirs {
            #[cfg(windows)]
            {
                for ext in ["exe", "cmd", "bat"] {
                    candidates.push(dir.join(format!("{base_name}.{ext}")));
                }
            }
            #[cfg(not(windows))]
            {
                candidates.push(dir.join(base_name));
            }
        }
        if client == AgentSetupClient::Codex
            && let Some(app) = &self.codex_app
        {
            candidates
                .push(app.join("Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex"));
            candidates.push(app.join("Contents/Resources/codex"));
        }
        #[cfg(target_os = "macos")]
        if client == AgentSetupClient::ClaudeCode {
            let versions = self
                .home
                .join("Library/Application Support/Claude/claude-code");
            if let Ok(entries) = fs::read_dir(&versions) {
                let mut folders: Vec<String> = entries
                    .flatten()
                    .filter_map(|e| e.file_name().into_string().ok())
                    .collect();
                folders.sort_by_cached_key(|name| descending_version(name));
                for ver in folders {
                    let root = versions.join(ver);
                    if let Ok(builds) = fs::read_dir(&root) {
                        for build in builds.flatten() {
                            candidates.push(build.path().join("claude.app/Contents/MacOS/claude"));
                        }
                    }
                }
            }
        }

        let found = candidates
            .into_iter()
            .find(|path| is_executable_file(path))?;
        let bin_dir = found.parent()?.to_path_buf();
        let mut ordered = vec![bin_dir.clone()];
        let bin_key = normalize_path_key(&bin_dir);
        ordered.extend(
            dirs.into_iter()
                .filter(|d| normalize_path_key(d) != bin_key),
        );
        let search_path = std::env::join_paths(ordered)
            .ok()?
            .to_string_lossy()
            .into_owned();
        Some(FoundExecutable {
            path: found,
            search_path,
        })
    }

    fn run_cli(
        &self,
        client: AgentSetupClient,
        executable: &FoundExecutable,
        arguments: &[String],
    ) -> Result<(i32, Vec<u8>), ()> {
        #[cfg(target_os = "macos")]
        let mut command = {
            let sandbox = Path::new("/usr/bin/sandbox-exec");
            if sandbox.is_file() {
                let mut cmd = Command::new(sandbox);
                cmd.args(["-p", "(version 1) (allow default) (deny network*)"]);
                cmd.arg(&executable.path);
                cmd.args(arguments);
                cmd
            } else {
                let mut cmd = Command::new(&executable.path);
                cmd.args(arguments);
                cmd
            }
        };

        #[cfg(not(target_os = "macos"))]
        let mut command = {
            let mut cmd = Command::new(&executable.path);
            cmd.args(arguments);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            cmd
        };

        #[cfg(unix)]
        command.current_dir("/");
        #[cfg(windows)]
        command.current_dir(&self.home);
        command.env_clear();
        for (k, v) in &self.environment {
            command.env(k, v);
        }
        command.env("PATH", &executable.search_path);
        if client == AgentSetupClient::ClaudeCode {
            command.env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
            command.env("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = command.spawn().map_err(|_| ())?;
        let stdout = child.stdout.take().ok_or(())?;
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut output = Vec::new();
            let result = stdout.take(1024 * 1024 + 1).read_to_end(&mut output);
            let _ = sender.send(result.map(|_| output));
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            match child.try_wait().map_err(|_| ())? {
                Some(status) => break status,
                None if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(());
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        let output = receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| ())?
            .map_err(|_| ())?;
        if output.len() > 1024 * 1024 {
            return Err(());
        }
        Ok((status.code().unwrap_or(1), output))
    }
}

pub fn mcp_server_name_for_data_directory(data_root: &Path) -> String {
    data_root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("wdrop")
        .to_owned()
}

pub fn cli_command_for_copy(client: AgentSetupClient, name: &str, helper: &Path) -> String {
    let quoted_name = if name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        name.to_owned()
    } else {
        shell_quote(name)
    };
    let quoted_helper = shell_quote(&helper.to_string_lossy());
    match client {
        AgentSetupClient::ClaudeCode => format!(
            "claude mcp add --scope user --transport stdio {quoted_name} -- {quoted_helper}"
        ),
        AgentSetupClient::Codex => format!("codex mcp add {quoted_name} -- {quoted_helper}"),
    }
}

pub fn generic_mcp_json(name: &str, helper: &Path) -> String {
    let mut servers = Map::new();
    let mut entry = Map::new();
    entry.insert("command".into(), json!(helper.to_string_lossy()));
    servers.insert(name.to_owned(), Value::Object(entry));
    let mut root = Map::new();
    root.insert("mcpServers".into(), Value::Object(servers));
    serde_json::to_string_pretty(&Value::Object(root)).unwrap_or_else(|_| "{}".into())
}

pub fn shell_quote(value: &str) -> String {
    if cfg!(windows) {
        format!("'{}'", value.replace('\'', "''"))
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// Syncs `wdrop-mcp.json` beside the helper binary (when writable) so external MCP clients
/// launching `wdrop-mcp` without `WDROP_DATA_DIRECTORY` connect to the active store.
pub fn sync_helper_endpoint_metadata(helper: &Path, data_directory: &Path) {
    let Some(dir) = helper.parent() else {
        return;
    };
    if dir.ends_with("Contents/MacOS") {
        return;
    }
    let Ok(absolute) = std::path::absolute(data_directory) else {
        return;
    };
    let Some(directory) = absolute.to_str() else {
        return;
    };
    let target = dir.join("wdrop-mcp.json");
    let expected = json!({
        "dataDirectory": directory,
    });
    if let Ok(existing) = fs::read(&target)
        && serde_json::from_slice::<Value>(&existing).ok().as_ref() == Some(&expected)
    {
        return;
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(&expected) {
        let _ = write_atomically(&target, &bytes);
    }
}

fn write_atomically(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = destination.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
    let mut file = fs::File::create_new(&temporary)?;
    let result = file.write_all(bytes);
    drop(file);
    let result = result.and_then(|()| fs::rename(&temporary, destination));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// Writes a Claude Desktop `.mcpb` extension archive using pure-Rust ZIP framing
/// (no external `/usr/bin/zip` dependency, works on macOS, Windows, and Linux).
pub fn write_desktop_installer(
    destination: &Path,
    name: &str,
    version: &str,
    description: &str,
    helper: &Path,
) -> io::Result<()> {
    if !is_usable_helper(helper) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "找不到可执行的 wdrop-mcp",
        ));
    }
    let helper = helper
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "MCP 路径无法编码为 UTF-8"))?;
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(windows) {
        "win32"
    } else {
        "linux"
    };
    let launcher_name = if cfg!(windows) {
        "launch-wdrop.cmd"
    } else {
        "launch-wdrop"
    };
    let command = if cfg!(windows) {
        helper.to_owned()
    } else {
        format!("${{__dirname}}/{launcher_name}")
    };
    let manifest = json!({
        "author": {"name": "wdrop"},
        "compatibility": {"platforms": [platform]},
        "description": description,
        "display_name": name,
        "manifest_version": "0.3",
        "name": name,
        "server": {
            "entry_point": launcher_name,
            "mcp_config": {
                "args": [],
                "command": command,
            },
            "type": "binary",
        },
        "version": if version.is_empty() { "1.0.0" } else { version },
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let launcher_bytes = if cfg!(windows) {
        format!(
            "@echo off\r\nsetlocal DisableDelayedExpansion\r\nchcp 65001 >nul\r\n\"{}\"\r\n",
            helper.replace('%', "%%")
        )
        .into_bytes()
    } else {
        format!("#!/bin/sh\nexec {}\n", shell_quote(helper)).into_bytes()
    };

    let archive = build_zip_archive(&[
        ("manifest.json", &manifest_bytes, 0o644),
        (launcher_name, &launcher_bytes, 0o755),
    ])?;

    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    write_atomically(destination, &archive)
}

fn build_zip_archive(entries: &[(&str, &[u8], u32)]) -> io::Result<Vec<u8>> {
    struct CentralRecord {
        name: Vec<u8>,
        crc: u32,
        compressed_len: u32,
        uncompressed_len: u32,
        offset: u32,
        mode: u32,
    }

    let mut out = Vec::new();
    let mut central = Vec::with_capacity(entries.len());

    for &(name, data, mode) in entries {
        let offset = out.len() as u32;
        let mut hasher = Crc32::new();
        hasher.update(data);
        let crc = hasher.finalize();

        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data)?;
        let compressed = encoder.finish()?;

        let name_bytes = name.as_bytes().to_vec();
        let compressed_len = compressed.len() as u32;
        let uncompressed_len = data.len() as u32;

        // Local file header
        out.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
        out.extend_from_slice(&20_u16.to_le_bytes()); // version needed (2.0)
        out.extend_from_slice(&0_u16.to_le_bytes()); // flags
        out.extend_from_slice(&8_u16.to_le_bytes()); // method: deflate
        out.extend_from_slice(&0_u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0_u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&compressed_len.to_le_bytes());
        out.extend_from_slice(&uncompressed_len.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes()); // extra len
        out.extend_from_slice(&name_bytes);
        out.extend_from_slice(&compressed);

        central.push(CentralRecord {
            name: name_bytes,
            crc,
            compressed_len,
            uncompressed_len,
            offset,
            mode,
        });
    }

    let central_start = out.len() as u32;
    for rec in &central {
        out.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
        out.extend_from_slice(&0x0314_u16.to_le_bytes()); // version made by: Unix 2.0
        out.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0_u16.to_le_bytes()); // flags
        out.extend_from_slice(&8_u16.to_le_bytes()); // method: deflate
        out.extend_from_slice(&0_u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0_u16.to_le_bytes()); // mod date
        out.extend_from_slice(&rec.crc.to_le_bytes());
        out.extend_from_slice(&rec.compressed_len.to_le_bytes());
        out.extend_from_slice(&rec.uncompressed_len.to_le_bytes());
        out.extend_from_slice(&(rec.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes()); // extra len
        out.extend_from_slice(&0_u16.to_le_bytes()); // comment len
        out.extend_from_slice(&0_u16.to_le_bytes()); // disk number
        out.extend_from_slice(&0_u16.to_le_bytes()); // internal attrs
        let external_attrs = (0o100000 | rec.mode) << 16;
        out.extend_from_slice(&external_attrs.to_le_bytes());
        out.extend_from_slice(&rec.offset.to_le_bytes());
        out.extend_from_slice(&rec.name);
    }
    let central_size = (out.len() as u32) - central_start;

    // End of central directory
    out.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&(central.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u16).to_le_bytes());
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&central_start.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    Ok(out)
}

fn claude_entry_in(root: &Map<String, Value>, name: &str) -> Result<SavedEntry, ()> {
    let Some(servers_val) = root.get("mcpServers") else {
        return Ok(SavedEntry::Missing);
    };
    let servers = servers_val.as_object().ok_or(())?;
    let Some(raw) = servers.get(name) else {
        return Ok(SavedEntry::Missing);
    };
    let Some(obj) = raw.as_object() else {
        return Ok(SavedEntry::Custom);
    };
    match obj.get("type") {
        None => {}
        Some(Value::String(t)) if t == "stdio" => {}
        _ => return Ok(SavedEntry::Custom),
    }
    Ok(simple_helper_in(obj))
}

fn simple_helper_in(obj: &Map<String, Value>) -> SavedEntry {
    let Some(command) = obj.get("command").and_then(Value::as_str) else {
        return SavedEntry::Custom;
    };
    if !Path::new(command).is_absolute() {
        return SavedEntry::Custom;
    }
    let only_simple = obj
        .iter()
        .all(|(k, v)| matches!(k.as_str(), "type" | "command") || json_value_is_empty(v));
    if only_simple {
        SavedEntry::Helper(command.to_owned())
    } else {
        SavedEntry::Custom
    }
}

fn is_managed_codex_entry(entry: &Value, name: &str, expected_path: &str) -> bool {
    let Some(transport) = enabled_codex_transport(entry) else {
        return false;
    };
    entry["name"] == name
        && simple_helper_in(transport) == SavedEntry::Helper(expected_path.to_owned())
        && entry.as_object().is_some_and(|fields| {
            fields.iter().all(|(key, value)| match key.as_str() {
                "name" | "transport" | "enabled" | "auth_status" => true,
                "required" => value.is_null() || value.as_bool() == Some(false),
                "enabled_tools" => value.is_null(),
                _ => json_value_is_empty(value),
            })
        })
}

fn enabled_codex_transport(entry: &Value) -> Option<&Map<String, Value>> {
    if entry.get("enabled").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    if entry
        .get("disabled_reason")
        .is_some_and(|v| !json_value_is_empty(v))
    {
        return None;
    }
    let transport = entry.get("transport")?.as_object()?;
    (transport.get("type").and_then(Value::as_str) == Some("stdio")).then_some(transport)
}

fn descending_version(name: &str) -> std::cmp::Reverse<Vec<u64>> {
    std::cmp::Reverse(
        name.trim_start_matches('v')
            .split('.')
            .map(|part| part.parse().unwrap_or_default())
            .collect(),
    )
}

fn json_value_is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

fn is_usable_helper(path: &Path) -> bool {
    path.is_absolute() && path.to_str().is_some() && is_executable_file(path)
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(resolved) = fs::canonicalize(path) else {
        return false;
    };
    let Ok(meta) = fs::metadata(&resolved) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn normalize_path_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy();
    #[cfg(windows)]
    {
        text.strip_prefix(r"\\?\")
            .unwrap_or(&text)
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        text.trim_end_matches('/').to_owned()
    }
}

fn default_codex_app_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let app = PathBuf::from("/Applications/Codex.app");
        app.exists().then_some(app)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_cli_paths_prefer_the_selected_node_interpreter() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        let config = home.path().join("config");
        let asdf = home.path().join("asdf");
        let environment = HashMap::from([
            ("XDG_DATA_HOME".into(), data.to_string_lossy().into_owned()),
            (
                "XDG_CONFIG_HOME".into(),
                config.to_string_lossy().into_owned(),
            ),
            ("ASDF_DATA_DIR".into(), asdf.to_string_lossy().into_owned()),
            ("MISE_DATA_DIR".into(), "relative".into()),
        ]);
        let setup = AgentCliConfiguration::new(home.path().to_owned(), environment, None);
        let versions = config.join("nvm/versions/node");
        for version in ["v9.0.0", "v22.2.0", "v22.10.0", "v24.0.0"] {
            fs::create_dir_all(versions.join(version).join("bin")).unwrap();
        }
        let directories = setup.search_directories();
        assert!(directories.contains(&data.join("pnpm")));
        assert!(directories.contains(&data.join("mise/shims")));
        assert!(directories.contains(&asdf.join("shims")));
        let selected = versions.join("v22.10.0/bin");
        for bin in [
            &selected,
            &versions.join("v9.0.0/bin"),
            &versions.join("v22.2.0/bin"),
        ] {
            let name = if cfg!(windows) { "codex.exe" } else { "codex" };
            fs::copy(std::env::current_exe().unwrap(), bin.join(name)).unwrap();
        }
        let executable = setup.find_executable(AgentSetupClient::Codex).unwrap();
        assert_eq!(executable.path.parent(), Some(selected.as_path()));
        assert_eq!(
            std::env::split_paths(&executable.search_path).next(),
            Some(selected)
        );
    }

    #[test]
    fn codex_tool_restrictions_prevent_relocation_and_removal() {
        let helper = std::env::current_exe().unwrap();
        let path = helper.to_str().unwrap();
        let mut entry = json!({
            "name":"wdrop", "enabled":true, "required":false, "enabled_tools":null,
            "transport":{"type":"stdio", "command":path, "args":[]}
        });
        assert!(is_managed_codex_entry(&entry, "wdrop", path));
        for tools in [json!([]), json!(["search_items"])] {
            entry["enabled_tools"] = tools;
            assert!(!is_managed_codex_entry(&entry, "wdrop", path));
        }
    }

    #[test]
    fn empty_string_options_are_custom_configuration() {
        let command = std::env::current_exe().unwrap();
        let entry = json!({"command":command, "args":[], "env":{}, "cwd":""});
        assert_eq!(
            simple_helper_in(entry.as_object().unwrap()),
            SavedEntry::Custom
        );
    }

    #[test]
    fn claude_config_detects_configured_moved_conflict_and_project_override() {
        let dir = tempfile::tempdir().unwrap();
        let helper = dir.path().join(if cfg!(windows) {
            "wdrop-mcp.exe"
        } else {
            "wdrop-mcp"
        });
        fs::write(&helper, b"binary").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let fake_claude = dir.path().join(if cfg!(windows) {
            "claude.cmd"
        } else {
            "claude"
        });
        fs::write(&fake_claude, b"echo ok").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&fake_claude, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let mut env = HashMap::new();
        let path_key = if cfg!(windows) { "Path" } else { "PATH" };
        env.insert(path_key.into(), dir.path().to_string_lossy().into_owned());
        let setup = AgentCliConfiguration::new(dir.path().to_path_buf(), env, None);

        // 1. Unconfigured when .claude.json does not exist
        let st = setup.status(AgentSetupClient::ClaudeCode, "wdrop-dev", &helper, None);
        assert_eq!(st.state, AgentSetupState::Unconfigured);

        // 2. Configured when command matches helper
        let old_helper = dir.path().join("old-wdrop-mcp");
        fs::write(
            dir.path().join(".claude.json"),
            serde_json::to_vec(&json!({
                "mcpServers": {
                    "wdrop-dev": {
                        "type": "stdio",
                        "command": helper.to_string_lossy()
                    }
                },
                "projects": {
                    "/work": {
                        "mcpServers": {
                            "wdrop-dev": {
                                "command": old_helper.to_string_lossy()
                            }
                        }
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let st = setup.status(AgentSetupClient::ClaudeCode, "wdrop-dev", &helper, None);
        assert_eq!(st.state, AgentSetupState::Configured);
        assert!(st.project_override);

        // 3. Moved vs Conflict when pointing to previous_helper vs unknown custom entry
        fs::write(
            dir.path().join(".claude.json"),
            serde_json::to_vec(&json!({
                "mcpServers": {
                    "wdrop-dev": {
                        "command": old_helper.to_string_lossy()
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let moved = setup.status(
            AgentSetupClient::ClaudeCode,
            "wdrop-dev",
            &helper,
            Some(&old_helper.to_string_lossy()),
        );
        assert_eq!(moved.state, AgentSetupState::Moved);

        let conflict = setup.status(AgentSetupClient::ClaudeCode, "wdrop-dev", &helper, None);
        assert_eq!(conflict.state, AgentSetupState::Conflict);
    }

    #[test]
    fn metadata_keeps_signed_bundle_intact() {
        let dir = tempfile::tempdir().unwrap();
        let binaries = dir.path().join("wdrop.app/Contents/MacOS");
        fs::create_dir_all(&binaries).unwrap();
        sync_helper_endpoint_metadata(&binaries.join("wdrop-mcp"), dir.path());
        assert!(!binaries.join("wdrop-mcp.json").exists());
    }

    #[test]
    fn desktop_installer_writes_valid_zip_archive() {
        let dir = tempfile::tempdir().unwrap();
        let helper = dir
            .path()
            .join("安装目录 O'Brien %MCP% !")
            .join("wdrop-mcp.exe");
        let out = dir.path().join("wdrop.mcpb");
        assert!(write_desktop_installer(&out, "wdrop-dev", "", "MCP", &helper).is_err());
        fs::create_dir_all(helper.parent().unwrap()).unwrap();
        fs::write(&helper, b"#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
        }
        write_desktop_installer(&out, "wdrop-dev", "1.4.3", "Local MCP bridge", &helper).unwrap();
        let bytes = fs::read(&out).unwrap();
        let mut remaining = bytes.as_slice();
        let mut entries = HashMap::new();
        while remaining.starts_with(b"PK\x03\x04") {
            let size = u32::from_le_bytes(remaining[18..22].try_into().unwrap()) as usize;
            let name_len = u16::from_le_bytes(remaining[26..28].try_into().unwrap()) as usize;
            let start = 30 + name_len;
            let name = std::str::from_utf8(&remaining[30..start]).unwrap();
            let mut content = String::new();
            flate2::read::DeflateDecoder::new(&remaining[start..start + size])
                .read_to_string(&mut content)
                .unwrap();
            assert_eq!(
                crc32fast::hash(content.as_bytes()).to_le_bytes(),
                remaining[14..18]
            );
            entries.insert(name, content);
            remaining = &remaining[start + size..];
        }
        assert!(remaining.starts_with(b"PK\x01\x02"));
        assert_eq!(entries.len(), 2);
        let manifest: Value = serde_json::from_str(&entries["manifest.json"]).unwrap();
        let server = &manifest["server"];
        let launcher = &entries[server["entry_point"].as_str().unwrap()];
        if cfg!(windows) {
            assert_eq!(server["mcp_config"]["command"], helper.to_str().unwrap());
            assert!(launcher.contains("%%MCP%%"));
        } else {
            assert_eq!(server["mcp_config"]["command"], "${__dirname}/launch-wdrop");
            assert!(launcher.contains(&shell_quote(helper.to_str().unwrap())));
        }
    }
}
