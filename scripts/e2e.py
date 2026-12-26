#!/usr/bin/env python3
"""Launch packaged Mac applications from an empty directory and collect evidence."""
import argparse
from array import array
import json
import math
import plistlib
from pathlib import Path
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT/"dist"
PROOF = DIST/"proof"
REPLAYS = ROOT/"examples"/"night-relay"/"replays"
PERFECT = REPLAYS/"perfect.json"
WALL = REPLAYS/"wall.json"
BIN = Path("Night Relay.app/Contents/MacOS/engine")
GAME, STAGE, LEAN = DIST/BIN, DIST/"stage"/BIN, DIST/"lean"/BIN


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def output(*args):
    result = subprocess.run(args, text=True, stdout=subprocess.PIPE, check=False)
    require(result.returncode == 0, f"{args} exited {result.returncode}\n{result.stdout}")
    return result.stdout


def game(app, *args):
    data = json.loads(output(app, *args, "--json"))
    require(data.get("passed") and data.get("complete", True), data)
    return data


def save(name, data):
    (PROOF/name).write_text(json.dumps(data, indent=2, allow_nan=False)+"\n")


def read_pcm(path):
    data = path.read_bytes()
    require(data[:4] == b"RIFF" and data[8:12] == b"WAVE", "bad WAV header")
    size = data.index(b"data")+4
    length, = struct.unpack_from("<I", data, size)
    pcm = array("f", data[size+4:])
    require(length == len(pcm)*4 == 240000*8, "incorrect rendered PCM duration")
    return pcm


def speakers():
    clear = json.loads(WALL.read_text())
    clear["events"] = [e for e in clear["events"] if e["action"] != "toggle_wall"]
    clear["checks"] = []
    Path("clear.json").write_text(json.dumps(clear))

    def render(trace, audio):
        run = game(STAGE, "replay", trace, "--audio", audio, "--wav", "mix.wav")
        require(0 < run["metrics"]["peak"] < 1, run)
        return read_pcm(Path("mix.wav"))

    blocked, open_mix, dry = render(WALL, "spatial"), render("clear.json", "spatial"), render(WALL, "basic")

    # Isolate the loudspeaker from the common song and hit sound. The left
    # speaker strikes at 96000. Its tail is over by the second window.
    def energy(mix, a, b):
        return sum((mix[x]-dry[x])**2 for x in range(2*a, 2*b))

    def change(a, b):
        return 10*math.log10(energy(blocked, a, b)/energy(open_mix, a, b))

    left, right = change(96000, 104000), change(114000, 117000)
    require(left < -12 and abs(right) < 0.1, f"occlusion readback failed: {left}, {right} dB")
    return {"left_change_db": left, "right_change_db": right,
            "kind": "offline stereo energy after subtracting the dry mix"}


def verify_artwork(name, width=1280, height=720):
    image = (PROOF/name).read_bytes()
    require(image[:8] == b"\x89PNG\r\n\x1a\n" and len(image) > 5000 and
            struct.unpack_from(">II", image, 16) == (width, height), f"unexpected PNG {name}")


def verify_score(result):
    s = result["state"]
    require(s["score"] == s["best"] == 98000 and s["miss"] == s["good"] == 0 and
            s["perfect"] == 98 and s["screen"] == "results" and s["song_sample"] == 1728000,
            result)


def stress():
    trace = json.loads(PERFECT.read_text())
    for i in range(1, 73):
        sample = 24137 + i*23600
        stage = "3d" if i % 2 else "2d"
        trace["events"].extend([{"sample": sample, "action": "toggle_stage"},
                                {"sample": sample, "action": "toggle_wall"}])
        trace["checks"].append({"sample": sample, "render": stage, "wall": bool(i % 2)})
    for field in ("checks", "events"):
        trace[field].sort(key=lambda v: v["sample"])
    save("stress.json", trace)
    run = game(GAME, "replay", PROOF/"stress.json", "--offscreen", "--budget-mib", "512",
               "--audio", "spatial")
    verify_score(run)
    require(run["checks"] == 76 and 0 < run["metrics"]["peak_bytes"] <= 512*1024*1024, run)
    return run


