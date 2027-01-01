import argparse
import base64
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import plistlib
import re
import secrets
import shutil
import struct
import subprocess
import tarfile
import tempfile
import tomllib

ANCHOR = "400a4b35cffdfa088227b9824176affb37b807fb26eb3c59b48ae56fbf5e4d8b"
SPKI = "302a300506032b6570032100"
NAMESPACE = "artisan-release"
EXPECTED = {("ae", "linux", "x86_64"), ("ae", "macos", "aarch64"), ("ae", "windows", "x86_64"), ("editor", "linux", "x86_64"), ("editor", "macos", "aarch64"), ("editor", "windows", "x86_64")}
SYSTEMS = {"linux": "Linux", "macos": "macOS", "windows": "Windows"}
CHIPS = {("macos", "aarch64"): "Apple Silicon"}
SBOMS = {"ae": "ae CLI", "forge": "Forge", "editor-aqua": "Artisan Editor"}
SUPPORT = {"install.sh": "Install script for Linux and macOS", "release.json.sig": "Release manifest signature", "release.json.sshsig": "Release manifest signature for ssh-keygen", "release.json": "Signed release manifest"}
HERON = "https://github.com/sandersonstabo/heron"
HERON_COMMIT = "d8d69b4fae7297ddc375fc104d056e49e20f96aa"
SQLITE = "3.50.4"
FORGES = {
    "linux": ("x86_64-unknown-linux-gnu", ("--target=linux-x86-64", "--features=avx2,bmi2")),
    "windows": ("x86_64-pc-windows-msvc", ("--target=windows-x86-64", "--features=avx2,bmi2")),
    "macos": ("aarch64-apple-darwin", ("--target=mac-arm64",)),
}
FORGE_VERSION = Path("heron/src/version.heron")
WINDOWS_GUI = 2
STABLE = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
LATEST = "releases/latest/download/release.json"
NOTES_LIMIT = 125000
DISK_IMAGE = "Artisan-Editor-macos-aarch64.dmg"
LINUX_INSTALLER = "Artisan-Editor-linux-x86_64.tar.gz"
LINUX_FOLDER = "Artisan-Editor-linux-x86_64"
LINUX_STEPS = b"""Install Artisan Editor on Linux

Use a Wayland desktop on an x86-64-v3 computer (Intel or AMD with AVX2).
Extract the entire archive into a folder where you can run programs.

Open a terminal in the extracted folder and run

    ./artisan-editor

Choose where to install Artisan Editor and Forge, then follow the prompts.
Use your regular account. If the file manager removed the executable bit,
run chmod +x artisan-editor first.

To install from a terminal without opening the setup window, run

    ./artisan-editor --install --yes
"""
BUNDLE = "Artisan Editor.app"
EXECUTABLE = "artisan-editor"
IDENTIFIER = "com.artisanstreet.editor"
ICON = "artisan-editor"
DESKTOP_BUNDLE = "Artisan Remote Desktop.app"
DESKTOP_ARCHIVE = "desktop.tar"
DESKTOP_IDENTIFIER = "st.artisan.desktop"
DESKTOP_PROGRAMS = (
    ("artisan-computer", "st.artisan.desktop.computer"),
    ("artisan-desktop-service", "st.artisan.desktop.service"),
    ("artisan-desktop-helper", DESKTOP_IDENTIFIER),
)
MAC_ASSETS = ("crates/editor-assets/app/macos/artisan-editor.icns", "crates/editor-assets/app/macos/Assets.car")
PROGRAMS = ("forge", "artisan-computer")
PROGRAM_RECORD = "programs"
SEAL = "Contents/_CodeSignature/CodeResources"
CARRIED = "Contents/Resources/carried-programs"
CARRIED_MARK = b"artisan-carried1"
FFMPEG = "ffmpeg-9.1.tar.xz"
DAV1D = "dav1d-1.5.5.tar.xz"
VIDEO_SOURCES = {
    FFMPEG: ("https://ffmpeg.org/releases/", "1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433"),
    DAV1D: ("https://download.videolan.org/pub/videolan/dav1d/1.5.5/", "ca96b1d0ba3f01f55de7231d775892b64994ba061aaeeaaa4f662a390b3abf9e"),
}
VIDEO_CONFIGURATION = (
    "--disable-autodetect", "--disable-everything", "--disable-doc", "--disable-debug", "--disable-network",
    "--disable-devices", "--disable-ffplay", "--disable-avdevice", "--disable-shared", "--enable-static",
    "--disable-symver", "--enable-small", "--enable-ffmpeg", "--enable-ffprobe", "--enable-protocol=fd,pipe",
    "--enable-demuxer=mov,matroska,avi,ogg", "--enable-libdav1d", "--pkg-config=pkg-config", "--pkg-config-flags=--static",
    "--enable-parser=h263,h264,hevc,vp8,vp9,mpeg4video,mpegvideo,av1,mjpeg,mpegaudio,aac,opus,vorbis",
    "--enable-decoder=h263,h264,hevc,mpeg4,vp8,vp9,libdav1d,theora,prores,mjpeg,mpeg1video,mpeg2video,"
    "msmpeg4v3,dvvideo,rawvideo,aac,mp3,opus,vorbis,alac,flac,pcm_s16le,pcm_s24le,pcm_f32le",
    "--enable-encoder=rawvideo", "--enable-muxer=rawvideo,matroska",
    "--enable-filter=scale,trim,tpad,format,transpose,hflip,vflip,rotate,null,aresample,atrim",
    "--enable-bsf=aac_adtstoasc,vp9_superframe,extract_extradata",
)


