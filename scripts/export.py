#!/usr/bin/env python3
"""Export the SDK source tree and tested Mac bundles without build caches."""
import argparse
import hashlib
import json
from pathlib import Path
import tempfile
import stat
import zipfile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT/"dist"
APPS = (
    "Night Relay.app", "stage/Night Relay.app", "lean/Night Relay.app",
    "sdk/Signal Run.app", "sdk/Latency Probe.app", "sdk/LAN Rooms.app",
    "orrery/Orrery.app", "sdk/Observatory.app",
    "sdk/Alpine.app", "sdk/UI Gallery.app",
    "sdk/Lantern Trail.app", "sdk/Prism Vault.app",
)


def sources():
    for name in ("Cargo.toml", "Cargo.lock", ".gitignore", "engine", "engine.cmd", "README.md", "ARCHITECTURE.md", "AGENTS.md"):
        yield ROOT/name
    for name in ("crates", "include", "runtime", "platform", "examples", "tests", "scripts", "schemas", "docs", "tools"):
        for path in sorted((ROOT/name).rglob("*")):
            if any(component in {"__pycache__", "target", ".zig-cache", "build"}
                   or component.startswith("build-") for component in path.relative_to(ROOT).parts[:-1]):
                continue
            if path.is_symlink() or not path.is_file():
                continue
            if path.name in {"Makefile", ".gitignore", "OFL.txt"} or path.suffix in {
                ".md", ".rs", ".toml", ".zig", ".py", ".sh", ".ps1", ".json", ".h", ".c", ".m",
                ".inc", ".vert", ".frag", ".wgsl", ".html", ".js", ".css", ".cjs", ".mjs",
                ".png", ".rmodel", ".glb", ".gltf", ".mtl", ".obj", ".hdr", ".jpg", ".exr", ".bin", ".ttf",
            }:
                yield path


def apps():
    for name in APPS:
        app = DIST/name
        for file in ("MacOS/engine", "Resources/Game.icns", "Resources/NanumGothic-OFL.txt",
                     "Info.plist", "_CodeSignature/CodeResources"):
            if not (app/"Contents"/file).is_file():
                raise FileNotFoundError(f"run scripts/package.sh macos before export: {app}/{file}")
        if not name.startswith("sdk/") and not (app/"Contents/Resources/game.pak").is_file():
            raise FileNotFoundError(f"missing game data in {app}")
        yield from (p for p in sorted(app.rglob("*")) if p.is_file() and p.name != ".DS_Store")


def tool_samples():
    """Only ship the explicitly generated demo buffers and reports."""
    proof = DIST/"proof"
    folder = proof/"tools"
    checks = json.loads((folder/"checks.json").read_bytes())
    if not checks["passed"] or checks["graphics"]["output"] != "offscreen-float":
        raise ValueError("regenerate the sample with scripts/verify-tools.py on Mac")
    yield "README.md", ROOT/"docs/tool-sample.md"
    for name in ("checks.json", "model.png", "wavefront.png", "lan-rooms.png",
                 "observatory.png", "linear.pfm"):
        yield name, folder/name
    for name in ("frame.ram", "frames.csv", "memory.json", "profile.json", "report.html", "summary.json",
                 "trace.json"):
        yield "profile/"+name, folder/"profile"/name
    layers = ("albedo base-color coverage-u24 depth depth-u24 emission-map emission environment id-u24 "
              "lit metallic normal-map normal occlusion overdraw overlay reflection roughness "
              "shadow-map shadow triangle-id uv wireframe")
    for layer in layers.split():
        name = f"profile/graphics/{layer}.png"
        yield name, folder/name
    device = json.loads((proof/"device-summary.json").read_bytes())
    if not device["passed"]:
        raise ValueError("regenerate device reports with scripts/e2e.py --device")
    yield "device-summary.json", proof/"device-summary.json"
    for mode in ("2d", "3d"):
        for name in ("report.html", "summary.json", "profile.json"):
            entry = f"device-profile-{mode}/{name}"
            yield entry, proof/entry


def export(filename, prefix, entries):
    dest = DIST/filename
    # Validate the whole archive before replacing any previous export.
    with tempfile.TemporaryDirectory(dir=DIST) as scratch:
        temporary = Path(scratch)/filename
        names = set()
        with zipfile.ZipFile(temporary, "w") as out:
            for name, path in entries:
                if name in names or Path(name).is_absolute() or ".." in Path(name).parts:
                    raise ValueError(f"unexpected archive entry: {name}")
                if path.is_symlink() or not path.resolve().is_relative_to(ROOT):
                    raise ValueError(f"expected local file: {path}")
                names.add(name)
                info = zipfile.ZipInfo(prefix + "/" + name)
                mode = 0o755 if path.stat().st_mode & stat.S_IXUSR else 0o644
                info.create_system = 3
                info.external_attr = (stat.S_IFREG | mode) << 16
                data = path.read_bytes()
                if filename != "relay-source.zip" and any(s in data for s in
                        (str(ROOT).encode(), str(Path.home()).encode(), b"/private/var/folders/")):
                    raise ValueError(f"local paths in {name}")
                out.writestr(info, data, compress_type=zipfile.ZIP_DEFLATED)
        with zipfile.ZipFile(temporary) as archive:
            bad = archive.testzip()
            if bad:
                raise ValueError(f"{bad} failed CRC verification")
        temporary.replace(dest)
        print(f"{filename}   {len(names)} files   {dest.stat().st_size} bytes")
    return dest


def mac_entries():
    yield "engine", ROOT/"scripts/bundle-cli.sh"
    yield "README.md", ROOT/"docs/macos.md"
    yield from ((path.relative_to(DIST).as_posix(), path) for path in apps())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--source-only", action="store_true")
    group.add_argument("--tools", action="store_true", help="also export verified Mac captures and reports")
    args = parser.parse_args()
    DIST.mkdir(exist_ok=True)
    outputs = [export("relay-source.zip", "game-making",
                      ((p.relative_to(ROOT).as_posix(), p) for p in sources()))]
    if not args.source_only:
        outputs.append(export("relay-macos.zip", "Relay", mac_entries()))
        switch = DIST/"relay-switch.zip"
        if switch.is_file():
            manifest = json.loads((DIST/"proof/nro.json").read_bytes())
            if not manifest["passed"] or manifest["sha256"] != hashlib.sha256(switch.read_bytes()).hexdigest():
                raise ValueError("rebuild Switch packages before exporting")
            outputs.append(switch)
        if args.tools:
            outputs.append(export("relay-tools.zip", "Relay-Tools", tool_samples()))
        (DIST/"SHA256SUMS").write_text("".join(
            f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n" for path in outputs
        ))
