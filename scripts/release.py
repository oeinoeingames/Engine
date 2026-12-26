#!/usr/bin/env python3
"""Build, verify and activate local releases of standalone Relay SDK games."""
import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import plistlib
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import uuid
import zipfile

ROOT = Path(__file__).resolve().parents[1]
GAME = r"[a-z][a-z0-9_-]{0,63}"
VERSION = r"(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){2}"
HASH = r"[0-9a-f]{64}"
PLATFORMS = ("macos-arm64", "macos-x64", "windows-x64")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def matches(pattern, value):
    return isinstance(value, str) and re.fullmatch(pattern, value)


def version_key(version):
    require(matches(VERSION, version), "expected a numeric MAJOR.MINOR.PATCH version")
    return tuple(map(int, version.split(".")))


def host_platform():
    machine = platform.machine().lower()
    if sys.platform == "darwin":
        return {"arm64": "macos-arm64", "x86_64": "macos-x64"}.get(machine)
    if sys.platform == "win32" and machine in ("amd64", "x86_64"):
        return "windows-x64"
    return None


def digest(stream, output=None):
    hasher = hashlib.sha256()
    length = 0
    while True:
        block = stream.read(1024 * 1024)
        if not block:
            return hasher.hexdigest(), length
        hasher.update(block)
        length += len(block)
        if output is not None:
            output.write(block)


def hash_file(path):
    with path.open("rb") as stream:
        return digest(stream)


def write_json(path, document):
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent,
                                     delete=False) as output:
        temp = Path(output.name)
        try:
            json.dump(document, output, indent=2, ensure_ascii=False, sort_keys=True)
            output.write("\n")
            output.flush()
            os.fsync(output.fileno())
        except BaseException:
            output.close()
            temp.unlink()
            raise
    try:
        temp.replace(path)
    finally:
        temp.unlink(missing_ok=True)


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def archive_name(game, version, target):
    return f"{game}-{version}-{target}.zip"


def build_identity(game, version, target, archive_hash):
    fields = (game, version, target, archive_hash)
    return hashlib.sha256("\n".join(fields).encode("ascii")).hexdigest()


def safe_path(name):
    require(isinstance(name, str) and name and not name.startswith("/"), "invalid archive path")
    pieces = name.split("/")
    for piece in pieces:
        require(piece and piece not in (".", "..") and piece[-1] not in (" ", ".")
                and not re.search(r'[<>:"\\|?*\x00-\x1f]', piece)
                and not re.fullmatch(r"(?i:con|prn|aux|nul|conin\$|conout\$|com[0-9¹²³]|lpt[0-9¹²³])",
                                     piece.split(".")[0].rstrip()),
                f"invalid archive path {name!r}")
    return PurePosixPath(*pieces)


def load_manifest(path):
    release = read_json(path)
    require(isinstance(release, dict) and release.get("schema") == 1, "unsupported release manifest")
    game = release.get("game")
    require(matches(GAME, game), "invalid game ID")
    version = release.get("version")
    version_key(version)
    target = release.get("platform")
    require(target in PLATFORMS, "unsupported release platform")
    require(release.get("archive") == archive_name(game, version, target), "invalid archive name")
    require(matches(HASH, release.get("sha256")) and matches(HASH, release.get("entrypoint_sha256")),
            "invalid release hash")
    require(type(release.get("bytes")) is int and release["bytes"] > 0, "invalid archive size")
    require(release.get("build_id") == build_identity(game, version, target, release["sha256"]),
            "invalid build identity")
    entry = safe_path(release.get("entrypoint")).parts
    require(entry == ("engine.exe",) if target == "windows-x64" else
            len(entry) == 4 and entry[0].endswith(".app") and entry[1:] == ("Contents", "MacOS", "engine"),
            "invalid release entry point")
    return release


def write_member(archive, name, source, size, mode):
    info = zipfile.ZipInfo(name)
    info.create_system = 3
    info.external_attr = (stat.S_IFREG | mode) << 16
    info.compress_type = zipfile.ZIP_DEFLATED
    info.file_size = size
    with archive.open(info, "w") as target:
        shutil.copyfileobj(source, target)