def filename(app, system, arch):
    if app == "ae":
        suffix = ".exe" if system == "windows" else ""
        return f"ae-{system}-{arch}{suffix}"
    if system == "linux":
        return f"Artisan-Editor-linux-{arch}"
    if system == "macos":
        return f"Artisan-Editor-macos-{arch}.tar.gz"
    return f"Artisan-Editor-{arch}.exe"


def label(app, system, arch):
    if app == "editor" and system == "macos":
        return "Artisan Editor update archive for macOS (Apple Silicon)"
    product = "Artisan Editor" if app == "editor" else "ae CLI"
    return f"{product} for {SYSTEMS[system]} ({CHIPS.get((system, arch), arch)})"


def run(*args, **kwargs):
    return subprocess.check_output(args, text=True, **kwargs).strip()


def ssh_string(data):
    return len(data).to_bytes(4, "big") + data


def ssh_public(anchor):
    return ssh_string(b"ssh-ed25519") + ssh_string(bytes.fromhex(anchor))


def allowed_signer(anchor):
    return f"{NAMESPACE} ssh-ed25519 {base64.b64encode(ssh_public(anchor)).decode()}"


def pem_public(anchor):
    return base64.b64encode(bytes.fromhex(SPKI + anchor)).decode()


def sshsig_message(manifest):
    return b"SSHSIG" + ssh_string(NAMESPACE.encode()) + ssh_string(b"") + ssh_string(b"sha512") + ssh_string(hashlib.sha512(manifest).digest())


def sshsig_armor(anchor, signature):
    blob = b"SSHSIG" + (1).to_bytes(4, "big") + ssh_string(ssh_public(anchor)) + ssh_string(NAMESPACE.encode()) + ssh_string(b"") + ssh_string(b"sha512") + ssh_string(ssh_string(b"ssh-ed25519") + ssh_string(signature))
    text = base64.b64encode(blob).decode()
    lines = [text[index:index + 70] for index in range(0, len(text), 70)]
    return "-----BEGIN SSH SIGNATURE-----\n" + "\n".join(lines) + "\n-----END SSH SIGNATURE-----\n"


def tag_for(version):
    if STABLE.fullmatch(version):
        return "v" + version
    raise ValueError(f"no release tag for version {version!r}")


def precedence(version):
    if STABLE.fullmatch(version):
        return tuple(int(part) for part in version.split("."))
    raise ValueError(f"unordered release version {version!r}")


def advances(candidate, current):
    return current is None or precedence(candidate) > precedence(current)


def public_key(value):
    value = value.strip().lower()
    if value.startswith(SPKI):
        value = value[24:]
    if value != ANCHOR:
        raise ValueError("release public key does not match the compiled trust anchor")
    return value


def workspace_version(root):
    version = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    if not STABLE.fullmatch(version):
        raise ValueError(f"workspace version {version!r} is not MAJOR.MINOR.PATCH")
    return version


def due(version, published):
    if version == "0.0.0":
        return None
    tag = tag_for(version)
    if tag in published:
        return None
    released = [name[1:] for name in published if re.fullmatch(r"v" + STABLE.pattern, name)]
    greatest = max(released, key=precedence, default=None)
    if not advances(version, greatest):
        raise ValueError(f"version {version} must be greater than the latest release {greatest}")
    return tag


def plan(root, repository):
    version = workspace_version(root)
    listed = run("gh", "release", "list", "--repo", repository, "--limit", "1000", "--json", "tagName,isDraft", "--jq", ".[] | select(.isDraft | not) | .tagName")
    tag = due(version, set(listed.split()))
    return f"version={version}\ntag={tag or ''}\nskip={str(tag is None).lower()}"


def previous_release(listed, tag):
    return next((name for name in listed if name.startswith("v") and name != tag), None)


def changelog(commits):
    lines = []
    used = 0
    for index, (sha, subject) in enumerate(commits):
        line = f"- {subject} {sha}"
        if used + len(line) + 1 > NOTES_LIMIT - 100:
            lines.append(f"- and {len(commits) - index} earlier commits")
            break
        lines.append(line)
        used += len(line) + 1
    return "\n".join(lines)


def release_notes(repository, tag, sha):
    listed = run("gh", "release", "list", "--repo", repository, "--limit", "1000", "--json", "tagName,isDraft", "--jq", ".[] | select(.isDraft | not) | .tagName")
    previous = previous_release(listed.split(), tag)
    log = run("git", "log", "--no-merges", "--format=%H%x1f%s", f"{previous}..{sha}" if previous else sha)
    return changelog([tuple(line.split("\x1f", 1)) for line in log.splitlines()])


def renamed(source, names):
    for name, value in names.items():
        source, count = re.subn(rf'(?m)^({name} *= ")[^"]*("$)', lambda match: match[1] + value + match[2], source)
        if count != 1:
            raise ValueError(f"{name} not found in the Heron Forge")
    return source


