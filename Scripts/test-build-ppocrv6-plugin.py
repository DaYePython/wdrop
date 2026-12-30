import hashlib
import importlib.util
import json
import tempfile
import unittest
import zipfile
from pathlib import Path

SCRIPT = Path(__file__).with_name("build-ppocrv6-plugin.py")
SPEC = importlib.util.spec_from_file_location("wdrop_ppocrv6_builder", SCRIPT)
BUILDER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(BUILDER)
ASSEMBLY_SCRIPT = Path(__file__).with_name("assemble-ppocrv6-plugin.py")
ASSEMBLY_SPEC = importlib.util.spec_from_file_location("wdrop_ppocrv6_assembler", ASSEMBLY_SCRIPT)
ASSEMBLER = importlib.util.module_from_spec(ASSEMBLY_SPEC)
ASSEMBLY_SPEC.loader.exec_module(ASSEMBLER)


class PluginPackageTests(unittest.TestCase):
    def create_platform_packages(self, input_dir, different_model_target=None):
        for target in ASSEMBLER.TARGETS:
            stage = input_dir / target / "stage"
            model_root = input_dir / target / "official_models"
            executable_directory = input_dir / target / "dist/wdrop-ppocrv6"
            for model_name in BUILDER.MODEL_NAMES:
                model_directory = model_root / model_name
                model_directory.mkdir(parents=True)
                contents = model_name.encode()
                if target == different_model_target and model_name == BUILDER.MODEL_NAMES[0]:
                    contents += b"-different"
                (model_directory / "inference.onnx").write_bytes(contents)
                cache_directory = model_directory / ".cache/huggingface"
                cache_directory.mkdir(parents=True)
                (cache_directory / "marker").write_bytes(target.encode())
            executable_directory.mkdir(parents=True)
            executable_name = (
                "wdrop-ppocrv6.exe" if target.startswith("windows-") else "wdrop-ppocrv6"
            )
            (executable_directory / executable_name).write_bytes(target.encode())
            package_path = BUILDER.write_package(
                stage,
                input_dir,
                "1.5.8",
                target,
                model_root,
                executable_directory,
                executable_name,
            )
            with zipfile.ZipFile(package_path, "a") as package:
                for model_name in BUILDER.MODEL_NAMES:
                    package.writestr(
                        f"models/{model_name}/.cache/huggingface/legacy-marker",
                        target.encode(),
                    )

    def test_package_contains_the_offline_models_and_matching_protocol_manifest(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            stage = root / "stage"
            output = root / "release"
            model_root = root / "official_models"
            executable_directory = root / "dist/wdrop-ppocrv6"
            for model_name in BUILDER.MODEL_NAMES:
                model_directory = model_root / model_name
                model_directory.mkdir(parents=True)
                (model_directory / "inference.onnx").write_bytes(model_name.encode())
                cache_directory = model_directory / ".cache/huggingface"
                cache_directory.mkdir(parents=True)
                (cache_directory / "marker").write_text("cache metadata")
            executable_directory.mkdir(parents=True)
            executable = executable_directory / "wdrop-ppocrv6"
            executable.write_bytes(b"helper")

            archive_path = BUILDER.write_package(
                stage, output, "1.5.7", "macos-arm64", model_root, executable_directory, executable.name
            )

            with zipfile.ZipFile(archive_path) as archive:
                manifest = json.loads(archive.read("manifest.json"))
                self.assertEqual(manifest["engine"], "ppOcrV6")
                self.assertEqual(manifest["model"], "medium")
                self.assertEqual(manifest["protocolVersion"], 1)
                self.assertEqual(archive.read(manifest["executable"]), b"helper")
                for model_name in BUILDER.MODEL_NAMES:
                    self.assertEqual(
                        archive.read(f"models/{model_name}/inference.onnx"),
                        model_name.encode(),
                    )
                self.assertFalse(any("/.cache/" in name for name in archive.namelist()))

            checksum = Path(f"{archive_path}.sha256").read_text(encoding="ascii").split()
            self.assertEqual(checksum[0], hashlib.sha256(archive_path.read_bytes()).hexdigest())
            self.assertEqual(checksum[-1], archive_path.name)

    def test_universal_package_contains_all_runtimes_and_one_model_set(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            input_dir = root / "platform-packages"
            output_dir = root / "release"
            self.create_platform_packages(input_dir)

            archive_path = ASSEMBLER.assemble_universal_package(input_dir, output_dir, "1.5.8")

            with zipfile.ZipFile(archive_path) as archive:
                self.assertIsNone(archive.testzip())
                manifest = json.loads(archive.read("manifest.json"))
                self.assertEqual(manifest["version"], "1.5.8")
                self.assertEqual(manifest["protocolVersion"], 1)
                self.assertEqual(set(manifest["executables"]), set(ASSEMBLER.TARGETS))
                for target in ASSEMBLER.TARGETS:
                    executable = manifest["executables"][target]
                    self.assertEqual(archive.read(executable), target.encode())
                model_files = [name for name in archive.namelist() if name.startswith("models/")]
                self.assertEqual(len(model_files), len(BUILDER.MODEL_NAMES))
                self.assertFalse(any("/.cache/" in name for name in model_files))

            checksum = Path(f"{archive_path}.sha256").read_text(encoding="ascii").split()
            self.assertEqual(checksum[0], hashlib.sha256(archive_path.read_bytes()).hexdigest())
            self.assertEqual(checksum[-1], archive_path.name)

    def test_universal_package_rejects_different_model_files(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            input_dir = root / "platform-packages"
            self.create_platform_packages(input_dir, different_model_target="linux-x86_64")

            with self.assertRaisesRegex(ValueError, "model files differ"):
                ASSEMBLER.assemble_universal_package(input_dir, root / "release", "1.5.8")


if __name__ == "__main__":
    unittest.main()
