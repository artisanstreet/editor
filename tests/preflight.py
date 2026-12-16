from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
import preflight


def request():
    return {
        "number": 7, "state": "open", "draft": True, "title": "Release 0.0.3",
        "head": {"repo": {"full_name": "artisanstreet/editor"}, "ref": "development", "sha": "abc"},
        "base": {"repo": {"full_name": "artisanstreet/editor"}, "ref": "master", "sha": "def"},
    }


class Preflight(unittest.TestCase):
    def test_rejects_wrong_branch_fork_and_unrelated_pr(self):
        for side, branch in (("head", "feature"), ("base", "development")):
            pr = request()
            pr[side]["ref"] = branch
            with self.assertRaises(ValueError):
                preflight.candidate(pr, "0.0.3", "abc", "")
        pr = request()
        pr["head"]["repo"]["full_name"] = "fork/editor"
        with self.assertRaises(ValueError):
            preflight.candidate(pr, "0.0.3", "abc", "")

    def test_rejects_stale_or_dirty_checkout_and_wrong_version(self):
        for version, head, dirty in (("0.0.2", "abc", ""), ("0.0.3", "old", ""), ("0.0.3", "abc", " M file")):
            with self.assertRaises(ValueError):
                preflight.candidate(request(), version, head, dirty)

    @patch("preflight.plan", return_value="skip=true")
    @patch("preflight.inspect_checkout", return_value="receipt")
    def test_published_version_stops_before_any_build(self, inspect, plan):
        with patch("preflight.subprocess.run") as execute:
            with self.assertRaises(ValueError):
                preflight.start(7)
            execute.assert_not_called()

    @patch("preflight.plan", return_value="skip=false")
    @patch("preflight.inspect_checkout", return_value="receipt")
    def test_only_successful_checks_arm_the_pr_before_marking_it_ready(self, inspect, plan):
        with patch("preflight.subprocess.run") as execute:
            preflight.start(7)
            commands = [call.args[0] for call in execute.call_args_list]
            changes = [command for command in commands if command[0] == "gh"]
            self.assertEqual(changes, commands[-2:])
            self.assertEqual(changes[0][1:3], ["variable", "set"])
            self.assertIn("receipt", changes[0])
            self.assertEqual(changes[1][1:4], ["pr", "ready", "7"])

    @patch("preflight.plan", return_value="skip=false")
    @patch("preflight.inspect_checkout", return_value="receipt")
    def test_failed_local_check_never_starts_actions(self, inspect, plan):
        with patch("preflight.subprocess.run", side_effect=subprocess.CalledProcessError(1, "fmt")) as execute:
            with self.assertRaises(subprocess.CalledProcessError):
                preflight.start(7)
            self.assertEqual(execute.call_count, 1)

    @patch("preflight.plan", return_value="skip=false")
    @patch("preflight.verify")
    def test_changed_base_invalidates_checks(self, verify, plan):
        pr = request()
        before = preflight.candidate(pr, "0.0.3", "abc", "")
        pr["base"]["sha"] = "changed"
        after = preflight.candidate(pr, "0.0.3", "abc", "")
        with patch("preflight.inspect_checkout", side_effect=[before, after]), patch("preflight.subprocess.run") as execute:
            with self.assertRaises(ValueError):
                preflight.start(7)
            self.assertFalse(any(call.args[0][0] == "gh" for call in execute.call_args_list))


if __name__ == "__main__":
    unittest.main()