def stamp(root, version):
    workspace_path = root / "Cargo.toml"
    workspace = workspace_path.read_text(encoding="utf-8")
    parsed = tomllib.loads(workspace)
    members = {tomllib.loads((root / member / "Cargo.toml").read_text(encoding="utf-8"))["package"]["name"] for member in parsed["workspace"]["members"]}
    workspace, count = re.subn(r'(?m)^(version = ")[^"]+("$)', lambda match: match[1] + version + match[2], workspace, count=1)
    if count != 1:
        raise ValueError("workspace version not found")
    lock_path = root / "Cargo.lock"
    blocks = lock_path.read_text(encoding="utf-8").split("[[package]]")
    for index, block in enumerate(blocks[1:], 1):
        record = tomllib.loads(block)
        if record["name"] in members and "source" not in record:
            blocks[index] = re.sub(r'(?m)^(version = ")[^"]+("$)', lambda match: match[1] + version + match[2], block, count=1)
    forge_path = root / FORGE_VERSION
    forge = renamed(forge_path.read_text(encoding="utf-8"), {"forge_version": version})
    workspace_path.write_text(workspace, encoding="utf-8")
    lock_path.write_text("[[package]]".join(blocks), encoding="utf-8")
    forge_path.write_text(forge, encoding="utf-8")


def build_heron(folder):
    subprocess.run(["git", "init", "--quiet", str(folder)], check=True)
    subprocess.run(["git", "fetch", "--quiet", "--depth", "1", HERON, HERON_COMMIT], cwd=folder, check=True)
    subprocess.run(["git", "checkout", "--quiet", HERON_COMMIT], cwd=folder, check=True)
    for made in ("src/build", "build"):
        (folder / made).mkdir(parents=True, exist_ok=True)
    options = ("--features=x86-64", "--profile=release")
    subprocess.run(["bootstrap/heron", "run", *options, "src/library/make.heron", "src/build/sources", "src/build/checked"], cwd=folder, check=True)
    subprocess.run(["bootstrap/heron", "build", *options, "src/main.heron", "build/heron"], cwd=folder, check=True)
    return folder / "build/heron"


def windowless(program):
    content = bytearray(program)
    header = struct.unpack_from("<I", content, 0x3C)[0]
    if content[header:header + 4] != b"PE\0\0":
        raise ValueError("Forge for Windows is not a Windows program")
    struct.pack_into("<H", content, header + 92, WINDOWS_GUI)
    return bytes(content)


def build_forges(root, output, version, commit):
    output = output.resolve()
    with tempfile.TemporaryDirectory() as temporary:
        heron = build_heron(Path(temporary) / "heron")
        sources = Path(temporary) / "forge"
        shutil.copytree(root / "heron/src", sources / "src")
        stamped = sources / FORGE_VERSION.relative_to("heron")
        for system, (target, options) in FORGES.items():
            stamped.write_text(renamed(stamped.read_text(encoding="utf-8"), {"forge_version": version, "forge_commit": commit, "forge_target": target}), encoding="utf-8")
            forge = output / system / executable("forge", system)
            forge.parent.mkdir(parents=True, exist_ok=True)
            subprocess.run([str(heron), "build", "--profile=release", *options, "src/forge.heron", str(forge)], cwd=sources, check=True)
            if system == "windows":
                forge.write_bytes(windowless(forge.read_bytes()))


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def video_source(directory, name):
    path = directory / name
    if digest(path) != VIDEO_SOURCES[name][1]:
        raise ValueError(f"video source checksum mismatch for {name}")
    return path


def build_decoder(sources, output, system):
    sources.mkdir(parents=True, exist_ok=True)
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        for name, (base, _) in VIDEO_SOURCES.items():
            if not (sources / name).is_file():
                run("curl", "--fail", "--show-error", "--silent", "--location", "--proto", "=https", "--retry", "3",
                    "--max-time", "180", "--output", str(sources / name), base + name)
            with tarfile.open(video_source(sources, name), "r:xz") as archive:
                archive.extractall(root, filter="data")
        dav1d = root / DAV1D.removesuffix(".tar.xz")
        ffmpeg = root / FFMPEG.removesuffix(".tar.xz")
        prefix = root / "static"
        cross = []
        options = []
        suffix = ""
        if system == "windows":
            cross = ["--cross-file", str(dav1d / "package/crossfiles/x86_64-w64-mingw32.meson")]
            options = ["--target-os=mingw32", "--arch=x86_64", "--cross-prefix=x86_64-w64-mingw32-", "--extra-ldflags=-static"]
            suffix = ".exe"
        jobs = str(min(os.cpu_count() or 1, 8))
        run("meson", "setup", "build", "--buildtype=release", "--default-library=static", "--wrap-mode=nodownload",
            "--prefix", str(prefix), "--libdir=lib", "-Denable_tools=false", "-Denable_tests=false", "-Denable_docs=false",
            *cross, cwd=dav1d)
        run("ninja", "-C", "build", "-j", jobs, "install", cwd=dav1d)
        build_env = os.environ | {"PKG_CONFIG_LIBDIR": str(prefix / "lib/pkgconfig"), "PKG_CONFIG_PATH": ""}
        config = run("./configure", *VIDEO_CONFIGURATION, *options, cwd=ffmpeg, env=build_env)
        if "License: LGPL version 2.1 or later" not in config.splitlines():
            raise ValueError("unexpected FFmpeg licence configuration")
        tools = [name + suffix for name in ("ffmpeg", "ffprobe")]
        run("make", "-j", jobs, *tools, cwd=ffmpeg, env=build_env)
        for tool in tools:
            program = output / tool
            shutil.copy2(ffmpeg / tool, program)
            if system == "macos":
                run("codesign", "--force", "--sign", "-", "--timestamp=none", str(program))
                run("codesign", "--verify", "--strict", str(program))
            if system != "windows":
                run(str(program.resolve()), "-version")


