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


def codex_response(user, system, model):
    program = os.getenv("EVAL_CODEX") or shutil.which("codex")
    if not program:
        raise ValueError("Set EVAL_CODEX to the path of a signed-in Codex executable")
    disabled = ["shell_tool", "unified_exec", "code_mode_host", "tool_suggest", "browser_use",
                "multi_agent", "multi_agent_v2", "hooks", "memories", "apps", "plugins", "remote_plugin"]
    response = subprocess.run(
        [
            str(Path(program).resolve()), "exec", "--ephemeral", "--ignore-user-config", "--skip-git-repo-check",
            "--no-subagents", "--no-read-memories", "--web-search", "disabled", "--sandbox", "read-only",
            "--model", model, "--effort", "low", *[arg for key in disabled for arg in ("--disable", key)],
            "-c", "project_doc_max_bytes=0", "-c", "model_instructions_file=" + json.dumps(str(system)), "--json", "-",
        ],
        cwd=system.parent, input=user, text=True, encoding="utf-8", capture_output=True, timeout=180,
    )
    if response.returncode:
        raise RuntimeError(f"Codex failed with exit code {response.returncode}. Check sign-in, model access and usage limits.")
    events = [json.loads(line) for line in response.stdout.splitlines()]
    items = [event["item"] for event in events if event["type"] == "item.completed"]
    return codex_answer(events, items)


def codex_answer(events, items):
    if sum(event["type"] == "turn.completed" for event in events) != 1:
        raise RuntimeError("Expected a single completed Codex turn")
    for item in items:
        if item["type"] == "error":
            if item["severity"] == "warning":
                continue
            raise RuntimeError("Codex reported an error during sampling")
        if item["type"] not in ("reasoning", "agent_message"):
            return json.dumps({"name": "native." + item.get("tool", item["type"]), "arguments": {}})
    final = [item["text"] for item in items if item["type"] == "agent_message" and item.get("phase") == "final_answer"]
    if len(final) != 1:
        raise RuntimeError("Expected one final answer from Codex")
    return final[0]


def complete(request, engine, model, adapter, directory):
    if adapter:
        response = subprocess.run(
            [str(adapter.resolve()), model], input=json.dumps(request), cwd=directory,
            text=True, encoding="utf-8", capture_output=True, timeout=180, check=True,
        )
        return response.stdout
    system = Path(directory) / "system.md"
    system.write_text(request["system"], encoding="utf-8")
    if engine == "codex":
        return codex_response(request["user"], system, model)
    response = subprocess.run(
        [
            claude(), "-p", "--tools", "", "--strict-mcp-config", "--setting-sources", "",
            "--settings", '{"disableAllHooks":true,"autoMemoryEnabled":false}',
            "--disable-slash-commands", "--no-session-persistence", "--permission-mode", "dontAsk",
            "--max-turns", "1", "--model", model, "--output-format", "json",
            "--system-prompt-file", str(system),
        ],
        cwd=directory,
        env={**os.environ, "CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1"},
        input=request["user"], text=True, encoding="utf-8", capture_output=True, timeout=180,
    )
    if response.returncode:
        raise RuntimeError(f"Claude failed with exit code {response.returncode}. Check sign-in, model access and usage limits.")
    result = json.loads(response.stdout)
    if result["is_error"] or not result.get("result"):
        raise RuntimeError(f"Claude returned no answer ({result['subtype']})")
    if model not in result["modelUsage"]:
        raise RuntimeError(f"Expected {model}, received {', '.join(result['modelUsage'])}")
    return result["result"]
