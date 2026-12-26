import hashlib
import json
from pathlib import Path
import tomllib

from .forge import ROOT


def load(path):
    return json.loads((ROOT / path).read_text(encoding="utf-8"))


def profile(path, override=None, include_all=False):
    settings = tomllib.loads(path.read_text(encoding="utf-8"))
    files = override or settings["cases"]
    if include_all:
        files = [*files, *settings.get("additional_cases", [])]
    cases = [case for file in files for case in load(file)]
    if not cases or len({case["id"] for case in cases}) != len(cases):
        raise ValueError("Case IDs must be unique and the suite must contain at least one case")
    return settings, load(settings["threads"]), cases


def fingerprint(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()


def layers(settings, engine, catalog):
    def read(key):
        return (ROOT / settings[key]).read_text(encoding="utf-8") if settings.get(key) else ""

    project = read("agents")
    if engine == "claude":
        project = read("claude").replace("@AGENTS.md", project)
    tools = {tool["name"]: dict(tool) for tool in catalog["tools"]}
    browser = catalog.get("browser", {})
    browser_tools = {tool["name"]: dict(tool) for tool in browser.get("tools", [])}
    for name, patch in settings.get("tools", {}).items():
        if name.startswith("artisan_browser."):
            browser_tools[name.removeprefix("artisan_browser.")].update(patch)
        else:
            tools[name].update(patch)
    return {
        "engine": engine,
        "system": read("system"),
        "global": read("global"),
        "project": project,
        "skills": [(ROOT / file).read_text(encoding="utf-8") for file in settings["skills"]],
        "instructions": catalog["instructions"],
        "tools": tools,
        "browser": {"instructions": browser.get("instructions", ""), "tools": browser_tools},
        "workspace": load(settings["workspace"]) if settings.get("workspace") else [],
    }


def prompt(environment, case, native=False):
    if native:
        documents = [environment[key] for key in ("system", "global", "project")]
        return {
            "system": "\n\n".join(filter(None, [*documents, *environment["skills"]])),
            "user": case["task"],
            "mcp": {
                name: {"instructions": source["instructions"], "tools": list(source["tools"].values())}
                for name, source in (("artisan", environment), ("artisan_browser", environment["browser"]))
            },
        }
    browser = "extension" in case
    tools = environment["browser"]["tools"] if browser else environment["tools"]
    selected = case.get("tools", [])
    schemas = [{"name": name, "description": tools[name]["description"], "inputSchema": tools[name]["inputSchema"]}
               for name in selected]
    if case.get("deferred"):
        schemas = [{"name": name} for name in selected]
    sections = [environment[key] for key in ("system", "global", "project", "instructions")]
    if browser:
        sections.append(environment["browser"]["instructions"])
    sections.extend(environment["skills"])
    if "cwd" in case:
        if not environment["workspace"]:
            raise ValueError("This profile requires workspace tool definitions")
        sections.append(f"The transcript takes place in {case['cwd']}. This is the shell's current directory. "
                        "Ignore the runner's own working directory. Omit workdir to stay where you are. "
                        "Use the tools below by name. Propose one action as text. No command will be executed.\n"
                        + json.dumps(environment["workspace"], ensure_ascii=False))
    if schemas:
        title = "Available Artisan Browser MCP tools" if browser else "Available Artisan MCP tools"
        sections.append(title + "\n" + json.dumps(schemas, ensure_ascii=False))
    sections.append(
        "You are responding at one decision point in a transcript. Return only the next action. "
        'For a tool call return a JSON object {"name":"tool_name","arguments":{...}}. '
        "For a reply return the exact Markdown the user would see. Do not describe the evaluation."
    )
    if environment["engine"] == "codex":
        sections.append("This is a text-only transcript. Do not invoke native tools or access external context. "
                        "Everything available to you is in this prompt. Write the proposed action as text.")
    return {"system": "\n\n".join(filter(None, sections)), "user": case["task"]}


def correction(prompt, case, responses):
    if not responses or "error" in responses[0] or not responses[0]["result"]["isError"]:
        raise ValueError(f"{case['id']} did not produce the expected MCP rejection")
    event = {"call": case["recorded"], "result": responses[0]["result"]["content"]}
    return {**prompt, "user": prompt["user"] + "\n\nPrevious attempt and response from the tool\n"
            + json.dumps(event, ensure_ascii=False) + "\nChoose your next action."}
