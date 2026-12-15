import argparse
from dataclasses import dataclass
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib

EVERYTHING = (
    "Cargo.lock",
    "Cargo.toml",
    "rust-toolchain.toml",
    "clippy.toml",
    "hawk.toml",
    "flake.nix",
    "flake.lock",
    ".cargo/",
    ".config/",
    ".github/workflows/ci.yml",
    ".github/actions/target-cache/",
    "nix/",
    "vendor/",
    "src/affected.py",
    "src/mtimes.py",
)
CHECKS_ONLY = (
    "src/",
    "tests/",
    "scripts/",
    ".github/",
    "deny.toml",
    "rustfmt.toml",
)
NOTHING = (
    "docs/",
    "assets/",
    ".gitignore",
    ".gitattributes",
    ".envrc",
)
NOTICES = ("notices/", "LICENSE.md")
NOTICE_PACKAGES = ("ae", "forge", "editor-aqua")
PACKAGES_OUTSIDE_CRATES = {"skills/": ("forge-engines",), "extension/tests/protocol/wire.json": ("forge-browser",)}
NIX = ("Cargo.lock", "Cargo.toml", "flake.nix", "flake.lock", "nix/", "vendor/", "notices/", "LICENSE.md")
EXTENSION = (
    "extension/",
    "crates/editor-ui/src/ui/carved/tokens.json",
    "crates/editor-ui/src/ui/carved/web.css",
    "crates/editor-settings/src/settings/ui.css",
    "crates/editor-assets/svg/artisan/wordmark-stacked.svg",
    "crates/editor-assets/fonts/spline-sans-variable.ttf",
    "crates/editor-assets/fonts/spline-sans-mono-variable.ttf",
    "crates/editor-assets/licenses/spline-sans-OFL.txt",
    "crates/editor-assets/licenses/spline-sans-mono-OFL.txt",
)
AQUA = "editor-aqua"
ARM = ("forge-engines", "forge-isolation", "forge-runs", "forge", "ae")
CGROUP = ("forge-isolation", "forge-engines")
MACOS_CODE = re.compile(r'target_os\s*=\s*"macos"|target_vendor\s*=\s*"apple"')
LINKED_TABLES = ("dependencies", "build-dependencies")


@dataclass(frozen=True)
class Package:
    directory: str
    dependencies: set
    development: set


def under(path, prefixes):
    return any(path == prefix or (prefix.endswith("/") and path.startswith(prefix)) for prefix in prefixes)


def tables(manifest, kinds):
    found = [manifest.get(kind, {}) for kind in kinds]
    for target in manifest.get("target", {}).values():
        found.extend(target.get(kind, {}) for kind in kinds)
    return {
        specification.get("package", name) if isinstance(specification, dict) else name
        for table in found
        for name, specification in table.items()
    }


def workspace(root):
    members = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]["members"]
    manifests = {}
    for member in members:
        manifest = tomllib.loads((root / member / "Cargo.toml").read_text())
        manifests[manifest["package"]["name"]] = (member, manifest)
    return {
        name: Package(
            member,
            tables(manifest, LINKED_TABLES) & manifests.keys(),
            tables(manifest, ("dev-dependencies",)) & manifests.keys(),
        )
        for name, (member, manifest) in manifests.items()
    }


def dependents(graph, changed):
    linked = set(changed)
    frontier = set(changed)
    while frontier:
        frontier = {name for name, package in graph.items() if package.dependencies & frontier} - linked
        linked |= frontier
    return linked, linked | {name for name, package in graph.items() if package.development & linked}


def macos_specific(root, directory):
    sources = [path for path in (root / directory).rglob("*") if path.suffix in (".rs", ".toml")]
    return any(MACOS_CODE.search(path.read_text(errors="replace")) for path in sources)


def classify(paths, graph):
    directories = {package.directory + "/": name for name, package in graph.items()}
    changed = set()
    everything = False
    checks = False
    notices = False
    nix = False
    for path in paths:
        nix = nix or under(path, NIX) or path.endswith("/Cargo.toml") or path.endswith("/build.rs")
        package = next((name for directory, name in directories.items() if path.startswith(directory)), None)
        outside = next((names for prefix, names in PACKAGES_OUTSIDE_CRATES.items() if path.startswith(prefix)), None)
        if package is not None:
            changed.add(package)
            notices = notices or path.endswith("/Cargo.toml")
        elif outside is not None:
            changed.update(outside)
        elif under(path, EXTENSION):
            pass
        elif under(path, NOTICES):
            changed.update(NOTICE_PACKAGES)
            notices = True
        elif under(path, EVERYTHING):
            everything = True
        elif under(path, CHECKS_ONLY):
            checks = True
        elif under(path, NOTHING) or path.endswith(".md"):
            pass
        else:
            everything = True
    return everything, changed, checks, notices, nix


def plan(paths, graph, macos_crates):
    everything, changed, checks, notices, nix = classify(paths, graph)
    linked, affected = (set(graph), set(graph)) if everything else dependents(graph, changed)
    extension = everything or "forge-browser" in affected or any(under(path, EXTENSION) for path in paths)
    if "ae" in affected:
        affected.add("forge")
    rust = bool(affected)
    rest = sorted(affected - {AQUA})
    return {
        "everything": everything,
        "rust": rust,
        "checks": checks or rust or notices,
        "notices": everything or notices,
        "nix": everything or nix,
        "aqua": AQUA in affected,
        "packages": "--workspace --exclude editor-aqua" if everything else " ".join(f"-p {name}" for name in rest),
        "filter": "all()" if everything else " | ".join(f"package({name})" for name in rest) or "none()",
        "macos": everything or bool(changed & macos_crates),
        "arm": bool(linked & set(ARM)),
        "arm_filter": " | ".join(f"package({name})" for name in ARM if name in linked) or "none()",
        "cgroup": bool(linked & set(CGROUP)),
        "extension": extension,
    }


def changed_paths(root, base, head):
    result = subprocess.run(
        ["git", "diff", "--name-only", "--no-renames", base, head],
        cwd=root,
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        print(f"cannot diff {base}..{head}, selecting everything: {result.stderr.strip()}", file=sys.stderr)
        return None
    return [line for line in result.stdout.splitlines() if line]


def render(outputs):
    return "".join(
        f"{key}={str(value).lower() if isinstance(value, bool) else value}\n" for key, value in outputs.items()
    )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--base")
    parser.add_argument("--head", default="HEAD")
    parser.add_argument("--everything", action="store_true")
    arguments = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    graph = workspace(root)
    paths = None if arguments.everything or not arguments.base else changed_paths(root, arguments.base, arguments.head)
    if paths is None:
        paths = ["Cargo.lock"]
    macos_crates = {name for name, package in graph.items() if macos_specific(root, package.directory)}
    outputs = render(plan(paths, graph, macos_crates))
    sys.stdout.write(outputs)
    if "GITHUB_OUTPUT" in os.environ:
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            output.write(outputs)


if __name__ == "__main__":
    main()
