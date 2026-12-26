# LAN sync acceptance record

## Tested environment

- macOS 27.3, Apple Silicon arm64.
- Wi-Fi interface en1 at 192.168.50.253/24.
- Tailscale interface utun3 at 100.102.108.43/32.
- Tailscale status reported online Windows peer LAPTOP-KAGFQCBU at 100.97.208.108. The wdrop service state and LAN toggle on that Windows peer were not observable from this Mac.
- No active second physical LAN interface was available. No Windows wdrop desktop session or VM was available.

## Automated and local results

| Area | Result | Observation type |
| --- | --- | --- |
| Locked macOS app build | cargo build --locked -p wdrop passed | macOS host build |
| Locked workspace check | cargo check --locked --workspace --all-targets --all-features passed with one dependency future-compatibility warning | macOS host targets |
| Persistence | 159 passed, 1 ignored | Isolated synthetic SQLite data |
| UI | 77 passed, 1 ignored | macOS-host test support |
| Swift/Rust store compatibility | Scripts/test-rust-storage-parity.sh passed. Swift opened GRDB v20 data and Rust reopened Swift-written rows | Local Swift/Rust round trip |
| LAN and route tests | Discovery, /32 routed input, preferred Wi-Fi route, pairing cancellation, simultaneous restart, service recovery and replay tests passed | Synthetic route and loopback tests |
| Three-peer desktop probe | A–B and B–C pairing, ordered history, withdrawals, restore, reconnect and revocation isolation passed on automatic Wi-Fi routing | Three isolated services, data directories and named pasteboards |
| Explicit clipboard write | The macOS native clipboard API updated isolated pasteboards once and the clipboard monitor did not recapture the write | Simulated write, no real keyboard or paste target |
| Windows history/cloud opt-out policy | Windows API policy unit test and local persistence tests passed. History opt-out skips capture. Cloud opt-out retains local history while detaching LAN shares and suppressing automatic classification and link metadata fetches | Host-independent policy and persistence tests |
| Windows MSVC cross-check | Attempted with x86_64-pc-windows-msvc. The Rust std target is present, but the ring C build fails because the Mac compiler cannot find Windows SDK/MSVC assert.h | Cross-check stopped before compiling the Windows clipboard module |

The Tailscale-only wdrop probe selected utun3 and loaded the online peer list, then ran for 35 seconds without receiving a wdrop beacon response. Tailscale ping reached that peer through DERP once earlier in the session. A later ping timed out. No result establishes that the remote wdrop service was enabled or running.

## Hardware checks still required

- Install and run the same wdrop build on the Windows peer, enable LAN sync, pair the two physical machines, and verify discovery and encrypted history exchange over both Wi-Fi and Tailscale.
- Test actual Windows copy and paste with the clipboard-history and cloud-upload marker formats, then test real keyboard paste, focus behavior and writeback suppression.
- Exercise an active second physical interface, unplug/replug, IP change, sleep/wake, firewall or local-network permission interruption, and reverse Mac/Windows direction.
- Repeat the durable-history and restore cases across a physical network change while checking that the receiver's preexisting clipboard remains unchanged.

The successful loopback and isolated-pasteboard tests above do not substitute for physical Windows desktop observations.
