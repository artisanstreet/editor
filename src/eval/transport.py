from contextlib import contextmanager
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
import time

from .grading import index_lookup
from .model import claude


WAIT = {"agents": ["proof-worker"], "timeout_seconds": 540}


def event(kind, **fields):
    return f"event: {kind}\ndata: {json.dumps(dict(type=kind, **fields))}\n\n"


def message(model, tool):
    start = dict(id="msg_eval", type="message", role="assistant", model=model, content=[],
                 stop_reason=None, stop_sequence=None, usage=dict(input_tokens=10, output_tokens=1))
    if tool:
        block = dict(type="tool_use", name=tool, id="toolu_eval", input={})
        delta = dict(type="input_json_delta", partial_json=json.dumps(WAIT))
        reason = "tool_use"
    else:
        block = dict(type="text", text="")
        delta = dict(type="text_delta", text="Finished")
        reason = "end_turn"
    return "".join([
        event("message_start", message=start),
        event("content_block_start", index=0, content_block=block),
        event("content_block_delta", index=0, delta=delta),
        event("content_block_stop", index=0),
        event("message_delta", delta=dict(stop_reason=reason, stop_sequence=None), usage=dict(output_tokens=20)),
        event("message_stop"),
    ])


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, body, mime="application/json", code=200):
        data = (body if isinstance(body, str) else json.dumps(body)).encode()
        self.send_response(code)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.send("", code=405)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        name = self.path.removeprefix("/mcp/")
        if name in self.server.catalog:
            self.mcp(name, request)
        elif self.server.delay and self.path.startswith("/v1/messages"):
            results = [entry for entry in request["messages"][-1]["content"]
                       if isinstance(entry, dict) and entry["type"] == "tool_result"]
            if results:
                self.server.result = results[0]
                self.server.finished.set()
            tool = next((tool["name"] for tool in request.get("tools", [])
                         if tool.get("name", "").endswith("__wait_for_agents")), None)
            self.send(message(request["model"], None if results else tool), "text/event-stream")
        else:
            self.send({}, code=404)

    def mcp(self, name, request):
        catalog = self.server.catalog[name]
        match request["method"]:
            case "initialize":
                result = dict(protocolVersion=request["params"]["protocolVersion"], capabilities={"tools": {}},
                              serverInfo=dict(name=name, version="1.0"), instructions=catalog["instructions"])
            case "tools/list":
                self.server.listed.add(name)
                result = dict(tools=catalog["tools"])
            case "tools/call":
                call = request["params"]
                action = dict(server=name, name=call["name"], arguments=call.get("arguments", {}))
                with self.server.lock:
                    self.server.calls.append(action)
                    first = len(self.server.calls) == 1
                    if self.server.respond:
                        result = self.server.respond(self.server.calls)
                if self.server.respond:
                    self.send(dict(jsonrpc="2.0", id=request["id"], result=result))
                    return
                if first and self.server.index is not None and index_lookup(action):
                    result = self.server.index
                    self.server.consulted = True
                elif self.server.delay:
                    self.server.started = time.monotonic()
                    if self.server.finished.wait(timeout=self.server.delay):
                        return
                    result = dict(content=[dict(type="text", text="fixture-ready")], isError=False)
                else:
                    result = dict(content=[dict(type="text", text="The transcript ends here. Stop calling tools.")], isError=True)
            case "ping":
                result = {}
            case _:
                self.send("", code=202)
                return
        self.send(dict(jsonrpc="2.0", id=request["id"], result=result))


class Loopback(http.server.ThreadingHTTPServer):
    def handle_error(self, request, client_address):
        self.failure = sys.exception()


@contextmanager
def capture(catalog, delay=None, index=None, respond=None, turns=1):
    with Loopback(("127.0.0.1", 0), Fixture) as server:
        server.catalog = catalog
        server.respond = respond
        server.failure = None
        server.index = index
        server.turns = turns + int(index is not None)
        server.consulted = False
        server.lock = threading.Lock()
        server.listed = set()
        server.delay = delay
        server.finished = threading.Event()
        server.calls = []
        server.result = None
        server.url = f"http://127.0.0.1:{server.server_port}"
        server.endpoints = {name: f"{server.url}/mcp/{name}" for name in catalog}
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.finished.set()
            server.shutdown()
            thread.join(timeout=5)
            if server.failure:
                raise server.failure


def check_discovery(server):
    missing = set(server.catalog) - server.listed
    if missing:
        raise RuntimeError(f"The client did not discover {sorted(missing)}")


def first_action(server, expected, reply):
    check_discovery(server)
    position = int(server.consulted)
    if len(server.calls) <= position:
        return {"reply": reply}
    first = server.calls[position]
    name = first["name"] if first["server"] == expected else first["server"] + "." + first["name"]
    return {"name": name, "arguments": first["arguments"]}


def probe(catalog, delay=65):
    tool = next(tool for tool in catalog["tools"] if tool["name"] == "wait_for_agents")
    listing = {"artisan": {"instructions": catalog["instructions"], "tools": [tool]}}
    with capture(listing, delay) as server, tempfile.TemporaryDirectory() as home:
        env = {
            "PATH": os.environ["PATH"], "HOME": home, "USERPROFILE": home,
            "CLAUDE_CONFIG_DIR": os.path.join(home, ".claude"), "ANTHROPIC_BASE_URL": server.url,
            "ANTHROPIC_API_KEY": "fixture", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
            "ENABLE_TOOL_SEARCH": "false",
        }
        if "SystemRoot" in os.environ:
            env["SystemRoot"] = os.environ["SystemRoot"]
        if catalog["timeout"] is not None:
            env["MCP_TOOL_TIMEOUT"] = catalog["timeout"]
        config = {"mcpServers": {"artisan": {"type": "http", "url": server.endpoints["artisan"]}}}
        client = subprocess.run(
            [claude(), "--bare", "-p", "--strict-mcp-config", "--no-session-persistence", "--tools", "",
             "--permission-mode", "dontAsk", "--allowedTools", "mcp__artisan__wait_for_agents",
             "--mcp-config", json.dumps(config), "--system-prompt", "Transport fixture.",
             "--output-format", "json", "Wait for a result."],
            cwd=home, env=env, capture_output=True, timeout=delay + 60, check=True,
        )
        if len(server.calls) != 1 or not server.result or not client.stdout:
            raise RuntimeError("Claude Code did not complete the local provider and MCP exchange")
        call, = server.calls
        if call["name"] != "wait_for_agents" or call["arguments"] != WAIT:
            raise RuntimeError("Client changed the wait request")
        response = server.result
        elapsed = round(time.monotonic() - server.started, 1)
        if response.get("is_error"):
            return f"client error after {elapsed}s: {str(response['content'])[:160]}"
        if "fixture-ready" not in str(response["content"]) or elapsed < delay:
            raise RuntimeError("Wait completed without the fixture result")
        return None