def sdk_checks(app, project, name, expected):
    source = ROOT/"examples"/project/"replays"/(name+".json")
    job = {"trace": json.loads(source.read_text()), "offscreen": True, "capture_frame": 20,
           "capture": str(PROOF/(project+".png"))}
    result = subprocess.run([app, "--engine-test"], input=json.dumps(job), capture_output=True,
                            text=True, timeout=60)
    require(result.returncode == 0, (result.stdout, result.stderr))
    report = json.loads(result.stdout)
    require(report["passed"] and report["complete"] and
            report["checks"] == report["checks_expected"] == expected and
            report["metrics"]["frames"] == job["trace"]["ticks"]+1 and
            report["metrics"]["gpu_p95_ns"] > 0, report)
    verify_artwork(project+".png")
    return report


def packages():
    orrery = DIST/"orrery/Orrery.app/Contents/MacOS/engine"
    rooms = DIST/"sdk/LAN Rooms.app/Contents/MacOS/engine"
    observatory = DIST/"sdk/Observatory.app/Contents/MacOS/engine"
    alpine = DIST/"sdk/Alpine.app/Contents/MacOS/engine"
    gallery = DIST/"sdk/UI Gallery.app/Contents/MacOS/engine"
    for exe in (GAME, STAGE, LEAN, orrery, rooms, observatory, alpine, gallery, DIST/"sdk/Signal Run.app/Contents/MacOS/engine",
                DIST/"sdk/Latency Probe.app/Contents/MacOS/engine"):
        output("codesign", "--verify", "--deep", "--strict", exe.parents[2])
        output("plutil", "-lint", exe.parents[1]/"Info.plist")
        require((exe.parents[1]/"Resources/Game.icns").read_bytes()[:4] == b"icns", exe)
        info = plistlib.loads((exe.parents[1]/"Info.plist").read_bytes())
        require(bool(info.get("NSLocalNetworkUsageDescription")) == (exe == rooms), exe)
        image = exe.read_bytes()
        for local in (ROOT, Path.home()/".cargo", Path.home()/".cache/zig"):
            require(bytes(local) + b"/" not in image, f"{exe} embeds a build-machine path")
    # A shipped player cannot run SDK commands against the developer's checkout.
    doctor = subprocess.run([GAME, "doctor", "--json"], text=True, stdout=subprocess.PIPE)
    require(doctor.returncode != 0 and "source SDK" in json.loads(doctor.stdout)["error"], doctor)
    run = {}
    for name, app, mode in (("game", GAME, "2d"), ("stage", STAGE, "3d"), ("lean", LEAN, "2d")):
        print(f"Checking packaged {name} in Metal", flush=True)
        args = ["replay", PERFECT, "--offscreen", "--capture-frame", "412", "--capture", PROOF/(name+".png")]
        if name == "game":
            args.extend(["--storage-dir", "storage", "--record", PROOF/"input.json"])
        result = run[name] = game(app, *args)
        verify_score(result)
        require(result["state"]["render"] == mode and result["checks"] == 4 and
                result["metrics"]["audio_frames"] == 1776000 and result["metrics"]["frames"] == 2221 and
                result["metrics"]["gpu_p95_ns"] > 0, result)
        verify_artwork(name+".png")
    print("Checking packaged Alpine, UI Gallery, Observatory, LAN Rooms and Orrery", flush=True)
    run["lan-rooms"] = sdk_checks(rooms, "lan-rooms", "rooms", 3)
    run["observatory"] = sdk_checks(observatory, "observatory", "transit", 8)
    run["alpine"] = sdk_checks(alpine, "alpine", "lake", 4)
    run["ui-gallery"] = sdk_checks(gallery, "ui-gallery", "menu", 4)
    run["orrery"] = game(orrery, "test", "--offscreen", "--capture-frame", "136",
                         "--capture", PROOF/"orrery.png")
    verify_score(run["orrery"])
    require(run["orrery"]["state"]["render"] == "3d", run["orrery"])
    verify_artwork("orrery.png")
    # The reduced build correctly omits the stage-switch hint in the footer.
    require(run["lean"]["state"] == run["game"]["state"], "2D game state differs")
    run["restart"] = game(GAME, "replay", REPLAYS/"restart.json", "--offscreen", "--storage-dir", "storage")
    require(run["restart"]["state"]["best"] == 98000, run["restart"])
    run["recorded"] = game(GAME, "replay", PROOF/"input.json", "--wav", PROOF/"song.wav")
    verify_score(run["recorded"])
    require(0 < run["recorded"]["metrics"]["peak"] < 1, "unexpected song peak")
    run["transitions"] = game(GAME, "replay", REPLAYS/"transitions.json", "--offscreen", "--audio", "spatial")
    require(run["transitions"]["checks"] == 7, run["transitions"])
    run["wall"] = game(STAGE, "replay", WALL, "--offscreen", "--capture-frame", "180",
                       "--capture", PROOF/"wall.png")
    run["occlusion"] = speakers()
    run["stress"] = stress()
    game(GAME, "run", "--offscreen", "--capture", PROOF/"title.png")
    game(GAME, "replay", PERFECT, "--offscreen", "--capture", PROOF/"results.png")
    for name, mode in (("scene", ["--offscreen"]), ("ref-stage", ["--headless"])):
        game(STAGE, "replay", PERFECT, *mode, "--hide-ui", "--capture-frame", "412",
             "--capture", PROOF/(name+".png"))
    sdk = DIST/"sdk/Signal Run.app/Contents/MacOS/engine"
    run["signal"] = json.loads(output(sdk, "--headless"))
    require(run["signal"] == {"ticks": 120, "caught": 2, "missed": 0}, run["signal"])
    output(sdk, "--offscreen", PROOF/"signal.png")
    for name in ("title", "results", "scene", "wall", "signal"):
        verify_artwork(name+".png")
    verify_artwork("ref-stage.png", 640, 360)
    output("cc", "-std=c11", "-Wall", "-Wextra", "-Werror", ROOT/"tests/frame_check.c",
           "-o", "frame-check", "-framework", "CoreFoundation", "-framework", "CoreGraphics",
           "-framework", "ImageIO")
    run["image_difference"] = json.loads(output("./frame-check", PROOF/"game.png",
                                                  PROOF/"lean.png", PROOF/"scene.png",
                                                  PROOF/"ref-stage.png"))
    print("Compared full and lean UI, CPU and Metal", run["image_difference"])
    print("Verified save, restart, replay, transitions and independent speakers", run["occlusion"])
    save("summary.json", {"passed": True, "platform": "macos", "runs": run})


