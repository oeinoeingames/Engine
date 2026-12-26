#!/usr/bin/env python3
"""Round-trip the four locally produced archives from an empty path on macOS."""
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import socket
import stat
import subprocess
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"


def require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def archives(work):
    files = {}
    for line in (DIST/"SHA256SUMS").read_text().splitlines():
        expected, filename = line.split("  ")
        files[filename] = expected
    require(set(files) == {f"relay-{part}.zip" for part in ("source", "macos", "tools", "switch")},
            "Generate all four packages with python3 scripts/export.py --tools")
    for name, digest in files.items():
        path = DIST/name
        require(hashlib.sha256(path.read_bytes()).hexdigest() == digest, f"checksum mismatch in {name}")
        with zipfile.ZipFile(path) as archive:
            require(not archive.testzip(), f"CRC failure in {name}")
            require(len(archive.namelist()) == len(set(archive.namelist())), "duplicate paths")
            for item in archive.infolist():
                p = Path(item.filename)
                require(not p.is_absolute() and ".." not in p.parts and stat.S_ISREG(item.external_attr >> 16),
                        f"unexpected entry in {name}: {p}")
        subprocess.run(["unzip", "-qq", path], cwd=work, check=True, timeout=30)
    return files


def check_switch(work):
    expected = json.loads((DIST/"proof/nro.json").read_text())["packages"]
    files = sorted((work/"switch").rglob("*.nro"))
    require(len(files) == len(expected) == 13, "missing Switch apps")
    for meta in expected.values():
        require(hashlib.sha256((work/meta["sd_path"]).read_bytes()).hexdigest() == meta["sha256"],
                meta["sd_path"])
    return len(files)


def peer_test(engine, work, run):
    # Use a private discovery port on loopback. The server chooses its game port.
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as receiver:
        receiver.bind(("127.0.0.1", 0))
        port = receiver.getsockname()[1]
    args = ["net", "--local", "--game", "relay.export", "--discovery-port", str(port)]
    names = ["연습실", "관측소"]
    with ExitStack() as stack:
        hosts = []
        try:
            for name in names:
                host = [engine, *args, "host", "--name", name, "--metadata", "채널 "+name,
                        "--port", "0", "--duration-ms", "4500", "--json"]
                process = subprocess.Popen(host, cwd=work, text=True, stdout=subprocess.PIPE,
                                           stderr=subprocess.PIPE)
                hosts.append(stack.enter_context(process))
            listing = run(*args, "discover", "--timeout-ms", "1100")["rooms"]
            by_name = {item["name"]: item for item in listing}
            require(len(listing) == 2 and set(by_name) == set(names), listing)
            require(len({item["address"] for item in listing}) == len(names), listing)
            for name in reversed(names):
                room = by_name[name]
                require(room["metadata"] == "채널 "+name and room["joinable"], room)
                message = "준비 완료 "+name
                joined = run(*args, "join", "--name", name, "--message", message)
                require(joined["address"] == room["address"] and joined["echo"] == message, joined)
            for process in hosts:
                stdout, stderr = process.communicate(timeout=7)
                require(process.returncode == 0, stderr)
                result = json.loads(stdout)
                require(result["announced"] and result["messages"] == result["connections"] == 1, result)
        finally:
            for process in hosts:
                if process.poll() is None:
                    process.terminate()
    return {"rooms": len(listing), "matches": names, "messages": len(hosts)}


