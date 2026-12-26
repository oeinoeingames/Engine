"""Qualify the shipped roadmap examples with isolated processes and replay data."""
import argparse
from collections import Counter
from dataclasses import dataclass
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shutil
import statistics
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from zipfile import ZipFile


ROOT = Path(__file__).resolve().parents[1]
MIB = 1024 ** 2
RESOLUTION = (1280, 720)
WARMUP = 120
CPU_BUDGET_MS = 12.0
GPU_BUDGET_MS = 12.0
SOAK_ITERATIONS = 12
REFERENCES = ROOT / "tests" / "fixtures" / "roadmap"


@dataclass(frozen=True)
class Game:
    name: str
    title: str
    replay: str
    ending: dict
    peak_mib: int
    growth_mib: int
    select_next: int
    confirm: int
    increase: int
    play_frame: int


GAMES = (
    Game("lantern-trail", "Lantern Trail", "journey.json",
         {"screen": "results", "completed": 2, "sparks": 4, "scene": "tidal-garden"},
         384, 32, 2, 5, 4, 188),
    Game("prism-vault", "Prism Vault", "restore-the-vault.json",
         {"screen": "results", "aligned": 3, "gate": "open"}, 512, 48, 10, 12, 11, 87),
)


def require(test, description):
    if not test:
        raise RuntimeError(description)


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def write(path, value):
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def files(game):
    return ROOT / "examples" / game.name


def trace(game, name=None):
    return read(files(game) / "replays" / (name or game.replay))


def execute(command, cwd, *, timeout=900, **options):
    return subprocess.run(command, cwd=cwd, check=True, timeout=timeout, **options)


def build(game):
    execute(["cargo", "build", "--release", "--locked", "-p", game.name], ROOT)
    return ROOT / "target" / "release" / (game.name + (".exe" if os.name == "nt" else ""))


def extract(game, archive, destination):
    # Release archives are prepared by scripts/package.sh. Reject links out of the
    # extraction root before passing a macOS ZIP to ditto.
    with ZipFile(archive) as zip_file:
        for member in zip_file.infolist():
            name = Path(member.filename)
            require(not name.is_absolute() and ".." not in name.parts
                    and "\\" not in member.filename and ":" not in member.filename,
                    f"unsafe archive member {member.filename}")
            require((member.external_attr >> 16) & 0o170000 != 0o120000,
                    f"unexpected symbolic link in archive {member.filename}")
        if sys.platform != "darwin":
            zip_file.extractall(destination)
    if sys.platform == "darwin":
        execute(["ditto", "-x", "-k", archive, destination], destination.parent)
        return destination / (game.title + ".app") / "Contents" / "MacOS" / "engine"
    return destination / "engine.exe"


def assert_fields(observed, expected, label, tolerance=0):
    for field, value in expected.items():
        actual = observed.get(field)
        equal = actual == value
        if tolerance and isinstance(actual, (int, float)) and isinstance(value, (int, float)):
            equal = abs(actual - value) <= tolerance
        require(field in observed and equal, f"{label}.{field}: expected {value!r}, got {actual!r}")


def replay(binary, cwd, storage, report, input_trace, *, frame=None, tools=None, content=None):
    request = {"trace": input_trace, "offscreen": frame is not None or tools is not None}
    if frame is not None:
        request.update(capture=str(report.with_suffix(".png")), capture_frame=frame)
    if tools is not None:
        request["tools"] = tools
    env = {**os.environ, "RELAY_STORAGE_DIR": str(storage)}
    env.pop("RELAY_CONTENT_DIR", None)
    if content is not None:
        env["RELAY_CONTENT_DIR"] = str(content)
    result = subprocess.run([binary, "--engine-test"], cwd=cwd, text=True,
                            encoding="utf-8", input=json.dumps(request),
                            env=env,
                            capture_output=True, timeout=900)
    if result.stderr:
        report.with_suffix(".stderr.txt").write_text(result.stderr, encoding="utf-8")
    try:
        data = json.loads(result.stdout)
    except ValueError as error:
        raise RuntimeError(f"{report.stem}: invalid replay output ({result.returncode}): "
                           f"{result.stderr[:500]} {result.stdout[:500]}") from error
    write(report, data)
    require(result.returncode == 0 and data.get("passed") is True
            and data.get("complete") is True and data.get("ticks") == input_trace["ticks"]
            and data.get("checks") == len(input_trace["checks"]),
            f"{report.stem}: replay failed: {data.get('failure') or data.get('error') or data}")
    return data


