import json
import unittest
from urllib.request import Request, urlopen

from src.eval import transport


def send(url, method, **params):
    body = json.dumps(dict(jsonrpc="2.0", id=1, method=method, params=params)).encode()
    with urlopen(Request(url, data=body, headers={"Content-Type": "application/json"}), timeout=5) as response:
        return json.load(response)["result"]


class NativeDecisions(unittest.TestCase):
    def test_capture_distinguishes_a_real_first_call_from_text_and_followup_calls(self):
        catalog = {
            "artisan": dict(instructions="Workspace", tools=[dict(name="recall")]),
            "artisan_browser": dict(instructions="Page", tools=[dict(name="tabs")]),
        }
        with transport.capture(catalog) as server:
            local, browser = server.endpoints.values()
            send(local, "tools/list")
            with self.assertRaises(RuntimeError):
                transport.first_action(server, "artisan", "")
            self.assertEqual(send(browser, "tools/list")["tools"], [dict(name="tabs")])
            reply = '{"name":"recall","arguments":{}}'
            self.assertEqual(transport.first_action(server, "artisan", reply), {"reply": reply})
            send(browser, "tools/call", name="tabs", arguments={"browser": "preview"})
            send(local, "tools/call", name="recall", arguments={})
            first = transport.first_action(server, "artisan", reply)
            self.assertEqual(first, dict(name="artisan_browser.tabs", arguments={"browser": "preview"}))
            self.assertEqual(transport.first_action(server, "artisan_browser", "")["name"], "tabs")
