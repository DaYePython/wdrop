#!/usr/bin/env python3
from __future__ import annotations

import argparse
import base64
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
import xml.etree.ElementTree as ET
import zipfile


RELEASE_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+$")
DEFAULT_REPOSITORY = "DaYePython/wdrop"
DEFAULT_FEED = "https://raw.githubusercontent.com/DaYePython/wdrop/gh-pages/appcast.xml"
SPARKLE_ACCOUNT = "wdrop-release"


def run(command: list[str], cwd: Path, *, capture: bool = False) -> str:
    environment = os.environ.copy()
    environment.update({"NO_COLOR": "1", "CLICOLOR": "0", "GH_FORCE_TTY": "never"})
    result = subprocess.run(
        command,
        cwd=cwd,
        env=environment,
        check=True,
        text=True,
        stdout=subprocess.PIPE if capture else None,
    )
    return result.stdout.strip() if capture else ""


def repo_path(args: argparse.Namespace) -> Path:
    return Path(args.repo).expanduser().resolve() if args.repo else Path.cwd().resolve()


def sparkle_tools(repo: Path) -> dict[str, Path]:
    root = repo / ".build/xcode/SourcePackages/artifacts/sparkle/Sparkle/bin"
    tools = {name: root / name for name in ("generate_appcast", "generate_keys", "sign_update")}
    missing = [str(path) for path in tools.values() if not path.is_file()]
    if missing:
        raise SystemExit("Missing Sparkle tools. Run xcodebuild -resolvePackageDependencies first.\n" + "\n".join(missing))
    return tools


def resolve_framework(repo: Path) -> Path:
    candidates = sorted(
        path for path in (repo / ".build/xcode/SourcePackages/artifacts/sparkle").rglob("Sparkle.framework")
        if (path / "Headers/SPUUpdater.h").is_file() and (path / "Sparkle").is_file()
    )
    if not candidates:
        run(
            ["xcodebuild", "-resolvePackageDependencies", "-project", "wdrop.xcodeproj", "-scheme", "wdrop", "-derivedDataPath", ".build/xcode"],
            repo,
        )
        candidates = sorted(
            path for path in (repo / ".build/xcode/SourcePackages/artifacts/sparkle").rglob("Sparkle.framework")
            if (path / "Headers/SPUUpdater.h").is_file() and (path / "Sparkle").is_file()
        )
    if not candidates:
        raise SystemExit("Sparkle.framework was not found after resolving package dependencies.")
    return candidates[-1]


def public_key(repo: Path) -> str:
    tools = sparkle_tools(repo)
    output = run([str(tools["generate_keys"]), "--account", SPARKLE_ACCOUNT, "-p"], repo, capture=True)
    for value in reversed(output.splitlines()):
        value = value.strip()
        if re.fullmatch(r"[A-Za-z0-9+/=]{40,}", value):
            return value
    raise SystemExit("Sparkle did not return a public key for the wdrop-release keychain account.")


def version_from_cargo(repo: Path) -> str:
    cargo = (repo / "Cargo.toml").read_text(encoding="utf-8")
    match = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.MULTILINE)
    if not match:
        raise SystemExit("Cargo.toml has no workspace version.")
    return match.group(1)


def current_sha(repo: Path) -> str:
    return run(["git", "rev-parse", "HEAD"], repo, capture=True)


def check_command(name: str) -> None:
    if shutil.which(name) is None:
        raise SystemExit(f"Required command is unavailable: {name}")


def ensure_release_targets(repo: Path) -> None:
    installed = run(["rustup", "target", "list", "--installed", "--toolchain", "1.98.1"], repo, capture=True).splitlines()
    required = ("aarch64-apple-darwin", "x86_64-apple-darwin")
    missing = [target for target in required if target not in installed]
    if missing:
        run(["rustup", "target", "add", "--toolchain", "1.98.1", *missing], repo)