def storage_cli(storage, operation, *arguments):
    engine = ROOT / ("engine.cmd" if os.name == "nt" else "engine")
    result = execute([engine, "storage", "--dir", storage, operation, *arguments, "--json"],
                     ROOT, text=True, stdout=subprocess.PIPE)
    return json.loads(result.stdout)["data"]


def percentile(values, q):
    return sorted(values)[math.ceil(q * len(values)) - 1]


def profile_summary(profile, cycles, game, output):
    samples = profile["samples"]
    require(len(samples) == profile["total_frames"], "profile samples were truncated")
    require(len(samples) > 2 * WARMUP, "performance trace too short")
    steady = samples[WARMUP:]
    dimensions = {(sample["render_width"], sample["render_height"]) for sample in steady}
    require(dimensions == {RESOLUTION}, f"unexpected render resolution {dimensions}")
    gpu_samples = [sample["gpu_ns"] for sample in steady if sample["gpu_ns"] > 0]
    result = {
        "frames": len(samples),
        "cycles": cycles,
        "resolution": RESOLUTION,
        "warmup_frames": WARMUP,
        "cpu_p95_ms": percentile([s["cpu_ns"] for s in steady], .95) / 1e6,
        "gpu_p95_ms": percentile(gpu_samples, .95) / 1e6 if gpu_samples else None,
        "gpu_sample_coverage": len(gpu_samples) / len(steady),
        "process_peak_mib": profile["process_peak_bytes"] / MIB,
        "virtual_seconds": (len(samples) - 1) / 60,
    }
    require(all(s["process_bytes"] > 0 for s in steady), "missing process-memory samples")
    # Compare medians of steady windows to resist a single transient allocation.
    result["process_growth_mib"] = (statistics.median(s["process_bytes"] for s in steady[-WARMUP:])
                                    - statistics.median(s["process_bytes"] for s in steady[:WARMUP])) / MIB
    write(output, result)
    require(0 < result["cpu_p95_ms"] <= CPU_BUDGET_MS, f"CPU budget: {result}")
    require(result["gpu_sample_coverage"] >= .95, f"insufficient GPU timing coverage: {result}")
    require(result["gpu_p95_ms"] <= GPU_BUDGET_MS, f"GPU budget: {result}")
    require(0 < result["process_peak_mib"] <= game.peak_mib, f"peak memory budget: {result}")
    require(result["process_growth_mib"] <= game.growth_mib, f"memory growth budget: {result}")
    return result


def compare_images(path, reference):
    from PIL import Image, ImageChops, ImageStat

    with Image.open(path) as original:
        require(original.size == RESOLUTION, f"{path.name}: expected {RESOLUTION}, got {original.size}")
        thumbnail = original.convert("RGB").resize((160, 90), Image.Resampling.BOX)
    means = ImageStat.Stat(thumbnail).stddev
    require(max(means) >= 12, f"{path.name}: frame lacks visible contrast")
    with Image.open(reference) as expected:
        expected = expected.convert("RGB")
        require(expected.size == thumbnail.size, f"{reference.name}: invalid reference size")
        difference = ImageChops.difference(thumbnail, expected)
    mean_error = sum(ImageStat.Stat(difference).mean) / 3
    red, green, blue = difference.split()
    maximum = ImageChops.lighter(ImageChops.lighter(red, green), blue)
    outlier_ratio = sum(maximum.histogram()[33:]) / (160 * 90)
    require(mean_error <= 8 and outlier_ratio <= .10,
            f"{path.name}: frame differs from {reference.name}, "
            f"mean error {mean_error:.2f}, changed fraction {outlier_ratio:.3f}")
    return {"mean_error": mean_error, "outlier_ratio": outlier_ratio, "rgb_stddev": means}


def offset_trace(full, offset, result):
    result["events"].extend({**e, "sample": e["sample"] + 800 * offset} for e in full["events"])
    for check in full["checks"]:
        if offset and check["tick"] == 0:
            # Returning to the title can leave a completed level behind the menu.
            # The next New Game action is responsible for resetting progress.
            result["checks"].append({"tick": offset, "expect": {"screen": "title"}})
        else:
            result["checks"].append({**check, "tick": check["tick"] + offset})


def press(tick, action):
    return [{"sample": 800 * tick, "action": action, "value": 32767},
            {"sample": 800 * (tick + 2), "action": action, "value": 0}]


