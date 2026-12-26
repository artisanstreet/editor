import json
import os
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
TEST = "relay::relay_tests::eval::tooling"


def build():
    process = subprocess.run(
        ["cargo", "test", "--locked", "-p", "forge-http", "--lib", "--no-run", "--message-format=json-render-diagnostics"],
        cwd=ROOT,
        env={**os.environ, "CARGO_TARGET_DIR": "target/integration"},
        stdout=subprocess.PIPE,
        text=True,
        check=True,
    )
    artifacts = (json.loads(line) for line in process.stdout.splitlines())
    binary, = [
        row["executable"] for row in artifacts
        if row["reason"] == "compiler-artifact" and row["target"]["name"] == "forge_http" and row["executable"]
    ]
    return binary


def execute(binary, engine, threads, cases, root):
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        request = {"engine": engine, "root": str(root), "threads": threads, "cases": cases}
        (folder / "requests.json").write_text(json.dumps(request), encoding="utf-8")
        run = subprocess.run(
            [binary, "--ignored", "--exact", TEST, "--nocapture"],
            env={**os.environ, "ARTISAN_EVAL_DIR": tmp},
            cwd=folder,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            timeout=60 + 15 * sum(map(len, cases)),
        )
        report = folder / "responses.json"
        if run.returncode or not report.is_file():
            raise RuntimeError(f"Isolated Forge failed ({run.returncode})\n{run.stdout[-2000:]}")
        return json.loads(report.read_text(encoding="utf-8"))