def verify_windows_workflow(repo: Path, repository: str) -> None:
    workflow = (repo / ".github/workflows/release.yml").read_text(encoding="utf-8")
    expected = f"WDROP_UPDATE_REPOSITORY: {repository}"
    if expected not in workflow:
        raise SystemExit(f"Desktop release workflow must embed {expected} for update checks.")


def preflight(args: argparse.Namespace) -> None:
    repo = repo_path(args)
    for command in ("git", "gh", "rustup", "xcodebuild", "codesign", "shasum"):
        check_command(command)
    if sys.platform != "darwin":
        raise SystemExit("wdrop-release requires macOS for the Universal DMG build.")
    run(["git", "diff", "--check"], repo)
    run(["gh", "auth", "status"], repo)
    verify_windows_workflow(repo, args.repository)
    ensure_release_targets(repo)
    run(["rustup", "run", "1.98.1", "rustc", "--version"], repo)
    framework = resolve_framework(repo)
    key = public_key(repo)
    version = args.version or version_from_cargo(repo)
    if not RELEASE_RE.fullmatch(version):
        raise SystemExit(f"Invalid release version: {version}")
    print(json.dumps({"repository": args.repository, "version": version, "sha": current_sha(repo), "framework": str(framework), "public_key": key}, ensure_ascii=False))


def build(args: argparse.Namespace) -> None:
    repo = repo_path(args)
    version = args.version or version_from_cargo(repo)
    framework = Path(args.sparkle_framework).expanduser().resolve() if args.sparkle_framework else resolve_framework(repo)
    key = args.public_key or public_key(repo)
    environment = os.environ.copy()
    environment.update({
        "WDROP_UPDATE_REPOSITORY": args.repository,
        "WDROP_UPDATE_FEED_URL": args.feed_url or DEFAULT_FEED,
        "WDROP_UPDATE_PUBLIC_KEY": key,
        "WDROP_SPARKLE_FRAMEWORK": str(framework),
        "WDROP_SIGN_RELEASE": environment.get("WDROP_SIGN_RELEASE", "false"),
        "RUSTUP_TOOLCHAIN": "1.98.1",
        "PATH": f"{Path(run(['rustup', 'which', 'cargo', '--toolchain', '1.98.1'], repo, capture=True)).parent}:{environment.get('PATH', '')}",
    })
    subprocess.run(
        ["Scripts/release-rust.sh", version, str(args.build_number), str(args.revision)],
        cwd=repo,
        env=environment,
        check=True,
    )
    print(repo / f".build/release/{version}/wdrop-{version}.dmg")


def github_run_for_sha(
    repo: Path, repository: str, sha: str, workflow: str, label: str
) -> str | None:
    output = run(
        [
            "gh", "run", "list", "-R", repository, "--workflow", workflow, "--limit", "30",
            "--json", "databaseId,headSha,status,conclusion,event",
        ],
        repo,
        capture=True,
    )
    for item in json.loads(output):
        if item["headSha"] != sha or item["event"] != "push":
            continue
        if item["status"] == "completed" and item["conclusion"] == "success":
            return str(item["databaseId"])
        if item["status"] == "completed":
            raise SystemExit(f"{label} release workflow failed: {item['conclusion']}")
    return None


def download_windows(args: argparse.Namespace) -> None:
    repo = repo_path(args)
    output = Path(args.output).expanduser().resolve()
    output.mkdir(parents=True, exist_ok=True)
    deadline = time.monotonic() + args.timeout
    run_id = None
    while time.monotonic() < deadline:
        try:
            run_id = github_run_for_sha(
                repo, args.repository, args.sha, "release.yml", "Desktop"
            )
        except (subprocess.CalledProcessError, json.JSONDecodeError):
            run_id = None
        if run_id:
            break
        time.sleep(args.poll_interval)
    if not run_id:
        raise SystemExit("Timed out waiting for the desktop release workflow.")
    run(
        ["gh", "run", "download", run_id, "-R", args.repository, "-n", "wdrop-windows", "-D", str(output)],
        repo,
    )
    installers = list(output.glob("wdrop-*-windows-x64-setup.exe"))
    if len(installers) != 1:
        raise SystemExit(f"Expected one Windows installer in {output}, found {len(installers)}")
    print(installers[0])


