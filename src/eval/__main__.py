import argparse
import json
from pathlib import Path
import tempfile

from . import environment, forge, grading, model, session, transport


def options():
    parser = argparse.ArgumentParser(description="Replay agent decisions against isolated Forges.")
    parser.add_argument("--profile", type=Path, default=forge.ROOT / "tests/eval/profile.toml")
    parser.add_argument("--skill", type=Path, action="append", help="Append a local skill or reference document to this profile")
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--cases", type=Path, action="append", help="Override the profile's case files")
    selection.add_argument("--all", action="store_true", help="List or replay every recorded pack in the profile")
    parser.add_argument("--binary", type=Path, help="Use a previously built forge-http lib test executable")
    parser.add_argument("--engine", choices=["claude", "codex", "antigravity", "opencode"], help="Defaults to Claude or the reused report's engine")
    parser.add_argument("--case", action="append", dest="ids", help="Only this case. Repeat to select several.")
    parser.add_argument("--split", choices=["observed", "holdout", "control", "guard"])
    parser.add_argument("--after-error", action="store_true", help="Give the model the actual rejection before choosing a correction")
    parser.add_argument("--native", action="store_true", help="Capture actual Claude or Codex calls to the complete loopback MCP catalog")
    parser.add_argument("--allow-index", action="store_true", help="In native mode, answer one initial recall before grading the next tool")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--list", action="store_true")
    mode.add_argument("--show-prompt", action="store_true", help="Print the exact adapter request for a single --case")
    mode.add_argument("--model", help="Opt in to fresh one-turn completions using this exact model ID")
    mode.add_argument("--reuse", type=Path, help="Run a previous model report's actions against this build")
    mode.add_argument("--transport", action="store_true", help="Run a 65-second Claude Code wait on loopback")
    parser.add_argument("--adapter", type=Path, help="Use this executable for model completions")
    parser.add_argument("--repeat", type=int, default=1)
    parser.add_argument("--report", type=Path, help="Save grades and scenario answers to JSON")
    parser.add_argument("--compare", type=Path, help="Compare with a report from the same cases and model")
    args = parser.parse_args()
    if args.all and (args.model or args.reuse or args.show_prompt or args.transport):
        parser.error("--all is for recorded replays and --list. Use --cases or --profile for model runs")
    if args.native and (args.adapter or not (args.model or args.list or args.show_prompt)):
        parser.error("--native requires --model, --show-prompt or --list and a built-in client")
    if args.allow_index and not args.native:
        parser.error("--allow-index requires --native")
    if args.transport and (args.ids or args.split or args.engine not in (None, "claude")):
        parser.error("--transport is a standalone Claude Code check")
    if args.after_error and not (args.model or args.list or args.show_prompt):
        parser.error("--after-error requires --model, --show-prompt or --list")
    if args.show_prompt and (len(args.ids or []) != 1 or args.report or args.compare):
        parser.error("--show-prompt requires one --case without --report or --compare")
    if args.repeat < 1 or (not args.model and (args.adapter or args.repeat != 1)):
        parser.error("Repeats must be positive. --adapter and repeated completions require --model")
    if args.report and args.report.resolve() in [p.resolve() for p in (args.reuse, args.compare) if p]:
        parser.error("Choose a new path for the report to preserve the input")
    if args.model and args.engine in ("antigravity", "opencode") and not args.adapter:
        parser.error("Pass --adapter for OpenCode or Antigravity completions")
    return args


def select(args, cases):
    selected = [case for case in cases if (not args.ids or case["id"] in args.ids)
                and (not args.split or case["split"] == args.split)
                and (not args.after_error or "repair" in case)
                and (not args.native or ("tools" in case and case["split"] != "guard"))
                and (not (args.model or args.show_prompt) or case["split"] != "guard")]
    missing = set(args.ids or []) - {case["id"] for case in selected}
    if missing or not selected:
        raise ValueError(f"No matching cases for {sorted(missing)} in this mode")
    return selected


def lane(case, live):
    if live:
        return "model"
    if case["expect"]["kind"] == "session":
        return "sessions"
    if "extension" in case:
        return "browser"
    if "cwd" in case or case["expect"]["kind"] == "proposal":
        return "recorded decisions"
    if "rpc" in case["expect"]:
        return "gateway"
    if "repair" in case:
        return "recovery"
    return "tools" if "name" in case["recorded"] else "recorded replies"


def check(report, previous, ids):
    for field in ("suite", "model", "engine", "repeat"):
        if report[field] != previous[field]:
            raise ValueError(f"Cannot compare different {field} values")
    expected = [(trial + 1, name) for trial in range(report["repeat"]) for name in ids]
    if [(row["trial"], row["id"]) for row in previous["results"]] != expected:
        raise ValueError("The prior report is incomplete or out of order")


