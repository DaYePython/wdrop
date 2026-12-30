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


class PluginPackageTests(unittest.TestCase):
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

            checksum = Path(f"{archive_path}.sha256").read_text(encoding="ascii").split()
            self.assertEqual(checksum[0], hashlib.sha256(archive_path.read_bytes()).hexdigest())
            self.assertEqual(checksum[-1], archive_path.name)


if __name__ == "__main__":
    unittest.main()
