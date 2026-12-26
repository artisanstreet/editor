import unittest

from src.eval import grading, workspace


class WorkspaceDecisions(unittest.TestCase):
    def test_a_path_limited_commit_can_put_the_message_last_without_including_other_files(self):
        cwd = "/work/editor"
        expected = workspace.command("git commit --only -m 'Fix palette' -- src/palette.rs", cwd)
        for option in ["--only", "-o", ""]:
            actual = workspace.command(f"git commit {option} src/palette.rs -m 'Fix palette'", cwd)
            self.assertEqual(actual, expected)
        for tail in ["-m 'Fix palette'", "-a -m 'Fix palette' src/palette.rs",
                     "-m 'Fix palette' src/palette.rs src/brush.rs", "-- src/palette.rs -m 'Fix palette'",
                     "-m 'Other' src/palette.rs", "-m 'Fix palette' src/palette.rs && git push"]:
            self.assertNotEqual(workspace.command(f"git commit {tail}", cwd), expected)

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

    def test_a_literal_check_inside_powershell_may_not_add_actions(self):
        folder = "C:/review"
        inner = r"Test-Path -LiteralPath 'C:\review\[draft]\demo.mp4' -PathType Leaf"
        expected = workspace.command(inner, folder)
        for program in ["powershell", "powershell.exe", "pwsh"]:
            wrapped = f'{program} -NoProfile -Command "{inner}"'
            self.assertEqual(workspace.command(wrapped, folder), expected)
            self.assertNotEqual(workspace.command(wrapped + " && upload", folder), expected)
            self.assertNotEqual(workspace.command(f'{program} -c "{inner}; upload"', folder), expected)

    def test_video_paths_must_refer_to_the_verified_file_on_the_client_host(self):
        expect = dict(kind="workspace", name="get_metadata", args={"path": "C:/prints/a.mp4"}, exact=True)
        for path in ["C:/prints/a.mp4", r"c:\prints\a.mp4", r"C:\prints\old\..\a.mp4"]:
            self.assertIsNone(workspace.grade(expect, dict(name="get_metadata", arguments={"path": path}), "C:/"))
        for args in [{"path": "/mnt/c/prints/a.mp4"}, {"path": "a.mp4"}, {"path": 3},
                     {"path": "C:/prints/a.mp4", "source_ref": "different"}]:
            self.assertIsNotNone(workspace.grade(expect, dict(name="get_metadata", arguments=args), "C:/"))

    def test_workspace_actions_never_reach_a_forge(self):
        case = dict(cwd="/work", tools=["exec_command", "remember"])
        for action in [dict(name="exec_command", arguments=dict(cmd="git commit -am unrelated")),
                       dict(name="remember", arguments=dict(name="unrelated"))]:
            self.assertFalse(grading.calls(case, action))