def build_ocr(args: argparse.Namespace) -> None:
    repo = repo_path(args)
    if not RELEASE_RE.fullmatch(args.version):
        raise SystemExit(f"Invalid OCR release version: {args.version}")
    tag = f"ocr-v{args.version}"
    tag_sha = run(["git", "rev-parse", f"{tag}^{{commit}}"], repo, capture=True)
    head_sha = current_sha(repo)
    if tag_sha != head_sha:
        raise SystemExit(f"Check out {tag} before building its macOS OCR runtime.")
    try:
        run(["git", "merge-base", "--is-ancestor", tag, "release"], repo)
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"OCR tag {tag} must point to a commit on the release branch.") from error
    dirty = run(["git", "status", "--porcelain", "--untracked-files=no"], repo, capture=True)
    if dirty:
        raise SystemExit("The OCR tag worktree has tracked changes. Use a clean release checkout.")
    environment = os.environ.copy()
    environment.setdefault("WDROP_SIGN_RELEASE", "false")
    subprocess.run(["Scripts/release-ocr.sh", args.version], cwd=repo, env=environment, check=True)
    print(repo / f".build/release/ocr-{args.version}")


def download_ocr(args: argparse.Namespace) -> None:
    repo = repo_path(args)
    output = Path(args.output).expanduser().resolve()
    output.mkdir(parents=True, exist_ok=True)
    deadline = time.monotonic() + args.timeout
    run_id = None
    while time.monotonic() < deadline:
        try:
            run_id = github_run_for_sha(
                repo, args.repository, args.sha, "ocr-release.yml", "PP-OCRv6"
            )
        except (subprocess.CalledProcessError, json.JSONDecodeError):
            run_id = None
        if run_id:
            break
        time.sleep(args.poll_interval)
    if not run_id:
        raise SystemExit("Timed out waiting for the PP-OCRv6 release workflow.")
    for artifact in ("wdrop-windows-ocr", "wdrop-linux-ocr"):
        run(
            ["gh", "run", "download", run_id, "-R", args.repository, "-n", artifact, "-D", str(output)],
            repo,
        )
    for target in ("windows-x86_64", "linux-x86_64"):
        package = output / f"wdrop-ppocrv6-medium-{target}.zip"
        if not package.is_file():
            raise SystemExit(f"OCR workflow did not provide {package.name}.")
    print(output)


def previous_release(repo: Path, repository: str, version: str) -> str | None:
    output = run(["gh", "release", "list", "-R", repository, "--limit", "20", "--json", "tagName,isDraft,isPrerelease"], repo, capture=True)
    versions = []
    for item in json.loads(output):
        tag = item["tagName"]
        if item["isDraft"] or item["isPrerelease"] or tag == f"v{version}":
            continue
        if re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
            versions.append(tag)
    return versions[0] if versions else None