def bundle_fields(name, executable, identifier, version, minimum_system):
    return {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleDisplayName": name,
        "CFBundleExecutable": executable,
        "CFBundleIconFile": ICON,
        "CFBundleIconName": ICON,
        "CFBundleIdentifier": identifier,
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleName": name,
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "LSMinimumSystemVersion": minimum_system,
        "NSHighResolutionCapable": True,
    }


def info_plist(version):
    return plistlib.dumps({
        **bundle_fields("Artisan Editor", EXECUTABLE, IDENTIFIER, version, "14.0"),
        "CFBundleURLTypes": [{"CFBundleURLName": "Artisan link", "CFBundleURLSchemes": ["artisan"]}],
        "LSApplicationCategoryType": "public.app-category.developer-tools",
        "NSAudioCaptureUsageDescription": "Groove follows audio playing on this Mac to animate your Daemon avatar.",
        "NSMicrophoneUsageDescription": "Artisan Editor transcribes speech on this Mac when you test your microphone or dictate a message.",
        "NSSupportsAutomaticGraphicsSwitching": True,
    })


def desktop_plist(version):
    return plistlib.dumps({
        **bundle_fields("Artisan Remote Desktop", DESKTOP_PROGRAMS[-1][0], DESKTOP_IDENTIFIER, version, "15.0"),
        "LSUIElement": True,
        "NSPasteboardUsageDescription": "Artisan shares the clipboard with the people you let control this Mac.",
    })


def open_certificate(keychain, certificate, password):
    guard = secrets.token_hex(32)
    security = lambda *arguments: run("security", *arguments)
    security("create-keychain", "-p", guard, str(keychain))
    security("set-keychain-settings", "-lut", "21600", str(keychain))
    security("unlock-keychain", "-p", guard, str(keychain))
    with tempfile.TemporaryDirectory() as folder:
        carried = Path(folder) / "certificate.p12"
        carried.touch(mode=0o600)
        carried.write_bytes(base64.b64decode(certificate))
        security("import", str(carried), "-k", str(keychain), "-P", password, "-T", "/usr/bin/codesign")
    security("set-key-partition-list", "-S", "apple-tool:,apple:,codesign:", "-s", "-k", guard, str(keychain))
    searched = [line.strip().strip('"') for line in security("list-keychains", "-d", "user").splitlines()]
    security("list-keychains", "-d", "user", "-s", str(keychain), *searched)
    identities = set(re.findall(r"\b[0-9A-F]{40}\b", security("find-identity", "-p", "codesigning", str(keychain))))
    if len(identities) != 1:
        raise ValueError(f"the signing certificate must hold exactly one code signing identity, not {len(identities)}")
    return identities.pop()


def seal(path, identifier, identity, signer, entitlements=None):
    arguments = ["codesign", "--force", "--sign", identity, "--identifier", identifier, "--options", "runtime"]
    requirement = f'identifier "{identifier}" and ({signer})' if signer else f'identifier "{identifier}"'
    if signer:
        arguments += ["--requirements", f"=designated => {requirement}"]
    if signer and "anchor apple" in signer:
        arguments += ["--timestamp"]
    else:
        arguments += ["--timestamp=none"]
    if entitlements:
        arguments += ["--entitlements", str(entitlements)]
    run(*arguments, str(path))
    run("codesign", "--verify", "--strict", "--deep", f"-R={requirement}", str(path))


def desktop_bundle(root, binaries, output, version, identity, signer, entitlements):
    app = output / DESKTOP_BUNDLE
    if app.exists():
        shutil.rmtree(app)
    contents = app / "Contents"
    for folder in ("MacOS", "Resources"):
        (contents / folder).mkdir(parents=True)
    (contents / "Info.plist").write_bytes(desktop_plist(version))
    for asset in MAC_ASSETS:
        shutil.copyfile(root / asset, contents / "Resources" / Path(asset).name)
    for program, _ in DESKTOP_PROGRAMS:
        shutil.copyfile(binaries / program, contents / "MacOS" / program)
        (contents / "MacOS" / program).chmod(0o755)
    for program, identifier in DESKTOP_PROGRAMS[:-1]:
        seal(contents / "MacOS" / program, identifier, identity, signer)
    seal(app, DESKTOP_IDENTIFIER, identity, signer, entitlements)
    with tarfile.open(output / DESKTOP_ARCHIVE, "w") as tar:
        tar.add(app, arcname=DESKTOP_BUNDLE, filter=owned_by_nobody)
    return app


def executable(name, system):
    return f"{name}.exe" if system == "windows" else name


def desktop_archive(binaries, output, system):
    output.mkdir(parents=True, exist_ok=True)
    with tarfile.open(output / DESKTOP_ARCHIVE, "w") as tar:
        for program, _ in DESKTOP_PROGRAMS:
            name = executable(program, system)
            source = binaries / name
            entry = owned_by_nobody(tarfile.TarInfo(name))
            entry.size = source.stat().st_size
            entry.mode = 0o755
            with source.open("rb") as content:
                tar.addfile(entry, content)


