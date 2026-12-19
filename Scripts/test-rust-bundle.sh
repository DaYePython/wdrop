#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root"
app="${1:-.build/rust}"
bin_dir="$app"
suffix=
case "$(uname -s)" in
    Darwin)
        app="${1:-.build/rust/wdrop-dev.app}"
        bin_dir="$app/Contents/MacOS"
        ;;
    MINGW*|MSYS*|CYGWIN*) suffix=.exe ;;
esac
test -x "$bin_dir/wdrop$suffix"
test -x "$bin_dir/wdrop-mcp$suffix"
test ! -e "$bin_dir/wdrop-agent$suffix"
python3 - "$bin_dir/wdrop-mcp$suffix" <<'PY'
import json
import subprocess
import sys

ping = {"jsonrpc": "2.0", "id": 1, "method": "ping"}
reply = subprocess.run([sys.argv[1]], input=json.dumps(ping) + "\n", text=True,
                       stdout=subprocess.PIPE, check=True, timeout=10)
if json.loads(reply.stdout) != {"jsonrpc": "2.0", "id": 1, "result": {}}:
    raise SystemExit("wdrop-mcp 的 ping 响应异常")
print("通过 wdrop-mcp 标准输入输出检查")
PY
if [[ "$(uname -s)" != Darwin ]]; then
    exit 0
fi
codesign --verify --deep --strict "$app"
codesign --verify --strict "$bin_dir/wdrop-mcp"
test -s "$app/Contents/Resources/AppIcon.icns"
test -s "$app/Contents/Resources/Assets.car"
test_dir="$(mktemp -d "${TMPDIR:-/tmp}/wdrop-bundle-test.XXXXXX")"
trap 'rm -rf "$test_dir"' EXIT
xcrun swiftc Scripts/RegressionTests/RustBundleWindow.swift -o "$test_dir/check-window"
cargo run --locked --quiet -p wdrop-persistence --example storage_parity -- seed "$test_dir"
python3 - "$app" "$test_dir" <<'PY'
import hashlib
import os
import plistlib
import sqlite3
import subprocess
import sys
import time
from contextlib import closing
from pathlib import Path

app = Path(sys.argv[1]).resolve()
root = Path(sys.argv[2]).resolve()
store = root / 'store'
database = store / 'wdrop.sqlite'
pending = store / 'clipboard-pending'
unfinished = pending / '.external.writing'
unfinished.mkdir(parents=True, mode=0o700)
payload = unfinished / '0.data'
payload.write_bytes(b'external copy')
with (app / 'Contents/Info.plist').open('rb') as stream:
    info = plistlib.load(stream)
if info.get('CFBundleIdentifier') != 'com.yepyeel.wdrop.rust.dev' or not info.get('LSUIElement'):
    raise SystemExit('Expected the wdrop development menu bar app')
assert info['CFBundleIconName'] == info['CFBundleIconFile'] == 'AppIcon'

services = {entry['NSMessage']: entry for entry in info['NSServices']}
assert set(services) == {'addToShelf', 'pinToLibrary'}
for language in ('en', 'zh-Hans'):
    strings = app / f'Contents/Resources/{language}.lproj/ServicesMenu.strings'
    with strings.open('rb') as stream:
        menu = plistlib.load(stream)
    for entry in services.values():
        assert entry['NSRequiredContext']['NSApplicationIdentifier'] == 'com.apple.finder'
        assert entry['NSSendFileTypes'] == ['public.item'] and entry['NSPortName'] == info['CFBundleName']
        key = entry['NSMenuItem']['default']
        assert menu[key] and (language == 'en' or menu[key] != key)
print('PASS both Finder services and English and Simplified Chinese menu resources')


def verify(mode, connection, version, digest, card=None):
    ignored = root / 'ignored'
    env = os.environ.copy()
    env['WDROP_DATA_DIRECTORY'] = str(ignored if mode == 'argument' else store)
    target = mode if mode in ('management', 'settings') else 'sheet'
    env['WDROP_OPEN_WINDOW'] = target
    args = [str(app / 'Contents/MacOS/wdrop')]
    if mode == 'argument':
        args.append(str(store))
    check = [str(root / 'check-window')]
    if card:
        # NSArgumentDomain overrides the card size for this process only.
        args.extend(['-sheet.cardSize', card, '-sheet.defaultTab', 'lastUsed', '-sheet.lastTab', 'library'])
    process = subprocess.Popen(args, env=env)
    try:
        check.extend([str(process.pid), target])
        if card:
            check.append(str({'small': 280, 'medium': 316, 'large': 362}[card]))
        subprocess.run(check, check=True, timeout=10)
        # Allow at least two active polling intervals and the initial cleanup to run.
        time.sleep(1.3)
        records = subprocess.check_output(
            ['/usr/sbin/lsof', '-a', '-p', str(process.pid), '-Ffan', str(database)], text=True
        )
        access = [line for line in records.splitlines() if line.startswith('a')]
        if not access or any(flag != 'ar' for flag in access):
            raise RuntimeError(f'Expected only read-only database descriptors, got {access}')
        if connection.execute('PRAGMA data_version').fetchone() != version:
            raise RuntimeError('Detected an external commit')
        if connection.execute("SELECT count(*) FROM item WHERE zone = 'clipboard'").fetchone()[0] != 4:
            raise RuntimeError('The expired fixture changed')
        if hashlib.sha256(database.read_bytes()).digest() != digest or ignored.exists():
            raise RuntimeError('Database content or directory selection changed')
        if payload.read_bytes() != b'external copy' or list(pending.iterdir()) != [unfinished]:
            raise RuntimeError('Read-only launch changed the pending Clipboard directory')
        print(f'PASS {mode}: read-only SQLite, unchanged expired rows and pending files', flush=True)
    finally:
        if process.poll() is None:
            process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


with closing(sqlite3.connect(database)) as connection:
    connection.execute("UPDATE item SET createdAt = '2001-01-01 12:00:00.000' WHERE zone = 'clipboard'")
    connection.commit()
    connection.execute('PRAGMA wal_checkpoint(TRUNCATE)').fetchone()
    digest = hashlib.sha256(database.read_bytes()).digest()
    version = connection.execute('PRAGMA data_version').fetchone()
    for mode in ['argument', 'environment', 'management', 'settings']:
        verify(mode, connection, version, digest)
    for card in ['small', 'medium', 'large']:
        verify('argument', connection, version, digest, card)
PY
codesign --verify --deep --strict "$app"
