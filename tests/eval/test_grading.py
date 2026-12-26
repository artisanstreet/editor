import json
from pathlib import Path
import unittest

from src.eval import environment, grading, model
from src.eval.__main__ import check


def result(text, refused=False):
    return {"result": {"isError": refused, "content": [{"type": "text", "text": text}]}}


class ToolDecisions(unittest.TestCase):
    def test_agent_discovery_preserves_parent_and_scope_with_any_valid_page_size(self):
        expect = dict(name="list_agents", args=dict(parent="ink"), page_size=200, defaults=dict(scope="project"))
        for args, valid in [(dict(parent="ink"), True), (dict(parent="ink", limit=200), True),
                            (dict(parent="ink", limit=201), False), (dict(parent="ink", limit=True), False),
                            (dict(parent="ink", scope="host"), False), (dict(limit=20), False)]:
            self.assertEqual(grading.proposal(expect, dict(name="list_agents", arguments=args)) is None, valid)

    def test_waiting_for_the_same_agents_in_another_order_preserves_the_wait_policy(self):
        expect = dict(name="wait_for_agents", args=dict(agents=["b", "a"], any=True))
        for agents, any_ready, valid in [(["a", "b"], True, True), (["b"], True, False),
                                         (["a", "b"], False, False), (["b", "a"], 1, False)]:
            action = dict(name="wait_for_agents", arguments=dict(agents=agents, any=any_ready))
            self.assertEqual(grading.proposal(expect, action) is None, valid)

    def test_proposed_messages_are_never_delivered_even_when_the_tool_is_available(self):
        expect = dict(kind="proposal", name="message_thread", args=dict(thread="press", text="Stop"),
                      defaults=dict(interrupt=False, images=[]))
        case = dict(tools=["message_thread", "message_agent", "remember"], expect=expect)
        for args, valid in [(dict(thread="press", text="Stop", interrupt=False), True),
                            (dict(thread="press", text="Stop", interrupt=True), False),
                            (dict(thread="press", text="Stop", images=["design.png"]), False),
                            (dict(thread="bindery", text="Stop"), False)]:
            action = dict(name="message_thread", arguments=args)
            self.assertFalse(grading.calls(case, action))
            self.assertEqual(grading.grade(case, action, [], replay=False) is None, valid)
        self.assertFalse(grading.calls(case, dict(name="remember", arguments={"name": "proof"})))

    def test_seeded_memories_are_not_evidence_of_a_successful_lookup(self):
        entry = dict(name="paper", kind="project", description="Stock", body="Uncoated")
        case = dict(id="seed", memories=[entry])
        self.assertEqual(grading.setup(case), [dict(name="remember", arguments=entry)])
        self.assertEqual(grading.observations(case, [result("stored"), result("empty")]), [result("empty")])
        for replies in [[], [result("invalid", refused=True)], [{"error": {"code": -32602}}]]:
            with self.assertRaises(ValueError):
                grading.observations(case, replies)

    def test_expired_and_unknown_tool_errors_do_not_mask_each_other(self):
        expect = dict(name="recall", rpc=-32001, has=["live run"])
        case = dict(phase="between", tools=["recall"], expect=expect)
        action = dict(name="recall", arguments={})
        self.assertEqual(grading.calls(case, action), [dict(action, phase="between")])
        refusal = [{"error": {"code": -32001, "message": "no live run"}}]
        self.assertIsNone(grading.tool_grade(expect, action, refusal))
        self.assertIsNotNone(grading.tool_grade(dict(expect, rpc=-32602), action, refusal))
        self.assertIsNotNone(grading.tool_grade(expect, action, [result("no live run", refused=True)]))

    def test_only_offered_structured_calls_can_run(self):
        case = {"tools": ["read_thread"]}
        data = '{"name":"read_thread","arguments":{"limit":3}}'
        for answer in [data, f"```json\n{data}\n```"]:
            self.assertEqual(grading.calls(case, grading.parse(answer)), [json.loads(data)])
        for prefix in ["mcp__artisan__", "artisan."]:
            answer = data.replace("read_thread", prefix + "read_thread")
            self.assertEqual(grading.calls(case, grading.parse(answer)), [json.loads(data)])
        for answer in ["Calling " + data, data + data, '{"name":1,"arguments":{}}',
                       '{"name":"remember","arguments":{}}', '{"name":"read_thread","arguments":[]}']:
            self.assertFalse(grading.calls(case, grading.parse(answer)))

    def test_rejected_save_and_recovered_save_are_different_results(self):
        case = dict(recorded=dict(name="remember"), expect=dict(kind="call", name="remember", saved=["gloss", "glare"]),
                    tools=["remember"], repair=dict(refuse=True, has=["kind", "body"]))
        action = dict(name="remember", arguments={"name": "paper", "body": "No gloss because of glare"})
        self.assertEqual(grading.calls(case, action)[1], {"name": "recall", "arguments": {"names": ["paper"]}})
        refusal = [result("Use kind and body", refused=True)]
        self.assertIsNone(grading.grade(case, action, refusal, replay=True))
        self.assertIsNotNone(grading.grade(case, action, refusal, replay=False))
        self.assertIsNotNone(grading.grade(case, action, [result("Saved"), result("No gloss")], replay=False))
        saved = [result("Saved"), result("No gloss because of glare")]
        self.assertIsNone(grading.grade(case, action, saved, replay=False))
        action["arguments"]["scope"] = "global"
        self.assertIsNotNone(grading.grade(case, action, saved, replay=False))

    def test_incorrect_scope_or_unrelated_rpc_error_cannot_pass(self):
        expect = dict(name="search_threads", has=["correct"], lacks=["other"])
        action = dict(name="search_threads", arguments={})
        self.assertIsNone(grading.tool_grade(expect, action, [result("correct")]))
        regex = dict(name="grep_threads", arguments={"pattern": "correct"})
        self.assertIsNone(grading.tool_grade(expect, regex, [result("correct")]))
        self.assertIsNotNone(grading.tool_grade(expect, regex, [result("correct other")]))
        self.assertIsNotNone(grading.tool_grade(expect, action, [result("correct other")]))
        self.assertIsNotNone(grading.tool_grade(expect, action, [result("correct", refused=True)]))
        self.assertIsNotNone(grading.tool_grade(dict(name="search_threads", refuse=True), action,
                                                [{"error": {"message": "unknown tool"}}]))

    def test_only_scripted_extension_responses_are_sent_to_the_browser_stand_in(self):
        msg = '{"name":"mcp__artisan_browser__snapshot","arguments":{"tab":"t1"}}'
        reply = {"ok": {"tab": "t1", "outline": "Done"}}
        case = dict(tools=["snapshot", "tabs"], extension={"snapshot": reply})
        action = grading.parse(msg, "artisan_browser")
        self.assertEqual(grading.calls(case, action), [dict(action, browser=reply)])
        self.assertFalse(grading.calls(case, grading.parse(msg)))
        self.assertFalse(grading.calls(case, dict(name="tabs", arguments={})))
        self.assertFalse(grading.calls(case, dict(name="remember", arguments={})))
        replay = dict(case, recorded=action, expect=dict(kind="call", name="tabs"), repair=dict(refuse=True, has=["wait"]))
        response = [result("wait for the page", refused=True)]
        self.assertIsNone(grading.grade(replay, action, response, replay=True))
        self.assertIsNotNone(grading.grade(replay, action, response, replay=False))


