import importlib.util
from pathlib import Path
import unittest

SPEC = importlib.util.spec_from_file_location("mtimes", Path(__file__).resolve().parents[1] / "src/mtimes.py")
mtimes = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(mtimes)


class Mtimes(unittest.TestCase):
    def test_only_edited_and_added_files_look_newer_than_the_cached_build(self):
        cached = mtimes.parse(mtimes.render({"crates/a/src/lib.rs": "1111", "crates/b/src/lib.rs": "2222"}))
        current = {"crates/a/src/lib.rs": "1111", "crates/b/src/lib.rs": "3333", "crates/c/src/my file.rs": "4444"}
        self.assertEqual(mtimes.changed(cached, current), {"crates/b/src/lib.rs", "crates/c/src/my file.rs"})

    def test_directories_look_newer_only_when_their_listing_changed(self):
        cached = {"crates/a/src/lib.rs": "1", "crates/a/licenses/mit.txt": "2", "crates/b/src/gone.rs": "3"}
        current = {"crates/a/src/lib.rs": "1", "crates/a/licenses/mit.txt": "2", "crates/b/src/lib.rs": "4"}
        stale, newer = mtimes.stamps(cached, current)
        self.assertEqual(stale, {"crates/b/src/lib.rs"})
        self.assertFalse(newer["crates/a/licenses"])
        self.assertFalse(newer["crates/a"])
        self.assertFalse(newer["crates/a/licenses/mit.txt"])
        self.assertTrue(newer["crates/b/src"])
        self.assertTrue(newer["crates/b/src/lib.rs"])
        self.assertTrue(newer["crates"])


if __name__ == "__main__":
    unittest.main()