def soak_trace(game, full, cycles):
    result = {"version": 2, "seed": full["seed"], "events": [], "checks": []}
    for cycle in range(cycles):
        offset = cycle * (full["ticks"] + 20)
        offset_trace(full, offset, result)
        end = offset + full["ticks"]
        if cycle == cycles - 1:
            break
        for tick, action in [(end + 3, game.select_next), (end + 9, game.confirm)]:
            result["events"].extend(press(tick, action))
    result["ticks"] = end
    return result


def data_only(game, binary, tmp, out):
    content = tmp / "content"
    shutil.copytree(files(game) / "levels", content / "levels")
    replay_input = trace(game)
    if game.name == "lantern-trail":
        index = content / "levels" / "index.json"
        last = index.parent / "tidal-garden.json"
        bonus = read(last)
        bonus["properties"]["label"] = "QUALIFICATION GROVE"
        write(index.parent / "qualification-grove.json", bonus)
        garden = read(last)
        garden["transitions"] = [
            {"trigger": "arch", "target": {"scene": "qualification-grove", "spawn": "west"}},
        ]
        write(last, garden)
        settings = read(index)
        settings["scenes"].append({"id": "qualification-grove", "path": "qualification-grove.json"})
        write(index, settings)
        # At the final arch, the data variant should take a transition instead of ending.
        replay_input["checks"] = [c for c in replay_input["checks"]
                                  if c["tick"] < replay_input["ticks"]
                                  and c["expect"].get("screen") != "results"]
        expected = {"scene": "qualification-grove"}
    else:
        index = content / "project.levels.json"
        shutil.copyfile(files(game) / index.name, index)
        shutil.copytree(files(game) / "assets", content / "assets")
        shutil.copyfile(content / "levels" / "vault.json", content / "levels" / "qualification-vault.json")
        settings = read(index)
        settings["scenes"].append({"id": "qualification-vault", "path": "levels/qualification-vault.json"})
        settings["start"]["scene"] = "qualification-vault"
        write(index, settings)
        for check in replay_input["checks"]:
            if check["expect"].get("scene") == "vault":
                check["expect"]["scene"] = "qualification-vault"
        expected = {**game.ending, "scene": "qualification-vault"}
    replay_input["checks"].append({"tick": replay_input["ticks"], "expect": expected})
    result = replay(binary, content, tmp / "scene-storage", out / "data-only.json",
                    replay_input, content=content)
    return result["state"]


def inspect_title(game, binary, outside, storage, report, expected):
    return replay(binary, outside, storage, report, {
        "version": 2, "seed": 3, "ticks": 5, "events": [],
        "checks": [{"tick": 5, "expect": {"screen": "title", **expected}, "tolerance": 0.000001}],
    })


def saved_preferences(game, music, effects, scale):
    if game.name == "lantern-trail":
        return {"music_volume": music, "effects_volume": effects, "text_scale": scale}
    return {"settings": {"music_percent": round(100 * music), "effects_percent": round(100 * effects),
                         "text_percent": round(100 * scale), "locale": "ko", "rebindings": 0}}


def settings_migration(game, binary, previous, outside, tmp, out, resolution_supported):
    storage = tmp / "migration"
    old_settings = {"version": 1, "music_volume": .2, "effects_volume": .7, "locale": "ko"}
    storage_cli(storage, "put", "settings", json.dumps(old_settings))
    before = saved_preferences(game, .2, .7, 1.0)
    after = saved_preferences(game, .3, .8, 1.5)
    events = []
    for tick, action in enumerate([game.select_next, game.confirm, game.increase, game.select_next,
                                   game.increase, game.select_next, game.increase], 1):
        events.extend(press(tick * 4, action))
    changed = replay(previous or binary, outside, storage, out / "settings-migrate.json", {
        "version": 2, "seed": 3, "ticks": 34, "events": events,
        "checks": [{"tick": 1, "expect": {"screen": "title", **before}, "tolerance": 0.000001},
                   {"tick": 34, "expect": {"screen": "settings", **after}, "tolerance": 0.000001}],
    })
    saved = json.loads(storage_cli(storage, "get", "settings")["value"])
    require(saved["version"] in ({2, 3} if previous else {3 if resolution_supported else 2}),
            f"unexpected settings version: {saved}")
    assert_fields(saved, {"music_volume": .3, "effects_volume": .8, "text_scale": 1.5,
                          "locale": "ko"}, "settings")
    write(out / f"settings-v{saved['version']}.json", saved)
    if saved["version"] == 3:
        assert_fields(saved, {"render_resolution": "720p"}, "settings")
    if resolution_supported:
        after["render_resolution"] = "720p"
    if game.name == "prism-vault":
        assert_fields(changed["state"], {"settings_load": "migrated"}, "settings migration")
        after["settings_load"] = "migrated" if resolution_supported and saved["version"] == 2 else "current"
    inspect_title(game, binary, outside, storage, out / "settings-restart.json", after)

    # Create one newer generation after stable preferences, then corrupt just that bank.
    storage_cli(storage, "put", "qualification", "interrupted write")
    banks = list(storage.glob("data.[01]"))
    require(len(banks) == 2, "expected two settings storage banks")
    newest = max(banks, key=lambda bank: int.from_bytes(bank.read_bytes()[8:16], "little"))
    newest.write_bytes(b"incomplete save")
    if game.name == "prism-vault":
        after["storage_recovered"] = True
    recovered = inspect_title(game, binary, outside, storage, out / "settings-recovered.json", after)
    return {"menu": changed["state"], "recovered": recovered["state"]}


