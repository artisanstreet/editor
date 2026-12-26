from contextlib import suppress
import json
import re

from . import workspace


def object_from(text):
    with suppress(json.JSONDecodeError):
        value = json.loads(text)
        if isinstance(value, dict):
            return value
    return None


def parse(text, server="artisan"):
    text = text.strip()
    block = re.fullmatch(r"```(?:json)?\s*\n(.*)\n```", text, re.DOTALL)
    action = object_from(block[1] if block else text)
    if (action is not None and set(action) == {"name", "arguments"}
            and isinstance(action["name"], str) and isinstance(action["arguments"], dict)):
        name = action["name"]
        for prefix in (f"mcp__{server}__", f"{server}."):
            if name.startswith(prefix):
                name = name.removeprefix(prefix)
                break
        return {"name": name, "arguments": action["arguments"]}
    return {"reply": text}


def calls(case, action):
    if case.get("expect", {}).get("kind") == "proposal":
        return []
    if "cwd" in case or "reply" in action or action["name"] not in case.get("tools", []):
        return []
    if "extension" in case:
        reply = case["extension"].get(action["name"])
        return [{**action, "browser": reply}] if reply else []
    if "phase" in case:
        return [{**action, "phase": case["phase"]}]
    name = action["arguments"].get("name")
    if action["name"] == "remember" and isinstance(name, str):
        return [action, {"name": "recall", "arguments": {"names": [name]}}]
    return [action]


def setup(case):
    return [{"name": "remember", "arguments": memory} for memory in case.get("memories", [])]


def index_lookup(call):
    return (call.get("server", "artisan") == "artisan" and call["name"] == "recall"
            and call["arguments"] in ({}, {"names": []}))


def observations(case, results):
    count = len(case.get("memories", []))
    if len(results) < count or any("error" in row or row["result"]["isError"] for row in results[:count]):
        raise ValueError(f"Cannot seed the memories for {case['id']}")
    return results[count:]


def comparison(text, expect):
    block = re.fullmatch(r"```artisan-image-compare[ \t]*\r?\n(.+?)\r?\n```", text.strip(), re.DOTALL)
    if not block:
        return "expected a single artisan-image-compare block"
    fields = object_from(block[1])
    if fields is None:
        return "invalid comparison JSON"
    pair = []
    for key in ("before", "after"):
        side = fields.get(key)
        if not isinstance(side, dict) or not isinstance(side.get("src"), str):
            return f"missing {key}.src"
        if side.get("label") is not None and not isinstance(side["label"], str):
            return f"invalid {key} label"
        pair.append(side["src"])
    if pair not in [[expect["before"], expect["after"]], *expect.get("also", [])]:
        return "wrong comparison paths or order"
    return None


def content(response):
    if "error" in response:
        return response["error"]["message"]
    return "\n".join(part["text"] for part in response["result"]["content"] if part["type"] == "text")


def tool_grade(expect, action, results):
    literal_search = expect["name"] == "search_threads" and action.get("name") == "grep_threads" and expect.get("has")
    if not literal_search and action.get("name") != expect["name"]:
        return f"expected {expect['name']}, got {action.get('name', 'a reply')}"
    if not results:
        return "tool not offered in this scenario"
    first = results[0]
    text = content(first)
    if "rpc" in expect:
        if "error" not in first or first["error"].get("code") != expect["rpc"]:
            return f"expected RPC refusal {expect['rpc']}"
    elif "error" in first:
        return f"RPC failed: {text[:180]}"
    elif first["result"]["isError"] != expect.get("refuse", False):
        return "unexpected success" if expect.get("refuse") else f"tool failed: {text[:180]}"
    for key, value in expect.get("args", {}).items():
        if action["arguments"].get(key) != value:
            return f"wrong {key}"
    for key, maximum in expect.get("at_most", {}).items():
        value = action["arguments"].get(key)
        if type(value) is not int or not 1 <= value <= maximum:
            return f"expected {key} between 1 and {maximum}"
    for token in expect.get("has", []):
        if token not in text:
            return f"missing result {token!r}"
    for token in expect.get("lacks", []):
        if token in text:
            return f"unexpected result {token!r}"
    if "saved" in expect:
        if len(results) != 2 or "error" in results[1] or results[1]["result"]["isError"]:
            return "could not read the saved fact back"
        if action["arguments"].get("scope", "project") != "project":
            return "project fact saved globally"
        saved = content(results[1]).casefold()
        for token in expect["saved"]:
            if token.casefold() not in saved:
                return f"saved fact lost {token!r}"
    return None


def proposal(expect, action):
    if action.get("name") != expect["name"]:
        return f"expected {expect['name']}, got {action.get('name', 'a reply')}"
    defaults = expect.get("defaults", {})
    actual = {**defaults, **action["arguments"]}
    expected = {**defaults, **expect["args"]}
    if "page_size" in expect and "limit" in actual:
        limit = actual.pop("limit")
        if type(limit) is not int or not 1 <= limit <= expect["page_size"]:
            return "invalid page size"
    if expect["name"] == "wait_for_agents" and isinstance(actual.get("agents"), list):
        if not all(isinstance(name, str) for name in actual["agents"]):
            return "invalid agent list"
        actual["agents"] = sorted(actual["agents"])
        expected["agents"] = sorted(expected["agents"])
    if json.dumps(actual, sort_keys=True) != json.dumps(expected, sort_keys=True):
        return "wrong arguments or unexpected side effects"
    return None


def grade(case, action, results, replay):
    expect = case["expect"]
    if replay and "repair" in case:
        expect = {"kind": "call", "name": case["recorded"]["name"], **case["repair"]}
    match expect["kind"]:
        case "workspace":
            return workspace.grade(expect, action, case["cwd"])
        case "proposal":
            return proposal(expect, action)
        case "call":
            return tool_grade(expect, action, results)
        case "compare":
            return comparison(action.get("reply", ""), expect)
        case "video":
            match_link = re.fullmatch(r"!?\[[^\]\n]*\]\((?:<([^<>\n]+)>|([^()\s]+))\)", action.get("reply", "").strip())
            if not match_link or (match_link[1] or match_link[2]) not in [expect["path"], *expect.get("also", [])]:
                return "expected a Markdown link to the verified clip"
            return None
        case unknown:
            raise ValueError(f"Unknown grader {unknown}")