def zip_app(artifact, archive):
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as out:
        for path in sorted(artifact.rglob("*")):
            require(not path.is_symlink(), f"unexpected symlink {path}")
            if path.is_dir() or path.name == ".DS_Store":
                continue
            require(path.is_file(), f"unexpected bundle file {path}")
            mode = 0o755 if os.access(path, os.X_OK) else 0o644
            with path.open("rb") as source:
                write_member(out, path.relative_to(artifact.parent).as_posix(), source, path.stat().st_size, mode)


def zip_windows(artifact, archive):
    # The legacy packager uses tar.exe, whose timestamps depend on the staging copy.
    with zipfile.ZipFile(artifact) as old, zipfile.ZipFile(archive, "w") as out:
        for entry in sorted(old.infolist(), key=lambda item: item.filename):
            name = safe_path(entry.filename.removesuffix("/")).as_posix()
            kind = stat.S_IFMT(entry.external_attr >> 16)
            if entry.is_dir():
                require(kind in (0, stat.S_IFDIR), f"invalid directory {name}")
                continue
            require(kind in (0, stat.S_IFREG), f"invalid file {name}")
            with old.open(entry) as source:
                write_member(out, name, source, entry.file_size, 0o755 if name == "engine.exe" else 0o644)


def seal_app(artifact, version):
    info = artifact / "Contents/Info.plist"
    with info.open("rb") as source:
        properties = plistlib.load(source)
    properties.update(CFBundleVersion=version, CFBundleShortVersionString=version)
    with info.open("wb") as target:
        plistlib.dump(properties, target)
    subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", artifact], check=True)


def build(args):
    version_key(args.version)
    project = args.project.resolve()
    output = args.out.resolve()
    require(args.target != "macos" or sys.platform == "darwin", "building a macOS bundle requires macOS")
    executable = args.engine.resolve() if args.engine else ROOT / "target/release" / (
        "engine.exe" if sys.platform == "win32" else "engine")
    if not args.engine:
        subprocess.run(["cargo", "build", "--release", "--locked", "-p", "engine-cli"], cwd=ROOT, check=True)
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".release-", dir=output) as temp:
        stage = Path(temp)
        result = subprocess.run([executable, "build", "--project", project, "--target", args.target,
                                 "--out", stage / "package", "--json"], cwd=ROOT, capture_output=True,
                                text=True, encoding="utf-8")
        if result.returncode:
            raise ValueError(f"engine build failed\n{result.stdout}{result.stderr}")
        summary = json.loads(result.stdout)
        game = summary.get("package")
        require(summary.get("passed") and summary.get("template") == "rust" and matches(GAME, game),
                "expected a standalone Rust SDK package")
        artifact = Path(summary["artifact"]).resolve()
        target = "windows-x64"
        if args.target == "macos":
            arch = subprocess.check_output(["lipo", "-archs", artifact / "Contents/MacOS/engine"],
                                           text=True).strip()
            require(arch in ("arm64", "x86_64"), f"unexpected binary architecture {arch}")
            target = "macos-arm64" if arch == "arm64" else "macos-x64"
        dest = output / game / args.version / target
        require(not dest.exists(), f"release already exists at {dest}")
        publication = stage / "publication"
        publication.mkdir()
        name = archive_name(game, args.version, target)
        archive = publication / name
        if args.target == "macos":
            seal_app(artifact, args.version)
            zip_app(artifact, archive)
            entrypoint = f"{artifact.name}/Contents/MacOS/engine"
        else:
            zip_windows(artifact, archive)
            entrypoint = "engine.exe"
        with zipfile.ZipFile(archive) as package, package.open(entrypoint) as entry:
            entry_hash, _ = digest(entry)
        archive_hash, archive_size = hash_file(archive)
        document = {"schema": 1, "game": game, "version": args.version, "platform": target,
                    "build_id": build_identity(game, args.version, target, archive_hash),
                    "archive": name, "sha256": archive_hash,
                    "bytes": archive_size, "entrypoint": entrypoint, "entrypoint_sha256": entry_hash}
        manifest = publication / "manifest.json"
        write_json(manifest, document)
        verify_archive(manifest)
        dest.parent.mkdir(parents=True, exist_ok=True)
        publication.rename(dest)
    return {"manifest": str(dest / "manifest.json"), **document}