def appcast(args: argparse.Namespace) -> None:
    repo = repo_path(args)
    version = args.version or version_from_cargo(repo)
    tools = sparkle_tools(repo)
    output = Path(args.output).expanduser().resolve()
    output.mkdir(parents=True, exist_ok=True)
    archive_dir = Path(tempfile.mkdtemp(prefix="wdrop-appcast-"))
    try:
        current_dmg = Path(args.dmg).expanduser().resolve()
        shutil.copy2(current_dmg, archive_dir / current_dmg.name)
        feed_path = archive_dir / "appcast.xml"
        try:
            with urllib.request.urlopen(args.feed_url or DEFAULT_FEED, timeout=20) as response:
                feed_path.write_bytes(response.read())
        except Exception:
            pass
        if feed_path.exists():
            tag = previous_release(repo, args.repository, version)
            if tag:
                try:
                    run(["gh", "release", "download", tag, "-R", args.repository, "--pattern", "wdrop-*.dmg", "-D", str(archive_dir), "--clobber"], repo)
                except subprocess.CalledProcessError:
                    pass
        run([
            str(tools["generate_appcast"]), "--account", SPARKLE_ACCOUNT,
            "--maximum-deltas", "1", "--maximum-versions", "0",
            "--download-url-prefix", f"https://github.com/{args.repository}/releases/download/v{version}/",
            "-o", str(feed_path), str(archive_dir),
        ], repo)
        run([
            "python3", "Scripts/update-appcast-notes.py", "--changelog", "CHANGELOG.md",
            "--appcast", str(feed_path), "--version", version, "--build", str(args.build_number),
            "--revision", str(args.revision),
        ], repo)
        normalize_appcast_urls(feed_path, args.repository, version)
        remove_oversized_deltas(feed_path, archive_dir, current_dmg, output)
        run([str(tools["sign_update"]), "--account", SPARKLE_ACCOUNT, str(feed_path)], repo)
        run([str(tools["sign_update"]), "--account", SPARKLE_ACCOUNT, "--verify", str(feed_path)], repo)
        shutil.copy2(feed_path, output / "appcast.xml")
        for delta in archive_dir.glob("*.delta"):
            shutil.copy2(delta, output / delta.name)
        print(json.dumps({"appcast": str(output / "appcast.xml"), "deltas": [str(path) for path in output.glob("*.delta")]}, ensure_ascii=False))
    finally:
        shutil.rmtree(archive_dir, ignore_errors=True)


SPARKLE_NS = "http://www.andymatuschak.org/xml-namespaces/sparkle"


def normalize_appcast_urls(feed_path: Path, repository: str, version: str) -> None:
    ET.register_namespace("sparkle", SPARKLE_NS)
    tree = ET.parse(feed_path)
    root = tree.getroot()
    for item in root.findall("./channel/item"):
        short_version = item.findtext(f"{{{SPARKLE_NS}}}shortVersionString") or version
        for enclosure in item.iter("enclosure"):
            url = enclosure.attrib.get("url", "")
            filename = url.rsplit("/", 1)[-1]
            enclosure.set("url", f"https://github.com/{repository}/releases/download/v{short_version}/{filename}")
    tree.write(feed_path, encoding="utf-8", xml_declaration=True)


def remove_oversized_deltas(feed_path: Path, archive_dir: Path, current_dmg: Path, output: Path) -> None:
    ET.register_namespace("sparkle", SPARKLE_NS)
    tree = ET.parse(feed_path)
    root = tree.getroot()
    for deltas in root.findall(f".//{{{SPARKLE_NS}}}deltas"):
        for enclosure in list(deltas):
            if enclosure.tag != "enclosure":
                continue
            url = enclosure.attrib.get("url", "")
            delta = archive_dir / url.rsplit("/", 1)[-1]
            if delta.is_file() and delta.stat().st_size >= current_dmg.stat().st_size:
                deltas.remove(enclosure)
                delta.unlink(missing_ok=True)
                (output / delta.name).unlink(missing_ok=True)
    tree.write(feed_path, encoding="utf-8", xml_declaration=True)


def release_notes(repo: Path, version: str) -> Path:
    changelog = (repo / "CHANGELOG.md").read_text(encoding="utf-8")
    match = re.search(rf"^## {re.escape(version)}\b.*?\n([\s\S]*?)(?=^## |\Z)", changelog, re.MULTILINE)
    body = match.group(1).strip() if match else f"Release v{version}."
    path = repo / f".build/release/{version}/release-notes.md"
    path.parent.mkdir(parents=True, exist_ok=True)
    footer = (
        "\n\n---\n"
        "- macOS 14 or later, Apple silicon and Intel Universal app\n"
        "- Windows x64 installer includes wdrop and its MCP helper.\n"
        "- PP-OCRv6 medium is an optional offline image-recognition plugin published separately.\n"
        "- Sparkle verifies the signed update feed and supports delta updates.\n"
        "- SHA-256 checksums are in SHA256SUMS.\n"
    )
    path.write_text(body + footer, encoding="utf-8")
    return path


