import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PLUGIN_SOURCE = ROOT / "rust-app/ocr/ppocrv6_plugin.py"
MODEL_NAMES = ("PP-OCRv6_medium_det", "PP-OCRv6_medium_rec")


def target_name():
    operating_system = {"Darwin": "macos", "Windows": "windows", "Linux": "linux"}.get(
        platform.system()
    )
    architecture = {"arm64": "arm64", "aarch64": "arm64", "AMD64": "x86_64", "x86_64": "x86_64"}.get(
        platform.machine()
    )
    if operating_system is None or architecture is None:
        raise RuntimeError("PP-OCRv6 packages support macOS, Windows and Linux on ARM64 or x86_64")
    return f"{operating_system}-{architecture}"


def prepare_models(cache_root, environment):
    environment["PADDLE_PDX_CACHE_HOME"] = str(cache_root)
    subprocess.run([sys.executable, str(PLUGIN_SOURCE), "--prepare"], check=True, env=environment)
    source_root = cache_root / "official_models"
    if not source_root.is_dir():
        raise RuntimeError(f"PaddleOCR did not create its model cache at {source_root}")
    return source_root


def model_directory(model_root, model_name):
    exact = model_root / model_name
    if exact.is_dir():
        return exact
    for candidate in model_root.iterdir():
        manifest = candidate / "inference.yml"
        if candidate.is_dir() and manifest.is_file():
            content = manifest.read_text(encoding="utf-8")
            if f"model_name: {model_name}" in content:
                return candidate
    raise RuntimeError(f"PaddleOCR did not create the {model_name} model directory")


def build_helper(stage, target, signing_identity):
    build_root = stage / "pyinstaller"
    command = [
        sys.executable,
        "-m",
        "PyInstaller",
        "--noconfirm",
        "--clean",
        "--onedir",
        "--name",
        "wdrop-ppocrv6",
        "--distpath",
        str(stage / "dist"),
        "--workpath",
        str(build_root / "work"),
        "--specpath",
        str(build_root / "spec"),
        "--collect-all",
        "paddleocr",
        "--collect-all",
        "paddlex",
        "--collect-all",
        "onnxruntime",
        "--collect-all",
        "cv2",
        "--recursive-copy-metadata",
        "paddlex",
        "--copy-metadata",
        "imagesize",
        "--copy-metadata",
        "pyclipper",
        "--copy-metadata",
        "pypdfium2",
        "--copy-metadata",
        "python-bidi",
        "--copy-metadata",
        "shapely",
        "--copy-metadata",
        "paddleocr",
        str(PLUGIN_SOURCE),
    ]
    subprocess.run(command, check=True)
    executable_name = "wdrop-ppocrv6.exe" if target.startswith("windows-") else "wdrop-ppocrv6"
    executable_directory = stage / "dist" / "wdrop-ppocrv6"
    executable = executable_directory / executable_name
    if not executable.is_file():
        raise RuntimeError(f"PyInstaller did not create {executable}")
    if target.startswith("macos-") and signing_identity:
        native_files = [executable]
        native_files.extend(
            path
            for path in executable_directory.rglob("*")
            if path.is_file()
            and path != executable
            and "Mach-O" in subprocess.run(
                ["file", "-b", str(path)], check=True, capture_output=True, text=True
            ).stdout
        )
        for path in native_files[1:]:
            subprocess.run(
                ["codesign", "--force", "--sign", signing_identity, str(path)],
                check=True,
            )
        subprocess.run(
            [
                "codesign",
                "--force",
                "--options",
                "runtime",
                "--sign",
                signing_identity,
                str(executable),
            ],
            check=True,
        )
    return executable_directory, executable_name


def write_package(stage, output, version, target, model_root, executable_directory, executable_name):
    package_root = stage / "package"
    binary_root = package_root / "bin"
    binary_root.mkdir(parents=True)
    shutil.copytree(executable_directory, binary_root / executable_directory.name)
    for model_name in MODEL_NAMES:
        shutil.copytree(
            model_directory(model_root, model_name),
            package_root / "models" / model_name,
            ignore=shutil.ignore_patterns(".cache"),
        )
    manifest = {
        "engine": "ppOcrV6",
        "model": "medium",
        "version": version,
        "protocolVersion": 1,
        "executable": f"bin/{executable_directory.name}/{executable_name}",
    }
    (package_root / "manifest.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    asset_name = f"wdrop-ppocrv6-medium-{target}.zip"
    output.mkdir(parents=True, exist_ok=True)
    archive = output / asset_name
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as packaged:
        for path in sorted(package_root.rglob("*")):
            if path.is_file():
                packaged.write(path, path.relative_to(package_root).as_posix())
    digest = hashlib.sha256()
    with archive.open("rb") as stream:
        while chunk := stream.read(1024 * 1024):
            digest.update(chunk)
    (output / f"{asset_name}.sha256").write_text(
        f"{digest.hexdigest()}  {asset_name}\n", encoding="ascii"
    )
    return archive


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--version", required=True)
    parser.add_argument("--output-dir", type=Path, default=ROOT / ".build/ppocrv6")
    parser.add_argument("--sign-identity")
    options = parser.parse_args()
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:[-_][A-Za-z0-9.-]+)?", options.version):
        parser.error("version must be a semantic release version")
    target = target_name()
    environment = os.environ.copy()
    with tempfile.TemporaryDirectory(prefix="wdrop-ppocrv6-") as temporary:
        stage = Path(temporary)
        cache_root = stage / "cache"
        model_root = prepare_models(cache_root, environment)
        executable_directory, executable_name = build_helper(stage, target, options.sign_identity)
        archive = write_package(
            stage,
            options.output_dir,
            options.version,
            target,
            model_root,
            executable_directory,
            executable_name,
        )
    print(archive)


if __name__ == "__main__":
    main()
