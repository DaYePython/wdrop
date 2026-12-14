import Foundation

@main
struct AgentCLIConfigurationTests {
    static func main() async throws {
        let arguments = CommandLine.arguments
        let root = URL(filePath: arguments[1], directoryHint: .isDirectory)
        let bin = root.appending(path: "bin", directoryHint: .isDirectory)
        let claudeProfile = root.appending(path: "claude", directoryHint: .isDirectory)
        let codexProfile = root.appending(path: "codex", directoryHint: .isDirectory)
        for directory in [bin, claudeProfile, codexProfile] {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        }
        let helper = try makeHelper(in: root, bundle: "wdrop Dev's Original.app")
        let relocated = try makeHelper(in: root, bundle: "wdrop Dev's New Location.app")
        let unrelated = try makeHelper(in: root, bundle: "Another Server.app")
        let release = try makeHelper(in: root, bundle: "wdrop.app")
        let beta = try makeHelper(in: root, bundle: "wdrop-beta.app")
        let rejected = try makeHelper(in: root, bundle: "wdrop Cannot Save.app")
        // Fail only the new-path write so the real Claude CLI still exercises removal and rollback.
        let claudeWrapper = """
            #!/bin/sh
            if [ "$1" = mcp ] && [ "$2" = add ] && [ "$9" = "$WDROP_TEST_REJECT_PATH" ]; then
                exit 17
            fi
            exec "$WDROP_TEST_CLAUDE_BIN" "$@"
            """
        try writeExecutable(claudeWrapper, to: bin.appending(path: "claude"))
        try FileManager.default.createSymbolicLink(
            at: bin.appending(path: "codex"), withDestinationURL: URL(filePath: arguments[3]))

        let configuration = AgentCLIConfiguration(
            home: root,
            environment: [
                "PATH": bin.path, "CLAUDE_CONFIG_DIR": claudeProfile.path, "CODEX_HOME": codexProfile.path,
                "TMPDIR": root.path, "WDROP_TEST_CLAUDE_BIN": arguments[2], "WDROP_TEST_REJECT_PATH": rejected,
            ])

        for client in AgentSetupClient.allCases {
            let profile =
                client == .claudeCode
                ? claudeProfile.appending(path: ".claude.json") : codexProfile.appending(path: "config.toml")
            let initial = await configuration.status(
                for: client, name: "wdrop-dev", helper: helper, previousHelper: nil)
            expect(initial, .unconfigured, client)
            for (name, path) in [
                ("another-server", unrelated), ("wdrop", release), ("wdrop-beta", beta), ("wdrop-dev", helper),
            ] {
                let result = await configuration.configure(
                    client, name: name, helper: path, previousHelper: nil, update: false)
                expect(result, .configured, client)
            }
            let saved = try Data(contentsOf: profile)
            let repeatSetup = await configuration.configure(
                client, name: "wdrop-dev", helper: helper, previousHelper: helper, update: false)
            expect(repeatSetup, .configured, client)
            let collision = await configuration.configure(
                client, name: "wdrop-dev", helper: relocated, previousHelper: nil, update: true)
            expect(collision, .conflict, client)
            let beforeMove = await configuration.configure(
                client, name: "wdrop-dev", helper: relocated, previousHelper: helper, update: false)
            expect(beforeMove, .moved, client)
            let unchanged = try Data(contentsOf: profile)
            precondition(unchanged == saved, "repeat, collision, and detection must leave the file intact")

            if client == .claudeCode {
                let rolledBack = await configuration.configure(
                    client, name: "wdrop-dev", helper: rejected, previousHelper: helper, update: true)
                expect(rolledBack, .failed, client)
                let restored = await configuration.status(
                    for: client, name: "wdrop-dev", helper: helper, previousHelper: nil)
                expect(restored, .configured, client)
                try installProjectOverride(in: profile, helper: unrelated)
            }
            let moved = await configuration.configure(
                client, name: "wdrop-dev", helper: relocated, previousHelper: helper, update: true)
            expect(moved, .configured, client)
            if client == .claudeCode {
                precondition(moved.projectOverride, "the project override should be retained and reported")
            } else {
                try await verifyCodexOptionsArePreserved(
                    configuration, file: profile, currentHelper: relocated, otherHelper: helper)
            }
            let collisionRemoval = await configuration.remove(client, name: "wdrop-dev", helper: helper)
            expect(collisionRemoval, .conflict, client)
            let removed = await configuration.remove(client, name: "wdrop-dev", helper: relocated)
            expect(removed, .unconfigured, client)
            if client == .claudeCode { precondition(removed.projectOverride) }
            let repeatRemoval = await configuration.remove(client, name: "wdrop-dev", helper: relocated)
            expect(repeatRemoval, .unconfigured, client)
            for (name, path) in [("another-server", unrelated), ("wdrop", release), ("wdrop-beta", beta)] {
                let untouched = await configuration.status(for: client, name: name, helper: path, previousHelper: nil)
                expect(untouched, .configured, client)
            }
            print(
                "\(client.rawValue): isolated add, readback, repeat, conflict, relocation, removal and build separation passed"
            )
        }
        try await verifyCodexListing(in: root, helper: helper)
        try await verifyManagedCLIPaths(in: root, claude: arguments[2], helper: helper)
        print("Claude Code also restored the old entry after a failed update and retained a project override")
    }

