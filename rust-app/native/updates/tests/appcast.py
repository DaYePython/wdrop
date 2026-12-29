"""Drive the signed disposable app against a loopback-only Sparkle appcast."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import threading
import time

work = Path(sys.argv[1]).resolve()
app = work / 'Fixture.app'
plist = app / 'Contents/Info.plist'
version2 = work / 'release/Fixture.app'
archive = work / 'release.zip'
framework = Path(os.environ['WDROP_SPARKLE_FRAMEWORK'])
signer = framework.parents[2] / 'bin/sign_update'


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


class Feed(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == '/feed.xml':
            body = feed
            content = 'application/xml'
        elif self.path == '/release.zip':
            requested.set()
            body = package
            if scenario == 'tamper':
                body = bytes([package[0] ^ 1]) + package[1:]
            elif scenario == 'cancel':
                (work / 'downloading').touch()
                time.sleep(2)
            content = 'application/octet-stream'
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header('Content-Type', content)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        try:
            self.wfile.write(body)
        except (ConnectionResetError, BrokenPipeError):
            pass


# CryptoKit creates a disposable seed in memory. sign_update always receives it via stdin.
private, public = subprocess.check_output(['xcrun', 'swift', '-e', '''
import CryptoKit
import Foundation
let key = Curve25519.Signing.PrivateKey()
print(key.rawRepresentation.base64EncodedString())
print(key.publicKey.rawRepresentation.base64EncodedString())
''']).splitlines()
server = ThreadingHTTPServer(('127.0.0.1', 0), Feed)
base = f'http://127.0.0.1:{server.server_port}'
run(Path(__file__).parents[1] / 'embed.sh', app,
    env=dict(os.environ, WDROP_UPDATE_FEED_URL=base + '/feed.xml', WDROP_UPDATE_PUBLIC_KEY=public.decode(), WDROP_SPARKLE_AUTOMATIC_CHECKS='true'))
info = plistlib.loads(plist.read_bytes())
assert info['SUVerifyUpdateBeforeExtraction'] and info['SURequireSignedFeed']
assert not info['SUAllowsAutomaticUpdates'] and info['SUEnableAutomaticChecks']
assert info['SUScheduledCheckInterval'] == 7200 and not info['SUSendProfileInfo']
run('codesign', '--force', '--sign', '-', app)
run('codesign', '--verify', '--strict', '--deep', app)
run('ditto', app, version2)
info['CFBundleVersion'] = '2'
info['CFBundleShortVersionString'] = '2.0'
(version2 / 'Contents/Info.plist').write_bytes(plistlib.dumps(info))
run('codesign', '--force', '--sign', '-', version2)
run('ditto', '-c', '-k', '--keepParent', version2, archive)
package = archive.read_bytes()
signature = subprocess.check_output([signer, '--ed-key-file', '-', '-p', archive], input=private).decode().strip()
feed = f'''<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
<channel><title>Fixture</title><item><title>Version 2</title><sparkle:version>2</sparkle:version>
<sparkle:shortVersionString>2.0</sparkle:shortVersionString>
<enclosure url="{base}/release.zip" length="{len(package)}" type="application/octet-stream"
 sparkle:edSignature="{signature}" /></item></channel></rss>'''
feed_path = work / 'feed.xml'
feed_path.write_text(feed, encoding='utf-8')
run(signer, '--ed-key-file', '-', feed_path, input=private)
feed = feed_path.read_bytes()
threading.Thread(target=server.serve_forever, daemon=True).start()
requested = threading.Event()
for scenario in ['scheduled', 'later', 'cancel', 'tamper', 'deny', 'install']:
    print('Running', scenario, flush=True)
    requested.clear()
    child = subprocess.Popen([app / 'Contents/MacOS/Fixture', '-AppleLanguages', '(en)'],
                             stdin=subprocess.PIPE, env=dict(os.environ, WDROP_FIXTURE_CASE=scenario))
    try:
        if scenario == 'install':
            for _ in range(300):
                if (work / 'prepared').exists() or child.poll() is not None:
                    break
                time.sleep(0.1)
            assert (work / 'prepared').exists(), 'Agent was not asked to suspend'
            time.sleep(0.3)
            assert child.poll() is None and not (work / 'restarted').exists()
            child.stdin.write(b'release\n')
            child.stdin.flush()
        assert child.wait(timeout=30) == 0, scenario
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()
        child.stdin.close()
    assert requested.is_set() == (scenario not in ('scheduled', 'later'))
    if scenario == 'install':
        for _ in range(150):
            if (work / 'restarted').exists():
                break
            time.sleep(0.1)
        assert (work / 'restarted').read_text() == '2'
        assert not (work / 'resumed').exists()
    else:
        if scenario == 'deny':
            assert (work / 'prepared').exists() and (work / 'resumed').exists()
            assert not (work / 'restarted').exists()
            (work / 'prepared').unlink()
            (work / 'resumed').unlink()
        assert not (work / 'prepared').exists()
        assert plistlib.loads(plist.read_bytes())['CFBundleVersion'] == '1'
    print('PASS', scenario, flush=True)
server.shutdown()