def cpu_and_storage(game, binary, previous, outside, tmp, out):
    baseline = trace(game)
    first = replay(binary, outside, tmp / "first", out / "headless.json", baseline)
    assert_fields(first["state"], game.ending, game.name)
    repeated = replay(binary, outside, tmp / "repeated", out / "headless-repeat.json", baseline)
    require(first["state"] == repeated["state"], f"{game.name}: final state is not deterministic")
    if game.name == "prism-vault":
        replay(binary, outside, tmp / "sealed", out / "sealed-iris.json",
               trace(game, "sealed-iris.json"))

    storage = tmp / "restart"
    stored = replay(previous or binary, outside, storage, out / "checkpoint.json",
                    trace(game, "checkpoint.json"))
    checkpoint = json.loads(storage_cli(storage, "get", "checkpoint")["value"])
    require(checkpoint["version"] == 1 and checkpoint["data"], f"invalid checkpoint: {checkpoint}")
    write(out / "saved-checkpoint.json", checkpoint)
    resume_trace = trace(game, "resume.json")
    if "render_resolution" in first["state"] and "render_resolution" not in stored["state"]:
        # Older packages wrote v2 player settings. Keep every progress and
        # preferences assertion while expecting the v3 reader to migrate them.
        for check in resume_trace["checks"]:
            if check["expect"].get("settings_load") == "current":
                check["expect"]["settings_load"] = "migrated"
    resumed = replay(binary, outside, storage, out / "resume.json", resume_trace)
    storage_cli(storage, "put", "checkpoint", '{"version":1,"data":{"damaged":true}}')
    inspect_title(game, binary, outside, storage, out / "checkpoint-corrupt.json", {"can_continue": False})
    return first, resumed


def metal(game, binary, outside, tmp, out, cycles):
    full = trace(game)
    result = {}
    for label, frame in [("title", 0), ("play", game.play_frame), ("results", full["ticks"])]:
        report = out / f"metal-{label}.json"
        data = replay(binary, outside, tmp / f"capture-{label}", report, full, frame=frame)
        require(data["metrics"]["backend"] == "metal-offscreen", f"unexpected Metal result: {data}")
        result[label] = {
            "frame": frame,
            **compare_images(report.with_suffix(".png"), REFERENCES / f"{game.name}-{label}.png"),
        }
    combined_trace = soak_trace(game, full, cycles)
    profile_path = out / "metal-soak"
    profile_path.mkdir()
    report = profile_path / "replay.json"
    elapsed = time.monotonic()
    data = replay(binary, outside, tmp / "soak-storage", report, combined_trace,
                  tools={"profile_dir": str(profile_path), "capacity": combined_trace["ticks"] + 1,
                         "split_passes": False})
    result["soak_wall_seconds"] = round(time.monotonic() - elapsed, 3)
    require(data["metrics"]["backend"] == "metal-offscreen", f"unexpected Metal result: {data}")
    result["soak"] = profile_summary(read(profile_path / "profile.json"), cycles,
                                     game, profile_path / "summary.json")
    return result