def verify_archive(manifest, destination=None):
    release = load_manifest(manifest)
    files = {}
    paths = set()
    # Read and extract the same bytes even if a publisher replaces an input file.
    with tempfile.TemporaryFile() as verified:
        with (manifest.parent / release["archive"]).open("rb") as source:
            identity = digest(source, verified)
        require(identity == (release["sha256"], release["bytes"]), "archive checksum or size mismatch")
        with zipfile.ZipFile(verified) as archive:
            for entry in archive.infolist():
                path = safe_path(entry.filename.removesuffix("/"))
                folded = path.as_posix().casefold()
                require(folded not in paths, f"duplicate archive path {entry.filename}")
                paths.add(folded)
                mode = entry.external_attr >> 16
                kind = stat.S_IFMT(mode)
                if entry.is_dir():
                    require(kind in (0, stat.S_IFDIR), f"invalid directory {entry.filename}")
                    continue
                require(kind in (0, stat.S_IFREG), f"invalid file {entry.filename}")
                if release["platform"].startswith("macos"):
                    require(path.parts[0] == release["entrypoint"].split("/")[0],
                            f"unexpected path outside app bundle {path}")
                current = destination.joinpath(*path.parts) if destination else None
                with archive.open(entry) as contents:
                    if current is None:
                        checksum, _ = digest(contents)
                    else:
                        current.parent.mkdir(parents=True, exist_ok=True)
                        with current.open("xb") as output:
                            checksum, _ = digest(contents, output)
                        if os.name != "nt":
                            current.chmod(0o755 if mode & 0o111 else 0o644)
                files[path.as_posix()] = checksum
    require(files.get(release["entrypoint"]) == release["entrypoint_sha256"], "entry point checksum mismatch")
    return release, files


@contextmanager
def locked(root, game):
    install = root.resolve() / game
    install.mkdir(parents=True, exist_ok=True)
    with (install / ".lock").open("a+b") as lock:
        if sys.platform == "win32":
            import msvcrt
            lock.seek(0)
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield install


def load_state(state_file):
    state = read_json(state_file)
    require(isinstance(state, dict) and matches(HASH, state.get("current"))
            and (state.get("previous") is None or matches(HASH, state["previous"]))
            and state.get("previous") != state["current"], "invalid installed state")
    return state


def installed(install, build_id):
    require(matches(HASH, build_id), "invalid installed build ID")
    slot = install / "builds" / build_id
    release = load_manifest(slot / "manifest.json")
    require(release["build_id"] == build_id and release["game"] == install.name
            and release["platform"] == host_platform(), "installed build identity mismatch")
    return slot, release


def check_installed(slot, release):
    content = slot / "payload"
    expected = read_json(slot / "files.json")
    actual = {}
    for path in content.rglob("*"):
        require(not path.is_symlink(), f"unexpected installed symlink {path}")
        if path.is_file():
            actual[path.relative_to(content).as_posix()] = hash_file(path)[0]
    require(actual == expected and actual.get(release["entrypoint"]) == release["entrypoint_sha256"],
            "installed files failed checksum verification")
    if release["platform"].startswith("macos"):
        require(os.access(content / release["entrypoint"], os.X_OK), "missing executable permission")
        app = content / release["entrypoint"].split("/")[0]
        subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)