def validate_ocr_packages(repo: Path, asset_dir: Path, version: str) -> tuple[Path, Path]:
    platform_plugins = [
        asset_dir / "wdrop-ppocrv6-medium-macos-arm64.zip",
        asset_dir / "wdrop-ppocrv6-medium-windows-x86_64.zip",
        asset_dir / "wdrop-ppocrv6-medium-linux-x86_64.zip",
    ]
    for plugin in platform_plugins:
        if not plugin.is_file():
            raise SystemExit(f"Missing PP-OCRv6 platform package {plugin.name}.")
        checksum_path = Path(f"{plugin}.sha256")
        fields = checksum_path.read_text(encoding="ascii").split() if checksum_path.is_file() else []
        actual = run(["shasum", "-a", "256", str(plugin)], repo, capture=True).split()[0]
        if len(fields) < 2 or fields[0].lower() != actual.lower() or fields[-1].lstrip("*") != plugin.name:
            raise SystemExit(f"PP-OCRv6 platform package checksum failed for {plugin.name}.")
    run([
        "python3", "Scripts/assemble-ppocrv6-plugin.py",
        "--version", version, "--input-dir", str(asset_dir), "--output-dir", str(asset_dir),
    ], repo)
    universal_plugin = asset_dir / "wdrop-ppocrv6-medium-universal.zip"
    if not universal_plugin.is_file():
        raise SystemExit("The release is missing the universal PP-OCRv6 medium plugin package.")
    universal_checksum = Path(f"{universal_plugin}.sha256")
    fields = universal_checksum.read_text(encoding="ascii").split() if universal_checksum.is_file() else []
    actual = run(["shasum", "-a", "256", str(universal_plugin)], repo, capture=True).split()[0]
    if len(fields) < 2 or fields[0].lower() != actual.lower() or fields[-1].lstrip("*") != universal_plugin.name:
        raise SystemExit("PP-OCRv6 universal package checksum failed.")
    targets = {"macos-arm64", "windows-x86_64", "linux-x86_64"}
    try:
        with zipfile.ZipFile(universal_plugin) as archive:
            if archive.testzip() is not None:
                raise SystemExit("PP-OCRv6 universal package failed its ZIP integrity check.")
            manifest = json.loads(archive.read("manifest.json"))
            members = set(archive.namelist())
            if not isinstance(manifest, dict):
                raise SystemExit("PP-OCRv6 universal package manifest is invalid.")
            executables = manifest.get("executables")
            model_paths = {
                path for path in members
                if path.startswith("models/") and not path.endswith("/")
            }
            model_roots = {
                path.split("/")[1] for path in model_paths
                if len(path.split("/")) > 2
            }
            if (
                manifest.get("engine") != "ppOcrV6"
                or manifest.get("model") != "medium"
                or manifest.get("version") != version
                or manifest.get("protocolVersion") != 1
                or not isinstance(executables, dict)
                or set(executables) != targets
                or any(not isinstance(path, str) or path not in members for path in executables.values())
                or model_roots != {"PP-OCRv6_medium_det", "PP-OCRv6_medium_rec"}
            ):
                raise SystemExit("PP-OCRv6 universal package manifest or contents are invalid.")
    except (OSError, zipfile.BadZipFile, KeyError, json.JSONDecodeError) as error:
        raise SystemExit(f"PP-OCRv6 universal package validation failed: {error}") from error
    return universal_plugin, universal_checksum


