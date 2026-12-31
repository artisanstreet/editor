import argparse
import json
import os
from pathlib import Path
import subprocess

from release import plan, run, workspace_version

REPOSITORY = "artisanstreet/editor"
ROOT = Path(__file__).resolve().parents[1]


def candidate(pr, version, head, dirty):
    if dirty:
        raise ValueError("release checkout has uncommitted changes")
    if pr["state"] != "open" or not pr["draft"]:
        raise ValueError("expected an open draft release PR")
    if pr["title"] != f"Release {version}":
        raise ValueError(f"expected release PR title Release {version}")
    for side, branch in (("head", "development"), ("base", "master")):
        ref = pr[side]
        if ref["repo"]["full_name"] != REPOSITORY or ref["ref"] != branch:
            raise ValueError(f"expected {side} to be {REPOSITORY}:{branch}")
    if pr["head"]["sha"] != head:
        raise ValueError("checkout differs from the release PR head")
    return f'{pr["number"]}:{head}:{pr["base"]["sha"]}:{pr["title"]}'


def inspect_checkout(number):
    pr = json.loads(run("gh", "api", f"repos/{REPOSITORY}/pulls/{number}"))
    receipt = candidate(pr, workspace_version(ROOT), run("git", "rev-parse", "HEAD"),
                        run("git", "status", "--porcelain", "--untracked-files=all"))
    subprocess.run(["git", "merge-base", "--is-ancestor", pr["base"]["sha"], "HEAD"], check=True)
    return receipt


CARGO = ["nix", "develop", ".#cargo-linux", "--command", "cargo"]
WORKSPACE = ["--locked", "--workspace", "--features", "editor-aqua/qualification,test-support/scenario"]


def lint():
    for command in (
        ["cargo", "fmt", "--all", "--", "--check"],
        ["python3", "src/rules.py"],
        ["nix", "shell", "--inputs-from", ".", "nixpkgs#cargo-deny", "--command", "cargo", "deny",
         "--locked", "check", "advisories", "licenses", "bans"],
        [*CARGO, "clippy", *WORKSPACE, "--all-targets", "--", "-D", "warnings"],
        [*CARGO, "clippy", "--locked", "-p", "desktop-service", "-p", "forge-desktop", "--features",
         "desktop-service/service,forge-desktop/helper", "--all-targets", "--", "-D", "warnings"],
    ):
        subprocess.run(command, check=True)


def test():
    subprocess.run([*CARGO, "nextest", "run", *WORKSPACE, "-E",
                    "not binary(contract) and not binary(budgets)"], check=True)


def verify():
    lint()
    test()


def start(number):
    receipt = inspect_checkout(number)
    if "skip=true" in plan(ROOT, REPOSITORY).splitlines():
        raise ValueError("version is already published or unavailable")
    verify()
    for suite in ("preflight", "release", "rules", "mtimes", "benches"):
        subprocess.run(["python3", f"tests/{suite}.py"], check=True)
    if inspect_checkout(number) != receipt:
        raise ValueError("release changed during verification")
    subprocess.run(["gh", "variable", "set", "RELEASE_PREFLIGHT", "-R", REPOSITORY, "--body", receipt], check=True)
    subprocess.run(["gh", "pr", "ready", str(number), "-R", REPOSITORY], check=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("number", type=int)
    args = parser.parse_args()
    os.chdir(ROOT)
    os.environ.update(CARGO_TARGET_DIR="target/integration", INSTA_UPDATE="no")
    start(args.number)


if __name__ == "__main__":
    main()
