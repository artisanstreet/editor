import importlib.util
from pathlib import Path
import unittest

SPEC = importlib.util.spec_from_file_location("affected", Path(__file__).resolve().parents[1] / "src/affected.py")
affected = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(affected)
Package = affected.Package

GRAPH = {
    "artisan-api": Package("crates/artisan-api", set(), {"test-support"}),
    "forge-engines": Package("crates/forge-engines", {"artisan-api"}, {"test-support"}),
    "forge": Package("crates/forge", {"forge-engines"}, {"test-support"}),
    "ae": Package("crates/ae", {"artisan-api"}, {"test-support"}),
    "editor-ui": Package("crates/editor-ui", {"artisan-api"}, {"test-support"}),
    "editor-aqua": Package("crates/editor-aqua", {"editor-ui"}, {"test-support"}),
    "test-support": Package("crates/test-support", {"editor-aqua", "forge-engines"}, set()),
    "artisan-paths": Package("crates/artisan-paths", set(), set()),
    "forge-browser": Package("crates/forge-browser", set(), set()),
}


def plan(*paths, macos=frozenset({"editor-ui"})):
    return affected.plan(list(paths), GRAPH, set(macos))


class Affected(unittest.TestCase):
    def test_an_editor_change_tests_every_crate_that_links_it_through_test_support_but_skips_arm(self):
        outputs = plan("crates/editor-ui/src/theme.rs")
        self.assertTrue(outputs["aqua"])
        self.assertFalse(outputs["arm"])
        self.assertFalse(outputs["everything"])
        self.assertEqual(
            outputs["packages"],
            "-p ae -p artisan-api -p editor-ui -p forge -p forge-engines -p test-support",
        )
        self.assertIn("package(forge)", outputs["filter"])

    def test_a_crate_nothing_links_tests_only_itself(self):
        outputs = plan("crates/artisan-paths/src/lib.rs")
        self.assertEqual(outputs["packages"], "-p artisan-paths")
        self.assertEqual(outputs["filter"], "package(artisan-paths)")
        self.assertFalse(outputs["aqua"])
        self.assertFalse(outputs["macos"])

    def test_an_engine_change_reaches_arm_and_cgroups_through_normal_dependencies(self):
        outputs = plan("crates/forge-engines/src/claude/door.rs")
        self.assertTrue(outputs["arm"])
        self.assertTrue(outputs["cgroup"])
        self.assertEqual(outputs["arm_filter"], "package(forge-engines) | package(forge)")

    def test_macos_runs_only_when_a_changed_crate_carries_macos_code(self):
        self.assertTrue(plan("crates/editor-ui/src/lib.rs")["macos"])
        self.assertFalse(plan("crates/forge/src/main.rs")["macos"])

    def test_documentation_selects_nothing(self):
        outputs = plan("docs/ci.md", "README.md", "assets/repo-banner/banner.svg")
        self.assertFalse(outputs["rust"])
        self.assertFalse(outputs["checks"])
        self.assertEqual(outputs["packages"], "")

    def test_tooling_runs_only_the_checks(self):
        outputs = plan("src/release.py", "tests/release.py")
        self.assertFalse(outputs["rust"])
        self.assertTrue(outputs["checks"])
        self.assertEqual(outputs["filter"], "none()")

    def test_lockfiles_toolchains_and_unknown_paths_select_everything(self):
        for path in ("Cargo.lock", "rust-toolchain.toml", ".config/nextest.toml", "nix/workspace.nix", "mystery/file"):
            outputs = plan(path)
            self.assertTrue(outputs["everything"], path)
            self.assertEqual(outputs["packages"], "--workspace --exclude editor-aqua")
            self.assertEqual(outputs["filter"], "all()")
            self.assertTrue(outputs["macos"] and outputs["arm"] and outputs["aqua"] and outputs["nix"])

    def test_the_browser_extension_runs_only_its_own_job(self):
        outputs = plan("extension/src/background/index.ts")
        self.assertTrue(outputs["extension"])
        self.assertFalse(outputs["rust"])
        self.assertFalse(outputs["everything"])
        self.assertFalse(plan("crates/forge/src/main.rs")["extension"])
        self.assertTrue(plan("Cargo.lock")["extension"])

    def test_the_extension_builds_when_shared_editor_design_inputs_change(self):
        self.assertTrue(plan("crates/editor-ui/src/ui/carved/tokens.json")["extension"])
        self.assertTrue(plan("crates/editor-ui/src/ui/carved/web.css")["extension"])
        self.assertFalse(plan("crates/editor-ui/src/ui/carved/tabs.rs")["extension"])

    def test_both_sides_of_the_browser_wire_run_when_either_changes(self):
        contract = plan("extension/tests/protocol/wire.json")
        self.assertTrue(contract["extension"])
        self.assertIn("package(forge-browser)", contract["filter"])
        self.assertTrue(plan("crates/forge-browser/src/wire.rs")["extension"])

    def test_notices_rebuild_the_crates_that_embed_them(self):
        outputs = plan("notices/forge.txt")
        self.assertTrue(outputs["notices"])
        self.assertTrue(outputs["aqua"])
        self.assertIn("-p ae", outputs["packages"])
        self.assertIn("-p forge", outputs["packages"])

    def test_a_manifest_change_rechecks_notices_and_nix(self):
        outputs = plan("crates/forge/Cargo.toml")
        self.assertTrue(outputs["notices"])
        self.assertTrue(outputs["nix"])
        self.assertFalse(plan("crates/forge/src/main.rs")["nix"])

    def test_skills_belong_to_the_engines_that_embed_them(self):
        self.assertTrue(plan("skills/artisan-editor/SKILL.md")["arm"])

    def test_outputs_render_as_github_output_lines(self):
        self.assertEqual(affected.render({"rust": True, "packages": "-p forge"}), "rust=true\npackages=-p forge\n")


if __name__ == "__main__":
    unittest.main()