def computer_path(system):
    program = executable("artisan-computer", system)
    return f"{DESKTOP_BUNDLE}/Contents/MacOS/{program}" if system == "macos" else program


def record_programs(forge, desktop, output, system, arch):
    if ("ae", system, arch) not in EXPECTED:
        raise ValueError("unsupported release platform")
    with tarfile.open(desktop) as tar:
        computer = hashlib.sha256(tar.extractfile(computer_path(system)).read()).hexdigest()
    hashes = {"forge": digest(forge), "artisan-computer": computer}
    output.mkdir(parents=True, exist_ok=True)
    entries = [{"app": app, "os": system, "arch": arch, "sha256": hashes[app]} for app in PROGRAMS]
    (output / f"{system}-{arch}.{PROGRAM_RECORD}").write_text(json.dumps(entries), encoding="utf-8")


def check_programs(entries):
    expected = {(app, system, arch) for app in PROGRAMS for carrier, system, arch in EXPECTED if carrier == "ae"}
    found = [(entry["app"], entry["os"], entry["arch"]) for entry in entries]
    if len(found) != len(expected) or set(found) != expected:
        raise ValueError("release does not list Forge and artisan-computer once for every platform")
    if any(not re.fullmatch(r"[0-9a-f]{64}", entry["sha256"]) for entry in entries):
        raise ValueError("a listed program has no SHA-256")
    return entries


def carried(ae, linux_ae=None):
    programs = [gzip.compress(ae.read_bytes(), mtime=0), gzip.compress(linux_ae.read_bytes(), mtime=0) if linux_ae else b""]
    return b"".join(programs) + b"".join(len(program).to_bytes(8, "little") for program in programs) + CARRIED_MARK


def attach(editor, ae, linux_ae=None):
    if editor.read_bytes().endswith(CARRIED_MARK):
        raise ValueError(f"{editor} already carries ae")
    with editor.open("ab") as program:
        program.write(carried(ae, linux_ae))


def bundle(root, binaries, ae, output, version):
    app = output / BUNDLE
    if app.exists():
        shutil.rmtree(app)
    contents = app / "Contents"
    for folder in ("MacOS", "Resources"):
        (contents / folder).mkdir(parents=True)
    (contents / "Info.plist").write_bytes(info_plist(version))
    shutil.copyfile(binaries / "editor-aqua", contents / "MacOS" / EXECUTABLE)
    (contents / "MacOS" / EXECUTABLE).chmod(0o755)
    (app / CARRIED).write_bytes(carried(ae))
    for asset in MAC_ASSETS:
        shutil.copyfile(root / asset, contents / "Resources" / Path(asset).name)
    return app


def owned_by_nobody(member):
    member.uid = member.gid = 0
    member.uname = member.gname = ""
    return member


def archive(app, path):
    if not (app / "Contents/MacOS" / EXECUTABLE).is_file():
        raise ValueError(f"{app} has no {EXECUTABLE} to run")
    if not (app / SEAL).is_file():
        raise ValueError(f"{app} is not signed; run codesign on it first")
    if not (app / CARRIED).is_file():
        raise ValueError(f"{app} carries no ae to install")
    with tarfile.open(path, "w:gz") as tar:
        tar.add(app, arcname=BUNDLE, filter=owned_by_nobody)


def linux_installer(output):
    editor = output / filename("editor", "linux", "x86_64")
    target = output / LINUX_INSTALLER
    with target.open("wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w") as tar:
            program = tarfile.TarInfo(f"{LINUX_FOLDER}/{EXECUTABLE}")
            program.size = editor.stat().st_size
            program.mode = 0o755
            with editor.open("rb") as source:
                tar.addfile(program, source)
            instructions = tarfile.TarInfo(f"{LINUX_FOLDER}/INSTALL.txt")
            instructions.size = len(LINUX_STEPS)
            tar.addfile(instructions, io.BytesIO(LINUX_STEPS))
    return {"file": LINUX_INSTALLER, "sha256": digest(target)}


def package(binaries, output, app, system, arch):
    if (app, system, arch) not in EXPECTED:
        raise ValueError("unsupported release artifact")
    output.mkdir(parents=True, exist_ok=True)
    name = filename(app, system, arch)
    if app == "editor" and system == "macos":
        archive(binaries / BUNDLE, output / name)
    else:
        binary = "editor-aqua" if app == "editor" else app
        binary += ".exe" if system == "windows" else ""
        if app == "editor" and not (binaries / binary).read_bytes().endswith(CARRIED_MARK):
            raise ValueError(f"{binary} carries no ae to install")
        shutil.copyfile(binaries / binary, output / name)
        (output / name).chmod(0o755)
    entry = {"app": app, "os": system, "arch": arch, "file": name, "sha256": digest(output / name)}
    (output / f"{name}.json").write_text(json.dumps(entry), encoding="utf-8")
    return entry


