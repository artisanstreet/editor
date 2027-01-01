import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch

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
    def test_release_notes_start_from_the_newest_published_version_tag(self):
        listed = ["v0.2.0", "nightly", "v0.1.0", "v0.0.0-nightly.20261211113632"]
        self.assertEqual(release.previous_release(listed, "v0.2.0"), "v0.1.0")
        self.assertEqual(release.previous_release(["nightly", "v0.0.0-nightly.20261211113632"], "v0.1.0"), "v0.0.0-nightly.20261211113632")
        self.assertIsNone(release.previous_release(["nightly"], "v0.1.0"))

    def test_release_notes_list_every_commit_and_name_how_many_did_not_fit(self):
        commits = [("a" * 40, "Composer shadows"), ("b" * 40, "Sign-in controls")]
        self.assertEqual(release.changelog(commits), f"- Composer shadows {'a' * 40}\n- Sign-in controls {'b' * 40}")
        many = [(f"{index:040x}", "x" * 200) for index in range(1000)]
        notes = release.changelog(many)
        self.assertLessEqual(len(notes), release.NOTES_LIMIT)
        kept = notes.count(" " + "x" * 200 + " ")
        self.assertTrue(notes.startswith(f"- {'x' * 200} {0:040x}"))
        self.assertTrue(notes.endswith(f"- and {1000 - kept} earlier commits"))

    def test_a_version_bump_publishes_once_and_only_forward(self):
        self.assertIsNone(release.due("0.0.0", set()))
        self.assertEqual(release.due("0.1.0", set()), "v0.1.0")
        self.assertEqual(release.due("0.1.0", {"nightly", "v0.0.0-nightly.20261211113632"}), "v0.1.0")
        self.assertIsNone(release.due("0.1.0", {"v0.1.0"}))
        self.assertEqual(release.due("0.2.0", {"v0.1.0", "v0.1.1"}), "v0.2.0")
        self.assertEqual(release.due("0.10.0", {"v0.9.0"}), "v0.10.0")
        for stale in ("0.1.0", "0.0.9"):
            with self.assertRaises(ValueError):
                release.due(stale, {"v0.1.1"})

    def test_the_workspace_version_must_be_a_plain_release_version(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for version, valid in (("1.2.3", True), ("1.2", False), ("1.2.3-rc.1", False)):
                (root / "Cargo.toml").write_text(f'[workspace]\nmembers = []\n\n[workspace.package]\nversion = "{version}"\n')
                if valid:
                    self.assertEqual(release.workspace_version(root), version)
                else:
                    with self.assertRaises(ValueError):
                        release.workspace_version(root)

    def test_key_normalizes_only_the_expected_der_or_raw_anchor(self):
        self.assertEqual(release.public_key(release.ANCHOR), release.ANCHOR)
        self.assertEqual(release.public_key("302a300506032b6570032100" + release.ANCHOR), release.ANCHOR)
        for key in ("", "00" * 32, "ff" + release.ANCHOR):
            with self.assertRaises(ValueError):
                release.public_key(key)

    def test_the_programs_that_check_updates_trust_the_key_that_signs_them(self):
        source = (Path(__file__).resolve().parents[1] / "crates/desktop-service/src/broker/admission.rs").read_text(encoding="utf-8")
        compiled = re.search(r"pub const RELEASE_KEY: &str = .*?=> \"([0-9a-f]{64})\",\n\};", source, re.DOTALL)
        self.assertIsNotNone(compiled)
        self.assertEqual(compiled.group(1), release.ANCHOR)

    def fixture(self, root, anchor=release.ANCHOR, version="1.2.3"):
        (root / "scripts").mkdir(parents=True)
        (root / "bin").mkdir()
        (root / "input").mkdir()
        (root / "input" / release.DISK_IMAGE).write_bytes(b"mac installer")
        fixture_sources = {}
        for name, (base, _) in release.VIDEO_SOURCES.items():
            path = root / "input" / name
            path.write_bytes(name.encode())
            fixture_sources[name] = (base, release.digest(path))
        self.enterContext(patch.object(release, "VIDEO_SOURCES", fixture_sources))
        installer = INSTALLER.read_text()
        installer = installer.replace(release.allowed_signer(release.ANCHOR), release.allowed_signer(anchor))
        installer = installer.replace(release.pem_public(release.ANCHOR), release.pem_public(anchor))
        (root / "scripts/install.sh").write_text(installer)
        (root / "bin/ae").write_bytes(FIXTURE_AE)
        (root / "bin/ae.exe").write_bytes(b"MZ Windows installer carrying Forge")
        (root / "bin/editor-aqua.exe").write_bytes(b"native fixture editor")
        release.attach(root / "bin/editor-aqua.exe", root / "bin/ae.exe", root / "bin/ae")
        (root / "bin/editor-aqua").write_bytes(b"mac fixture editor")
        for asset in release.MAC_ASSETS:
            (root / asset).parent.mkdir(parents=True, exist_ok=True)
            (root / asset).write_bytes(f"fixture {asset}".encode())
        app = release.bundle(root, root / "bin", root / "bin/ae", root / "bin", version)
        self.seal(app)
        (root / "bin/editor-aqua").write_bytes(b"linux fixture editor")
        release.attach(root / "bin/editor-aqua", root / "bin/ae")
        for crate in release.SBOMS:
            write_sbom(root, crate, version)
        for app, system, arch in release.EXPECTED:
            if app == "ae":
                self.record(root, system, arch)

    def record(self, root, system, arch):
        built = root / "built" / system
        built.mkdir(parents=True, exist_ok=True)
        forge = built / release.executable("forge", system)
        forge.write_bytes(f"forge for {system}".encode())
        for program, _ in release.DESKTOP_PROGRAMS:
            (built / release.executable(program, system)).write_bytes(f"{program} for {system}".encode())
        if system == "macos":
            with patch.object(release, "seal"):
                release.desktop_bundle(root, built, built, "1.2.3", "-", None, None)
        else:
            release.desktop_archive(built, built, system)
        release.record_programs(forge, built / release.DESKTOP_ARCHIVE, root / "input", system, arch)

    def seal(self, app):
        (app / release.SEAL).parent.mkdir(parents=True, exist_ok=True)
        (app / release.SEAL).write_text("fixture seal")

    def package_all(self, root, anchor=release.ANCHOR):
        self.fixture(root, anchor)
        for app, system, arch in release.EXPECTED:
            release.package(root / "bin", root / "input", app, system, arch)

    def signed_release(self, root):
        key, public = throwaway_key()
        self.package_all(root, public)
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
        evil = b"#!/bin/sh\necho evil > \"$ARTISAN_TEST_MARKER\"\n"
        text = (root / "dist/release.json").read_text()
        for entry in json.loads(text)["artifacts"]:
            if entry["app"] == "ae":
                (root / "dist" / entry["file"]).write_bytes(evil)
                text = text.replace(entry["sha256"], release.digest(root / "dist" / entry["file"]))
        (root / "dist/release.json").write_text(text)

    def test_packaging_assembly_and_signature_reject_corruption(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.package_all(root)
            key, public = throwaway_key()
            with self.assertRaisesRegex(ValueError, "trust anchor"):
                release.assemble(root, root / "input", root / "unpinned", "1.2.3", "a" * 40, public)
            release.assemble(root, root / "input", root / "dist", "1.2.3", "a" * 40, release.ANCHOR)
            manifest = json.loads((root / "dist/release.json").read_text())
            self.assertEqual(sorted(entry["file"] for entry in manifest["artifacts"]), ["Artisan-Editor-linux-x86_64", "Artisan-Editor-macos-aarch64.tar.gz", "Artisan-Editor-x86_64.exe", "ae-linux-x86_64", "ae-macos-aarch64", "ae-windows-x86_64.exe"])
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

    def test_a_signed_release_lists_the_forge_and_computer_programs_of_every_platform(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            _, public = self.signed_release(root)
            listed = release.verify(root / "dist", public, "a" * 40)["programs"]
            expected = {
                (app, system, hashlib.sha256(f"{app} for {system}".encode()).hexdigest())
                for app in ("forge", "artisan-computer")
                for system in ("linux", "macos", "windows")
            }
            self.assertEqual({(entry["app"], entry["os"], entry["sha256"]) for entry in listed}, expected)

    def test_a_release_without_every_program_is_not_assembled(self):
        for damage in (lambda path: path.unlink(), lambda path: path.write_text(json.dumps(json.loads(path.read_text()) * 2))):
            with tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                self.package_all(root)
                damage(root / "input/windows-x86_64.programs")
                with self.assertRaisesRegex(ValueError, "once for every platform"):
                    release.assemble(root, root / "input", root / "dist", "1.2.3", "a" * 40, release.ANCHOR)

    def test_a_release_lists_readable_names(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.package_all(root)
            release.assemble(root, root / "input", root / "dist", "1.2.3", "a" * 40, release.ANCHOR)
            listed = dict(line.rsplit("#", 1) for line in release.assets(root / "dist"))
            self.assertEqual(listed[str(root / "dist/Artisan-Editor-x86_64.exe")], "Artisan Editor for Windows (x86_64)")
            self.assertEqual(listed[str(root / "dist/ae-macos-aarch64")], "ae CLI for macOS (Apple Silicon)")
            self.assertEqual(listed[str(root / "dist/Artisan-Editor-macos-aarch64.dmg")], "Artisan Editor for macOS (Apple Silicon)")
            self.assertEqual(listed[str(root / "dist/Artisan-Editor-macos-aarch64.tar.gz")], "Artisan Editor update archive for macOS (Apple Silicon)")
            self.assertEqual(listed[str(root / "dist/ae-linux-x86_64")], "ae CLI for Linux (x86_64)")
            self.assertEqual(listed[str(root / "dist/editor-aqua.cdx.json")], "Software bill of materials for Artisan Editor (CycloneDX)")
            self.assertEqual(listed[str(root / "dist/Artisan-Editor-linux-x86_64")], "Artisan Editor for Linux (x86_64)")
            for path in listed:
                self.assertTrue(path.endswith((".sig", ".sshsig")) or Path(path).is_file(), path)

    def test_each_shipped_binary_has_an_sbom_for_the_release_that_the_signature_covers(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            key, public = throwaway_key()
            self.package_all(root, public)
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

    def test_both_decoder_sources_are_verified_and_shipped_with_every_release(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            _, public = self.signed_release(root)
            dist = root / "dist"
            assets = {line.rsplit("#", 1)[0] for line in release.assets(dist)}
            for archive in release.VIDEO_SOURCES:
                target = dist / archive
                self.assertIn(str(target), assets)
                self.assertEqual(target.read_bytes(), (root / "input" / archive).read_bytes())
                target.write_bytes(b"other version")
                with self.assertRaisesRegex(ValueError, "source checksum mismatch"):
                    release.verify(dist, public, "a" * 40)
                shutil.copyfile(root / "input" / archive, target)
                (root / "input" / archive).unlink()
                with self.assertRaisesRegex(ValueError, "expected one video source"):
                    release.assemble(root, root / "input", root / archive, "1.2.3", "a" * 40, public)
                shutil.copyfile(target, root / "input" / archive)

    def test_the_mac_installer_is_required_and_signed_separately_from_the_update(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            _, public = self.signed_release(root)
            (root / "input" / release.DISK_IMAGE).unlink()
            with self.assertRaisesRegex(ValueError, "one macOS disk image"):
                release.assemble(root, root / "input", root / "missing", "1.2.3", "a" * 40, public)
            (root / "dist" / release.DISK_IMAGE).write_bytes(b"changed installer")
            with self.assertRaisesRegex(ValueError, "disk image changed"):
                release.verify(root / "dist", public, "a" * 40)

    def test_a_standalone_windows_installer_must_be_present_and_signed(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            _, public = self.signed_release(root)
            manifest = release.verify(root / "dist", public, "a" * 40)
            windows = next(item for item in manifest["artifacts"] if item["app"] == "ae" and item["os"] == "windows")
            program = root / "dist" / windows["file"]
            self.assertEqual(program.suffix, ".exe")
            self.assertEqual(program.read_bytes(), (root / "bin/ae.exe").read_bytes())
            (root / "input" / (program.name + ".json")).unlink()
            with self.assertRaisesRegex(ValueError, "missing platform"):
                release.assemble(root, root / "input", root / "missing", "1.2.3", "a" * 40, public)
            program.write_bytes((root / "bin/ae").read_bytes())
            with self.assertRaisesRegex(ValueError, "artifact changed"):
                release.verify(root / "dist", public, "a" * 40)

    def test_linux_download_includes_the_update_binary_and_instructions_under_the_signature(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            _, public = self.signed_release(root)
            dist = root / "dist"
            manifest = release.verify(dist, public, "a" * 40)
            archive = dist / manifest["linux_installer"]["file"]
            self.assertIn(str(archive), {line.rsplit("#", 1)[0] for line in release.assets(dist)})
            update = dist / "Artisan-Editor-linux-x86_64"
            with tarfile.open(archive) as tar:
                tar.extractall(root / "extracted", filter="data")
            instructions, = (root / "extracted").rglob("INSTALL.txt")
            program = instructions.with_name("artisan-editor")
            self.assertTrue(os.access(program, os.X_OK))
            self.assertEqual(program.read_bytes(), update.read_bytes())
            self.assertIn(f"./{program.name}", instructions.read_text())
            update.chmod(0o644)
            self.assertEqual(release.linux_installer(dist), manifest["linux_installer"])
            archive.write_bytes(b"different archive")
            with self.assertRaisesRegex(ValueError, "Linux installer changed"):
                release.verify(dist, public, "a" * 40)

    def test_the_linux_editor_is_required_and_covered_by_the_release_signature(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            _, public = self.signed_release(root)
            metadata = root / "input/Artisan-Editor-linux-x86_64.json"
            entry = json.loads(metadata.read_text())
            metadata.unlink()
            with self.assertRaisesRegex(ValueError, "missing platform"):
                release.assemble(root, root / "input", root / "missing", "1.2.3", "a" * 40, public)
            program = root / "dist" / entry["file"]
            self.assertTrue(program.read_bytes().startswith(b"linux fixture editor"))
            program.write_bytes(b"changed program")
            with self.assertRaisesRegex(ValueError, "artifact changed"):
                release.verify(root / "dist", public, "a" * 40)

    def test_the_mac_editor_ships_as_a_signed_app_that_opens_the_editor(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.fixture(root, version="1.2.4")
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
                    "Artisan Editor.app/Contents/Resources/carried-programs",
                    "Artisan Editor.app/Contents/_CodeSignature/CodeResources",
                ])
                self.assertEqual({(member.uid, member.gid, member.uname) for member in members.values()}, {(0, 0, "")})
                program = members["Artisan Editor.app/Contents/MacOS/artisan-editor"]
                self.assertEqual(program.mode & 0o777, 0o755)
                self.assertEqual(tar.extractfile(program).read(), b"mac fixture editor")
                info = release.plistlib.loads(tar.extractfile("Artisan Editor.app/Contents/Info.plist").read())
            self.assertTrue(info["NSMicrophoneUsageDescription"].strip())
            self.assertEqual(info["CFBundleExecutable"], "artisan-editor")
            self.assertEqual(info["CFBundleIdentifier"], "com.artisanstreet.editor")
            self.assertEqual(info["CFBundleShortVersionString"], "1.2.4")
            self.assertEqual(info["CFBundleIconFile"], "artisan-editor")
            self.assertEqual(info["CFBundleURLTypes"][0]["CFBundleURLSchemes"], ["artisan"])

    def test_an_updated_remote_desktop_app_keeps_the_identity_that_people_gave_permissions_to(self):
        signer = 'certificate leaf = H"00112233445566778899aabbccddeeff00112233"'
        signed = {}
        for version in ("1.2.3", "1.2.4"):
            with tempfile.TemporaryDirectory() as temporary, patch.object(release, "run") as codesign:
                root = Path(temporary)
                for asset in release.MAC_ASSETS:
                    (root / asset).parent.mkdir(parents=True, exist_ok=True)
                    (root / asset).write_bytes(b"asset")
                (root / "bin").mkdir()
                for program, _ in release.DESKTOP_PROGRAMS:
                    (root / "bin" / program).write_bytes(version.encode())
                app = release.desktop_bundle(root, root / "bin", root / "out", version, "identity", signer, None)
                signed[version] = [
                    (Path(call.args[-1]).relative_to(root / "out"), next(word for word in call.args if word.startswith("=designated")))
                    for call in codesign.call_args_list if "--sign" in call.args
                ]
                self.assertEqual(release.plistlib.loads((app / "Contents/Info.plist").read_bytes())["CFBundleVersion"], version)
        self.assertEqual(signed["1.2.3"], signed["1.2.4"])
        last, requirement = signed["1.2.3"][-1]
        self.assertEqual(last, Path(release.DESKTOP_BUNDLE), "signing a program inside the app after the app would break its signature")
        self.assertEqual(requirement, f'=designated => identifier "st.artisan.desktop" and ({signer})')

    def test_the_editor_ships_only_with_the_ae_attached_after_it_was_built(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "editor-aqua.exe").write_bytes(b"editor")
            (root / "ae").write_bytes(b"ae program")
            (root / "linux-ae").write_bytes(b"linux ae program")
            with self.assertRaisesRegex(ValueError, "carries no ae"):
                release.package(root, root / "dist", "editor", "windows", "x86_64")
            release.attach(root / "editor-aqua.exe", root / "ae", root / "linux-ae")
            shipped = (root / "editor-aqua.exe").read_bytes()
            self.assertEqual(shipped[-16:], b"artisan-carried1")
            ae, linux_ae = (int.from_bytes(shipped[start:start + 8], "little") for start in (-32, -24))
            programs = shipped[len(b"editor"):-32]
            self.assertEqual(len(programs), ae + linux_ae)
            self.assertEqual(release.gzip.decompress(programs[:ae]), b"ae program")
            self.assertEqual(release.gzip.decompress(programs[ae:]), b"linux ae program")
            with self.assertRaisesRegex(ValueError, "already carries ae"):
                release.attach(root / "editor-aqua.exe", root / "ae")
            release.package(root, root / "dist", "editor", "windows", "x86_64")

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

    def test_versions_name_their_immutable_tag_and_order_releases(self):
        self.assertEqual(release.tag_for("1.2.3"), "v1.2.3")
        for version in ("1.2", "v1.2.3", "0.0.0-nightly.20261111220000+aaaaaaaaaaaa", "1.2.3/../evil"):
            with self.assertRaises(ValueError):
                release.tag_for(version)
        self.assertTrue(release.advances("1.2.3", None))
        self.assertTrue(release.advances("2.0.0", "1.9.9"))
        self.assertTrue(release.advances("1.10.0", "1.9.0"))
        self.assertFalse(release.advances("1.9.1", "2.0.0"))
        self.assertFalse(release.advances("2.0.0", "2.0.0"))

    def test_a_web_release_ships_every_file_the_hosted_page_loads(self):
        root = Path(__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as temporary:
            bundle = Path(temporary) / "bundle"
            bundle.mkdir()
            (bundle / "editor_aqua.js").write_text("export default async () => {};")
            (bundle / "editor_aqua_bg.wasm").write_bytes(b"\0asm")
            (bundle / "sw.js").write_text("self.skipWaiting();")
            output = Path(temporary) / "web"
            release.web(root, bundle, output, "1.2.4")
            manifest = json.loads((output / "editor-web.json").read_text())
            shipped = {entry["name"]: entry["sha256"] for entry in manifest["files"]}
            page = (root / "crates/editor-aqua/src/web/index.html").read_text()
            loaded = set(re.findall(r'"\./([^"/]+)"', page))
            self.assertTrue(loaded)
            self.assertNotRegex(page, r'import\(\s*"\./', "WebKit resolves this against the page address, not the versioned base")
            self.assertLessEqual(loaded | {"index.html", "sw.js", "editor_aqua_bg.wasm"}, set(shipped))
            for name, sha256 in shipped.items():
                self.assertEqual(hashlib.sha256((output / f"editor-web-{name}").read_bytes()).hexdigest(), sha256)
            with self.assertRaises(ValueError):
                release.web(root, bundle, output, "1.2.3/../evil")

    def test_version_stamp_updates_workspace_packages_only(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "crates/ae").mkdir(parents=True)
            (root / release.FORGE_VERSION).parent.mkdir(parents=True)
            (root / release.FORGE_VERSION).write_text('forge_version = "0.0.0"\nforge_commit = "unknown"\nforge_release = forge_version\n')
            (root / "crates/ae/Cargo.toml").write_text('[package]\nname = "ae"\nversion.workspace = true\n')
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/ae"]\n[workspace.package]\nversion = "0.0.0"\n')
            (root / "Cargo.lock").write_text('version = 4\n[[package]]\nname = "ae"\nversion = "0.0.0"\n[[package]]\nname = "dependency"\nversion = "1.0.0"\nsource = "registry"\n')
            release.stamp(root, "1.2.3")
            self.assertIn('version = "1.2.3"', (root / "Cargo.toml").read_text())
            self.assertIn('name = "ae"\nversion = "1.2.3"', (root / "Cargo.lock").read_text())
            self.assertIn('name = "dependency"\nversion = "1.0.0"', (root / "Cargo.lock").read_text())
            self.assertEqual((root / release.FORGE_VERSION).read_text(), 'forge_version = "1.2.3"\nforge_commit = "unknown"\nforge_release = forge_version\n')

    def test_the_released_forge_names_its_version_commit_and_platform(self):
        source = (Path(__file__).resolve().parents[1] / release.FORGE_VERSION).read_text(encoding="utf-8")
        named = release.renamed(source, {"forge_version": "1.2.3", "forge_commit": "a" * 40, "forge_target": "aarch64-apple-darwin"})
        assigned = dict(re.findall(r'(?m)^(\w+) *= "([^"]*)"$', named))
        self.assertEqual(assigned, {"forge_version": "1.2.3", "forge_commit": "a" * 40, "forge_target": "aarch64-apple-darwin"})
        with self.assertRaisesRegex(ValueError, "forge_target not found"):
            release.renamed('forge_version = "0.0.0"\n', {"forge_target": "aarch64-apple-darwin"})

    def test_forge_for_windows_opens_no_console_window(self):
        program = bytearray(512)
        struct.pack_into("<I", program, 0x3C, 128)
        program[128:132] = b"PE\0\0"
        struct.pack_into("<H", program, 128 + 92, 3)
        changed = release.windowless(bytes(program))
        self.assertEqual(struct.unpack_from("<H", changed, 128 + 92)[0], 2)
        self.assertEqual(changed[:220] + changed[222:], bytes(program[:220] + program[222:]))
        program[128:132] = b"NE\0\0"
        with self.assertRaisesRegex(ValueError, "not a Windows program"):
            release.windowless(bytes(program))

    def test_the_forge_sbom_describes_the_heron_program_in_the_release(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "crates/forge").mkdir(parents=True)
            (root / "out").mkdir()
            release.describe_forge(root, "1.2.3")
            release.bill(root, root / "out", "forge", "1.2.3")
            document = json.loads((root / "out/forge.cdx.json").read_text())
            known = {entry["bom-ref"] for entry in document["components"]}
            self.assertEqual(set(document["dependencies"][0]["dependsOn"]), known)
            self.assertIn(f"pkg:github/sandersonstabo/heron@{release.HERON_COMMIT}", known)


if __name__ == "__main__":
    unittest.main()