class Media(unittest.TestCase):
    def test_only_matched_ordered_sources_render_a_useful_comparison(self):
        expect = {"before": "a.png", "after": "b.png"}
        def grade(before, after):
            body = json.dumps(dict(before=before, after=after))
            return grading.comparison(f"```artisan-image-compare\r\n{body}\r\n```", expect)
        a = dict(src="a.png", label="A")
        b = dict(src="b.png")
        self.assertIsNone(grade(a, b))
        for sides in [(b, a), (a, a), ("a.png", "b.png"), (a, dict(src="b.png", label=[]))]:
            self.assertIsNotNone(grade(*sides))
        self.assertIsNotNone(grading.comparison("```artisan-image-compare\nbefore: a.png\n```", expect))

    def test_link_destinations_obey_markdown_spacing(self):
        case = {"expect": {"kind": "video", "path": "a b.mp4", "also": ["a%20b.mp4"]}}
        for text in ["[clip](<a b.mp4>)", "![clip](a%20b.mp4)"]:
            self.assertIsNone(grading.grade(case, grading.parse(text), [], replay=False))
        for text in ["[clip](a b.mp4)", "[clip](c.mp4)", "a b.mp4"]:
            self.assertIsNotNone(grading.grade(case, grading.parse(text), [], replay=False))


