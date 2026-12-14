#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
fixture=$(mktemp -d "${TMPDIR:-/tmp}/wdrop-paste.XXXXXXXX")
cleanup() {
    for pid in ${receiver_pids:-}; do
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    done
    rm -rf "$fixture"
}
trap cleanup EXIT
swiftc -swift-version 6 Scripts/RegressionTests/RustPasteReceiver.swift -o "$fixture/Receiver"
cargo --config 'profile.dev.package.wdrop-ui.codegen-units=105' \
      --config 'profile.dev.package.wdrop-platform-macos.codegen-units=105' \
      build --locked -p wdrop-ui --features native-smoke --example native_sheet
cp "$CARGO_TARGET_DIR/debug/examples/native_sheet" "$fixture/Sheet"
for name in other target; do
    mkdir "$fixture/$name"
    "$fixture/Receiver" "$fixture/$name" &
    receiver_pids="${receiver_pids:-} $!"
    for _ in {1..200}; do
        if [[ -s "$fixture/$name/ready" ]]; then break; fi
        sleep 0.05
    done
    test -s "$fixture/$name/ready" || { echo "Receiver did not become key" >&2; exit 1; }
done
WDROP_PASTE_FIXTURE="$fixture" "$fixture/Sheet"