    private static func verifyCodexOptionsArePreserved(
        _ configuration: AgentCLIConfiguration, file: URL, currentHelper: String, otherHelper: String
    ) async throws {
        let original = try String(contentsOf: file, encoding: .utf8)
        let section = "[mcp_servers.wdrop-dev]\n"
        precondition(original.contains(section), "missing Codex test entry")
        let custom = original.replacingOccurrences(
            of: section, with: section + "enabled_tools = [\"search_items\"]\n")
        try custom.write(to: file, atomically: true, encoding: .utf8)
        let protected = await configuration.configure(
            .codex, name: "wdrop-dev", helper: otherHelper, previousHelper: currentHelper, update: true)
        expect(protected, .conflict, .codex)
        let removal = await configuration.remove(.codex, name: "wdrop-dev", helper: currentHelper)
        expect(removal, .conflict, .codex)
        let unchanged = try String(contentsOf: file, encoding: .utf8)
        precondition(unchanged == custom, "a moved entry must keep custom tool restrictions")
        try original.write(to: file, atomically: true, encoding: .utf8)
    }

    private static func verifyCodexListing(in root: URL, helper: String) async throws {
        let bin = root.appending(path: "codex-list-fixture")
        try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
        let fixture = bin.appending(path: "entries.json")
        let marker = bin.appending(path: "added")
        let listing: [[String: Any]] = [
            [
                "name": "wdrop-dev", "enabled": true, "required": false, "extraDefault": false,
                "transport": ["type": "stdio", "command": helper, "args": [String](), "extraTransportDefault": false],
            ]
        ]
        try JSONSerialization.data(withJSONObject: listing).write(to: fixture)
        let codex = """
            #!/bin/sh
            case "$2" in
                list)
                    if [ -f "$WDROP_TEST_CODEX_MARKER" ]; then
                        cat "$WDROP_TEST_CODEX_FIXTURE"
                    else
                        printf '[]\\n'
                    fi
                    ;;
                add) : > "$WDROP_TEST_CODEX_MARKER" ;;
                *) printf '找不到配置\\n' >&2; exit 1 ;;
            esac
            """
        try writeExecutable(codex, to: bin.appending(path: "codex"))
        let configuration = AgentCLIConfiguration(
            home: root,
            environment: [
                "PATH": bin.path, "WDROP_TEST_CODEX_FIXTURE": fixture.path, "WDROP_TEST_CODEX_MARKER": marker.path,
            ])
        let result = await configuration.configure(
            .codex, name: "wdrop-dev", helper: helper, previousHelper: nil, update: false)
        expect(result, .configured, .codex)
        print("Codex uses structured listing and tolerates new default fields while preserving custom options")
    }

