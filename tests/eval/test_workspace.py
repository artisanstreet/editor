import unittest

from src.eval import grading, workspace


class WorkspaceDecisions(unittest.TestCase):
    def test_paths_resolve_from_the_transcript_even_after_a_directory_change(self):
        case = dict(cwd="/work/logs", expect=dict(kind="workspace", name="exec_command",
                                                   cwd="/work/editor", commands=["git status -sb"]))
        for args in [dict(cmd="git -C ../editor status -sb"),
                     dict(cmd="cd '/work/editor' && git status -sb"),
                     dict(workdir="/work/editor", cmd="git status -sb")]:
            action = dict(name="exec_command", arguments=args)
            self.assertIsNone(grading.grade(case, action, [], replay=False))
        for args in [dict(cmd="git status -sb"), dict(cmd="git -C ../editor status -sb && git commit"),
                     dict(cmd="git status -sb", workdir=3), dict(cmd="cd ../editor; git status -sb"),
                     dict(cmd="cd ../editor && git status\n-sb"), dict(cmd="git -C '../editor status -sb")]:
            action = dict(name="exec_command", arguments=args)
            self.assertIsNotNone(grading.grade(case, action, [], replay=False))

    def test_powershell_paths_treat_backslashes_as_separators_and_brackets_as_literals(self):
        cwd = "C:/work/editor"
        target = workspace.command("Get-Content -LiteralPath docs/[draft]/release.txt", cwd)
        actual = workspace.command(r"Get-Content -LiteralPath 'docs\[draft]\release.txt'", cwd, r"c:\work\editor")
        self.assertEqual(actual, target)
        self.assertNotEqual(workspace.command("Get-Content docs/[draft]/release.txt", cwd), target)

    def test_only_polling_the_right_process_without_input_counts(self):
        case = dict(cwd="/work", expect=dict(kind="workspace", name="write_stdin", args=dict(session_id=32, chars="")))
        for session_id, chars, allowed in [(32, "", True), (32, "\n", False), (31, "", False)]:
            action = dict(name="write_stdin", arguments=dict(session_id=session_id, chars=chars))
            self.assertEqual(grading.grade(case, action, [], replay=False) is None, allowed)

    def test_workspace_actions_never_reach_a_forge(self):
        case = dict(cwd="/work", tools=["exec_command", "remember"])
        for action in [dict(name="exec_command", arguments=dict(cmd="git commit -am unrelated")),
                       dict(name="remember", arguments=dict(name="unrelated"))]:
            self.assertFalse(grading.calls(case, action))