def window_probe(tmp):
    # Inspect only this process's Quartz window metadata. Screen-recording and
    # accessibility permissions are unnecessary for the window dimensions.
    list_window = """
    import CoreGraphics
    import Foundation
    let pid = Int(CommandLine.arguments[1])!
    let windows = CGWindowListCopyWindowInfo(
        [.optionAll, .excludeDesktopElements], kCGNullWindowID
    ) as? [[String: Any]] ?? []
    let gameWindows = windows.filter {
        $0[kCGWindowOwnerPID as String] as? Int == pid &&
        $0[kCGWindowLayer as String] as? Int == 0
    }
    let bounds = gameWindows.compactMap { $0[kCGWindowBounds as String] }
    print(String(data: try JSONSerialization.data(withJSONObject: bounds), encoding: .utf8)!)
    """
    helper = tmp / "list-window.swift"
    helper.write_text(list_window, encoding="utf-8")
    return helper


def window_bounds(helper, cwd, pid):
    query = execute(["xcrun", "swift", helper, str(pid)], cwd, timeout=15,
                    capture_output=True, text=True)
    return [w for w in json.loads(query.stdout) if w["Width"] >= 320 and w["Height"] >= 180]


def native_window(binary, outside, tmp, out):
    helper = window_probe(tmp)
    env = {**os.environ, "RELAY_STORAGE_DIR": str(tmp / "launch-storage")}
    env.pop("RELAY_CONTENT_DIR", None)
    with (out / "native-launch.log").open("wb") as log:
        with subprocess.Popen([binary], cwd=outside, stdout=log, stderr=log, env=env) as child:
            try:
                for _ in range(8):
                    require(child.poll() is None, f"game exited during native launch: {child.returncode}")
                    windows = window_bounds(helper, outside, child.pid)
                    if windows:
                        result = {"window_bounds_points": windows, "process_alive": child.poll() is None}
                        write(out / "native-launch.json", result)
                        return result
                    time.sleep(.25)
                raise RuntimeError("no native game window found")
            finally:
                if child.poll() is None:
                    child.terminate()
                    try:
                        child.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        child.kill()


def native_case(binary, outside, storage, report, replay_path, capture=None, window_helper=None):
    command = [binary, "--play-actions", replay_path]
    if capture:
        command += ["--capture", capture]
    env = {**os.environ, "RELAY_STORAGE_DIR": str(storage)}
    env.pop("RELAY_CONTENT_DIR", None)
    windows = []
    with report.with_suffix(".log").open("wb") as log:
        with subprocess.Popen(command, cwd=outside, env=env, stdout=subprocess.PIPE, stderr=log,
                              text=True, encoding="utf-8") as child:
            deadline = time.monotonic() + 60
            try:
                if window_helper:
                    while child.poll() is None:
                        require(time.monotonic() < deadline, "native replay timed out")
                        windows.extend(window_bounds(window_helper, outside, child.pid))
                        time.sleep(.15)
                stdout, _ = child.communicate(timeout=max(1, deadline - time.monotonic()))
            finally:
                if child.poll() is None:
                    child.kill()
    require(child.returncode == 0, f"{report.stem} failed ({child.returncode}): {stdout}")
    data = json.loads(stdout)
    write(report, data)
    expected = read(replay_path)
    require(data.get("complete") and data.get("ticks") == expected["ticks"],
            f"{report.stem} incomplete: {data}")
    for check in expected["checks"]:
        if check["tick"] == expected["ticks"]:
            assert_fields(data["state"], check["expect"], report.stem, check.get("tolerance", 0))
    metrics = data.get("display", data.get("metrics"))
    require(metrics["backend"] == "metal" and metrics["gpu_p95_ns"] > 0
            and metrics["audio_frames"] > 0 and metrics["input_drops"] == 0
            and metrics["underruns"] == 0,
            f"{report.stem} GPU, audio, or input check failed: {metrics}")
    return metrics, windows


def native_replay(game, binary, outside, tmp, out):
    # These options open the regular game window on macOS, where the host writes
    # its own drawable capture without screen-recording access.
    from PIL import Image, ImageStat

    results = {}
    for label, filename in [("journey", game.replay), ("checkpoint", "checkpoint.json"),
                            ("resume", "resume.json")]:
        replay_path = files(game) / "replays" / filename
        capture = out / "native-results.png" if label == "journey" else None
        metrics, _ = native_case(binary, outside, tmp / "native-save", out / f"native-{label}.json",
                                 replay_path, capture)
        results[label] = metrics
        if capture:
            with Image.open(capture) as image:
                require(max(ImageStat.Stat(image.convert("RGB")).stddev) >= 12,
                        "native results capture lacks visible contrast")
                results["native_capture_size"] = image.size
    return results


