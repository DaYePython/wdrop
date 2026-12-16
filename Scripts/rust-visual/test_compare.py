"""End-to-end checks of the portable comparison command."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from PIL import Image


class Comparison(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.swift = self.root / 'swift-en-Light/screens'
        self.rust = self.root / 'rust-en-Light'
        self.swift.mkdir(parents=True)
        self.rust.mkdir()

    def compare(self, name, expected=0):
        command = Path(__file__).resolve().parents[1] / 'compare-rust-visual.py'
        result = subprocess.run([
            sys.executable, command, self.root, self.root, self.root / 'report',
            '--variant', 'en-Light', '--screen', name,
        ], capture_output=True, text=True)
        self.assertEqual(result.returncode, expected, result.stderr + result.stdout)
        return json.loads((self.root / 'report/report.json').read_text())['pairs'][0]

    def test_sheet_uses_points_preserving_left_edge_and_reports_unmatched_width(self):
        reference = Image.new('RGB', (1920, 316), 'white')
        reference.putpixel((24, 100), (0, 0, 0))
        reference.save(self.swift / 'ClipboardSheet.png')
        actual = Image.new('RGB', (2560, 316), 'white')
        actual.paste(reference)
        actual.putpixel((25, 100), (255, 0, 0))
        actual.resize((5120, 632), Image.Resampling.NEAREST).save(self.rust / 'ClipboardSheet.png')
        pair = self.compare('ClipboardSheet')
        self.assertEqual(pair['changed_pixels'], 1)
        self.assertEqual(pair['excluded_pixels'], [0, 640 * 316])
        self.assertEqual(pair['scales'], [1, 2])
        self.assertEqual(pair['peak'], 255)
        self.assertTrue((self.root / 'report' / pair['diff']).is_file())


if __name__ == '__main__':
    unittest.main()
