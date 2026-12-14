#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
# Keep the path in the same form as Foundation's applicationSupportDirectory.
work="$(mktemp -d /tmp/wdrop-agent-test.XXXXXX)"
trap 'rm -rf "$work"' EXIT
app="$work/wdrop-dev.app"
bin="$app/Contents/MacOS"
mkdir -p "$bin"
plist="$app/Contents/Info.plist"
plutil -create xml1 "$plist"
plutil -insert CFBundleIdentifier -string com.yepyeel.wdrop.rust.dev "$plist"
plutil -insert CFBundleExecutable -string wdrop "$plist"
plutil -insert CFBundlePackageType -string APPL "$plist"
plutil -insert CFBundleShortVersionString -string 1.0.0 "$plist"
plutil -insert LSUIElement -bool YES "$plist"
# Only the helpers run. A minimal host also allows testing before the first GPUI build.
if [[ -x "$repo_root/target/release/wdrop" ]]; then
    install -m 755 "$repo_root/target/release/wdrop" "$bin/wdrop"
else
    xcrun clang -x c - -o "$bin/wdrop" <<<'int main(void) { return 0; }'
fi
"$repo_root/Scripts/build-rust-agent.sh" "$app" --use-built-kit
for target in "$bin/wdrop-agent" "$bin/wdrop-mcp" "$app"; do
    codesign --force --sign - "$target"
done
codesign --verify --deep --strict "$app"

python3 - "$work" "$bin" <<'PY'
import json
import signal
import sqlite3
import subprocess
import sys
import time
from contextlib import closing
from pathlib import Path

work, binaries = map(Path, sys.argv[1:])
database = work / 'Library/Application Support/wdrop-rust-dev/wdrop.sqlite'
database.parent.mkdir(parents=True)
database.touch()
# CFFIXED_USER_HOME redirects AppPaths, but macOS may still serve the real preferences via cfprefsd.
profile = '''(version 1) (allow default)
    (deny network* user-preference-read user-preference-write)
    (deny mach-lookup (global-name-regex #".*cfprefsd.*"))
    (deny file-read* (subpath (param "REAL_LIBRARY")))
    (deny file-write* (require-not (subpath (param "WORK"))))'''
sandbox = ['/usr/bin/sandbox-exec', '-D', f'REAL_LIBRARY={Path.home() / "Library"}',
           '-D', f'WORK={work.resolve()}', '-p', profile]
env = {'CFFIXED_USER_HOME': str(work), 'TMPDIR': str(work) + '/', 'PATH': '/usr/bin:/bin'}
helper = binaries / 'wdrop-mcp'
ping = json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': 'ping'}) + '\n'
reply = subprocess.check_output([*sandbox, helper], input=ping, text=True, env=env, timeout=10)
if json.loads(reply) != {'jsonrpc': '2.0', 'id': 1, 'result': {}}:
    raise RuntimeError('Unexpected MCP ping reply')


frames = subprocess.check_output([*sandbox, helper], input='{bad}\n' + ping + '{', text=True,
                                 env=env, timeout=10).splitlines()
invalid, recovered, truncated = map(json.loads, frames)
assert invalid['error']['code'] == -32700 and recovered == json.loads(reply)
assert truncated['error'] == dict(code=-32700, message='Incomplete message')


def read_event():
    def timeout(*_):
        raise TimeoutError('Timed out waiting for adapter event')

    previous = signal.signal(signal.SIGALRM, timeout)
    signal.alarm(10)
    try:
        return json.loads(agent.stdout.readline())
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, previous)


def check_status():
    status = read_event()
    if status != dict(event='status', enabled=False, failed=False, sessions=[], connections=0,
                      helper=str(helper)) or (database.parent / 'agent.sock').exists():
        raise RuntimeError(f'Expected Agent off with the staged helper, got {status}')


agent = subprocess.Popen([*sandbox, binaries / 'wdrop-agent', database], env=env,
                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
try:
    check_status()
    for action in ('suspend', 'resume'):
        print(json.dumps(dict(action=action, id=action)), file=agent.stdin, flush=True)
        if read_event() != dict(event='update', id=action):
            raise RuntimeError(f'Wrong {action} acknowledgement')
    with closing(sqlite3.connect(database)) as db:
        # An unsupported URL scheme would be marked attempted immediately by an active service.
        db.execute('''INSERT INTO item(id, zone, storage, kind, title, searchText, isSensitive,
                       isPreviewOnly, createdAt, lastUsedAt, useCount, syncVersion)
                      VALUES(randomblob(16), 'clipboard', 'copy', 'link', 'about:blank', 'about:blank',
                             0, 0, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP, 0, 0)''')
        db.commit()
        print('{"action":"apply"}', file=agent.stdin, flush=True)
        check_status()
        time.sleep(2.5)
        # Persist a synthetic record to exercise the same Settings commands as GPUI.
        key = 'team:FIXTURE:example.test'
        db.execute("""INSERT INTO agentClient(clientKey, displayName, signingIdentifier, firstSeenAt, lastCallAt)
                      VALUES(?, 'Local fixture', 'example.test', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)""", (key,))
        db.execute("""INSERT INTO agentActivity(clientKey, occurredAt, tool, outcome, itemIDs)
                      VALUES(?, CURRENT_TIMESTAMP, 'get_item', 'not_found', '[]')""", (key,))
        db.commit()
        for command in [dict(action='decision', id=key, value=True),
                        dict(action='scope', id=key, scope='library', value=False),
                        dict(action='scope', id=key, scope='write', value=False), dict(action='refresh')]:
            print(json.dumps(command), file=agent.stdin, flush=True)
        records = {}
        for _ in range(2):
            event = read_event()
            records[event['event']] = event
        client, = records['clients']['clients']
        assert client['signingIdentifier'] == 'example.test' and client['decision'] == 'allowed'
        assert set(client['access']['readZones']) == {'shelf', 'clipboard'} and not client['access']['mayWrite']
        entry, = records['activity']['activity']
        assert entry['key'] == key and entry['outcome'] == 'not_found' and entry['tool'] == 'get_item'
        print(json.dumps(dict(action='decision', id=key, value=False)), file=agent.stdin, flush=True)
        assert read_event()['clients'][0]['decision'] == 'denied'
        agent.stdin.close()
        if agent.wait(timeout=5) != 0:
            raise RuntimeError('Adapter failed on EOF')
        if db.execute('SELECT title, linkFetchedAt FROM item').fetchall() != [('about:blank', None)]:
            raise RuntimeError('Link metadata changed without consent')
finally:
    if agent.poll() is None:
        agent.kill()
        agent.wait()
print('PASS signed helper bundle, MCP framing, settings identity, scope, activity, revoke, Agent off, link metadata off, suspend, resume, apply and EOF')
PY
