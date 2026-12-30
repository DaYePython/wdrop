import argparse
import hashlib
import json
import os
import re
import tempfile
import zipfile
from pathlib import Path, PurePosixPath

TARGETS = ("macos-arm64", "windows-x86_64", "linux-x86_64")
MODEL_NAMES = ("PP-OCRv6_medium_det", "PP-OCRv6_medium_rec")
ASSET_NAME = "wdrop-ppocrv6-medium-universal.zip"
PROTOCOL_VERSION = 1


def safe_member_name(name):
    if not name or chr(92) in name:
        return False
    path = PurePosixPath(name)
    return (
        not path.is_absolute()
        and path.as_posix() == name
        and all(part not in ("", ".", "..") for part in path.parts)
    )


def member_digest(archive, info):
    digest = hashlib.sha256()
    with archive.open(info) as source:
        while chunk := source.read(1024 * 1024):
            digest.update(chunk)
    return info.file_size, digest.hexdigest()


def inspect_package(path, target, version):
    with zipfile.ZipFile(path) as package:
        files = {}
        for info in package.infolist():
            if info.is_dir():
                continue
            if not safe_member_name(info.filename):
                raise ValueError(f"Unsafe path in {path.name}: {info.filename}")
            if info.filename in files:
                raise ValueError(f"Duplicate path in {path.name}: {info.filename}")
            files[info.filename] = info

        if "manifest.json" not in files:
            raise ValueError(f"Missing plugin manifest in {path.name}")
        manifest = json.loads(package.read(files["manifest.json"]))
        if (
            manifest.get("engine") != "ppOcrV6"
            or manifest.get("model") != "medium"
            or manifest.get("version") != version
            or manifest.get("protocolVersion") != PROTOCOL_VERSION
        ):
            raise ValueError(f"Incompatible plugin manifest in {path.name}")

        executable = manifest.get("executable")
        if (
            not isinstance(executable, str)
            or not safe_member_name(executable)
            or not executable.startswith("bin/")
            or executable not in files
        ):
            raise ValueError(f"Invalid helper path for {target} in {path.name}")

        model_files = {
            name: info
            for name, info in files.items()
            if name.startswith("models/") and "/.cache/" not in name
        }
        for model_name in MODEL_NAMES:
            if not any(name.startswith(f"models/{model_name}/") for name in model_files):
                raise ValueError(f"Missing {model_name} model in {path.name}")
        model_fingerprints = {
            name: member_digest(package, info) for name, info in model_files.items()
        }
        runtime_names = [
            name for name in files if name != "manifest.json" and not name.startswith("models/")
        ]
        if not runtime_names or any(not name.startswith("bin/") for name in runtime_names):
            raise ValueError(f"Invalid runtime payload in {path.name}")
        return manifest, model_fingerprints, runtime_names


def copy_member(source_archive, source_info, output_archive, destination):
    info = zipfile.ZipInfo(destination, date_time=source_info.date_time)
    info.compress_type = zipfile.ZIP_DEFLATED
    info.create_system = source_info.create_system
    info.external_attr = source_info.external_attr
    info.internal_attr = source_info.internal_attr
    info.extra = source_info.extra
    info.comment = source_info.comment
    with source_archive.open(source_info) as source, output_archive.open(
        info, "w", force_zip64=True
    ) as destination_stream:
        while chunk := source.read(1024 * 1024):
            destination_stream.write(chunk)


def universal_runtime_path(target, source_path):
    return f"bin/{target}/{source_path.removeprefix('bin/')}"


def checksum(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        while chunk := source.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def assemble_universal_package(input_dir, output_dir, version):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:[-_][A-Za-z0-9.-]+)?", version):
        raise ValueError("version must be a semantic release version")

    input_dir = Path(input_dir)
    output_dir = Path(output_dir)
    packages = {}
    shared_models = None
    for target in TARGETS:
        package_path = input_dir / f"wdrop-ppocrv6-medium-{target}.zip"
        if not package_path.is_file():
            raise ValueError(f"Missing PP-OCRv6 package for {target}")
        manifest, model_fingerprints, runtime_names = inspect_package(
            package_path, target, version
        )
        if shared_models is None:
            shared_models = model_fingerprints
        elif model_fingerprints != shared_models:
            raise ValueError(f"PP-OCRv6 model files differ in the {target} package")
        packages[target] = (package_path, manifest, runtime_names)

    executables = {
        target: universal_runtime_path(target, manifest["executable"])
        for target, (_, manifest, _) in packages.items()
    }
    output_dir.mkdir(parents=True, exist_ok=True)
    archive_path = output_dir / ASSET_NAME
    checksum_path = Path(f"{archive_path}.sha256")
    manifest = {
        "engine": "ppOcrV6",
        "model": "medium",
        "version": version,
        "protocolVersion": PROTOCOL_VERSION,
        "executables": executables,
    }

    with tempfile.TemporaryDirectory(prefix="wdrop-ppocrv6-assembly-", dir=output_dir) as temporary:
        temporary_dir = Path(temporary)
        temporary_archive_path = temporary_dir / ASSET_NAME
        temporary_checksum_path = temporary_dir / f"{ASSET_NAME}.sha256"
        with zipfile.ZipFile(
            temporary_archive_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6
        ) as universal:
            first_package = packages[TARGETS[0]][0]
            with zipfile.ZipFile(first_package) as source:
                for info in sorted(source.infolist(), key=lambda item: item.filename):
                    if (
                        not info.is_dir()
                        and info.filename.startswith("models/")
                        and "/.cache/" not in info.filename
                    ):
                        copy_member(source, info, universal, info.filename)

            for target, (package_path, _, runtime_names) in packages.items():
                with zipfile.ZipFile(package_path) as source:
                    for name in sorted(runtime_names):
                        copy_member(
                            source,
                            source.getinfo(name),
                            universal,
                            universal_runtime_path(target, name),
                        )
            universal.writestr(
                "manifest.json",
                json.dumps(manifest, ensure_ascii=False, indent=2) + "\n",
            )

        temporary_checksum_path.write_text(
            f"{checksum(temporary_archive_path)}  {ASSET_NAME}\n", encoding="ascii"
        )
        os.replace(temporary_archive_path, archive_path)
        os.replace(temporary_checksum_path, checksum_path)

    return archive_path


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--version", required=True)
    parser.add_argument("--input-dir", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    options = parser.parse_args()
    try:
        archive = assemble_universal_package(
            options.input_dir, options.output_dir, options.version
        )
    except (OSError, ValueError, zipfile.BadZipFile, json.JSONDecodeError) as error:
        parser.error(str(error))
    print(archive)


if __name__ == "__main__":
    main()
