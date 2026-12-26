from . import forge, grading, transport


LIMIT = 8


def request(case, call):
    name = call["name"]
    server = call.get("server", "artisan")
    action = {"name": name, "arguments": call["arguments"]}
    extension = case.get("extension", {})
    if server == "artisan" and name in case["tools"] and name not in extension:
        return action
    if server == "artisan_browser" and name in case["tools"] and name in extension:
        response = extension[name]
        tab = response.get("ok", {}).get("tab") if isinstance(response, dict) else None
        if tab is None or action["arguments"].get("tab") == tab:
            return {**action, "browser": response}
    return None


def requests(case, calls):
    return [request(case, call) or {"name": "unavailable", "arguments": {}} for call in calls[:LIMIT]]


def refusal(text):
    return dict(isError=True, content=[dict(type="text", text=text)])


def sample(binary, engine, threads, root, case, prompt, complete):
    def respond(calls):
        if len(calls) > LIMIT:
            return refusal("The call budget has ended. Report what you found.")
        sequences = [grading.setup(case) + requests(case, calls)]
        rows, = forge.execute(binary, engine, threads, sequences, root)["results"]
        last = grading.observations(case, rows)[-1]
        if "error" in last:
            return refusal(last["error"]["message"])
        return last["result"]

    with transport.capture(prompt["mcp"], respond=respond, turns=LIMIT + 1) as server:
        answer = complete(server)
        transport.check_discovery(server)
        return {"calls": server.calls, "reply": answer}


def matches(step, call, response):
    if (step["name"] == "recall" and call["name"] == "search_memories"
            and step.get("has") and not step.get("args")):
        step = dict(step, name="search_memories")
    return grading.tool_grade(step, call, [response]) is None


def grade(case, action, results):
    expect = case["expect"]
    calls = action["calls"]
    if len(calls) > LIMIT:
        return f"exceeded {LIMIT} calls"
    if (not calls or not grading.index_lookup(calls[0])
            or not results or "error" in results[0] or results[0]["result"]["isError"]):
        return "missing the initial memory index"
    evidence = []
    for call, response in zip(calls, results, strict=True):
        if not request(case, call):
            return f"unavailable action or tab: {call['name']}"
        if "error" not in response and not response["result"]["isError"]:
            evidence.append((call, response))
    steps = iter(evidence)
    for step in expect["steps"]:
        if not any(matches(step, call, response) for call, response in steps):
            return f"missing evidence from {step['name']}"
    for token in expect.get("evidence", []):
        if not any(token in grading.content(response) for _, response in evidence):
            return f"missing evidence {token!r}"
    answer = action["reply"].casefold()
    for token in expect["answer"]:
        if token.casefold() not in answer:
            return f"missing answer {token!r}"
    for token in expect.get("exclude", []):
        if token.casefold() in answer:
            return f"unexpected answer {token!r}"
    return None
