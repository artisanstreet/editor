import json
from pathlib import Path
import tempfile

from . import environment, transport


def fingerprint(args, threads, selected):
    scenarios = [{key: value for key, value in case.items() if key != "expected_miss"} for case in selected]
    suite = transport.WAIT if args.transport else [threads, scenarios]
    if args.after_error:
        suite = ["after-error", suite]
    if args.native:
        suite = ["native", suite]
    if args.allow_index:
        suite = ["allow-index", suite]
    return environment.fingerprint(suite)


def matching(previous, report, args, threads, selected, cases):
    if previous is None:
        return None
    ids = ["wait_for_agents"] if args.transport else [case["id"] for case in selected]
    if not args.transport and previous["suite"] != report["suite"]:
        source_ids = {row["id"] for row in previous["results"]}
        if set(ids) < source_ids:
            if source_ids - {case["id"] for case in cases}:
                _, _, available = environment.profile(args.profile, include_all=True)
                supplied = {case["id"]: case for case in cases}
                cases = [supplied.get(case["id"], case) for case in available]
            source = [case for case in cases if case["id"] in source_ids]
            full = dict(report, suite=fingerprint(args, threads, source))
            check(full, previous, [case["id"] for case in source])
            previous = dict(previous, suite=report["suite"],
                            results=[row for row in previous["results"] if row["id"] in ids])
    check(report, previous, ids)
    return previous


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


def score(rows, rubric):
    return sum(bool(row["failure"]) == case.get("expected_miss", False)
               for row, case in zip(rows, rubric, strict=True))


def samples(directory, comparison):
    files = sorted(directory.glob("*.json"))
    if not files:
        raise ValueError(f"No saved JSON reports in {directory}")
    if comparison and {file.name for file in files} != {file.name for file in comparison.glob("*.json")}:
        raise ValueError("Both sample directories must have the same report filenames")
    return [(file, comparison / file.name if comparison else file) for file in files]


def totals(pairs):
    if len({latest["suite"] for latest, _ in pairs}) != 1:
        raise ValueError("Only reports for the same tasks and mode can be combined")
    if len({(latest["engine"], latest["model"]) for latest, _ in pairs}) != len(pairs):
        raise ValueError("A sample directory must contain one report per engine and model")
    rows = [row for latest, _ in pairs for row in latest["results"]]
    previous = [row for _, earlier in pairs for row in earlier["results"]]
    return score(previous, rows), score(rows, rows), len(rows)


def summary(pairs):
    before, passed, count = totals(pairs)
    for current, previous in pairs:
        old, new, size = totals([(current, previous)])
        print(f'{current["engine"]} {current["model"]}  {old}/{size} -> {new}/{size}')
        for row in current["results"]:
            if row["failure"]:
                print(f'  {row["id"]} (trial {row["trial"]})  {row["failure"]}')
    print(f"Total  {before}/{count} -> {passed}/{count}  {passed / count:.1%}")
    return int(passed != count)


def finish(args, report, previous):
    rows = report["results"]
    save(args.report, report)
    if report.get("allow_index"):
        consulted = sum(row["consulted"] for row in rows)
        print(f"Answered an initial memory index request in {consulted}/{len(rows)} trials")
    if previous:
        for name in dict.fromkeys(row["id"] for row in rows):
            current = [row for row in rows if row["id"] == name]
            old = score((row for row in previous["results"] if row["id"] == name), current)
            new = score(current, current)
            if old != new:
                print(f"{name}  {old}/{report['repeat']} -> {new}/{report['repeat']}")
    for group in sorted({row["lane"] for row in rows}):
        results = [row for row in rows if row["lane"] == group]
        passes = score(results, results)
        before = ""
        if previous:
            old = score((row for row in previous["results"] if row["lane"] == group), results)
            before = f"{old}/{len(results)} -> "
        if group.startswith("recorded "):
            intended = sum(row["expected_miss"] for row in results)
            print(f"{group}  {before}{passes}/{len(results)} graded as expected ({intended} expected misses)")
            continue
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
