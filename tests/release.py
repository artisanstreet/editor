import datetime
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("release", Path(__file__).resolve().parents[1] / "src/release.py")
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)
INSTALLER = Path(__file__).resolve().parents[1] / "scripts/install.sh"
FIXTURE_AE = b'#!/bin/sh\nprintf "%s\\n" "$*" > "$ARTISAN_TEST_MARKER"\n'
TOOLS = ("uname", "mktemp", "rm", "cp", "grep", "head", "sed", "chmod", "sha256sum", "cut", "tr", "cat")


def write_sbom(root, crate, version):
    path = root / "crates" / crate / f"{crate}.cdx.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps({"bomFormat": "CycloneDX", "specVersion": "1.5", "metadata": {"component": {"name": crate, "version": version}}, "components": [{"name": "serde"}]}))


def throwaway_key():
    key = subprocess.check_output(["openssl", "genpkey", "-algorithm", "ED25519"], text=True)
    public = subprocess.check_output(["openssl", "pkey", "-pubout", "-outform", "DER"], input=key.encode())[-32:].hex()
    return key, public


class Release(unittest.TestCase):
    def test_refs_and_nightly_ordering(self):
        sha = "a" * 40
        self.assertEqual(release.version_for("v1.2.3", sha, "20261111031700"), ("1.2.3", "v1.2.3"))
        self.assertEqual(release.version_for("master", sha, "20261111031700"), ("0.0.0-nightly.20261111031700+aaaaaaaaaaaa", "nightly"))
        for reference in ("v01.2.3", "v1.2.3-rc1", "feature/branch", "--help"):
            with self.assertRaises(ValueError):
                release.version_for(reference, sha, "20261111031700")

    def test_nightly_pins_the_last_oslo_midnight_however_late_the_schedule_fires(self):
        utc = lambda month, day, hour: datetime.datetime(2026, month, day, hour, 20, tzinfo=datetime.timezone.utc)
        midnight = lambda month, day, offset: datetime.datetime(2026, month, day, 24 - offset, tzinfo=datetime.timezone.utc)
        self.assertEqual(release.nightly_cutoff(utc(7, 14, 22)), midnight(7, 14, 2))
        self.assertEqual(release.nightly_cutoff(utc(7, 14, 21)), midnight(7, 13, 2))
        self.assertEqual(release.nightly_cutoff(utc(7, 15, 19)), midnight(7, 14, 2))
        self.assertEqual(release.nightly_cutoff(utc(1, 14, 22)), midnight(1, 13, 1))
        self.assertEqual(release.nightly_cutoff(utc(1, 14, 23)), midnight(1, 14, 1))
        self.assertEqual(release.nightly_cutoff(utc(1, 15, 18)), midnight(1, 14, 1))
        self.assertEqual(release.nightly_cutoff(utc(3, 29, 20)), midnight(3, 28, 1))

    def test_gate_rejects_pr_runs_and_newer_failed_or_pending_runs(self):
        sha = "a" * 40
        good = {"id": 1, "head_sha": sha, "event": "push", "head_branch": "master", "conclusion": "success"}
        self.assertTrue(release.ci_green([good], sha))
        for changes in ({"event": "pull_request"}, {"head_branch": "other"}, {"head_sha": "b" * 40}):
            self.assertFalse(release.ci_green([good | changes], sha))
        for conclusion in ("failure", "cancelled", None):
            self.assertFalse(release.ci_green([good, good | {"id": 2, "conclusion": conclusion}], sha))

    def test_key_normalizes_only_the_expected_der_or_raw_anchor(self):
        self.assertEqual(release.public_key(release.ANCHOR), release.ANCHOR)
        self.assertEqual(release.public_key("302a300506032b6570032100" + release.ANCHOR), release.ANCHOR)
        for key in ("", "00" * 32, "ff" + release.ANCHOR):
            with self.assertRaises(ValueError):
                release.public_key(key)

    def fixture(self, root, anchor=release.ANCHOR, version="1.2.3"):
        (root / "scripts").mkdir(parents=True)
        (root / "bin").mkdir()
        installer = INSTALLER.read_text()
        installer = installer.replace(release.allowed_signer(release.ANCHOR), release.allowed_signer(anchor))
        installer = installer.replace(release.pem_public(release.ANCHOR), release.pem_public(anchor))
        (root / "scripts/install.sh").write_text(installer)
        (root / "bin/ae").write_bytes(FIXTURE_AE)
        (root / "bin/editor-aqua.exe").write_bytes(b"native fixture editor")
        (root / "bin/editor-aqua").write_bytes(b"mac fixture editor")
        for asset in release.MAC_ASSETS:
            (root / asset).parent.mkdir(parents=True, exist_ok=True)
            (root / asset).write_bytes(f"fixture {asset}".encode())
        app = release.bundle(root, root / "bin", root / "bin", version)
        self.seal(app)
        for crate in release.SBOMS:
            write_sbom(root, crate, version)

    def seal(self, app):
        (app / release.SEAL).parent.mkdir(parents=True, exist_ok=True)
        (app / release.SEAL).write_text("fixture seal")

    def signed_release(self, root):
        key, public = throwaway_key()
        self.fixture(root, public)
        for app, system, arch in release.EXPECTED:
            release.package(root / "bin", root / "input", app, system, arch)
        release.assemble(root, root / "input", root / "dist", "1.2.3", "a" * 40, public)
        release.sign(root / "dist", key, public)
        return key, public

    def bootstrap(self, root, verifiers):
        tools = root / "tools"
        tools.mkdir(exist_ok=True)
        for tool in TOOLS + verifiers:
            os.symlink(shutil.which(tool), tools / tool)
        marker = root / "ran"
        marker.unlink(missing_ok=True)
        environment = {"PATH": str(tools), "ARTISAN_RELEASES": str(root / "dist"), "ARTISAN_TEST_MARKER": str(marker), "HOME": str(root)}
        result = subprocess.run(["/bin/sh", str(root / "dist/install.sh"), "--yes"], env=environment, capture_output=True, text=True, stdin=subprocess.DEVNULL)
        shutil.rmtree(tools)
        return result, marker.read_text() if marker.exists() else None

    def tamper(self, root):
        manifest = json.loads((root / "dist/release.json").read_text())
        evil = b"#!/bin/sh\necho evil > \"$ARTISAN_TEST_MARKER\"\n"
        text = (root / "dist/release.json").read_text()
        for entry in manifest["artifacts"]:
            if entry["app"] == "ae":
                (root / "dist" / entry["file"]).write_bytes(evil)
                text = text.replace(entry["sha256"], release.digest(root / "dist" / entry["file"]))
        (root / "dist/release.json").write_text(text)

    def test_packaging_assembly_and_signature_reject_corruption(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.fixture(root)
            for app, system, arch in release.EXPECTED:
                release.package(root / "bin", root / "input", app, system, arch)
            key, public = throwaway_key()
            with self.assertRaisesRegex(ValueError, "trust anchor"):
                release.assemble(root, root / "input", root / "unpinned", "1.2.3", "a" * 40, public)
            release.assemble(root, root / "input", root / "dist", "1.2.3", "a" * 40, release.ANCHOR)
            manifest = json.loads((root / "dist/release.json").read_text())
            self.assertEqual(sorted(entry["file"] for entry in manifest["artifacts"]), ["Artisan-Editor-macos-aarch64.tar.gz", "Artisan-Editor-x86_64.exe", "ae-linux-x86_64", "ae-macos-aarch64"])
            self.assertEqual(len((root / "dist/release.json").read_text().splitlines()), 10)
            self.assertIn(release.LATEST, (root / "dist/install.sh").read_text())
            with self.assertRaisesRegex(ValueError, "trust anchor"):
                release.sign(root / "dist", key, "00" * 32)
            release.sign(root / "dist", key, public)
            release.verify(root / "dist", public, "a" * 40)
            with self.assertRaisesRegex(ValueError, "manifest commit"):
                release.verify(root / "dist", public, "b" * 40)
            self.assertTrue((root / "dist/release.json.sig").is_file())
            artifact = manifest["artifacts"][0]["file"]
            (root / "dist" / artifact).write_bytes(b"tampered")
            with self.assertRaisesRegex(ValueError, "changed before signing"):
                release.sign(root / "dist", key, public)
            (root / "input" / artifact).write_bytes(b"tampered")
            with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                release.assemble(root, root / "input", root / "broken", "1.2.3", "a" * 40, release.ANCHOR)

    def test_a_release_lists_readable_names(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.fixture(root, version="0.0.0-nightly.20261111220000+aaaaaaaaaaaa")
            for app, system, arch in release.EXPECTED:
                release.package(root / "bin", root / "input", app, system, arch)
            release.assemble(root, root / "input", root / "dist", "0.0.0-nightly.20261111220000+aaaaaaaaaaaa", "a" * 40, release.ANCHOR)
            listed = dict(line.rsplit("#", 1) for line in release.assets(root / "dist"))
            self.assertEqual(listed[str(root / "dist/Artisan-Editor-x86_64.exe")], "Artisan Editor for Windows (x86_64)")
            self.assertEqual(listed[str(root / "dist/ae-macos-aarch64")], "ae CLI for macOS (Apple Silicon)")
            self.assertEqual(listed[str(root / "dist/Artisan-Editor-macos-aarch64.tar.gz")], "Artisan Editor for macOS (Apple Silicon)")
            self.assertEqual(listed[str(root / "dist/ae-linux-x86_64")], "ae CLI for Linux (x86_64)")
            self.assertEqual(listed[str(root / "dist/editor-aqua.cdx.json")], "Software bill of materials for Artisan Editor (CycloneDX)")
            self.assertEqual(len(listed), 11)
            for path in listed:
                self.assertTrue(path.endswith((".sig", ".sshsig")) or Path(path).is_file(), path)
            installer = (root / "dist/install.sh").read_text()
            self.assertIn(release.NIGHTLY, installer)
            self.assertNotIn(release.LATEST, installer)

    def test_each_shipped_binary_has_an_sbom_for_the_release_that_the_signature_covers(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            key, public = throwaway_key()
            self.fixture(root, public)
            for app, system, arch in release.EXPECTED:
                release.package(root / "bin", root / "input", app, system, arch)
            (root / "crates/forge/forge.cdx.json").unlink()
            with self.assertRaisesRegex(ValueError, "no SBOM for forge"):
                release.assemble(root, root / "input", root / "missing", "1.2.3", "a" * 40, public)
            write_sbom(root, "forge", "1.2.2")
            with self.assertRaisesRegex(ValueError, "does not describe forge 1.2.3"):
                release.assemble(root, root / "input", root / "stale", "1.2.3", "a" * 40, public)
            write_sbom(root, "forge", "1.2.3")
            release.assemble(root, root / "input", root / "dist", "1.2.3", "a" * 40, public)
            manifest = json.loads((root / "dist/release.json").read_text())
            self.assertEqual([(entry["sbom"], entry["file"]) for entry in manifest["sboms"]], [("ae", "ae.cdx.json"), ("forge", "forge.cdx.json"), ("editor-aqua", "editor-aqua.cdx.json")])
            self.assertEqual(manifest["sboms"][1]["sha256"], release.digest(root / "crates/forge/forge.cdx.json"))
            release.sign(root / "dist", key, public)
            release.verify(root / "dist", public, "a" * 40)
            (root / "dist/editor-aqua.cdx.json").write_text("{}")
            with self.assertRaisesRegex(ValueError, "SBOM changed"):
                release.verify(root / "dist", public, "a" * 40)

    def test_the_mac_editor_ships_as_a_signed_app_that_opens_the_editor(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.fixture(root, version="0.0.0-nightly.20261211000000+aaaaaaaaaaaa")
            (root / "bin" / release.BUNDLE / release.SEAL).unlink()
            with self.assertRaisesRegex(ValueError, "not signed"):
                release.package(root / "bin", root / "input", "editor", "macos", "aarch64")
            self.seal(root / "bin" / release.BUNDLE)
            entry = release.package(root / "bin", root / "input", "editor", "macos", "aarch64")
            self.assertEqual(entry["file"], "Artisan-Editor-macos-aarch64.tar.gz")
            with tarfile.open(root / "input" / entry["file"]) as tar:
                members = {member.name: member for member in tar.getmembers()}
                self.assertEqual(sorted(name for name, member in members.items() if member.isfile()), [
                    "Artisan Editor.app/Contents/Info.plist",
                    "Artisan Editor.app/Contents/MacOS/artisan-editor",
                    "Artisan Editor.app/Contents/Resources/Assets.car",
                    "Artisan Editor.app/Contents/Resources/artisan-editor.icns",
                    "Artisan Editor.app/Contents/_CodeSignature/CodeResources",
                ])
                self.assertEqual({(member.uid, member.gid, member.uname) for member in members.values()}, {(0, 0, "")})
                program = members["Artisan Editor.app/Contents/MacOS/artisan-editor"]
                self.assertEqual(program.mode & 0o777, 0o755)
                self.assertEqual(tar.extractfile(program).read(), b"mac fixture editor")
                info = release.plistlib.loads(tar.extractfile("Artisan Editor.app/Contents/Info.plist").read())
            self.assertEqual(info["CFBundleExecutable"], "artisan-editor")
            self.assertEqual(info["CFBundleIdentifier"], "com.artisanstreet.editor")
            self.assertEqual(info["CFBundleShortVersionString"], "0.0.0-nightly.20261211000000+aaaaaaaaaaaa")
            self.assertEqual(info["CFBundleIconFile"], "artisan-editor")
            self.assertEqual(info["CFBundleURLTypes"][0]["CFBundleURLSchemes"], ["artisan"])

    def test_assembly_rejects_missing_and_duplicate_platforms(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.fixture(root)
            entry = release.package(root / "bin", root / "input", "ae", "linux", "x86_64")
            with self.assertRaisesRegex(ValueError, "missing platform"):
                release.assemble(root, root / "input", root / "missing", "1.2.3", "a" * 40, release.ANCHOR)
            (root / "input/duplicate.json").write_text(json.dumps(entry))
            with self.assertRaisesRegex(ValueError, "duplicate"):
                release.assemble(root, root / "input", root / "duplicate", "1.2.3", "a" * 40, release.ANCHOR)

    def test_verification_rejects_a_signed_manifest_changed_after_signing(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            _, public = self.signed_release(root)
            release.verify(root / "dist", public, "a" * 40)
            self.tamper(root)
            with self.assertRaisesRegex(ValueError, "not signed"):
                release.verify(root / "dist", public, "a" * 40)

    def test_verification_rejects_altered_signature_bytes(self):
        for name in ("release.json.sig", "release.json.sshsig"):
            with self.subTest(name), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                _, public = self.signed_release(root)
                signature = root / "dist" / name
                text = signature.read_text()
                index = text.index("=") - 8 if name.endswith(".sig") else text.index("\n-----END") - 8
                signature.write_text(text[:index] + ("A" if text[index] != "A" else "B") + text[index + 1:])
                with self.assertRaisesRegex(ValueError, "not signed"):
                    release.verify(root / "dist", public, "a" * 40)
                with self.assertRaisesRegex(ValueError, "not signed"):
                    release.verify(root / "dist", throwaway_key()[1], "a" * 40)

    def test_bootstrap_runs_ae_only_from_a_release_signed_by_the_pinned_key(self):
        for verifiers in (("ssh-keygen",), ("openssl",)):
            with self.subTest(verifiers), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                self.signed_release(root)
                result, ran = self.bootstrap(root, verifiers)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(ran, f"install --feed {root / 'dist'} --yes\n")
                self.tamper(root)
                result, ran = self.bootstrap(root, verifiers)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("not signed by Artisan's release key", result.stderr)
                self.assertIsNone(ran)

    def test_bootstrap_rejects_a_release_signed_by_another_key(self):
        for verifiers in (("ssh-keygen",), ("openssl",)):
            with self.subTest(verifiers), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                self.signed_release(root)
                key, public = throwaway_key()
                (root / "dist/release.json.sig").unlink()
                (root / "dist/release.json.sshsig").unlink()
                release.sign(root / "dist", key, public)
                result, ran = self.bootstrap(root, verifiers)
                self.assertIn("not signed by Artisan's release key", result.stderr)
                self.assertIsNone(ran)

    def test_bootstrap_refuses_to_run_ae_when_it_cannot_check_the_signature(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.signed_release(root)
            result, ran = self.bootstrap(root, ())
            self.assertIn("needs ssh-keygen (OpenSSH) or OpenSSL 3", result.stderr)
            self.assertIsNone(ran)

    def test_versions_name_their_immutable_tag_and_order_the_channels(self):
        self.assertEqual(release.tag_for("1.2.3"), "v1.2.3")
        self.assertEqual(release.tag_for("0.0.0-nightly.20261111220000+aaaaaaaaaaaa"), "v0.0.0-nightly.20261111220000")
        for version in ("1.2", "v1.2.3", "0.0.0-nightly.2026+aaaaaaaaaaaa", "1.2.3/../evil"):
            with self.assertRaises(ValueError):
                release.tag_for(version)
        self.assertTrue(release.advances("1.2.3", None))
        self.assertTrue(release.advances("2.0.0", "1.9.9"))
        self.assertTrue(release.advances("1.10.0", "1.9.0"))
        self.assertFalse(release.advances("1.9.1", "2.0.0"))
        self.assertFalse(release.advances("2.0.0", "2.0.0"))
        self.assertTrue(release.advances("0.0.0-nightly.20261112220000+bbbbbbbbbbbb", "0.0.0-nightly.20261111220000+aaaaaaaaaaaa"))
        self.assertFalse(release.advances("0.0.0-nightly.20261110220000+bbbbbbbbbbbb", "0.0.0-nightly.20261111220000+aaaaaaaaaaaa"))

    def test_a_web_release_ships_every_file_the_hosted_page_loads(self):
        root = Path(__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as temporary:
            bundle = Path(temporary) / "bundle"
            bundle.mkdir()
            (bundle / "editor_aqua.js").write_text("export default async () => {};")
            (bundle / "editor_aqua_bg.wasm").write_bytes(b"\0asm")
            output = Path(temporary) / "web"
            release.web(root, bundle, output, "0.0.0-nightly.20261211000000+aaaaaaaaaaaa")
            manifest = json.loads((output / "editor-web.json").read_text())
            shipped = {entry["name"]: entry["sha256"] for entry in manifest["files"]}
            page = (root / "crates/editor-aqua/src/web/index.html").read_text()
            loaded = set(re.findall(r'"\./([^"/]+)"', page))
            self.assertTrue(loaded)
            self.assertLessEqual(loaded | {"index.html", "sw.js", "editor_aqua_bg.wasm"}, set(shipped))
            for name, sha256 in shipped.items():
                self.assertEqual(hashlib.sha256((output / f"editor-web-{name}").read_bytes()).hexdigest(), sha256)
            with self.assertRaises(ValueError):
                release.web(root, bundle, output, "1.2.3/../evil")

    def test_version_stamp_updates_workspace_packages_only(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "crates/ae").mkdir(parents=True)
            (root / "crates/ae/Cargo.toml").write_text('[package]\nname = "ae"\nversion.workspace = true\n')
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/ae"]\n[workspace.package]\nversion = "0.0.0"\n')
            (root / "Cargo.lock").write_text('version = 4\n[[package]]\nname = "ae"\nversion = "0.0.0"\n[[package]]\nname = "dependency"\nversion = "1.0.0"\nsource = "registry"\n')
            release.stamp(root, "1.2.3")
            self.assertIn('version = "1.2.3"', (root / "Cargo.toml").read_text())
            self.assertIn('name = "ae"\nversion = "1.2.3"', (root / "Cargo.lock").read_text())
            self.assertIn('name = "dependency"\nversion = "1.0.0"', (root / "Cargo.lock").read_text())


if __name__ == "__main__":
    unittest.main()