def resolution_replay(game, binary, outside, tmp, out):
    from PIL import Image, ImageStat

    helper = window_probe(tmp)
    expected_extents = {
        "render-resolution.json": [[1280, 720], [1920, 1080], [2560, 1440],
                                   [3840, 2160], [960, 540], [1280, 720]],
        "render-resolution-persist.json": [[1280, 720], [1920, 1080], [2560, 1440]],
        "render-resolution-restore.json": [[2560, 1440]],
        "render-resolution-max.json": [[1280, 720], [1920, 1080], [2560, 1440], [3840, 2160]],
    }
    persistent = tmp / "resolution-save"
    storage_cli(persistent, "put", "settings", json.dumps({
        "version": 2, "master_volume": .85, "music_volume": .6, "effects_volume": .7,
        "text_scale": 1., "locale": "en", "rebindings": [],
    }))
    results = {}
    common_window = set()
    for filename, extents in expected_extents.items():
        stem = Path(filename).stem
        store = persistent if stem in {"render-resolution-persist", "render-resolution-restore"} else tmp / stem
        capture = out / f"{stem}.png"
        fixture = files(game) / "replays" / (
            "render-resolution.json" if stem == "render-resolution-max" else filename)
        # The final hold leaves time to observe Quartz bounds after the last preset
        # change, even if the release machine presents at a lower refresh rate.
        input_trace = read(fixture)
        if stem == "render-resolution-max":
            stop = next(c["tick"] for c in input_trace["checks"]
                        if c["expect"].get("render_resolution") == "2160p")
            input_trace["ticks"] = stop
            input_trace["events"] = [e for e in input_trace["events"] if e["sample"] <= stop * 800]
            input_trace["checks"] = [c for c in input_trace["checks"] if c["tick"] <= stop]
        input_trace["ticks"] += 120
        input_trace["checks"].append({
            **input_trace["checks"][-1], "tick": input_trace["ticks"],
        })
        extended = tmp / filename
        write(extended, input_trace)
        metrics, windows = native_case(binary, outside, store, out / filename, extended,
                                       capture, helper)
        require(metrics.get("render_extents") == extents,
                f"{stem}: expected actual render extents {extents}, got {metrics.get('render_extents')}")
        require(len(windows) >= 2, f"{stem}: too few window samples: {windows}")
        dimensions = Counter((w["Width"], w["Height"]) for w in windows)
        # Quartz also reports intermediate AppKit opening/closing animation
        # bounds. Compare the stable bounds sampled repeatedly during the replay.
        (stable, observations), = dimensions.most_common(1)
        require(observations > len(windows) / 2, f"{stem}: window bounds failed to stabilize: {dimensions}")
        common_window.add(stable)
        with Image.open(capture) as image:
            require(list(image.size) == extents[-1],
                    f"{stem}: expected native capture of {extents[-1]}, got {image.size}")
            require(max(ImageStat.Stat(image.convert("RGB")).stddev) >= 12,
                    f"{stem}: native capture lacks visible contrast")
            results[stem] = {
                "render_extents": extents, "capture_size": image.size,
                "window_samples": len(windows), "window_bounds_points": stable,
                "observed_bounds_points": [
                    {"bounds": bounds, "samples": count} for bounds, count in dimensions.most_common()
                ],
            }
            if game.name == "lantern-trail":
                results[stem]["canvas_extents"] = metrics["canvas_extents"]
    require(len(common_window) == 1, f"resolution changed the Quartz window bounds: {common_window}")
    saved = json.loads(storage_cli(persistent, "get", "settings")["value"])
    assert_fields(saved, {"version": 3, "render_resolution": "1440p", "master_volume": .85,
                          "music_volume": .6, "effects_volume": .7, "text_scale": 1.,
                          "locale": "en", "rebindings": []}, "resolution settings")
    write(out / "render-resolution-settings.json", saved)

    capture = out / "render-resolution-offscreen.png"
    fixture = files(game) / "replays" / "render-resolution-restore.json"
    replay(binary, outside, persistent, capture.with_suffix(".json"), read(fixture), frame=10)
    with Image.open(capture) as image:
        require(image.size == RESOLUTION, f"offscreen capture size unexpectedly changed: {image.size}")
        results["offscreen_capture_size"] = image.size
    write(out / "render-resolution-summary.json", results)
    return results


