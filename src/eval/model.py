import json
import os
from pathlib import Path
import shutil
import subprocess


def claude():
    program = os.getenv("EVAL_CLAUDE") or shutil.which("claude")
    if not program:
        raise ValueError("Set EVAL_CLAUDE to the path of a signed-in Claude Code executable")
    return str(Path(program).resolve())


def codex_response(user, system, model, capture=None):
    program = os.getenv("EVAL_CODEX") or shutil.which("codex")
    if not program:
        raise ValueError("Set EVAL_CODEX to the path of a signed-in Codex executable")
    disabled = ["shell_tool", "unified_exec", "tool_suggest", "browser_use",
                "multi_agent", "multi_agent_v2", "hooks", "memories", "apps", "plugins", "remote_plugin"]
    servers = []
    if capture:
        for name, url in capture.endpoints.items():
            servers.extend(["-c", f"mcp_servers.{name}.url=" + json.dumps(url),
                            "-c", f"mcp_servers.{name}.required=true"])
    else:
        disabled.append("code_mode_host")
    response = subprocess.run(
        [
            str(Path(program).resolve()), "exec", "--ephemeral", "--ignore-user-config", "--skip-git-repo-check",
            "--no-subagents", "--no-read-memories", "--web-search", "disabled", "--sandbox", "read-only",
            "--model", model, "--effort", "low", *[arg for key in disabled for arg in ("--disable", key)],
            "-c", "project_doc_max_bytes=0", "-c", "model_instructions_file=" + json.dumps(str(system)),
            *servers, "--json", "-",
        ],
        cwd=system.parent, input=user, text=True, encoding="utf-8", capture_output=True, timeout=180,
    )
    if response.returncode:
        raise RuntimeError(f"Codex failed with exit code {response.returncode}. Check sign-in, model access and usage limits.")
    events = [json.loads(line) for line in response.stdout.splitlines()]
    items = [event["item"] for event in events if event["type"] == "item.completed"]
    return codex_answer(events, items, session=bool(capture and capture.respond))


def codex_answer(events, items, session=False):
    if sum(event["type"] == "turn.completed" for event in events) != 1:
        raise RuntimeError("Expected a single completed Codex turn")
    for item in items:
        if item["type"] == "error":
            if item["severity"] == "warning":
                continue
            raise RuntimeError("Codex reported an error during sampling")
        if not session and item["type"] not in ("reasoning", "agent_message"):
            return json.dumps({"name": "native." + item.get("tool", item["type"]), "arguments": {}})
    final = [item["text"] for item in items if item["type"] == "agent_message" and item.get("phase") == "final_answer"]
    if len(final) != 1:
        raise RuntimeError("Expected one final answer from Codex")
    return final[0]


def complete(request, engine, model, adapter, directory, capture=None):
    if adapter:
        response = subprocess.run(
            [str(adapter.resolve()), model], input=json.dumps(request), cwd=directory,
            text=True, encoding="utf-8", capture_output=True, timeout=180, check=True,
        )
        return response.stdout
    system = Path(directory) / "system.md"
    system.write_text(request["system"], encoding="utf-8")
    if engine == "codex":
        return codex_response(request["user"], system, model, capture)
    servers = []
    if capture:
        config = {name: {"type": "http", "url": url} for name, url in capture.endpoints.items()}
        allowed = [f"mcp__{name}__{tool['name']}" for name, data in capture.catalog.items() for tool in data["tools"]]
        servers = ["--mcp-config", json.dumps({"mcpServers": config}), "--allowedTools", *allowed]
    turns = capture.turns if capture else 1
    response = subprocess.run(
        [
            claude(), "-p", "--tools", "", "--strict-mcp-config", "--setting-sources", "",
            "--settings", '{"disableAllHooks":true,"autoMemoryEnabled":false}',
            "--disable-slash-commands", "--no-session-persistence", "--permission-mode", "dontAsk",
            "--max-turns", str(turns), "--model", model, "--output-format", "json",
            *servers, "--system-prompt-file", str(system),
        ],
        cwd=directory,
        env={**os.environ, "CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1"},
        input=request["user"], text=True, encoding="utf-8", capture_output=True, timeout=180,
    )
    if response.returncode and not (capture and capture.calls and response.stdout):
        raise RuntimeError(f"Claude failed with exit code {response.returncode}. Check sign-in, model access and usage limits.")
    result = json.loads(response.stdout)
    if model not in result["modelUsage"]:
        raise RuntimeError(f"Expected {model}, received {', '.join(result['modelUsage'])}")
    if capture and capture.calls and result["subtype"] == "error_max_turns":
        return ""
    if result["is_error"] or not result.get("result"):
        raise RuntimeError(f"Claude returned no answer ({result['subtype']})")
    return result["result"]
