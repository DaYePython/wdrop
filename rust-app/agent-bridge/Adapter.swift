import Agent
import AppKit
import Capture
import Core
import Extraction
import GRDB
import Observation
import Storage
import UniformTypeIdentifiers

// Private stdin/stdout pipes keep the two SQLite runtimes in separate processes.
// The existing app controller owns the socket, peer authentication and approval UI.
@main
private final class Adapter {
    private let access: AgentAccessController
    private var linkMetadata: (service: LinkMetadataService, task: Task<Void, Never>)?
    private var maintenance: [Task<Void, Never>] = []
    private let setup = AgentCLIConfiguration(
        codexApp: NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.openai.codex"))
    private var observers: [Task<Void, Never>] = []
    private var checking = Set<AgentSetupClient>()
    private var saving = false
    private var updateTask: Task<Void, Never>?

    static func main() throws {
        let paths = AppPaths.standard
        guard Bundle.main.bundleIdentifier == "com.yepyeel.wdrop.rust.dev",
            Bundle.main.object(forInfoDictionaryKey: "WdropDataDirectory") as? String == "wdrop-rust-dev",
            CommandLine.arguments.count == 2,
            CommandLine.arguments[1] == paths.database.path(percentEncoded: false),
            try paths.root.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink != true,
            try paths.database.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink != true,
            paths.database.standardizedFileURL.path(percentEncoded: false) == CommandLine.arguments[1],
            try paths.database.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true,
            FileManager.default.isExecutableFile(atPath: AgentSetupCommands.path)
        else { throw CocoaError(.fileReadNoPermission) }

        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        Preferences.registerDefaults()
        let library = Library.open(at: paths)
        if let error = library.databaseError { throw error }
        let adapter = Adapter(library: library)
        try adapter.applySettings()
        adapter.reportStatus()
        DispatchQueue.global().async {
            while let line = readLine() {
                DispatchQueue.main.async { adapter.receive(line) }
            }
            DispatchQueue.main.async {
                adapter.stop()
                exit(EXIT_SUCCESS)
            }
        }
        app.run()
    }

    private init(library: Library) {
        access = AgentAccessController(library: library)
        maintenance.append(Task { await Self.observeExternalWrites(in: library.database) })
        if library.isStorageAvailable {
            let extraction = ExtractionService(library: library)
            let recognition = TextRecognitionService(library: library)
            maintenance.append(Task { await extraction.run() })
            maintenance.append(Task(priority: .utility) { await recognition.run() })
        }
    }

    private func applySettings() throws {
        let defaults = UserDefaults.standard
        guard defaults.synchronize() else {
            stop()
            throw CocoaError(.fileReadUnknown)
        }
        access.apply()

        let timestamp = defaults.double(forKey: Preferences.Key.fetchesLinkTitlesSince)
        guard defaults.bool(forKey: Preferences.Key.fetchesLinkTitles), timestamp.isFinite, timestamp > 0 else {
            stopLinkMetadata()
            return
        }
        let since = Date(timeIntervalSince1970: timestamp)
        let ignoredApps = ClipboardPolicy(userDefaults: defaults).ignoredApps
        if let service = linkMetadata?.service, service.since == since, service.ignoredApps == ignoredApps { return }

        stopLinkMetadata()
        let service = LinkMetadataService(database: access.database, since: since, ignoredApps: ignoredApps)
        let task = Task { await service.run() }
        linkMetadata = (service, task)
    }

    // GRDB observes its own transactions. SQLite's data_version compares external
    // commits only on the same connection, so use the pool's single writer.
    private static func observeExternalWrites(in database: AppDatabase) async {
        var lastVersion: Int64?
        while !Task.isCancelled {
            do {
                try await Task.sleep(for: .seconds(1), tolerance: .milliseconds(200))
                let previous = lastVersion
                lastVersion = try await database.writer.writeWithoutTransaction { db in
                    let version = try Int64.fetchOne(db, sql: "PRAGMA data_version")
                    // Also notify on the first sample to cover commits during observation startup.
                    if version != previous {
                        try db.inTransaction(.deferred) {
                            try db.notifyChanges(in: Item.all())
                            return .commit
                        }
                    }
                    return version
                }
            } catch {
                // Keep the previous version and retry transient SQLite failures on the next tick.
            }
        }
    }

    private func stopLinkMetadata() {
        linkMetadata?.task.cancel()
        linkMetadata = nil
    }

    private func stop() {
        for task in maintenance { task.cancel() }
        for task in observers { task.cancel() }
        stopLinkMetadata()
        access.stop()
    }

    private struct Command: Decodable {
        let action: String
        let id: String?
        let scope: String?
        let value: Bool?
    }

    private func receive(_ line: String) {
        do {
            let command = try JSONDecoder().decode(Command.self, from: Data(line.utf8))
            let id = command.id ?? ""
            let database = access.database
            switch command.action {
            case "suspend", "resume":
                guard !id.isEmpty else { return }
                // A timeout can enqueue resume while the previous drain is still pending.
                updateTask = Task { [previous = updateTask] in
                    await previous?.value
                    if command.action == "suspend" {
                        await access.prepareForUpdate()
                    } else {
                        access.updateDidEnd()
                    }
                    send(["event": "update", "id": id])
                }
            case "apply":
                try applySettings()
                sendStatus()
            case "refresh":
                observeRecords()
            case "check":
                for client in AgentSetupClient.allCases { configure(client, update: nil) }
            case "remove":
                guard let client = AgentSetupClient(rawValue: id) else { return }
                configure(client, update: nil, remove: true)
            case "configure":
                guard let client = AgentSetupClient(rawValue: id), let update = command.value else { return }
                configure(client, update: update)
            case "copy":
                let text: String
                if let client = AgentSetupClient(rawValue: id) {
                    text = AgentSetupCommands.command(for: client)
                } else if id == "json" {
                    text = AgentSetupCommands.json
                } else { return }
                PasteboardWriter.writeString(text, to: .general, sourceBundleID: AppInfo.bundleIdentifier)
                send(["event": "copied"])
            case "installer":
                saveInstaller()
            case "decision":
                guard let record = try database.agentClient(id), let allowed = command.value else { return }
                let decision: AgentClientRecord.Decision = allowed ? .allowed : .denied
                access.setDecision(decision, for: record)
                guard try database.agentClient(id)?.decision == decision else { throw CocoaError(.fileWriteUnknown) }
            case "scope":
                guard let scope = command.scope, let value = command.value,
                    try database.agentClient(id)?.decision == .allowed else { return }
                try database.updateAgentAccess(for: id) { policy in
                    if let zone = Zone(rawValue: scope) {
                        if value { policy.readZones.insert(zone) } else { policy.readZones.remove(zone) }
                    } else if scope == "write" { policy.mayWrite = value }
                }
            case "revoke":
                if let session = access.activeSessionAuthorizations.first(where: { $0.id == id }) {
                    access.revokeSessionAuthorization(session)
                }
            case "clear":
                try database.clearAgentActivity()
            case "view":
                guard let uuid = UUID(uuidString: id), let item = try database.itemForAgentActivity(id: uuid)
                else { send(["event": "error", "message": "Unavailable"]); return }
                send(["event": "item", "id": id, "title": item.title, "source": item.sourceAppName ?? "",
                      "text": String(item.searchText.prefix(4000))])
            default: return
            }
        } catch {
            send(["event": "error", "message": "Failed"])
        }
    }

    private func reportStatus() {
        withObservationTracking {
            sendStatus()
        } onChange: { [weak self] in
            Task { @MainActor in self?.reportStatus() }
        }
    }

    private func sendStatus() {
        let sessions: [[String: Any]] = access.activeSessionAuthorizations.map {
            ["id": $0.id, "name": $0.displayName, "pid": $0.processID]
        }
        send(["event": "status", "enabled": access.isEnabled, "failed": access.hasStartError,
              "connections": access.connectionCount, "sessions": sessions, "helper": AgentSetupCommands.path])
    }

    private func observeRecords() {
        for observer in observers { observer.cancel() }
        let database = access.database
        observers = [
            Task {
                do {
                    for try await clients in database.observeAgentClients() {
                        guard !Task.isCancelled else { return }
                        let encoder = JSONEncoder()
                        encoder.dateEncodingStrategy = .secondsSince1970
                        let rows = try JSONSerialization.jsonObject(with: encoder.encode(clients))
                        send(["event": "clients", "clients": rows])
                    }
                } catch { if !Task.isCancelled { send(["event": "error", "message": "Unavailable"]) } }
            },
            Task {
                do {
                    for try await entries in database.observeAgentActivityEntries() {
                        guard !Task.isCancelled else { return }
                        send(["event": "activity", "activity": entries.map(activity)])
                    }
                } catch { if !Task.isCancelled { send(["event": "error", "message": "Unavailable"]) } }
            },
        ]
    }

    private func activity(_ entry: AgentActivityEntry) -> [String: Any] {
        let record = entry.record
        let items: [[String: String]] = entry.items.map { item in
            let id = item.id.uuidString
            switch item.status {
            case .deleted: return ["id": id, "status": "Deleted Item"]
            case .sensitive: return ["id": id, "status": "Sensitive Item"]
            case .available(let title): return ["id": id, "title": title]
            }
        }
        return ["id": record.rowID ?? 0, "key": record.clientKey, "name": record.clientName ?? "",
                "time": record.occurredAt.timeIntervalSince1970, "tool": record.tool,
                "outcome": record.outcome, "items": items]
    }

    private func configure(_ client: AgentSetupClient, update: Bool?, remove: Bool = false) {
        let editing = remove || update != nil
        if !checking.insert(client).inserted && !editing { return }
        Task {
            defer { checking.remove(client) }
            let name = AgentSetupCommands.name
            let helper = AgentSetupCommands.path
            let key = "agentAccess.lastConfiguredHelperPath.\(client.rawValue)"
            let previous = UserDefaults.standard.string(forKey: key)
            let status: AgentCLIConfiguration.Status
            if remove {
                status = await setup.remove(client, name: name, helper: helper)
                if status.state == .unconfigured { UserDefaults.standard.removeObject(forKey: key) }
            } else if let update {
                status = await setup.configure(client, name: name, helper: helper, previousHelper: previous, update: update)
            } else {
                status = await setup.status(for: client, name: name, helper: helper, previousHelper: previous)
            }
            if status.state == .configured {
                UserDefaults.standard.set(helper, forKey: key)
            }
            send(["event": "setup", "id": client.rawValue, "state": String(describing: status.state),
                  "project": status.projectOverride, "editing": editing])
        }
    }

    private func saveInstaller() {
        guard !saving else { return }
        saving = true
        let panel = NSSavePanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "mcpb") ?? .data]
        panel.nameFieldStringValue = AgentSetupCommands.name + ".mcpb"
        NSApp.activate()
        panel.begin { result in
            Task { @MainActor in
                defer { self.saving = false }
                guard result == .OK, let destination = panel.url else { return }
                do {
                    try await AgentDesktopInstaller.write(
                        to: destination, name: AgentSetupCommands.name, version: AppInfo.version,
                        description: String(localized: "Connect Claude Desktop to wdrop over a local MCP connection."),
                        helper: AgentSetupCommands.path)
                    self.send(["event": "saved"])
                } catch {
                    self.send(["event": "error", "message": "Couldn’t Save Installer"])
                }
            }
        }
    }

    private func send(_ event: [String: Any]) {
        do {
            var data = try JSONSerialization.data(withJSONObject: event)
            data.append(10)
            try FileHandle.standardOutput.write(contentsOf: data)
        } catch {
            stop()
            exit(EXIT_FAILURE)
        }
    }
}
