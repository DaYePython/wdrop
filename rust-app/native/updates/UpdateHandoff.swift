import Darwin
import Foundation
import os

/// Sparkle may abort while the Agent is draining or another process is copying a file.
/// Serialize prepare/resume so an older session cannot resume a newer one.
@MainActor
final class UpdateHandoff {
    private let queue = DispatchQueue(label: "wdrop.update-handoff", qos: .userInitiated)
    private let lockURL: URL
    private let prepare: @Sendable () -> Bool
    private let resume: @Sendable () -> Void
    private var pending: OSAllocatedUnfairLock<Bool>?
    private var lease: FileHandle?

    init(database: URL, prepare: @escaping @Sendable () -> Bool, resume: @escaping @Sendable () -> Void) {
        lockURL = database.deletingLastPathComponent().appendingPathComponent(".file-operations.lock")
        self.prepare = prepare
        self.resume = resume
    }

    func begin(install: @escaping @MainActor () -> Void, failed: @escaping @MainActor () -> Void = {}) {
        guard pending == nil else { return }
        let cancelled = OSAllocatedUnfairLock(initialState: false)
        pending = cancelled
        queue.async { [prepare, lockURL] in
            let handle = prepare() ? Self.acquire(lockURL, cancelled: cancelled) : nil
            DispatchQueue.main.async {
                guard !cancelled.withLock({ $0 }) else { return }
                guard let handle else {
                    self.abort()
                    failed()
                    return
                }
                self.lease = handle
                install()
            }
        }
    }

    func abort() {
        guard let pending else { return }
        pending.withLock { $0 = true }
        self.pending = nil
        lease = nil
        queue.async(execute: resume)
    }

    private nonisolated static func acquire(_ url: URL, cancelled: OSAllocatedUnfairLock<Bool>) -> FileHandle? {
        let descriptor = open(url.path, O_CREAT | O_RDWR | O_CLOEXEC | O_NOFOLLOW, 0o600)
        guard descriptor >= 0 else { return nil }
        let handle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        // Nonblocking attempts let an aborted update give the Agent back immediately,
        // even if a long file operation still holds its shared lock.
        while !cancelled.withLock({ $0 }) {
            if flock(descriptor, LOCK_EX | LOCK_NB) == 0 { return handle }
            guard errno == EWOULDBLOCK || errno == EINTR else { return nil }
            usleep(50_000)
        }
        return nil
    }
}