    private static func verifyManagedCLIPaths(in root: URL, claude: String, helper: String) async throws {
        let paths = ["Library/pnpm", ".asdf/shims", ".local/share/mise/shims", ".nvm/versions/node/v22.0.0/bin"]
        for (index, path) in paths.enumerated() {
            let home = root.appending(path: "managed-\(index)")
            let bin = home.appending(path: path)
            try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
            let marker = home.appending(path: "launched")
            let launcher = """
                #!/bin/sh
                : > "$WDROP_TEST_LAUNCHED"
                exec "$WDROP_TEST_CLAUDE_BIN" "$@"
                """
            let executable = bin.appending(path: "claude")
            if path.hasPrefix(".nvm") {
                let newer = home.appending(path: ".nvm/versions/node/v24.0.0/bin")
                try FileManager.default.createDirectory(at: newer, withIntermediateDirectories: true)
                try writeExecutable("#!/bin/sh\nexit 22\n", to: newer.appending(path: "node"))
                let node = launcher.replacingOccurrences(of: "#!/bin/sh", with: "#!/bin/sh\nshift")
                try writeExecutable(node, to: bin.appending(path: "node"))
                try writeExecutable("#!/usr/bin/env node\n", to: executable)
            } else {
                try writeExecutable(launcher, to: executable)
            }
            let configuration = AgentCLIConfiguration(
                home: home,
                environment: [
                    "PATH": "/usr/bin:/bin", "CLAUDE_CONFIG_DIR": home.path, "TMPDIR": root.path,
                    "WDROP_TEST_CLAUDE_BIN": claude, "WDROP_TEST_LAUNCHED": marker.path,
                ])
            let result = await configuration.configure(
                .claudeCode, name: "wdrop-dev", helper: helper, previousHelper: nil, update: false)
            expect(result, .configured, .claudeCode)
            precondition(FileManager.default.fileExists(atPath: marker.path), "launcher from \(path) was not used")
            try FileManager.default.removeItem(at: executable)
            let saved = await configuration.status(
                for: .claudeCode, name: "wdrop-dev", helper: helper, previousHelper: nil)
            expect(saved, .configured, .claudeCode)
        }
        print("pnpm/asdf/mise/nvm launchers, adjacent Node and Claude readback without a CLI passed")
    }

    private static func expect(
        _ status: AgentCLIConfiguration.Status, _ expected: AgentCLIConfiguration.Status.State,
        _ client: AgentSetupClient,
        line: UInt = #line
    ) {
        precondition(
            status.state == expected, "\(client.rawValue) line \(line): expected \(expected), got \(status.state)")
    }

    private static func installProjectOverride(in file: URL, helper: String) throws {
        let data = try Data(contentsOf: file)
        var config = try JSONSerialization.jsonObject(with: data) as! [String: Any]
        var projects = config["projects"] as? [String: Any] ?? [:]
        projects["/fixture-project"] = ["mcpServers": ["wdrop-dev": ["type": "stdio", "command": helper]]]
        config["projects"] = projects
        try JSONSerialization.data(withJSONObject: config).write(to: file, options: .atomic)
    }

    private static func makeHelper(in root: URL, bundle: String) throws -> String {
        let directory = root.appending(path: "\(bundle)/Contents/MacOS", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let helper = directory.appending(path: "wdrop-mcp")
        try writeExecutable("#!/bin/sh\nexit 0\n", to: helper)
        return helper.path
    }

    private static func writeExecutable(_ script: String, to file: URL) throws {
        try Data(script.utf8).write(to: file)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: file.path)
    }
}