def save(path, report):
    if path:
        path.parent.mkdir(exist_ok=True, parents=True)
        with tempfile.TemporaryDirectory(dir=path.parent) as directory:
            pending = Path(directory) / "report.json"
            pending.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
            pending.replace(path)


def finish(args, report, previous):
    rows = report["results"]
    save(args.report, report)
    if report.get("allow_index"):
        consulted = sum(row["consulted"] for row in rows)
        print(f"Answered an initial memory index request in {consulted}/{len(rows)} trials")
    if previous:
        for name in dict.fromkeys(row["id"] for row in rows):
            old, new = [sum(not row["failure"] for row in data if row["id"] == name)
                        for data in [previous["results"], rows]]
            if old != new:
                print(f"{name}  {old}/{report['repeat']} -> {new}/{report['repeat']}")
    for group in sorted({row["lane"] for row in rows}):
        results = [row for row in rows if row["lane"] == group]
        passes = sum(not row["failure"] for row in results)
        before = ""
        if previous:
            old = sum(not row["failure"] for row in previous["results"] if row["lane"] == group)
            before = f"{old}/{len(results)} -> "
        print(f"{group}  {before}{passes}/{len(results)}  {passes / len(results):.1%}")
        if group == "model":
            for split in sorted({row["split"] for row in results}):
                subset = [row for row in results if row["split"] == split]
                print(f"  {split}  {sum(not row['failure'] for row in subset)}/{len(subset)}")
    checks = [row for row in rows if not row["lane"].startswith("recorded ")]
    if len({row["lane"] for row in checks}) > 1:
        passed = sum(not row["failure"] for row in checks)
        before = ""
        if previous:
            old = sum(not row["failure"] for row in previous["results"] if not row["lane"].startswith("recorded "))
            before = f"{old}/{len(checks)} -> "
        print(f"Forge checks  {before}{passed}/{len(checks)}  {passed / len(checks):.1%}")
    unexpected = [row for row in rows if bool(row["failure"]) != row.get("expected_miss", False)]
    if unexpected:
        print("Unexpected results for " + ", ".join(dict.fromkeys(row["id"] for row in unexpected)))
    return int(bool(unexpected))


def actions(args, cases, prompts, trial, reused, root, binary, threads):
    if reused:
        return [(row["action"], row.get("consulted", False)) for row in reused["results"] if row["trial"] == trial]
    if not args.model:
        return [(case["recorded"], False) for case in cases]
    output = []
    for case, request in zip(cases, prompts, strict=True):
        print(f"Sampling {case['id']} ({trial}/{args.repeat})", flush=True)
        server = "artisan_browser" if "extension" in case else "artisan"
        if case["expect"]["kind"] == "session":
            decision = session.sample(binary, args.engine, threads, root, case, request,
                                      lambda capture: model.complete(request, args.engine, args.model, None, root, capture))
            output.append((decision, False))
            continue
        if args.native:
            with transport.capture(request["mcp"], index=request.get("index")) as capture:
                reply = model.complete(request, args.engine, args.model, None, root, capture)
                output.append((transport.first_action(capture, server, reply), capture.consulted))
            continue
        if "cwd" in case:
            server = "functions"
        reply = model.complete(request, args.engine, args.model, args.adapter, root)
        output.append((grading.parse(reply, server), False))
    return output


def execute(binary, engine, threads, cases, outputs, root):
    requests = []
    for case, action in zip(cases, outputs, strict=True):
        calls = (session.requests(case, action["calls"]) if case["expect"]["kind"] == "session"
                 else grading.calls(case, action))
        requests.append(grading.setup(case) + calls)
    results = forge.execute(binary, engine, threads, requests, root)["results"]
    return [grading.observations(case, row) for case, row in zip(cases, results, strict=True)]


def prepare(args, layers, cases, binary, threads, root):
    prompts = [environment.prompt(layers, case, native=args.native) for case in cases]
    if args.allow_index:
        lookups = [grading.setup(case) + [{"name": "recall", "arguments": {}}] for case in cases]
        results = forge.execute(binary, args.engine, threads, lookups, root)["results"]
        for case, prompt, rows in zip(cases, prompts, results, strict=True):
            lookup, = grading.observations(case, rows)
            if "error" in lookup or lookup["result"]["isError"]:
                raise ValueError(f"Cannot load the memory index for {case['id']}")
            if case["expect"].get("name") != "recall":
                prompt["index"] = lookup["result"]
    if not args.after_error:
        return prompts
    observations = execute(binary, args.engine, threads, cases, [case["recorded"] for case in cases], root)
    return [environment.correction(prompt, case, replies)
            for prompt, case, replies in zip(prompts, cases, observations, strict=True)]


