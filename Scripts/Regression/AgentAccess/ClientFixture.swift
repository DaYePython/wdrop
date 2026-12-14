import Foundation

// Standalone CLI fixture for the two user-scoped MCP command formats used by the setup regression.
let args = Array(CommandLine.arguments.dropFirst())
let env = ProcessInfo.processInfo.environment
guard args.first == "mcp", args.count >= 2 else { exit(1) }
if args.contains("--scope") {
    guard let directory = env["CLAUDE_CONFIG_DIR"], args[2...3] == ["--scope", "user"] else { exit(1) }
    let url = URL(filePath: directory).appending(path: ".claude.json")
    let data = (try? Data(contentsOf: url)) ?? Data("{}".utf8)
    var root = try JSONSerialization.jsonObject(with: data) as! [String: Any]
    var servers = root["mcpServers"] as? [String: Any] ?? [:]
    switch args[1] {
    case "add":
        guard args.count == 9, args[4...5] == ["--transport", "stdio"], args[7] == "--",
            servers[args[6]] == nil
        else { exit(1) }
        servers[args[6]] = ["type": "stdio", "command": args[8]]
    case "remove":
        guard args.count == 5, servers.removeValue(forKey: args[4]) != nil else { exit(1) }
    default: exit(1)
    }
    root["mcpServers"] = servers
    try JSONSerialization.data(withJSONObject: root).write(to: url, options: .atomic)
} else {
    guard let directory = env["CODEX_HOME"] else { exit(1) }
    let url = URL(filePath: directory).appending(path: "config.toml")
    // Only parse sections emitted by this fixture, plus the regression's enabled_tools override.
    let profile = (try? String(contentsOf: url, encoding: .utf8)) ?? ""
    var entries: [String: [String: Any]] = [:]
    for section in profile.components(separatedBy: "[mcp_servers.").dropFirst() {
        let name = String(section.prefix { $0 != "]" })
        let path = String(section.components(separatedBy: "command = ").last!.dropLast())
        let command = try JSONDecoder().decode(String.self, from: Data(path.utf8))
        entries[name] = ["name": name, "transport": ["type": "stdio", "command": command]]
        if section.contains("enabled_tools =") { entries[name]?["enabled_tools"] = ["search_items"] }
    }
    switch args[1] {
    case "list":
        FileHandle.standardOutput.write(try JSONSerialization.data(withJSONObject: Array(entries.values)))
        exit(0)
    case "get":
        guard let entry = entries[args[2]] else { exit(1) }
        FileHandle.standardOutput.write(try JSONSerialization.data(withJSONObject: entry))
        exit(0)
    case "add":
        guard args.count == 5, args[3] == "--" else { exit(1) }
        entries[args[2]] = ["transport": ["command": args[4]]]
    case "remove":
        guard args.count == 3, entries.removeValue(forKey: args[2]) != nil else { exit(1) }
    default: exit(1)
    }
    var output = ""
    for name in entries.keys.sorted() {
        let transport = entries[name]!["transport"] as! [String: String]
        let path = try JSONEncoder().encode(transport["command"]!)
        output += "[mcp_servers.\(name)]\ncommand = \(String(decoding: path, as: UTF8.self))\n"
    }
    try output.write(to: url, atomically: true, encoding: .utf8)
}
