import Agent
import AgentProtocol
import Core
import Darwin
import Foundation
import Storage
import Testing
import os

@Suite(.timeLimit(.minutes(1))) struct AgentBridgeTests {
    private let fixturePeer = AgentPeer(key: "test", signingIdentifier: "test", executablePath: "/test")

    @Test func disabledThenStartsAndReconnectsOnNextCall() async throws {
        try await withSocket { path in
            let server = AgentBridgeServer(socketURL: path, authorize: { _ in fixturePeer }) { _, _ in
                .success(["fixture": "ok"])
            }
            defer { server.stop() }
            let client = AgentBridgeClient(socketURL: path)
            defer { client.close() }

            let disabled = await call(client)
            #expect(disabled.error == .unavailable)
            #expect(!FileManager.default.fileExists(atPath: path.path))

            try server.start()
            let permissions =
                try FileManager.default.attributesOfItem(atPath: path.path)[.posixPermissions] as? NSNumber
            #expect(permissions?.intValue == 0o600)
            let enabled = await call(client)
            #expect(enabled.data["fixture"] == "ok")
            #expect(server.connectionCount == 1)

            server.stop()
            #expect(!FileManager.default.fileExists(atPath: path.path))
            #expect(server.connectionCount == 0)
            let stopped = await call(client)
            #expect(stopped.error == .unavailable)

            try server.start()
            let restarted = await call(client)
            #expect(restarted.data["fixture"] == "ok")
        }
    }

    @Test func rejectsUnauthenticatedPeersWithoutDispatchingTool() async throws {
        try await withSocket { path in
            let server = AgentBridgeServer(socketURL: path, authorize: { _ in nil }) { _, _ in
                Issue.record("Rejected peer reached the app")
                return .success([:])
            }
            try server.start()
            defer { server.stop() }
            let client = AgentBridgeClient(socketURL: path)
            defer { client.close() }

            let denied = await call(client)
            #expect(denied.error == .unavailable)
            #expect(server.connectionCount == 0)
        }
    }

    @Test func rejectsAnIncompatibleHelperAndStillAcceptsTheCurrentVersion() async throws {
        try await withSocket { path in
            let server = AgentBridgeServer(socketURL: path, authorize: { _ in fixturePeer }) { _, _ in
                .success(["fixture": "ok"])
            }
            try server.start()
            defer { server.stop() }
            let incompatible = try AgentSocketConnection.connect(to: AgentSocketAddress(url: path))
            incompatible.send(.hello(version: AgentBridgeFrame.version + 1))
            incompatible.read { _ in
                Issue.record("A helper with an incompatible bridge version received a response")
                incompatible.stop()
            }
            #expect(server.connectionCount == 0)

            let supported = AgentBridgeClient(socketURL: path)
            defer { supported.close() }
            #expect(await call(supported).data["fixture"] == "ok")
        }
    }

    @Test func stopCancelsInFlightCallsAndDisconnectsClient() async throws {
        try await withSocket { path in
            let (events, report) = AsyncStream<String>.makeStream()
            let server = AgentBridgeServer(socketURL: path, authorize: { _ in fixturePeer }) { _, _ in
                report.yield("started")
                do {
                    try await Task.sleep(for: .seconds(10))
                } catch {
                    report.yield("cancelled")
                }
                return .success([:])
            }
            try server.start()
            defer { server.stop() }
            let client = AgentBridgeClient(socketURL: path)
            let (replies, reply) = AsyncStream<AgentToolResult>.makeStream()
            client.call(id: "pending", request: request()) { result in
                reply.yield(result)
                reply.finish()
            }
            var event = events.makeAsyncIterator()
            let started = await event.next()
            #expect(started == "started")

            server.stop()
            let cancelled = await event.next()
            #expect(cancelled == "cancelled")
            var response = replies.makeAsyncIterator()
            let unavailable = await response.next()
            #expect(unavailable?.error == .unavailable)
        }
    }

    @Test func cancelOneCallKeepsConnectionUsable() async throws {
        try await withSocket { path in
            let (events, report) = AsyncStream<String>.makeStream()
            let server = AgentBridgeServer(socketURL: path, authorize: { _ in fixturePeer }) { _, request in
                if request.arguments["query"] == "delay" {
                    report.yield("started")
                    do {
                        try await Task.sleep(for: .seconds(10))
                    } catch {
                        report.yield("cancelled")
                    }
                }
                return .success(["fixture": "ok"])
            }
            try server.start()
            defer { server.stop() }
            let client = AgentBridgeClient(socketURL: path)
            client.call(id: "pending", request: request(query: "delay")) { _ in
                Issue.record("A cancelled MCP request received a response")
            }
            var event = events.makeAsyncIterator()
            let started = await event.next()
            #expect(started == "started")
            client.cancel(id: "pending")
            let cancelled = await event.next()
            #expect(cancelled == "cancelled")
            let followup = await call(client)
            #expect(followup.data["fixture"] == "ok")
            #expect(server.connectionCount == 1)
        }
    }

    @Test func revokingAccessDiscardsLateResultsFromCancelledCalls() async throws {
        try await withSocket { path in
            let (events, report) = AsyncStream<Void>.makeStream()
            let (replies, reply) = AsyncStream<AgentToolResult>.makeStream()
            let server = AgentBridgeServer(socketURL: path, authorize: { _ in fixturePeer }) { _, request in
                if request.arguments["query"] == "delay" {
                    report.yield(())
                    try? await Task.sleep(for: .seconds(10))
                }
                return .success(["fixture": "ok"])
            }
            try server.start()
            defer { server.stop() }
            let client = AgentBridgeClient(socketURL: path)
            client.call(id: "pending", request: request(query: "delay")) { reply.yield($0) }
            var event = events.makeAsyncIterator()
            _ = await event.next()
            server.cancelCalls(for: fixturePeer.key)
            var response = replies.makeAsyncIterator()
            let denied = await response.next()
            #expect(denied?.error == .accessDenied)
            let followup = await call(client)
            #expect(followup.data["fixture"] == "ok")
        }
    }

    @Test func updaterDrainWaitsForAcceptedCallsAndRejectsNewOnes() async throws {
        try await withSocket { path in
            let (started, signalStart) = AsyncStream<Void>.makeStream()
            let (released, releaseCall) = AsyncStream<Void>.makeStream()
            let drained = OSAllocatedUnfairLock(initialState: false)
            let server = AgentBridgeServer(socketURL: path, authorize: { _ in fixturePeer }) { _, request in
                if request.arguments["query"] == "hold" {
                    signalStart.yield(())
                    var release = released.makeAsyncIterator()
                    _ = await release.next()
                }
                return .success(["fixture": "ok"])
            }
            try server.start()
            defer { server.stop() }
            let client = AgentBridgeClient(socketURL: path)
            defer { client.close() }
            let (responses, respond) = AsyncStream<AgentToolResult>.makeStream()
            client.call(id: "accepted", request: request(query: "hold")) { result in
                respond.yield(result)
                respond.finish()
            }
            var start = started.makeAsyncIterator()
            _ = await start.next()

            let drain = Task {
                await server.suspendAndDrain()
                drained.withLock { $0 = true }
            }
            defer {
                releaseCall.finish()
                drain.cancel()
            }
            // Rejection establishes that the suspend command reached the listener queue.
            let deadline = ContinuousClock.now + .seconds(2)
            var suspended = false
            while ContinuousClock.now < deadline {
                if await call(client).error == .unavailable {
                    suspended = true
                    break
                }
                try await Task.sleep(for: .milliseconds(10))
            }
            try #require(suspended)
            #expect(!drained.withLock { $0 })

            releaseCall.yield(())
            var response = responses.makeAsyncIterator()
            let accepted = await response.next()
            #expect(accepted?.data["fixture"] == "ok")
            await drain.value

            server.resumeAcceptingCalls()
            #expect(await call(client).error == nil)
        }
    }

    @Test(arguments: [false, true])
    func oversizedBridgeFrameOnlyFailsItsOwnCall(oversizedCall: Bool) async throws {
        try await withSocket { path in
            let (entered, signalEntry) = AsyncStream<Void>.makeStream()
            let (released, release) = AsyncStream<Void>.makeStream()
            let large = String(repeating: "a", count: 16 * 1024 * 1024)
            let server = AgentBridgeServer(socketURL: path, authorize: { _ in fixturePeer }) { _, request in
                #expect(request.arguments["query"]?.string?.utf8.count ?? 0 < large.utf8.count)
                if request.arguments["query"] == "hold" {
                    signalEntry.yield(())
                    var iterator = released.makeAsyncIterator()
                    _ = await iterator.next()
                } else if request.arguments["query"] == "large" {
                    return .success(["value": .string(large)])
                }
                return .success(["fixture": "ok"])
            }
            try server.start()
            defer { server.stop() }
            let client = AgentBridgeClient(socketURL: path)
            defer { client.close() }

            async let pending = call(client, query: "hold")
            var entry = entered.makeAsyncIterator()
            _ = await entry.next()
            let oversized = await call(client, query: oversizedCall ? .string(large) : "large")
            release.finish()
            let accepted = await pending

            #expect(oversized.error == .tooLarge)
            #expect(accepted.data["fixture"] == "ok")
            #expect(await call(client).data["fixture"] == "ok")
            #expect(server.connectionCount == 1)
        }
    }

    @Test func socketStartupProtectsFilesAndLiveListeners() async throws {
        try await withSocket { path in
            let server = AgentBridgeServer(socketURL: path, authorize: { _ in fixturePeer }) { _, _ in .success([:]) }
            let competing = AgentBridgeServer(socketURL: path, authorize: { _ in nil }) { _, _ in .success([:]) }

            try Data("keep".utf8).write(to: path)
            #expect(throws: AgentFrameError.self) { try server.start() }
            #expect(try String(contentsOf: path, encoding: .utf8) == "keep")
            try FileManager.default.removeItem(at: path)

            let address = try AgentSocketAddress(url: path)
            let stale = socket(AF_UNIX, SOCK_STREAM, 0)
            try #require(stale >= 0)
            let bound = address.withAddress { bind(stale, $0, $1) }
            Darwin.close(stale)
            try #require(bound == 0)

            try server.start()
            defer { server.stop() }
            #expect(throws: AgentFrameError.self) { try competing.start() }

            let client = AgentBridgeClient(socketURL: path)
            let result = await call(client)
            #expect(result.error == nil)
        }
    }

    @Test(.enabled(if: ProcessInfo.processInfo.environment["WDROP_MCP_EXECUTABLE"] != nil))
    func packagedHelperCallsTheLocalService() async throws {
        let executable = try #require(ProcessInfo.processInfo.environment["WDROP_MCP_EXECUTABLE"])
        let helperURL = URL(filePath: executable)
        let appURL = helperURL.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        try await withSocket { path in
            let fixtureApp = path.deletingLastPathComponent().appending(path: appURL.lastPathComponent)
            try FileManager.default.copyItem(at: appURL, to: fixtureApp)
            let authenticator = try #require(AgentPeerAuthenticator(appURL: fixtureApp))
            let server = AgentBridgeServer(socketURL: path, authorize: authenticator.authenticate) { peer, request in
                #expect(!peer.key.isEmpty)
                #expect(!peer.executablePath.isEmpty)
                return .success(["query": request.arguments["query"] ?? .null])
            }
            defer { server.stop() }
            let helper = Process()
            helper.executableURL = fixtureApp.appending(path: "Contents/MacOS/wdrop-mcp")
            try await withMCP(helper, socket: path) { send in
                let initialized = try send(
                    1, "initialize", ["protocolVersion": "2025-06-18", "clientInfo": ["name": "fixture"]])
                #expect(initialized["result"]?["protocolVersion"] == "2025-06-18")
                let tools = try send(2, "tools/list", [:])
                #expect(tools["result"]?["tools"]?.array?.count == AgentTool.allCases.count)
                let call: AgentJSON = ["name": "search_items", "arguments": ["query": "测试"]]
                let disabled = try send(3, "tools/call", call)
                #expect(disabled["result"]?["structuredContent"]?["error"]?["code"] == "unavailable")

                try server.start()
                let foreign = AgentBridgeClient(socketURL: path)
                let denied = await self.call(foreign)
                #expect(denied.error == .unavailable)
                let active = try send(4, "tools/call", call)
                #expect(active["result"]?["structuredContent"]?["query"] == "测试")

                server.stop()
                let stopped = try send(5, "tools/call", call)
                #expect(stopped["result"]?["structuredContent"]?["error"]?["code"] == "unavailable")
                // Sparkle replaces the old App bundle while the Agent keeps the same stdio process.
                try FileManager.default.removeItem(at: fixtureApp)
                try FileManager.default.copyItem(at: appURL, to: fixtureApp)
                try server.start()
                let restarted = try send(6, "tools/call", call)
                #expect(restarted["result"]?["structuredContent"]?["query"] == "测试")
            }
        }
    }

    @Test(.enabled(if: ProcessInfo.processInfo.environment["WDROP_MCP_EXECUTABLE"] != nil))
    func sharedInterpreterCannotPassItsGrantToAnotherHelper() async throws {
        let executable = URL(filePath: try #require(ProcessInfo.processInfo.environment["WDROP_MCP_EXECUTABLE"]))
        let app = executable.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let changes = OSAllocatedUnfairLock(initialState: 0)
        let candidate = AgentPeerAuthenticator(
            appURL: app, sessionAuthorizationsChanged: { changes.withLock { $0 += 1 } })
        let authenticator = try #require(candidate)

        try await withSocket { path in
            let server = AgentBridgeServer(socketURL: path, authorize: authenticator.authenticate) { peer, request in
                #expect(peer.signingIdentifier == nil)
                guard let session = peer.sessionApproval else {
                    Issue.record("Inline code should require session authorization")
                    return .failure(.approvalRequired)
                }
                if request.arguments["query"] == "grant" {
                    session.decide(.allowed, displayName: "Same reported name")
                }
                switch session.decision {
                case .allowed: return .success(["granted": true])
                case .denied: return .failure(.accessDenied)
                case nil: return .failure(.approvalRequired)
                }
            }
            try server.start()
            defer { server.stop() }
            let initialize: AgentJSON = ["protocolVersion": "2025-06-18", "clientInfo": ["name": "Same reported name"]]
            let grantRequest: AgentJSON = ["name": "search_items", "arguments": ["query": "grant"]]
            let checkRequest: AgentJSON = ["name": "search_items", "arguments": ["query": "check"]]
            try await withMCP(interpreting(executable), socket: path) { first in
                _ = try first(1, "initialize", initialize)
                let granted = try first(2, "tools/call", grantRequest)
                #expect(granted["result"]?["structuredContent"]?["granted"] == true)
                let firstGrant = try #require(authenticator.activeSessionAuthorizations.first)
                #expect(firstGrant.displayName == "Same reported name")

                server.stop()
                #expect(authenticator.activeSessionAuthorizations == [firstGrant])
                try server.start()
                let reconnected = try first(3, "tools/call", checkRequest)
                #expect(reconnected["result"]?["structuredContent"]?["granted"] == true)

                try await withMCP(interpreting(executable), socket: path) { second in
                    _ = try second(1, "initialize", initialize)
                    let separate = try second(2, "tools/call", checkRequest)
                    #expect(separate["result"]?["structuredContent"]?["error"]?["code"] == "approval_required")
                    _ = try second(3, "tools/call", grantRequest)
                    let secondGrant = try #require(
                        authenticator.activeSessionAuthorizations.first { $0.id != firstGrant.id })
                    #expect(secondGrant.processID != firstGrant.processID)
                    #expect(authenticator.activeSessionAuthorizations.count == 2)

                    #expect(authenticator.revokeSessionAuthorization(firstGrant.id))
                    #expect(authenticator.activeSessionAuthorizations == [secondGrant])
                    let revoked = try first(4, "tools/call", grantRequest)
                    #expect(revoked["result"]?["structuredContent"]?["error"]?["code"] == "access_denied")
                    let stillAllowed = try second(4, "tools/call", checkRequest)
                    #expect(stillAllowed["result"]?["structuredContent"]?["granted"] == true)
                }
                let deadline = ContinuousClock.now + .seconds(1)
                while changes.withLock({ $0 }) < 4 && ContinuousClock.now < deadline {
                    try await Task.sleep(for: .milliseconds(5))
                }
                #expect(changes.withLock { $0 } == 4)
                #expect(authenticator.activeSessionAuthorizations.isEmpty)
            }
        }
    }

    @Test(.enabled(if: ProcessInfo.processInfo.environment["WDROP_MCP_EXECUTABLE"] != nil))
    func scriptIdentityUsesTheRealFileAndFallsBackForPreloads() async throws {
        let executable = URL(filePath: try #require(ProcessInfo.processInfo.environment["WDROP_MCP_EXECUTABLE"]))
        let app = executable.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let authenticator = try #require(AgentPeerAuthenticator(appURL: app))
        try await withSocket { path in
            let directory = path.deletingLastPathComponent()
            let ext = node == nil ? "py" : "js"
            let first = directory.appending(path: "first." + ext)
            let second = directory.appending(path: "second." + ext)
            let alias = directory.appending(path: "alias." + ext)
            try interpreterProgram.write(to: first, atomically: true, encoding: .utf8)
            try interpreterProgram.write(to: second, atomically: true, encoding: .utf8)
            try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: first)
            let library = Library.open(at: AppPaths(root: directory.appending(path: "fixture-library")))
            try #require(library.isStorageAvailable)
            let service = AgentAccessService(library: library, policy: { AgentAccessPolicy(isEnabled: true) })
            let server = AgentBridgeServer(socketURL: path, authorize: authenticator.authenticate) { peer, request in
                #expect(peer.signingIdentifier == nil)
                let result = await service.handle(peer, request)
                return .success([
                    "key": .string(peer.key), "path": .string(peer.executablePath),
                    "session": .bool(peer.sessionApproval != nil), "granted": .bool(result.error == nil),
                ])
            }
            try server.start()
            defer { server.stop() }
            func identity(_ process: Process) async throws -> AgentJSON {
                try await withMCP(process, socket: path) { send in
                    _ = try send(
                        1, "initialize",
                        ["protocolVersion": "2025-06-18", "clientInfo": ["name": "Same reported name"]])
                    let response = try send(2, "tools/call", ["name": "search_items", "arguments": [:]])
                    return try #require(response["result"]?["structuredContent"])
                }
            }

            let initial = try await identity(interpreting(executable, script: first.path))
            let key = try #require(initial["key"]?.string)
            try library.database.setAgentDecision(.allowed, for: key)
            let reopened = try await identity(interpreting(executable, script: alias.lastPathComponent))
            let separate = try await identity(interpreting(executable, script: second.path))
            #expect(key.hasPrefix("script:") && initial["granted"] == false)
            #expect(initial["path"]?.string?.hasSuffix("/first." + ext) == true)
            #expect(initial["key"] == reopened["key"] && initial["path"] == reopened["path"])
            #expect(reopened["granted"] == true)
            #expect(separate["key"]?.string?.hasPrefix("script:") == true)
            #expect(initial["key"] != separate["key"] && separate["granted"] == false)

            let preloaded = interpreting(executable, script: first.path)
            if node != nil {
                let preload = directory.appending(path: "preload.js")
                try Data().write(to: preload)
                let viaArgument = interpreting(executable, script: first.path)
                viaArgument.arguments?.insert(contentsOf: ["--require", preload.path], at: 0)
                #expect(try await identity(viaArgument)["session"] == true)
                preloaded.environment = ["NODE_OPTIONS": "--require \(preload.path)"]
            } else {
                let preload = directory.appending(path: "sitecustomize.py")
                try Data().write(to: preload)
                preloaded.arguments?.removeFirst()  // Drop -I so Python processes PYTHONPATH.
                preloaded.environment = ["PYTHONPATH": directory.path, "PYTHONDONTWRITEBYTECODE": "1"]
            }
            let fallback = try await identity(preloaded)
            #expect(fallback["session"] == true && fallback["granted"] == false)
            #expect(fallback["key"]?.string?.hasPrefix("helper:") == true)
        }
    }

    private var node: String? { ProcessInfo.processInfo.environment["WDROP_MCP_TEST_NODE"] }

    private var interpreterProgram: String {
        if node == nil {
            return "import subprocess, sys\nraise SystemExit(subprocess.call(sys.argv[1:]))"
        }
        return """
            const { spawn } = require("node:child_process")
            const child = spawn(process.argv[process.argv.length - 1], { stdio: "inherit" })
            child.on("exit", code => { process.exitCode = code ?? 1 })
            """
    }

    private func interpreting(_ helper: URL, script: String? = nil) -> Process {
        let process = Process()
        if let node {
            process.executableURL = URL(filePath: node)
            process.arguments = (script.map { [$0] } ?? ["-e", interpreterProgram]) + [helper.path]
        } else {
            process.executableURL = URL(filePath: "/usr/bin/python3")
            process.arguments = ["-I"] + (script.map { [$0] } ?? ["-c", interpreterProgram]) + [helper.path]
        }
        return process
    }

    private func withMCP<Result>(
        _ process: Process, socket: URL, _ run: ((Int64, String, AgentJSON) throws -> AgentJSON) async throws -> Result
    ) async throws -> Result {
        let directory = socket.deletingLastPathComponent()
        // The distribution helper resolves its socket under Application Support.
        // Give each helper the same disposable home as its test server.
        let fixtureHome = directory.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        process.currentDirectoryURL = directory
        process.environment = (process.environment ?? [:]).merging(
            ["CFFIXED_USER_HOME": fixtureHome.path, "WDROP_MCP_SOCKET": socket.path,
             "TMPDIR": directory.path, "PWD": directory.path]
        ) { _, value in value }
        let input = Pipe()
        let output = Pipe()
        process.standardInput = input
        process.standardOutput = output
        try process.run()
        defer {
            try? input.fileHandleForWriting.close()
            process.waitUntilExit()
        }

        let writer = AgentFrameWriter(descriptor: input.fileHandleForWriting.fileDescriptor)
        var reader = AgentFrameReader(descriptor: output.fileHandleForReading.fileDescriptor)
        return try await run { id, method, params in
            let request: AgentJSON = [
                "jsonrpc": "2.0", "id": .integer(id), "method": .string(method), "params": params,
            ]
            try writer.write(request)
            let frame = try #require(try reader.read())
            let response = try JSONDecoder().decode(AgentJSON.self, from: frame)
            #expect(response["id"] == .integer(id))
            return response
        }
    }

    private func withSocket(_ run: (URL) async throws -> Void) async throws {
        let directory = URL(filePath: "/tmp").appending(path: "wdrop-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        let support = directory.appending(path: "Library/Application Support/wdrop", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: support, withIntermediateDirectories: true)
        try await run(support.appending(path: AgentBridgeClient.socketName))
    }

    private func request(query: AgentJSON = "fixture") -> AgentToolCall {
        AgentToolCall(
            tool: .searchItems, arguments: ["query": query], client: AgentClientInfo(name: "Test", title: nil))
    }

    private func call(_ client: AgentBridgeClient, query: AgentJSON = "fixture") async -> AgentToolResult {
        await withCheckedContinuation { continuation in
            client.call(id: .string(UUID().uuidString), request: request(query: query)) { response in
                continuation.resume(returning: response)
            }
        }
    }
}