def publish(args: argparse.Namespace) -> None:
    repo = repo_path(args)
    version = args.version or version_from_cargo(repo)
    asset_dir = Path(args.asset_dir).expanduser().resolve()
    assets = [Path(args.dmg).expanduser().resolve(), Path(args.windows).expanduser().resolve()]
    assets.extend(sorted(asset_dir.glob("*.delta")))
    if any(not path.is_file() for path in assets):
        raise SystemExit("Every release asset must exist before publishing.")
    checksum = asset_dir / "SHA256SUMS"
    lines = []
    for path in assets:
        digest = run(["shasum", "-a", "256", str(path)], repo, capture=True).split()[0]
        lines.append(f"{digest}  {path.name}\n")
    checksum.write_text("".join(lines), encoding="utf-8")
    assets.append(checksum)
    notes = release_notes(repo, version)
    tag = f"v{version}"
    try:
        run(["gh", "release", "view", tag, "-R", args.repository], repo)
        run(["gh", "release", "upload", tag, *[str(path) for path in assets], "-R", args.repository, "--clobber"], repo)
    except subprocess.CalledProcessError:
        flags = ["--latest"] if args.publish else ["--draft"]
        run(["gh", "release", "create", tag, *[str(path) for path in assets], "-R", args.repository, "--verify-tag", "--title", f"wdrop {version}", "--notes-file", str(notes), *flags], repo)
    if args.publish:
        run(["gh", "release", "edit", tag, "-R", args.repository, "--draft=false", "--prerelease=false", "--latest"], repo)
    print(json.dumps({"tag": tag, "assets": [path.name for path in assets], "published": args.publish}, ensure_ascii=False))


def publish_ocr(args: argparse.Namespace) -> None:
    repo = repo_path(args)
    version = args.version
    if not RELEASE_RE.fullmatch(version):
        raise SystemExit(f"Invalid OCR release version: {version}")
    asset_dir = Path(args.asset_dir).expanduser().resolve()
    universal_plugin, universal_checksum = validate_ocr_packages(repo, asset_dir, version)
    assets = [universal_plugin, universal_checksum]
    checksum = asset_dir / "SHA256SUMS"
    lines = []
    for path in assets:
        digest = run(["shasum", "-a", "256", str(path)], repo, capture=True).split()[0]
        lines.append(f"{digest}  {path.name}\n")
    checksum.write_text("".join(lines), encoding="utf-8")
    assets.append(checksum)

    notes = asset_dir / "release-notes.md"
    notes.write_text(
        f"PP-OCRv6 medium {version}.\n\n"
        "Optional offline image text recognition plugin for wdrop.\n",
        encoding="utf-8",
    )
    tag = f"ocr-v{version}"
    try:
        run(["gh", "release", "view", tag, "-R", args.repository], repo)
        run(["gh", "release", "upload", tag, *[str(path) for path in assets], "-R", args.repository, "--clobber"], repo)
    except subprocess.CalledProcessError:
        flags = ["--latest=false"] if args.publish else ["--draft", "--latest=false"]
        run([
            "gh", "release", "create", tag, *[str(path) for path in assets], "-R", args.repository,
            "--verify-tag", "--title", f"PP-OCRv6 medium {version}", "--notes-file", str(notes), *flags,
        ], repo)
    if args.publish:
        run(["gh", "release", "edit", tag, "-R", args.repository, "--draft=false", "--prerelease=false"], repo)
    print(json.dumps({"tag": tag, "assets": [path.name for path in assets], "published": args.publish}, ensure_ascii=False))