def archive_in(root, game):
    target = "macos" if sys.platform == "darwin" else "windows"
    archives = list(root.resolve().rglob(f"{game.name}-*-{target}*.zip"))
    require(len(archives) == 1, f"expected one {target} archive for {game.name}: {archives}")
    return archives[0]


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="new directory for evidence")
    parser.add_argument("--archives", type=Path,
                        help="directory containing one platform ZIP per selected game, recursively")
    parser.add_argument("--previous-archives", type=Path,
                        help="older releases used to write the checkpoint and settings before restart")
    parser.add_argument("--game", choices=[game.name for game in GAMES], action="append")
    parser.add_argument("--metal", action="store_true", help="capture and profile offscreen Metal")
    parser.add_argument("--soak-cycles", type=int, default=SOAK_ITERATIONS,
                        help="number of complete journeys in the Metal soak, from 2 to 120")
    parser.add_argument("--native-window", action="store_true",
                        help="launch the macOS game and detect a native Quartz window")
    parser.add_argument("--native-replay", action="store_true",
                        help="play native Metal window replays and verify the host audio frame count")
    parser.add_argument("--resolution", action="store_true",
                        help="verify Metal presets in both menus, persistence, and Quartz window bounds")
    return parser.parse_args()


def main():
    args = parse_args()
    require(sys.platform in {"darwin", "win32"}, "qualification targets macOS and Windows")
    require(not args.metal or sys.platform == "darwin", "Metal requires macOS")
    require(not args.native_window or sys.platform == "darwin", "window detection requires macOS")
    require(not args.native_replay or sys.platform == "darwin", "native replay requires macOS")
    require(not args.resolution or sys.platform == "darwin", "Metal resolution checks require macOS")
    require(2 <= args.soak_cycles <= 120, "Metal soak requires 2 to 120 cycles")
    require(not args.previous_archives or args.archives, "previous releases require --archives")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    machine = {"platform": platform.platform(), "arch": platform.machine(),
               "processor": platform.processor(), "mode": "package" if args.archives else "source"}
    if sys.platform == "darwin":
        for key in ("hw.model", "machdep.cpu.brand_string", "hw.memsize"):
            machine[key] = subprocess.check_output(["sysctl", "-n", key], text=True).strip()
    write(out / "machine.json", machine)
    combined = {}
    for game in GAMES:
        if args.game and game.name not in args.game:
            continue
        print(f"Qualifying {game.title}", flush=True)
        game_out = out / game.name
        game_out.mkdir()
        with TemporaryDirectory(prefix=game.name + "-qualification-") as tmp:
            tmp = Path(tmp)
            outside = tmp / "working-directory"
            outside.mkdir()
            previous = None
            if args.archives:
                archive = archive_in(args.archives, game)
                binary = extract(game, archive, tmp / "extract")
                write(game_out / "archive.json",
                      {"file": archive.name, "sha256": hashlib.sha256(archive.read_bytes()).hexdigest()})
                if args.previous_archives:
                    old = archive_in(args.previous_archives, game)
                    previous = extract(game, old, tmp / "previous-extract")
                    write(game_out / "previous-archive.json",
                          {"file": old.name, "sha256": hashlib.sha256(old.read_bytes()).hexdigest()})
            else:
                binary = build(game)
            start = time.monotonic()
            first, resumed = cpu_and_storage(game, binary, previous, outside, tmp, game_out)
            combined[game.name] = {"ending": first["state"], "resumed": resumed["state"],
                                   "elapsed_seconds": round(time.monotonic() - start, 3)}
            combined[game.name]["settings"] = settings_migration(
                game, binary, previous, outside, tmp, game_out, "render_resolution" in first["state"])
            if not args.archives:
                combined[game.name]["data_only"] = data_only(game, binary, tmp, game_out)
            if args.native_window:
                combined[game.name]["native_window"] = native_window(binary, outside, tmp, game_out)
            if args.native_replay:
                combined[game.name]["native_replay"] = native_replay(game, binary, outside, tmp, game_out)
            if args.resolution:
                combined[game.name]["resolution"] = resolution_replay(game, binary, outside, tmp, game_out)
            if args.metal:
                combined[game.name]["metal"] = metal(game, binary, outside, tmp, game_out, args.soak_cycles)
            write(out / "summary.json", combined)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
