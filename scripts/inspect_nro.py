#!/usr/bin/env python3
"""Check the devkitPro build matrix, NACP title, icon, shader and RomFS inputs."""
import argparse
import hashlib
import json
import struct
import zipfile
from pathlib import Path

FONT_NOTICE = "NanumGothic-OFL.txt"
FONT_LICENSE = Path(__file__).resolve().parents[1]/"crates/engine/fonts/OFL.txt"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def files(rom):
    info = struct.unpack_from("<10Q", rom)
    offset, size, start = info[7:]
    end = offset + size
    require(info[0] == 80 and start <= offset and end <= len(rom), "bad RomFS header")
    entries = {}
    while offset < end:
        _, _, position, length, _, n = struct.unpack_from("<2I2Q2I", rom, offset)
        name = rom[offset+32:offset+32+n].decode()
        require(n and name not in entries and start+position+length <= len(rom),
                f"bad file record: {name}")
        entries[name] = rom[start+position:start+position+length]
        offset += 32 + ((n + 3) & ~3)
    require(offset == end, "truncated file table")
    return entries


def inspect(path, title, flat=False, check=False, pack=True):
    data = path.read_bytes()
    require(data[16:20] == b"NRO0", "missing NRO header")
    base, = struct.unpack_from("<I", data, 24)
    for local in (Path(__file__).resolve().parents[1], Path.home()/".cargo", Path.home()/".cache/zig"):
        require(bytes(local) + b"/" not in data[:base], "NRO embeds a build-machine path")
    require(data[base:base+4] == b"ASET", "missing ASET header")
    icon, icons, nacp, nacps, rom, roms = struct.unpack_from("<6Q", data, base+8)
    require(icon >= 56 and icons > 100 and icon+icons <= nacp and
            nacps == 0x4000 and nacp+nacps <= rom and base+rom+roms == len(data),
            "bad NRO assets")
    require(data[base+icon:base+icon+2] == b"\xff\xd8", "missing JPEG icon")
    name = data[base+nacp:base+nacp+512].partition(b"\0")[0].decode()
    require(name == title, f"incorrect NACP name {name!r}, expected {title!r}")
    contents = files(data[base+rom:])
    expected = {"ui.vert.dksh", "ui.frag.dksh"}
    if not flat:
        expected.update(("world.vert.dksh", "world.frag.dksh", "shadow.vert.dksh", "shadow.frag.dksh", "depth.frag.dksh"))
    for shader in expected:
        require(contents.get(shader, b"").startswith(b"DKSH"), f"bad {shader}")
    expected.add(FONT_NOTICE)
    require(contents.get(FONT_NOTICE) == FONT_LICENSE.read_bytes(), "incorrect RomFS font license")
    if pack:
        expected.add("game.pak")
        require(contents.get("game.pak") == path.with_name("game.pak").read_bytes(),
                "RomFS differs from compiled package")
    if check:
        expected.add("check")
        require(contents.get("check") == b"1\n", "missing benchmark flag")
    require(set(contents) == expected, f"unexpected files: {set(contents)^expected}")
    shaders = {filename: hashlib.sha256(payload).hexdigest()
               for filename, payload in sorted(contents.items()) if filename.endswith(".dksh")}
    return {"title": name, "bytes": len(data), "files": sorted(contents),
            "shader_sha256": shaders, "sha256": hashlib.sha256(data).hexdigest()}


def run(dist):
    matrix = {
        "night-relay.nro": ("Night Relay 2D",),
        "stage/night-relay.nro": ("Night Relay 3D",),
        "lean/night-relay.nro": ("Night Relay 2D", True),
        "check-2d/night-relay-check.nro": ("Night Relay 2D Check", False, True),
        "check-3d/night-relay-check.nro": ("Night Relay 3D Check", False, True),
        "orrery/night-relay.nro": ("Orrery 3D",),
        "sdk/observatory.nro": ("Observatory", False, False, False),
        "sdk/alpine.nro": ("Alpine", False, False, False),
        "sdk/ui-gallery.nro": ("UI Gallery", True, False, False),
        "sdk/lan-rooms.nro": ("LAN Rooms", True, False, False),
        "sdk/signal-run.nro": ("Signal Run", True, False, False),
        "sdk/latency-probe.nro": ("Latency Probe", True, False, False),
        "night-relay-smoke.nro": ("Night Relay", False, False, False),
    }
    results = {}
    for path, spec in matrix.items():
        try:
            results[path] = inspect(dist/path, *spec)
        except (ValueError, struct.error, OSError) as error:
            raise SystemExit(f"{path}: {error}") from error
    # All packages share the same shaders. Recompiling the same GLSL must not
    # silently introduce different GPU programs for the two display modes.
    shaders = {}
    for filename, result in results.items():
        for name, digest in result["shader_sha256"].items():
            require(shaders.setdefault(name, digest) == digest,
                    f"{filename} contains a different build of {name}")
    # Separate homebrew directories prevent the two boot modes and two
    # measurement executables from overwriting one another when copied.
    output = dist/"relay-switch.zip"
    with zipfile.ZipFile(output, "w") as archive:
        info = zipfile.ZipInfo(f"switch/{FONT_NOTICE}")
        info.external_attr = 0o100644 << 16
        archive.writestr(info, FONT_LICENSE.read_bytes(), compress_type=zipfile.ZIP_DEFLATED)
        for filename, result in sorted(results.items()):
            title = result["title"].replace(" ", "")
            if filename.startswith("lean/"):
                title += "Only"
            if filename.endswith("-smoke.nro"):
                title += "Smoke"
            name = f"switch/{title}/{title}.nro"
            info = zipfile.ZipInfo(name)
            info.external_attr = 0o100644 << 16
            archive.writestr(info, (dist/filename).read_bytes(), compress_type=zipfile.ZIP_DEFLATED)
            result["sd_path"] = name
    with zipfile.ZipFile(output) as archive:
        require(len(set(archive.namelist())) == len(matrix) + 1, "conflicting SD paths")
        require(archive.read(f"switch/{FONT_NOTICE}") == FONT_LICENSE.read_bytes(), "incorrect font license")
        for entry in results.values():
            actual = hashlib.sha256(archive.read(entry["sd_path"])).hexdigest()
            require(actual == entry["sha256"], "packaged file changed")
    report = {"passed": True, "device_tested": False, "packages": results,
              "archive": output.name, "sha256": hashlib.sha256(output.read_bytes()).hexdigest()}
    (dist/"proof").mkdir(parents=True, exist_ok=True)
    (dist/"proof"/"nro.json").write_text(json.dumps(report, indent=2)+"\n")
    print(f"verified {len(results)} NRO packages and their RomFS contents")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dist", nargs="?", default=Path("dist"), type=Path)
    run(parser.parse_args().dist)