def devices():
    output(ROOT/"platform/macos/test-device.sh")
    checks = {}
    for mode, app in (("2d", GAME), ("3d", STAGE)):
        print(f"Checking silent {mode} playback with generated timestamped input", flush=True)
        trace = PROOF/f"device-{mode}.json"
        profile = PROOF/f"device-profile-{mode}"
        result = game(app, "test", "--device", "--record", trace, "--profile", profile,
                      "--no-inspection", "--combined-gpu")
        report = json.loads((profile/"profile.json").read_text())
        samples = report["samples"]
        require(len(samples) == report["total_frames"] == result["metrics"]["frames"] and
                len(samples) == len(report["details"]) and
                sum(s["audio_calls"] for s in samples) > 0 and
                sum(s["gpu_ns"] > 0 for s in samples) > 0.95*len(samples) and
                not report["gpu_split"] and report["inspection_frame"] is None and
                not list(profile.glob("*.ram")), "incomplete or misaligned device frame report")
        save(f"live-{mode}.json", result)
        replay = game(app, "replay", trace)
        save(f"live-replay-{mode}.json", replay)
        verify_score(result)
        verify_score(replay)
        require(result["state"] == replay["state"] and result["state"]["render"] == mode and
                result["metrics"]["audio_frames"] >= 1728000, result)
        checks[mode] = result["metrics"]
    save("device-summary.json", {"passed": True, "metrics": checks, "synthetic_input": True,
                                 "physical_latency_measured": False})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--device", action="store_true", help="also open the real output device silently")
    parser.add_argument("--device-only", action="store_true")
    opts = parser.parse_args()
    PROOF.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory() as folder:
        import os
        os.chdir(folder)
        if not opts.device_only:
            packages()
        if opts.device or opts.device_only:
            devices()
        os.chdir(ROOT)