def describe_forge(root, version):
    used = [
        {"type": "library", "name": "heron", "version": HERON_COMMIT, "purl": f"pkg:github/sandersonstabo/heron@{HERON_COMMIT}", "licenses": [{"license": {"id": "Apache-2.0"}}]},
        {"type": "library", "name": "sqlite", "version": SQLITE, "purl": f"pkg:generic/sqlite@{SQLITE}", "licenses": [{"license": {"id": "blessing"}}]},
        {"type": "library", "name": "musl", "purl": "pkg:generic/musl", "licenses": [{"license": {"id": "MIT"}}]},
    ]
    document = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {"component": {"type": "application", "bom-ref": "forge", "name": "forge", "version": version}},
        "components": [{"bom-ref": entry["purl"], **entry} for entry in used],
        "dependencies": [{"ref": "forge", "dependsOn": [entry["purl"] for entry in used]}],
    }
    path = root / "crates/forge/forge.cdx.json"
    path.write_text(json.dumps(document, indent=2), encoding="utf-8")


def bill(root, output, crate, version):
    path = root / "crates" / crate / f"{crate}.cdx.json"
    if not path.is_file():
        raise ValueError(f"no SBOM for {crate}; run cargo cyclonedx first")
    document = json.loads(path.read_text(encoding="utf-8"))
    component = document.get("metadata", {}).get("component", {})
    if document.get("bomFormat") != "CycloneDX" or component.get("name") != crate or component.get("version") != version:
        raise ValueError(f"the {crate} SBOM does not describe {crate} {version}")
    name = f"{crate}.cdx.json"
    shutil.copyfile(path, output / name)
    return {"sbom": crate, "file": name, "sha256": digest(output / name)}


def assemble(root, source, output, version, sha, anchor):
    tag_for(version)
    entries = []
    seen = set()
    output.mkdir(parents=True, exist_ok=False)
    for metadata in sorted(source.rglob("*.json")):
        entry = json.loads(metadata.read_text(encoding="utf-8"))
        identity = (entry["app"], entry["os"], entry["arch"])
        if identity not in EXPECTED or identity in seen:
            raise ValueError("duplicate or unexpected release artifact")
        if entry["file"] != filename(*identity):
            raise ValueError("artifact name does not match the release")
        artifact = metadata.parent / entry["file"]
        if digest(artifact) != entry["sha256"]:
            raise ValueError("artifact checksum mismatch")
        shutil.copyfile(artifact, output / entry["file"])
        seen.add(identity)
        entries.append(entry)
    if not EXPECTED <= seen:
        raise ValueError("release is missing platform artifacts")
    video = []
    for name, (_, checksum) in VIDEO_SOURCES.items():
        matches = list(source.rglob(name))
        if len(matches) != 1:
            raise ValueError(f"expected one video source archive for {name}")
        shutil.copyfile(video_source(matches[0].parent, name), output / name)
        video.append({"file": name, "sha256": checksum})
    video_sources = json.dumps(video, separators=(",", ":"))
    images = list(source.rglob(DISK_IMAGE))
    if len(images) != 1:
        raise ValueError("expected one macOS disk image")
    shutil.copyfile(images[0], output / DISK_IMAGE)
    installer_image = json.dumps({"file": DISK_IMAGE, "sha256": digest(output / DISK_IMAGE)}, separators=(",", ":"))
    linux = json.dumps(linux_installer(output), separators=(",", ":"))
    bills = [bill(root, output, crate, version) for crate in SBOMS]
    records = [json.loads(record.read_text(encoding="utf-8")) for record in sorted(source.rglob(f"*.{PROGRAM_RECORD}"))]
    programs = json.dumps(check_programs([entry for record in records for entry in record]), separators=(",", ":"))
    lines = ",\n".join(json.dumps(entry, separators=(",", ":")) for entry in entries)
    sboms = ",\n".join(json.dumps(entry, separators=(",", ":")) for entry in bills)
    (output / "release.json").write_text(f'{{"version":"{version}","commit":"{sha}","video_sources":{video_sources},"macos_installer":{installer_image},"linux_installer":{linux},"programs":{programs},"artifacts":[\n{lines}\n],"sboms":[\n{sboms}\n]}}\n', encoding="utf-8")
    installer = (root / "scripts/install.sh").read_text(encoding="utf-8")
    if LATEST not in installer:
        raise ValueError("install.sh does not name the release feed")
    if f"signer='{allowed_signer(anchor)}'" not in installer or f"public_key='{pem_public(anchor)}'" not in installer:
        raise ValueError("install.sh does not pin the release trust anchor")
    (output / "install.sh").write_text(installer, encoding="utf-8")


WEB_SHELL = {
    "index.html": "crates/editor-aqua/src/web/index.html",
    "spline-sans-400.ttf": "crates/editor-assets/fonts/spline-sans-400.ttf",
    "favicon.ico": "crates/editor-assets/app/artisan-editor.ico",
}
WEB_BUNDLE = ("editor_aqua.js", "editor_aqua_bg.wasm", "sw.js")


def web(root, bundle, output, version):
    tag_for(version)
    sources = {name: root / path for name, path in WEB_SHELL.items()} | {name: bundle / name for name in WEB_BUNDLE}
    output.mkdir(parents=True, exist_ok=True)
    files = []
    for name, source in sorted(sources.items()):
        shutil.copyfile(source, output / f"editor-web-{name}")
        files.append({"name": name, "sha256": digest(source)})
    (output / "editor-web.json").write_text(json.dumps({"version": version, "files": files}, indent=2) + "\n", encoding="utf-8")