def activate(args):
    manifest = args.manifest.resolve()
    release = load_manifest(manifest)
    require(release["platform"] == host_platform(), "release platform does not match this host")
    identity = release["build_id"]
    with locked(args.root, release["game"]) as install:
        state_file = install / "state.json"
        state = load_state(state_file) if state_file.exists() else {}
        current = state.get("current")
        if current is not None:
            _, old = installed(install, current)
            require(current == identity or version_key(release["version"]) > version_key(old["version"]),
                    "update must have a newer version; use rollback for the previous build")
        builds = install / "builds"
        builds.mkdir(exist_ok=True)
        slot = builds / identity
        with tempfile.TemporaryDirectory(prefix=".stage-", dir=builds) as temp:
            stage = Path(temp) / "slot"
            stage.mkdir()
            verified, files = verify_archive(manifest, stage / "payload")
            require(verified == release, "release manifest changed during installation")
            write_json(stage / "manifest.json", release)
            write_json(stage / "files.json", files)
            check_installed(stage, release)
            if slot.exists():
                require(load_manifest(slot / "manifest.json") == release,
                        "existing build manifest differs from the release")
                check_installed(slot, release)
            else:
                stage.rename(slot)
        if current != identity:
            write_json(state_file, {"current": identity, "previous": current})
        return {"game": release["game"], "version": release["version"], "build_id": identity}


def rollback(args):
    with locked(args.root, args.game) as install:
        state_file = install / "state.json"
        state = load_state(state_file)
        require(state.get("previous"), "no previous build to roll back to")
        slot, release = installed(install, state["previous"])
        check_installed(slot, release)
        write_json(state_file, {"current": state["previous"], "previous": state["current"]})
        return {"game": args.game, "version": release["version"], "build_id": release["build_id"]}


def process_tail(stream):
    end = stream.seek(0, os.SEEK_END)
    stream.seek(max(0, end - 32768))
    return stream.read().decode("utf-8", errors="replace")


def launch(args):
    with locked(args.root, args.game) as install:
        state = load_state(install / "state.json")
        slot, release = installed(install, state["current"])
        check_installed(slot, release)
    executable = slot / "payload" / release["entrypoint"]
    command = [executable, *args.game_args]
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        failure = None
        try:
            code = subprocess.run(command, cwd=executable.parent, stdout=stdout, stderr=stderr).returncode
        except OSError as error:
            code = 1
            failure = str(error)
        if code:
            now = datetime.now(timezone.utc)
            diagnostics = install / "diagnostics"
            diagnostics.mkdir(exist_ok=True)
            report = diagnostics / f"{now:%Y%m%dT%H%M%S}-{uuid.uuid4().hex}.json"
            write_json(report, {"schema": 1, "time": now.isoformat(), "game": args.game,
                                "platform": release["platform"], "version": release["version"],
                                "build_id": release["build_id"], "exit_code": code, "error": failure,
                                "stdout_tail": process_tail(stdout), "stderr_tail": process_tail(stderr)})
            print(f"Game exited with code {code}. Local diagnostic: {report}", file=sys.stderr)
        return code


def verify(args):
    release, files = verify_archive(args.manifest.resolve())
    return {**release, "files": len(files)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    builder = commands.add_parser("build")
    builder.add_argument("--project", type=Path, required=True)
    builder.add_argument("--version", required=True)
    builder.add_argument("--target", choices=("macos", "windows"), required=True)
    builder.add_argument("--out", type=Path, default=ROOT / "dist/roadmap/releases")
    builder.add_argument("--engine", type=Path)
    verifier = commands.add_parser("verify")
    verifier.add_argument("manifest", type=Path)
    installer = commands.add_parser("install", aliases=["update"])
    installer.add_argument("manifest", type=Path)
    rollback_parser = commands.add_parser("rollback")
    launch_parser = commands.add_parser("launch")
    for command in (installer, rollback_parser, launch_parser):
        command.add_argument("--root", type=Path, required=True)
    for command in (rollback_parser, launch_parser):
        command.add_argument("--game", required=True)
    launch_parser.add_argument("game_args", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    try:
        if hasattr(args, "game"):
            require(matches(GAME, args.game), "invalid game ID")
        if args.command == "launch":
            if args.game_args[:1] == ["--"]:
                args.game_args.pop(0)
            return launch(args)
        handlers = {"build": build, "verify": verify, "install": activate,
                    "update": activate, "rollback": rollback}
        print(json.dumps(handlers[args.command](args), ensure_ascii=False, indent=2))
        return 0
    except (KeyError, OSError, RuntimeError, ValueError, subprocess.SubprocessError,
            zipfile.BadZipFile) as error:
        print(f"release: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