def run(args, root):
    settings, threads, cases = environment.profile(args.profile, args.cases, args.all)
    settings["skills"].extend(path.resolve() for path in args.skill or [])
    reused = environment.load(args.reuse.resolve()) if args.reuse else None
    args.engine = args.engine or (reused["engine"] if reused else "claude")
    if reused:
        args.model = reused["model"]
        args.repeat = reused["repeat"]
        args.native = reused.get("native", False)
        args.after_error = reused.get("after_error", False)
        args.allow_index = reused.get("allow_index", False)
        root = reused.get("root", root)
        if not args.model or args.repeat < 1:
            raise ValueError("--reuse needs a completed model report")
    selected = select(args, cases)
    if any(case["expect"]["kind"] == "session" for case in selected) and (args.model or args.show_prompt):
        if args.allow_index or args.adapter or args.engine not in ("claude", "codex"):
            raise ValueError("Sessions require the built-in Claude or Codex client and include their own index lookup")
        if not all(case["expect"]["kind"] == "session" for case in selected):
            raise ValueError("Sample multi-step sessions separately from first decisions")
        args.native = True
    if args.list:
        for case in selected:
            print(f"{case['id']:22}  {case['split']:10}  {case['source']}")
        return 0
    previous = environment.load(args.compare.resolve()) if args.compare else reused
    scenarios = [{key: value for key, value in case.items() if key != "expected_miss"} for case in selected]
    suite = transport.WAIT if args.transport else [threads, scenarios]
    if args.after_error:
        suite = ["after-error", suite]
    if args.native:
        suite = ["native", suite]
    if args.allow_index:
        suite = ["allow-index", suite]
    report = {
        "suite": environment.fingerprint(suite),
        "native": args.native,
        "after_error": args.after_error,
        "allow_index": args.allow_index,
        "engine": args.engine, "model": args.model, "repeat": args.repeat, "root": root, "results": [],
    }
    ids = ["wait_for_agents"] if args.transport else [case["id"] for case in selected]
    for prior in (previous, reused):
        if prior:
            check(report, prior, ids)
    binary = args.binary.resolve() if args.binary else forge.build()
    catalog = forge.execute(binary, args.engine, threads, [[]], root)["environment"]
    if args.transport:
        failure = transport.probe(catalog)
        report["timeout_ms"] = catalog["timeout"]
        report["results"].append(dict(id="wait_for_agents", trial=1, lane="transport", failure=failure))
        print(f"wait_for_agents  {failure or 'pass'}")
        return finish(args, report, previous)
    layers = environment.layers(settings, args.engine, catalog)
    if args.show_prompt:
        request, = prepare(args, layers, selected, binary, threads, root)
        print(json.dumps(request, ensure_ascii=False, indent=2))
        return 0
    report["environment"] = environment.fingerprint(layers)
    if reused:
        print("Replaying saved model actions without new completions")
        report["sampled_environment"] = reused.get("sampled_environment", reused["environment"])
    prompts = prepare(args, layers, selected, binary, threads, root) if args.model and not reused else []
    if prompts:
        report["prompts"] = environment.fingerprint(prompts)
    for trial in range(1, args.repeat + 1):
        decisions = actions(args, selected, prompts, trial, reused, root, binary, threads)
        outputs = [action for action, _ in decisions]
        results = execute(binary, args.engine, threads, selected, outputs, root)
        for case, (action, consulted), responses in zip(selected, decisions, results, strict=True):
            if case["expect"]["kind"] == "session":
                failure = session.grade(case, action, responses)
            else:
                failure = grading.grade(case, action, responses, replay=not args.model)
            row = {"id": case["id"], "split": case["split"], "trial": trial,
                   "lane": lane(case, args.model), "action": action, "failure": failure}
            if args.allow_index:
                row["consulted"] = consulted
            if row["lane"] in ("recorded decisions", "recorded replies"):
                row["expected_miss"] = case.get("expected_miss", False)
            report["results"].append(row)
            outcome = failure or "pass"
            if row.get("expected_miss"):
                outcome = f"expected miss ({failure})" if failure else "unexpected pass"
            print(f"{case['id']:22}  {outcome}", flush=True)
        if trial < args.repeat:
            save(args.report, report)
    return finish(args, report, previous)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as project:
        raise SystemExit(run(options(), str(Path(project).resolve())))