def assets(output):
    manifest_data = json.loads((output / "release.json").read_text(encoding="utf-8"))
    labelled = [(entry["file"], label(entry["app"], entry["os"], entry["arch"])) for entry in manifest_data["artifacts"]]
    labelled.insert(0, (LINUX_INSTALLER, "Artisan Editor and installation instructions for Linux (x86_64)"))
    labelled += [(entry["file"], f"Video decoder source ({entry['file']})") for entry in manifest_data["video_sources"]]
    labelled.insert(0, (DISK_IMAGE, "Artisan Editor for macOS (Apple Silicon)"))
    labelled += [(entry["file"], f"Software bill of materials for {SBOMS[entry['sbom']]} (CycloneDX)") for entry in manifest_data["sboms"]]
    return [f"{output / name}#{text}" for name, text in labelled + list(SUPPORT.items())]


def validate(output, sha=None):
    manifest_data = json.loads((output / "release.json").read_text(encoding="utf-8"))
    seen = set()
    for entry in manifest_data["artifacts"]:
        identity = (entry["app"], entry["os"], entry["arch"])
        if identity not in EXPECTED or identity in seen or entry["file"] != filename(*identity):
            raise ValueError("invalid signed artifact set")
        if digest(output / entry["file"]) != entry["sha256"]:
            raise ValueError("artifact changed before signing")
        seen.add(identity)
    if not EXPECTED <= seen:
        raise ValueError("signed release is incomplete")
    expected_sources = [{"file": name, "sha256": checksum} for name, (_, checksum) in VIDEO_SOURCES.items()]
    if manifest_data.get("video_sources") != expected_sources:
        raise ValueError("signed video sources do not match the decoder build")
    for name in VIDEO_SOURCES:
        video_source(output, name)
    if manifest_data.get("macos_installer") != {"file": DISK_IMAGE, "sha256": digest(output / DISK_IMAGE)}:
        raise ValueError("macOS disk image changed before signing")
    if manifest_data.get("linux_installer") != {"file": LINUX_INSTALLER, "sha256": digest(output / LINUX_INSTALLER)}:
        raise ValueError("Linux installer changed before signing")
    bills = manifest_data.get("sboms", [])
    if sorted(entry["sbom"] for entry in bills) != sorted(SBOMS) or any(entry["file"] != f"{entry['sbom']}.cdx.json" for entry in bills):
        raise ValueError("signed release does not carry one SBOM per shipped binary")
    if any(digest(output / entry["file"]) != entry["sha256"] for entry in bills):
        raise ValueError("SBOM changed before signing")
    check_programs(manifest_data.get("programs", []))
    if sha is not None and manifest_data.get("commit") != sha:
        raise ValueError("manifest commit differs from the release SHA")
    return manifest_data


def verify(output, expected, sha):
    manifest = output / "release.json"
    with tempfile.TemporaryDirectory() as temporary, manifest.open("rb") as signed:
        directory = Path(temporary)
        (directory / "public.der").write_bytes(bytes.fromhex(SPKI + expected))
        (directory / "signers").write_text(allowed_signer(expected) + "\n", encoding="utf-8")
        try:
            (directory / "signature").write_bytes(base64.b64decode((output / "release.json.sig").read_bytes(), validate=True))
            run("openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER", "-inkey", str(directory / "public.der"), "-in", str(manifest), "-sigfile", str(directory / "signature"), stderr=subprocess.DEVNULL)
            run("ssh-keygen", "-Y", "verify", "-f", str(directory / "signers"), "-I", NAMESPACE, "-n", NAMESPACE, "-s", str(output / "release.json.sshsig"), stdin=signed, stderr=subprocess.DEVNULL)
        except (subprocess.CalledProcessError, ValueError) as error:
            raise ValueError("release.json is not signed by the release key") from error
    return validate(output, sha)