def publish_appcast(args: argparse.Namespace) -> None:
    repo = repo_path(args)
    path = Path(args.appcast).expanduser().resolve()
    content = base64.b64encode(path.read_bytes()).decode("ascii")
    endpoint = f"repos/{args.repository}/contents/appcast.xml"
    sha = None
    try:
        sha = run(["gh", "api", f"{endpoint}?ref=gh-pages", "--jq", ".sha"], repo, capture=True)
    except subprocess.CalledProcessError:
        release_sha = run(["git", "rev-parse", f"v{args.version}^{{commit}}"], repo, capture=True)
        try:
            run(["gh", "api", "--method", "POST", f"repos/{args.repository}/git/refs", "-f", "ref=refs/heads/gh-pages", "-f", f"sha={release_sha}"], repo)
        except subprocess.CalledProcessError:
            pass
    command = ["gh", "api", "--method", "PUT", endpoint, "-f", "message=release: update Sparkle appcast", "-f", "branch=gh-pages", "-f", f"content={content}"]
    if sha:
        command.extend(["-f", f"sha={sha}"])
    run(command, repo)
    print(path)


def parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="wdrop app and OCR release publishing helper"
    )
    parser.add_argument("--repo")
    parser.add_argument("--repository", default=DEFAULT_REPOSITORY)
    subparsers = parser.add_subparsers(dest="command", required=True)

    preflight_parser = subparsers.add_parser("preflight")
    preflight_parser.add_argument("--version")
    preflight_parser.set_defaults(handler=preflight)

    build_parser = subparsers.add_parser("build")
    build_parser.add_argument("--version")
    build_parser.add_argument("--build-number", type=int, required=True)
    build_parser.add_argument("--revision", type=int, default=0)
    build_parser.add_argument("--feed-url")
    build_parser.add_argument("--public-key")
    build_parser.add_argument("--sparkle-framework")
    build_parser.set_defaults(handler=build)

    build_ocr_parser = subparsers.add_parser("build-ocr")
    build_ocr_parser.add_argument("--version", required=True)
    build_ocr_parser.set_defaults(handler=build_ocr)

    download_parser = subparsers.add_parser("download-windows")
    download_parser.add_argument("--sha", required=True)
    download_parser.add_argument("--output", required=True)
    download_parser.add_argument("--timeout", type=int, default=3600)
    download_parser.add_argument("--poll-interval", type=int, default=15)
    download_parser.set_defaults(handler=download_windows)

    download_ocr_parser = subparsers.add_parser("download-ocr")
    download_ocr_parser.add_argument("--sha", required=True)
    download_ocr_parser.add_argument("--output", required=True)
    download_ocr_parser.add_argument("--timeout", type=int, default=3600)
    download_ocr_parser.add_argument("--poll-interval", type=int, default=15)
    download_ocr_parser.set_defaults(handler=download_ocr)

    appcast_parser = subparsers.add_parser("appcast")
    appcast_parser.add_argument("--version")
    appcast_parser.add_argument("--build-number", type=int, required=True)
    appcast_parser.add_argument("--revision", type=int, default=0)
    appcast_parser.add_argument("--dmg", required=True)
    appcast_parser.add_argument("--output", required=True)
    appcast_parser.add_argument("--feed-url")
    appcast_parser.set_defaults(handler=appcast)

    publish_parser = subparsers.add_parser("publish")
    publish_parser.add_argument("--version")
    publish_parser.add_argument("--dmg", required=True)
    publish_parser.add_argument("--windows", required=True)
    publish_parser.add_argument("--asset-dir", required=True)
    publish_parser.add_argument("--publish", action="store_true")
    publish_parser.set_defaults(handler=publish)

    publish_ocr_parser = subparsers.add_parser("publish-ocr")
    publish_ocr_parser.add_argument("--version", required=True)
    publish_ocr_parser.add_argument("--asset-dir", required=True)
    publish_ocr_parser.add_argument("--publish", action="store_true")
    publish_ocr_parser.set_defaults(handler=publish_ocr)

    appcast_publish_parser = subparsers.add_parser("publish-appcast")
    appcast_publish_parser.add_argument("--version", required=True)
    appcast_publish_parser.add_argument("--appcast", required=True)
    appcast_publish_parser.set_defaults(handler=publish_appcast)
    return parser


if __name__ == "__main__":
    arguments = parser().parse_args()
    arguments.handler(arguments)
