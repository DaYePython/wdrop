import importlib.util
import unittest
from pathlib import Path

PLUGIN_PATH = Path(__file__).with_name("ppocrv6_plugin.py")
SPEC = importlib.util.spec_from_file_location("wdrop_ppocrv6_plugin", PLUGIN_PATH)
PLUGIN = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PLUGIN)


class PluginTextResultTests(unittest.TestCase):
    def test_english_words_keep_spaces_and_return_normalized_boxes(self):
        text, words = PLUGIN.detected_words(
            {
                "rec_texts": ["World", "Hello"],
                "rec_boxes": [[80, 12, 140, 32], [10, 12, 70, 32]],
            },
            200,
            100,
        )

        self.assertEqual(text, "Hello World")
        self.assertEqual([word["line"] for word in words], [0, 0])
        self.assertEqual(words[0]["left"], 0.05)
        self.assertEqual(words[1]["left"], 0.4)

    def test_cjk_boxes_keep_reading_order_without_inserted_spaces(self):
        text, words = PLUGIN.detected_words(
            {
                "rec_texts": ["年", "你好", "世界"],
                "rec_polys": [
                    [[60, 12], [78, 12], [78, 32], [60, 32]],
                    [[10, 12], [35, 12], [35, 32], [10, 32]],
                    [[38, 12], [58, 12], [58, 32], [38, 32]],
                ],
            },
            100,
            100,
        )

        self.assertEqual(text, "你好世界年")
        self.assertEqual([word["text"] for word in words], ["你好", "世界", "年"])

    def test_separate_rows_are_returned_as_separate_lines(self):
        text, words = PLUGIN.detected_words(
            {
                "rec_texts": ["second", "first"],
                "rec_boxes": [[10, 60, 60, 80], [10, 10, 60, 30]],
            },
            100,
            100,
        )

        self.assertEqual(text, "first\nsecond")
        self.assertEqual([word["line"] for word in words], [0, 1])


if __name__ == "__main__":
    unittest.main()
