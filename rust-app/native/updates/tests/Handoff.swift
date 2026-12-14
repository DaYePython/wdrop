import Darwin
import Foundation

@main
struct HandoffTests {
    @MainActor
    static func main() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let lock = root.appendingPathComponent(".file-operations.lock")
        let reader = open(lock.path, O_CREAT | O_RDWR | O_CLOEXEC, 0o600)
        precondition(reader >= 0 && flock(reader, LOCK_SH) == 0)
        defer { close(reader) }
        let prepared = root.appendingPathComponent("suspended")
        let resumed = root.appendingPathComponent("resumed")
        let handoff = UpdateHandoff(
            database: root.appendingPathComponent("wdrop.sqlite"),
            prepare: {
                precondition(!Thread.isMainThread)
                return FileManager.default.createFile(atPath: prepared.path, contents: nil)
            },
            resume: {
                precondition(!Thread.isMainThread)
                precondition(FileManager.default.createFile(atPath: resumed.path, contents: nil))
            })
        var installed = 0
        handoff.begin { installed += 1 }
        try await wait { FileManager.default.fileExists(atPath: prepared.path) }
        try await Task.sleep(for: .milliseconds(80))
        precondition(installed == 0, "install raced an active file operation")
        precondition(flock(reader, LOCK_UN) == 0)
        try await wait { installed == 1 }
        precondition(flock(reader, LOCK_SH | LOCK_NB) == -1 && errno == EWOULDBLOCK)
        handoff.abort()
        try await wait { FileManager.default.fileExists(atPath: resumed.path) }
        precondition(flock(reader, LOCK_SH | LOCK_NB) == 0)
        print("PASS suspension, file-operation drain, exclusive installation and abort recovery")

        try FileManager.default.removeItem(at: prepared)
        try FileManager.default.removeItem(at: resumed)
        handoff.begin { fatalError("cancelled continuation ran") }
        try await wait { FileManager.default.fileExists(atPath: prepared.path) }
        handoff.abort()
        try await wait { FileManager.default.fileExists(atPath: resumed.path) }
        precondition(flock(reader, LOCK_UN) == 0)
        try FileManager.default.removeItem(at: resumed)
        let failure = UpdateHandoff(
            database: root.appendingPathComponent("wdrop.sqlite"), prepare: { false },
            resume: { _ = FileManager.default.createFile(atPath: resumed.path, contents: nil) })
        var rejected = false
        failure.begin(install: { fatalError("drain failure allowed installation") }, failed: { rejected = true })
        try await wait { rejected && FileManager.default.fileExists(atPath: resumed.path) }
        print("PASS cancellation during drain and failed Agent suspension")
    }

    @MainActor
    static func wait(_ ready: () -> Bool) async throws {
        for _ in 0..<500 {
            if ready() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw CocoaError(.fileReadUnknown)
    }
}
