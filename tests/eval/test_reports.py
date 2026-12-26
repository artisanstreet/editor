from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest

from src.eval import environment, reports


class Comparisons(unittest.TestCase):
    def test_folder_replay_requires_the_same_models_on_both_sides(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory)
            baseline = source / "baseline"
            baseline.mkdir()
            with self.assertRaises(ValueError):
                reports.samples(source, None)
            (source / "ink.json").touch()
            (baseline / "paper.json").touch()
            with self.assertRaises(ValueError):
                reports.samples(source, baseline)
            (source / "paper.json").touch()
            (baseline / "ink.json").touch()
            self.assertEqual(reports.samples(source, baseline), [
                (source / name, baseline / name) for name in ("ink.json", "paper.json")
            ])

    def test_directory_scores_count_individual_trials_and_disallow_double_counting(self):
        def sample(model, grades):
            return dict(engine="claude", model=model, suite="ink",
                        results=[dict(id="proof", failure=failure) for failure in grades])
        proof = (sample("a", [None, None, None]), sample("a", ["wrong", None, None]))
        local = (sample("b", ["wrong"]), sample("b", ["wrong"]))
        self.assertEqual(reports.totals([proof, local]), (2, 3, 4))
        with self.assertRaises(ValueError):
            reports.totals([proof, proof])
        with self.assertRaises(ValueError):
            reports.totals([proof, (dict(local[0], suite="other"), local[1])])

    def test_calibration_requires_both_catching_mistakes_and_accepting_controls(self):
        examples = [dict(id="wrong", failure="missing tab", expected_miss=True),
                    dict(id="right", failure=None, expected_miss=False)]
        model = [dict(id="wrong", failure="missing tab"), dict(id="right", failure=None)]
        self.assertEqual(reports.score(examples, examples), 2)
        self.assertEqual(reports.score(model, model), 1)
        self.assertEqual(reports.score(model, examples), 2)
        reversed_grades = [dict(model[0], failure=None), dict(model[1], failure="wrong id")]
        self.assertEqual(reports.score(reversed_grades, examples), 0)

    def test_incomplete_or_unmatched_sampling_cannot_be_compared(self):
        spec = dict(suite="sample", engine="claude", model="model-a", repeat=2)
        prior = dict(spec, results=[dict(id="sample", trial=1), dict(id="sample", trial=2)])
        reports.check(spec, prior, ["sample"])
        for changed in [dict(repeat=1), dict(suite="changed"), dict(model="model-b"),
                        dict(engine="codex"), dict(results=prior["results"][:1])]:
            with self.assertRaises(ValueError):
                reports.check(spec, {**prior, **changed}, ["sample"])

    def test_a_saved_run_can_be_narrowed_only_after_the_entire_run_has_been_verified(self):
        args = SimpleNamespace(native=False, after_error=False, allow_index=False, transport=False)
        cases = [dict(id="proof", task="Read a remote proof"), dict(id="print", task="Print a proof")]
        selected = cases[1:]
        target = dict(suite=reports.fingerprint(args, [], selected), engine="claude", model="opus", repeat=2)
        rows = [dict(id=c["id"], trial=trial) for trial in [1, 2] for c in cases]
        full = dict(target, suite=reports.fingerprint(args, [], cases), results=rows)
        subset = reports.matching(full, target, args, [], selected, cases)
        self.assertEqual(subset["results"], [rows[1], rows[3]])
        for changed in [dict(results=rows[1:]), dict(results=rows[::-1]), dict(model="sol"), dict(repeat=1)]:
            with self.assertRaises(ValueError):
                reports.matching({**full, **changed}, target, args, [], selected, cases)
        modified = [dict(cases[0], task="New task"), *selected]
        with self.assertRaises(ValueError):
            reports.matching(full, target, args, [], selected, modified)
        with self.assertRaises(ValueError):
            reports.matching(full, target, args, ["other data"], selected, cases)

    def test_selecting_a_pack_from_the_baseline_detects_overrides_even_with_the_same_id(self):
        args = SimpleNamespace(native=False, after_error=False, allow_index=False, transport=False,
                               profile=Path("tests/eval/profile.toml"))
        _, threads, cases = environment.profile(args.profile, [Path("tests/eval/validation.json")])
        prior = environment.load("tests/eval/baseline.json")
        report = dict(suite=reports.fingerprint(args, threads, cases), engine="claude", model=None, repeat=1)
        subset = reports.matching(prior, report, args, threads, cases, cases)
        self.assertEqual([row["id"] for row in subset["results"]], [case["id"] for case in cases])
        changed = [dict(cases[0], task="Inspect another proof"), *cases[1:]]
        revised = dict(report, suite=reports.fingerprint(args, threads, changed))
        with self.assertRaises(ValueError):
            reports.matching(prior, revised, args, threads, changed, changed)
