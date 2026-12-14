import Darwin
import Foundation

nonisolated enum AgentSetupClient: String, CaseIterable, Sendable {
    case claudeCode = "claude"
    case codex

    func addArguments(name: String, helper: String) -> [String] {
        let options = self == .claudeCode ? ["--scope", "user", "--transport", "stdio"] : []
        return ["mcp", "add"] + options + [name, "--", helper]
    }
}

/// MC-03、MC-04: register the local helper through the client's CLI and verify only the saved entry.
nonisolated final class AgentCLIConfiguration: Sendable {
    struct Status: Sendable {
        enum State: Sendable, Equatable {
            case unconfigured, configured, moved, conflict, missingCLI, failed
        }

        let state: State
        var projectOverride = false
    }

    private enum Entry: Equatable {
        case missing
        case helper(String)
        case custom
    }

    private enum SetupError: Error {
        case invalidConfiguration, commandFailed
    }

    private struct Executable {
        let url: URL
        let searchPath: String
    }

    private let home: URL
    private let environment: [String: String]
    private let codexApp: URL?
    // Keep blocking process I/O off the Swift cooperative pool and serialize each read/write/verify.
    private let queue = DispatchQueue(label: "wdrop.agent.cli-configuration")

    init(
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        environment: [String: String] = ProcessInfo.processInfo.environment, codexApp: URL? = nil
    ) {
        self.home = home
        self.environment = environment
        self.codexApp = codexApp
    }

    func status(
        for client: AgentSetupClient, name: String, helper: String, previousHelper: String?
    ) async -> Status {
        await onQueue { [self] in
            let executable = executable(for: client)
            if client == .codex, executable == nil { return Status(state: .missingCLI) }
            do {
                let saved = try status(
                    of: client, executable: executable, name: name, helper: helper, previous: previousHelper
                ).status
                if executable == nil, saved.state == .unconfigured || saved.state == .moved {
                    return Status(state: .missingCLI, projectOverride: saved.projectOverride)
                }
                return saved
            } catch {
                return Status(state: .failed)
            }
        }
    }

    func configure(
        _ client: AgentSetupClient, name: String, helper: String, previousHelper: String?, update: Bool
    ) async -> Status {
        await onQueue { [self] in
            configureOnQueue(client, name: name, helper: helper, previousHelper: previousHelper, update: update)
        }
    }

    func remove(_ client: AgentSetupClient, name: String, helper: String) async -> Status {
        await onQueue { [self] in
            guard let executable = executable(for: client) else { return Status(state: .missingCLI) }
            do {
                let before = try status(of: client, executable: executable, name: name, helper: helper, previous: nil)
                guard before.status.state == .configured, case .helper(let path) = before.entry else {
                    return before.status
                }
                // A listing omits Codex tool restrictions. Recheck the full entry before removing it.
                if client == .codex, try !canMoveCodexEntry(executable: executable, name: name, path: path) {
                    return Status(state: .conflict)
                }
                let scope = client == .claudeCode ? ["--scope", "user"] : []
                let result = try run(client, executable: executable, arguments: ["mcp", "remove"] + scope + [name])
                let after = try status(of: client, executable: executable, name: name, helper: helper, previous: nil)
                guard result.code == 0, after.entry == .missing else { return Status(state: .failed) }
                return after.status
            } catch {
                return Status(state: .failed)
            }
        }
    }

    private func onQueue<Value: Sendable>(_ body: @escaping @Sendable () -> Value) async -> Value {
        await withCheckedContinuation { continuation in
            queue.async { continuation.resume(returning: body()) }
        }
    }

    private func configureOnQueue(
        _ client: AgentSetupClient, name: String, helper: String, previousHelper: String?, update: Bool
    ) -> Status {
        guard let executable = executable(for: client) else { return Status(state: .missingCLI) }
        guard FileManager.default.isExecutableFile(atPath: helper) else { return Status(state: .failed) }
        do {
            // Recheck when the user clicks. The configuration may have changed since the view loaded.
            let before = try status(
                of: client, executable: executable, name: name, helper: helper, previous: previousHelper)
            switch before.status.state {
            case .unconfigured:
                try add(client, executable: executable, name: name, helper: helper)
            case .moved where update:
                if client == .claudeCode, case .helper(let oldHelper) = before.entry {
                    try moveClaudeEntry(executable: executable, name: name, from: oldHelper, to: helper)
                } else {
                    try add(client, executable: executable, name: name, helper: helper)
                }
            default:
                return before.status
            }
            let after = try status(
                of: client, executable: executable, name: name, helper: helper, previous: previousHelper)
            guard after.status.state == .configured else { return Status(state: .failed) }
            return after.status
        } catch {
            return Status(state: .failed)
        }
    }

    private func status(
        of client: AgentSetupClient, executable: Executable?, name: String, helper: String, previous: String?
    ) throws -> (entry: Entry, status: Status) {
        let entry: Entry
        var projectOverride = false
        switch client {
        case .claudeCode:
            let configuration = try claudeConfiguration()
            entry = try claudeEntry(in: configuration, name: name)
            if let projects = configuration["projects"] as? [String: [String: Any]] {
                projectOverride = projects.values.contains { project in
                    guard let projectEntry = try? claudeEntry(in: project, name: name) else { return false }
                    switch projectEntry {
                    case .missing: return false
                    case .helper(let path): return resolved(path) != resolved(helper)
                    case .custom: return true
                    }
                }
            }
        case .codex:
            guard let executable else { throw SetupError.commandFailed }
            entry = try codexEntry(executable: executable, name: name)
        }

        let state: Status.State
        switch entry {
        case .missing: state = .unconfigured
        case .helper(let path) where resolved(path) == resolved(helper): state = .configured
        case .helper(let path) where path == previous:
            if client == .codex, let executable {
                state = try canMoveCodexEntry(executable: executable, name: name, path: path) ? .moved : .conflict
            } else {
                state = .moved
            }
        default: state = .conflict
        }
        return (entry, Status(state: state, projectOverride: projectOverride))
    }

    private func claudeConfiguration() throws -> [String: Any] {
        let directory: URL
        if let custom = environment["CLAUDE_CONFIG_DIR"], !custom.isEmpty {
            guard custom.hasPrefix("/") else { throw SetupError.invalidConfiguration }
            directory = URL(filePath: custom, directoryHint: .isDirectory)
        } else {
            directory = home
        }
        let data: Data
        do {
            data = try Data(contentsOf: directory.appending(path: ".claude.json"))
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile || error.code == .fileNoSuchFile {
            return [:]
        }
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw SetupError.invalidConfiguration
        }
        return root
    }

    private func claudeEntry(in root: [String: Any], name: String) throws -> Entry {
        // `claude mcp get/list` can connect to registered servers. Read the user entry from disk instead.
        guard let servers = root["mcpServers"] else { return .missing }
        guard let entries = servers as? [String: Any] else { throw SetupError.invalidConfiguration }
        guard let raw = entries[name] else { return .missing }
        guard let value = raw as? [String: Any], value["type"] == nil || value["type"] as? String == "stdio" else {
            return .custom
        }
        return simpleHelper(in: value)
    }

    private func codexEntry(executable: Executable, name: String) throws -> Entry {
        let result = try run(.codex, executable: executable, arguments: ["mcp", "list", "--json"])
        guard result.code == 0,
            let entries = try JSONSerialization.jsonObject(with: result.output) as? [[String: Any]],
            entries.allSatisfy({ $0["name"] is String })
        else { throw SetupError.commandFailed }
        let matches = entries.filter { $0["name"] as? String == name }
        guard let entry = matches.first else { return .missing }
        guard matches.count == 1, let transport = enabledCodexTransport(in: entry),
            let path = transport["command"] as? String, path.hasPrefix("/"),
            ["args", "env", "env_vars", "cwd"].allSatisfy({ transport[$0].map(isEmpty) ?? true })
        else { return .custom }
        return .helper(path)
    }

    private func enabledCodexTransport(in entry: [String: Any]) -> [String: Any]? {
        guard entry["enabled"] as? Bool != false, entry["disabled_reason"].map(isEmpty) ?? true,
            let transport = entry["transport"] as? [String: Any], transport["type"] as? String == "stdio"
        else { return nil }
        return transport
    }

    private func canMoveCodexEntry(executable: Executable, name: String, path: String) throws -> Bool {
        // Listing tells us which helper is configured. Only a full read can rule out custom tool and timeout options.
        let result = try run(.codex, executable: executable, arguments: ["mcp", "get", name, "--json"])
        guard result.code == 0,
            let entry = try JSONSerialization.jsonObject(with: result.output) as? [String: Any],
            entry["name"] as? String == name, let transport = enabledCodexTransport(in: entry),
            simpleHelper(in: transport) == .helper(path)
        else { return false }
        return entry.allSatisfy { key, value in
            switch key {
            case "name", "transport", "enabled", "auth_status": return true
            case "required": return value as? Bool == false || value is NSNull
            case "enabled_tools": return value is NSNull
            default: return isEmpty(value)
            }
        }
    }

    private func simpleHelper(in value: [String: Any]) -> Entry {
        guard let command = value["command"] as? String, command.hasPrefix("/"),
            value.allSatisfy({ ["type", "command"].contains($0.key) || isEmpty($0.value) })
        else { return .custom }
        return .helper(command)
    }

    private func isEmpty(_ value: Any) -> Bool {
        value is NSNull || (value as? [Any])?.isEmpty == true || (value as? [String: Any])?.isEmpty == true
    }

    private func resolved(_ path: String) -> URL {
        URL(filePath: path).standardizedFileURL.resolvingSymlinksInPath()
    }

    private func add(_ client: AgentSetupClient, executable: Executable, name: String, helper: String) throws {
        let result = try run(client, executable: executable, arguments: client.addArguments(name: name, helper: helper))
        guard result.code == 0 else { throw SetupError.commandFailed }
    }

    private func moveClaudeEntry(executable: Executable, name: String, from oldHelper: String, to helper: String) throws
    {
        // Claude Code rejects duplicate names, including add-json. Remove only the verified user entry.
        do {
            let removal = try run(
                .claudeCode, executable: executable, arguments: ["mcp", "remove", "--scope", "user", name])
            guard removal.code == 0, try claudeEntry(in: claudeConfiguration(), name: name) == .missing else {
                throw SetupError.commandFailed
            }
            try add(.claudeCode, executable: executable, name: name, helper: helper)
            guard try claudeEntry(in: claudeConfiguration(), name: name) == .helper(helper) else {
                throw SetupError.commandFailed
            }
        } catch {
            // Restore our old entry after a failed add, unless something else has since filled the name.
            if (try? claudeEntry(in: claudeConfiguration(), name: name)) == .missing {
                try? add(.claudeCode, executable: executable, name: name, helper: oldHelper)
            }
            throw error
        }
    }

    private var searchDirectories: [String] {
        let inherited = (environment["PATH"] ?? "").split(separator: ":").map(String.init)
        let userBins = [".local/bin", ".volta/bin", ".bun/bin", ".cargo/bin", "Library/pnpm", ".asdf/bin"].map {
            home.appending(path: $0).path
        }
        let data = directory("XDG_DATA_HOME", fallback: home.appending(path: ".local/share"))
        let asdf = directory("ASDF_DATA_DIR", fallback: home.appending(path: ".asdf"))
        let mise = directory("MISE_DATA_DIR", fallback: data.appending(path: "mise"))
        let managedBins =
            ["PNPM_HOME", "NVM_BIN"].compactMap { environment[$0] } + [
                data.appending(path: "pnpm").path, asdf.appending(path: "shims").path,
                mise.appending(path: "shims").path,
            ]
        let config = directory("XDG_CONFIG_HOME", fallback: home.appending(path: ".config"))
        let nvmRoots = [
            directory("NVM_DIR", fallback: home.appending(path: ".nvm")), config.appending(path: "nvm"),
        ]
        var seen = Set<String>()
        let candidates =
            inherited + userBins + managedBins + nvmRoots.flatMap(nodeBins)
            + ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"]
        return candidates.filter { $0.hasPrefix("/") && seen.insert($0).inserted }
    }

    private func directory(_ variable: String, fallback: URL) -> URL {
        guard let value = environment[variable], value.hasPrefix("/") else { return fallback }
        return URL(filePath: value, directoryHint: .isDirectory)
    }

    private func nodeBins(in root: URL) -> [String] {
        let versions = root.appending(path: "versions/node")
        let folders = (try? FileManager.default.contentsOfDirectory(atPath: versions.path)) ?? []
        return folders.filter { $0.hasPrefix("v") }
            .sorted { $0.compare($1, options: .numeric) == .orderedDescending }
            .map { versions.appending(path: "\($0)/bin").path }
    }

    private func executable(for client: AgentSetupClient) -> Executable? {
        let manager = FileManager.default
        let directories = searchDirectories
        var candidates = directories.map { URL(filePath: $0).appending(path: client.rawValue) }
        if client == .codex, let codexApp {
            candidates.append(
                codexApp.appending(path: "Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex"))
            candidates.append(codexApp.appending(path: "Contents/Resources/codex"))
        }
        if client == .claudeCode {
            // Claude Desktop can install the same Claude Code CLI in a versioned folder.
            let versions = home.appending(path: "Library/Application Support/Claude/claude-code")
            let folders = (try? manager.contentsOfDirectory(atPath: versions.path)) ?? []
            for version in folders.sorted(by: { $0.compare($1, options: .numeric) == .orderedDescending }) {
                let root = versions.appending(path: version)
                let builds = (try? manager.contentsOfDirectory(atPath: root.path)) ?? []
                candidates += builds.map { root.appending(path: "\($0)/claude.app/Contents/MacOS/claude") }
            }
        }
        guard
            let url = candidates.first(where: { candidate in
                manager.isExecutableFile(atPath: candidate.path)
                    && (try? candidate.resolvingSymlinksInPath().resourceValues(forKeys: [.isRegularFileKey])
                        .isRegularFile)
                        == true
            })
        else { return nil }
        let bin = url.deletingLastPathComponent().path
        // Use the selected CLI's adjacent interpreter first, including when another Node version is installed.
        return Executable(url: url, searchPath: ([bin] + directories.filter { $0 != bin }).joined(separator: ":"))
    }

    private func run(
        _ client: AgentSetupClient, executable: Executable, arguments: [String]
    ) throws -> (code: Int32, output: Data) {
        let process = Process()
        // D-13: only the CLI subprocess is restricted to local work. No shell or client session is started.
        process.executableURL = URL(filePath: "/usr/bin/sandbox-exec")
        process.arguments = ["-p", "(version 1) (allow default) (deny network*)", executable.url.path] + arguments
        process.currentDirectoryURL = URL(filePath: "/", directoryHint: .isDirectory)
        var childEnvironment = environment
        childEnvironment["PATH"] = executable.searchPath
        if client == .claudeCode {
            childEnvironment["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"] = "1"
            childEnvironment["ENABLE_CLAUDEAI_MCP_SERVERS"] = "false"
        }
        process.environment = childEnvironment
        let pipe = Pipe()
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice

        let finished = DispatchSemaphore(value: 0)
        process.terminationHandler = { _ in finished.signal() }
        try process.run()
        try? pipe.fileHandleForWriting.close()
        defer {
            if process.isRunning {
                process.terminate()
                if finished.wait(timeout: .now() + .seconds(1)) == .timedOut, process.isRunning {
                    kill(process.processIdentifier, SIGKILL)
                    _ = finished.wait(timeout: .now() + .seconds(1))
                }
            }
        }

        // Keep configuration JSON in memory and bound both the size and the time spent waiting for it.
        let deadline = DispatchTime.now() + .seconds(10)
        var output = Data()
        var bytes = [UInt8](repeating: 0, count: 8192)
        var reader = pollfd(fd: pipe.fileHandleForReading.fileDescriptor, events: Int16(POLLIN), revents: 0)
        while true {
            let now = DispatchTime.now()
            guard now < deadline else { throw SetupError.commandFailed }
            let remaining = deadline.uptimeNanoseconds - now.uptimeNanoseconds
            let ready = poll(&reader, 1, Int32((remaining + 999_999) / 1_000_000))
            if ready < 0, errno == EINTR { continue }
            guard ready > 0 else { throw SetupError.commandFailed }
            let count = bytes.withUnsafeMutableBytes { Darwin.read(reader.fd, $0.baseAddress, $0.count) }
            if count == 0 { break }
            if count < 0, errno == EINTR { continue }
            guard count > 0, output.count + count <= 1024 * 1024 else { throw SetupError.commandFailed }
            output.append(contentsOf: bytes.prefix(count))
        }
        guard finished.wait(timeout: deadline) == .success else { throw SetupError.commandFailed }
        return (process.terminationStatus, output)
    }
}