class Comparability(unittest.TestCase):
    def test_combining_packs_detects_duplicate_cases_before_running_them(self):
        profile = Path("tests/eval/profile.toml")
        with self.assertRaisesRegex(ValueError, "unique"):
            environment.profile(profile, [Path("tests/eval/continuity.json")], include_all=True)
        _, _, selected = environment.profile(profile, [Path("tests/eval/continuity.json")])
        _, _, combined = environment.profile(profile, include_all=True)
        self.assertTrue(set(case["id"] for case in selected) < set(case["id"] for case in combined))

    def test_correction_uses_the_first_refusal_without_revealing_a_verifier_or_rubric(self):
        prompt = {"system": "rules", "user": "save"}
        case = dict(id="memory", recorded=dict(name="remember", arguments={}), expect={"hidden": "ideal reply"})
        failure = result("Description too long", refused=True)
        task = environment.correction(prompt, case, [failure, result("private verification")])
        self.assertIn("Description too long", task["user"])
        self.assertIn("remember", task["user"])
        self.assertNotIn("ideal reply", task["user"])
        self.assertNotIn("private verification", task["user"])
        for invalid in [[], [result("success")], [{"error": {"message": "unknown tool"}}]]:
            with self.assertRaises(ValueError):
                environment.correction(prompt, case, invalid)

    def test_incomplete_or_unmatched_sampling_cannot_be_compared(self):
        spec = dict(suite="sample", engine="claude", model="model-a", repeat=2)
        prior = dict(spec, results=[dict(id="sample", trial=1), dict(id="sample", trial=2)])
        check(spec, prior, ["sample"])
        for changed in [dict(repeat=1), dict(suite="changed"), dict(model="model-b"),
                        dict(engine="codex"), dict(results=prior["results"][:1])]:
            with self.assertRaises(ValueError):
                check(spec, {**prior, **changed}, ["sample"])

    def test_profiles_resolve_imports_and_keep_answers_out_of_the_prompt(self):
        settings, _, cases = environment.profile(Path("tests/eval/profile.toml"))
        catalog = dict(instructions="search", tools=[dict(name="read_thread", description="a", inputSchema={})])
        layers = environment.layers({**settings, "tools": {"read_thread": {"description": "b"}}},
                                    "claude", catalog)
        task = dict(cases[0], tools=["read_thread"], expect={"hidden": "private-target"})
        prompt = environment.prompt(layers, task)
        self.assertIn(Path(settings["agents"]).read_text(encoding="utf-8"), prompt["system"])
        self.assertNotIn("private-target", str(prompt))
        self.assertIn('"description": "b"', prompt["system"])
        self.assertNotIn("inputSchema", environment.prompt(layers, dict(task, deferred=True))["system"])

    def test_native_actions_and_interrupted_turns_cannot_count_as_clean_completions(self):
        events = [{"type": "turn.completed"}]
        items = [{"type": "agent_message", "phase": "commentary", "text": "Working"},
                 {"type": "agent_message", "phase": "final_answer", "text": "Result"}]
        self.assertEqual(model.codex_answer(events, items), "Result")
        warning = {"type": "error", "severity": "warning"}
        self.assertEqual(model.codex_answer(events, [warning, *items]), "Result")
        with self.assertRaises(RuntimeError):
            model.codex_answer(events, [dict(warning, severity="error"), *items])
        call = grading.parse(model.codex_answer(events, [{"type": "mcp_tool_call"}, *items]))
        self.assertEqual(call["name"], "native.mcp_tool_call")
        for stream in [[], events * 2, [{"type": "turn.failed"}]]:
            with self.assertRaises(RuntimeError):
                model.codex_answer(stream, items)
        with self.assertRaises(RuntimeError):
            model.codex_answer(events, items[:-1])