def check(work):
    packages = archives(work)
    roadmap_sources = (
        "crates/engine/src/windows_gpu.rs", "platform/windows/test-device.ps1",
        "platform/macos/test-device.sh", "platform/macos/test_device.m", "platform/macos/engine_host.m",
        "scripts/release.py", "scripts/verify-release.py", "scripts/verify-roadmap.py",
        "docs/release.md", "docs/roadmap-verification.md", "docs/level-editor.md",
        "examples/lantern-trail/levels/index.json", "examples/prism-vault/project.levels.json",
        "examples/prism-vault/art/make-prism-vault.py", "examples/prism-vault/art/prism-vault.glb",
        "examples/prism-vault/assets/prism-vault.rmodel", "tools/level-editor/server.mjs",
        "tools/level-editor/editor.js", "tools/level-editor/preview.js",
    )
    thumbnails = (
        f"tests/fixtures/roadmap/{game}-{screen}.png"
        for game in ("lantern-trail", "prism-vault")
        for screen in ("title", "play", "results")
    )
    for name in (*roadmap_sources, *thumbnails):
        require((work/"game-making"/name).read_bytes() == (ROOT/name).read_bytes(),
                f"incorrect source file {name}")
    fonts = Path("crates/engine/fonts")
    for name in ("OFL.txt", "NanumGothic-Bold.ttf"):
        require((work/"game-making"/fonts/name).read_bytes() == (ROOT/fonts/name).read_bytes(),
                f"incorrect source file {name}")
    license_text = (ROOT/fonts/"OFL.txt").read_bytes()
    require((work/"switch/NanumGothic-OFL.txt").read_bytes() == license_text, "Switch font license")
    apps = sorted((work/"Relay").rglob("*.app"))
    require(len(apps) == 12 and {"Lantern Trail.app", "Prism Vault.app"} <= {app.name for app in apps},
            "missing Mac apps")
    for app in apps:
        require((app/"Contents/Resources/NanumGothic-OFL.txt").read_bytes() == license_text,
                f"incorrect font license in {app}")
        subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True, timeout=30)
    engine = work/"Relay/engine"
    samples = work/"Relay-Tools"
    source = work/"game-making"
    cwd = work/"개발 환경"
    cwd.mkdir()

    def run(*args):
        res = subprocess.run([engine, *args, "--json"], cwd=cwd, text=True,
                             capture_output=True, timeout=90)
        require(res.returncode == 0, f"{args} {res.stdout[:350]} {res.stderr[-350:]}")
        data = json.loads(res.stdout)
        require(data["passed"], data)
        return data

    demo = run("net", "demo")
    require(demo["clients"] == 2 and demo["messages"] == 4 and demo["expired"], demo)
    lan = peer_test(engine, cwd, run)
    run("storage", "--dir", "store", "put", "settings/lang", "한국어")
    replay = run("test", "--headless", "--storage-dir", "store")
    require(replay["complete"] and replay["state"]["score"] == 98000, replay)
    run("storage", "--dir", "store", "get", "settings/lang", "--out", "settings")
    require((cwd/"settings").read_text() == "한국어", "storage lost a key")
    run("storage", "--dir", "store", "get", "score", "--out", "score")
    require(json.loads((cwd/"score").read_text())["best"] == 98000, "score was not stored")

    asset = source/"examples/observatory/assets/transit.rmodel"
    run("model", asset, "--capture", "model.png", "--clip", "Transit", "--time", "0.31")
    require((cwd/"model.png").read_bytes() == (samples/"model.png").read_bytes(), "asset mismatch")
    profile = samples/"profile"
    dump = profile/"frame.ram"
    pixel = run("dump", "pixel", dump, "320", "180")
    require(pixel["triangle"] == json.loads((samples/"checks.json").read_text())["graphics"]["picked_triangle"]
            and pixel["surface"] is not None, pixel)
    run("dump", "render", dump, "--view", "reflection", "--capture", "reflection.png")
    run("analyze", profile, "--dump", dump, "--out", "regenerated")
    for expected in (profile/"graphics").glob("*.png"):
        require((cwd/"regenerated/graphics"/expected.name).read_bytes() == expected.read_bytes(),
                f"graphics mismatch {expected.name}")
    run("compare", profile, "regenerated", "--max-regression", "0")
    for mode in ["2d", "3d"]:
        live = samples/f"device-profile-{mode}"
        run("analyze", live, "--out", mode)
        require((cwd/mode/"summary.json").read_bytes() == (live/"summary.json").read_bytes(),
                "device statistics changed")
    return {"passed": True, "archives": packages, "apps": len(apps), "nro": check_switch(work),
            "loopback": lan, "score": 98000, "pixel_triangle": pixel["triangle"],
            "graphics": len(list((profile/"graphics").glob("*.png")))}


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="Relay exports ") as tmp:
        report = check(Path(tmp))
    result = json.dumps(report, ensure_ascii=False, indent=2)+"\n"
    (DIST/"proof/exports.json").write_text(result)
    print(result)