def sign(output, pem, expected):
    validate(output)
    with tempfile.TemporaryDirectory() as temporary:
        directory = Path(temporary)
        key = directory / "key.pem"
        key.write_text(pem, encoding="utf-8")
        key.chmod(0o600)
        public = subprocess.check_output(["openssl", "pkey", "-in", str(key), "-pubout", "-outform", "DER"])
        if public != bytes.fromhex(SPKI + expected):
            raise ValueError("signing key does not match the release trust anchor")
        manifest = output / "release.json"
        message = directory / "sshsig-message"
        message.write_bytes(sshsig_message(manifest.read_bytes()))
        signature = directory / "signature"
        sshsig = directory / "sshsig"
        run("openssl", "pkeyutl", "-sign", "-rawin", "-inkey", str(key), "-in", str(manifest), "-out", str(signature))
        run("openssl", "pkeyutl", "-sign", "-rawin", "-inkey", str(key), "-in", str(message), "-out", str(sshsig))
        (output / "release.json.sig").write_bytes(base64.b64encode(signature.read_bytes()))
        (output / "release.json.sshsig").write_text(sshsig_armor(expected, sshsig.read_bytes()), encoding="utf-8")
    verify(output, expected, None)


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    key = commands.add_parser("key")
    key.add_argument("--value", default=os.environ.get("ARTISAN_RELEASE_PUBLIC_KEY_HEX", ""))
    decoder = commands.add_parser("decoder")
    decoder.add_argument("--sources", required=True, type=Path)
    decoder.add_argument("--output", required=True, type=Path)
    decoder.add_argument("--os", choices=SYSTEMS, required=True)
    planning = commands.add_parser("plan")
    planning.add_argument("--repository", required=True)
    bundling = commands.add_parser("bundle")
    for name in ("binaries", "ae", "output", "version"):
        bundling.add_argument(f"--{name}", required=True)
    desktop = commands.add_parser("desktop")
    for name in ("binaries", "output", "version"):
        desktop.add_argument(f"--{name}", required=True)
    desktop.add_argument("--os", choices=SYSTEMS, default="macos")
    desktop.add_argument("--identity", default="-")
    desktop.add_argument("--entitlements", type=Path)
    recording = commands.add_parser("record")
    for name in ("forge", "desktop", "output", "os", "arch"):
        recording.add_argument(f"--{name}", required=True)
    opening = commands.add_parser("open-certificate")
    opening.add_argument("--keychain", type=Path, required=True)
    sealing = commands.add_parser("seal")
    for name in ("program", "identifier"):
        sealing.add_argument(f"--{name}", required=True)
    sealing.add_argument("--identity", default="-")
    sealing.add_argument("--entitlements", type=Path)
    forging = commands.add_parser("forge")
    for name in ("output", "version", "commit"):
        forging.add_argument(f"--{name}", required=True)
    describing = commands.add_parser("describe-forge")
    describing.add_argument("--version", required=True)
    attaching = commands.add_parser("attach")
    attaching.add_argument("--editor", required=True)
    attaching.add_argument("--ae", required=True)
    attaching.add_argument("--linux-ae")
    pack = commands.add_parser("package")
    for name in ("binaries", "output", "app", "os", "arch"):
        pack.add_argument(f"--{name}", required=True)
    combine = commands.add_parser("assemble")
    for name in ("source", "output", "version", "sha"):
        combine.add_argument(f"--{name}", required=True)
    stamping = commands.add_parser("stamp")
    stamping.add_argument("--version", required=True)
    verification = commands.add_parser("verify")
    verification.add_argument("--output", required=True)
    verification.add_argument("--sha", required=True)
    signing = commands.add_parser("sign")
    signing.add_argument("--output", required=True)
    listing = commands.add_parser("assets")
    listing.add_argument("--output", required=True)
    tagging = commands.add_parser("tag")
    tagging.add_argument("--version", required=True)
    browser = commands.add_parser("web")
    for name in ("bundle", "output", "version"):
        browser.add_argument(f"--{name}", required=True)
    noting = commands.add_parser("notes")
    for name in ("repository", "tag", "sha"):
        noting.add_argument(f"--{name}", required=True)
    promotion = commands.add_parser("advances")
    promotion.add_argument("--candidate", required=True)
    promotion.add_argument("--current")
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    if args.command == "key":
        print(public_key(args.value))
    elif args.command == "plan":
        print(plan(root, args.repository))
    elif args.command == "decoder":
        build_decoder(args.sources, args.output, args.os)
    elif args.command == "bundle":
        bundle(root, Path(args.binaries), Path(args.ae), Path(args.output), args.version)
    elif args.command == "record":
        record_programs(Path(args.forge), Path(args.desktop), Path(args.output), args.os, args.arch)
    elif args.command == "desktop" and args.os != "macos":
        desktop_archive(Path(args.binaries), Path(args.output), args.os)
    elif args.command == "desktop":
        desktop_bundle(root, Path(args.binaries), Path(args.output), args.version, args.identity, os.environ.get("ARTISAN_DESKTOP_REQUIREMENT"), args.entitlements)
    elif args.command == "open-certificate":
        print("ARTISAN_MAC_IDENTITY=" + open_certificate(args.keychain, os.environ["CERTIFICATE"], os.environ["CERTIFICATE_PASSWORD"]))
    elif args.command == "seal":
        seal(Path(args.program), args.identifier, args.identity, os.environ.get("ARTISAN_DESKTOP_REQUIREMENT"), args.entitlements)
    elif args.command == "forge":
        build_forges(root, Path(args.output), args.version, args.commit)
    elif args.command == "describe-forge":
        describe_forge(root, args.version)
    elif args.command == "attach":
        attach(Path(args.editor), Path(args.ae), Path(args.linux_ae) if args.linux_ae else None)
    elif args.command == "package":
        package(Path(args.binaries), Path(args.output), args.app, args.os, args.arch)
    elif args.command == "assemble":
        assemble(root, Path(args.source), Path(args.output), args.version, args.sha, ANCHOR)
    elif args.command == "stamp":
        stamp(root, args.version)
    elif args.command == "verify":
        verify(Path(args.output), public_key(os.environ["ARTISAN_RELEASE_PUBLIC_KEY_HEX"]), args.sha)
    elif args.command == "assets":
        print("\n".join(assets(Path(args.output))))
    elif args.command == "tag":
        print(tag_for(args.version))
    elif args.command == "web":
        web(root, Path(args.bundle), Path(args.output), args.version)
    elif args.command == "notes":
        print(release_notes(args.repository, args.tag, args.sha))
    elif args.command == "advances":
        print(str(advances(args.candidate, args.current or None)).lower())
    elif args.command == "sign":
        sign(Path(args.output), os.environ["ARTISAN_RELEASE_SIGNING_KEY_PEM"], public_key(os.environ["ARTISAN_RELEASE_PUBLIC_KEY_HEX"]))


if __name__ == "__main__":
    main()
