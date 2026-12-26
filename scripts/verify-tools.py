#!/usr/bin/env python3
"""Verify asset cooking, animation, graphics, profiling and opt-in networking.

Run after building the full release CLI. All network activity stays on the
loopback interface. The Mac branch runs Metal offscreen without device audio.
"""
import argparse
from array import array
import csv
import json
from pathlib import Path
import math
import os
import platform
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / "target/release/engine"
Mac = sys.platform == "darwin"
VIEWS = ("lit", "albedo", "normal", "roughness", "metallic", "uv", "depth",
         "shadow", "reflection", "emission", "occlusion", "wireframe", "overdraw", "triangle-id")


def require(ok, why):
    if not ok:
        raise RuntimeError(why)


def run(*args, ok=True):
    cmd = [CLI, *args, "--json"]
    result = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=360)
    try:
        data = json.loads(result.stdout)
    except ValueError as error:
        raise RuntimeError(f"{cmd} returned {result.stdout[:600]} {result.stderr[-600:]}") from error
    require((result.returncode == 0) == ok and data["passed"] == ok,
            f"{cmd} exit {result.returncode} {data} {result.stderr[-600:]}")
    return data


def load(path):
    return json.loads(path.read_text())


def check_image(path, width, height):
    data = path.read_bytes()
    require(data.startswith(b"\x89PNG\r\n\x1a\n"), path)
    require(struct.unpack_from(">II", data, 16) == (width, height), path)
    return data


def check_pfm(path):
    with path.open("rb") as f:
        require(f.readline() == b"PF\n", path)
        w, h = map(int, f.readline().split())
        require(float(f.readline()) == -1, path)
        pixels = array("f")
        pixels.fromfile(f, w*h*3)
        require(not f.read(1), "unexpected float data")
    if sys.byteorder != "little":
        pixels.byteswap()
    require(all(math.isfinite(p) for p in pixels) and 1 < max(pixels) <= 4.01,
            "HDR output lost its finite highlights")
    return {"width": w, "height": h, "max_linear": max(pixels),
            "channels_above_reference_white": sum(p > 1 for p in pixels)}


def metal_parity(asset, scratch):
    """Compare native Metal with the CPU rasterizer at the very same pose."""
    if not Mac:
        return None
    check = scratch/"compare-frame"
    subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", ROOT/"tests/frame_check.c",
                    "-o", check, "-framework", "CoreFoundation", "-framework", "CoreGraphics",
                    "-framework", "ImageIO"], check=True, timeout=60)
    reference, metal = scratch/"reference.png", scratch/"metal.png"
    results = {}
    for view in VIEWS[:11]:
        args = ["model", asset, "--time", "0.5", "--view", view, "--hdr", "sdr"]
        run(*args, "--capture", reference)
        run(*args, "--capture", metal, "--offscreen")
        delta = json.loads(subprocess.check_output([check, "--model", reference, metal], timeout=30))
        # A sub-texel shift in the shadow test can flip one of the nine PCF taps.
        mae, p99 = (1.5, 40) if view == "shadow" else (0.5, 4)
        require(delta["mae_8bit"] <= mae and delta["p99_max_rgb"] <= p99,
                f"Metal and reference disagree on {view}: {delta}")
        results[view] = delta
    print("Verified all 11 shared CPU and Metal views at 960 x 720.", flush=True)
    return results


def models(proof, scratch):
    src = ROOT/"examples/orrery/assets"
    scene = ROOT/"examples/observatory/assets/transit.rmodel"
    cooked = scratch/"model.rmodel"
    out = proof/"model.png"
    options = ["--time", "0.31", "--clip", "Transit"]
    data = run("model", src/"orrery.glb", "--target", "switch", "--environment", src/"studio.hdr",
               "--intensity", "0.85", "--yaw", "32", "--out", cooked, "--capture", out, *options)
    require(cooked.read_bytes() == scene.read_bytes(), "recook transit.rmodel after editing the source")
    m = data["model"]
    require(m["triangles"] == 27172 and len(m["materials"]) == 8 and
            m["skins"][0]["joints"] == 2 and m["clips"][0]["tracks"] == 11 and
            m["colored_vertices"] == 24 and m["morph_targets"] == 1, data)
    require(not m["warnings"] and m["atlas"]["bytes"] > 0, data)
    run("model", scene, "--capture", scratch/"copy.png", *options)
    require(check_image(out, 960, 720) == (scratch/"copy.png").read_bytes(), "cooked pixels differ")
    run("model", scene, "--time", "1.5", "--capture", scratch/"other.png")
    require(out.read_bytes() != (scratch/"other.png").read_bytes(), "animation did not advance")
    run("model", scene, "--clip", "Missing", ok=False)
    obj = run("model", src/"orrery.obj", "--target", "switch", "--capture", proof/"wavefront.png")["model"]
    require(obj["triangles"] == m["triangles"] and {s.replace("_"," ") for s in obj["materials"]} == set(m["materials"])
            and not obj["clips"] and obj["colored_vertices"] > 0 and obj["morph_targets"] == 0, obj)
    info = run("validate", "--project", "examples/orrery", "--target", "switch")
    require(info["model"]["clips"] == m["clips"] and info["working_set_estimate"] < 128*1048576, info)
    run("validate", "--project", "examples/orrery", "--target", "switch", "--budget-mib", "16", ok=False)
    run("build", "--project", "examples/orrery", "--target", "pak", "--out", scratch/"orrery")
    replay = run("test", "--pak", scratch/"orrery/game.pak", "--headless")
    require(replay["state"]["score"] == 98000 and replay["complete"], replay)
    print("Reproduced GLB, rig, OBJ+MTL and cooked preview. Packed replay completed.", flush=True)
    return {"glb": m, "obj": obj, "bytes": data["bytes"], "metal_parity": metal_parity(scene, scratch),
            "working_set_estimate": info["working_set_estimate"], "score": replay["state"]["score"]}


def profile(proof, scratch, browser):
    folder = proof/"profile"
    mode = ["--offscreen", "--hdr", "on", "--hdr-headroom", "4",
            "--hdr-capture", proof/"linear.pfm", "--capture", proof/"observatory.png"] if Mac else ["--headless"]
    args = ["profile", "--project", "examples/observatory", "--warmup", "5",
            "--capture-frame", "20", "--ram-dump"]
    result = run(*args, *mode, "--out", folder)
    require(result["checks"] == 8 and result["complete"] and result["ticks"] == 180, result)
    p = load(folder/"profile.json")
    require(len(p["samples"]) == len(p["details"]) == 181 and p["inspection_frame"] == 20, "frames")
    require(p["details"][20]["sample"] == 16000 and p["details"][20]["snapshot_ns"] > 0 and
            p["details"][20]["model_bytes"] > 1000000, "snapshot and model counters")
    require(p["samples"][20]["vertices"] == 27172*3, "submitted mesh changed")
    require(len(p["markers"]) == 361 and len({r["name"] for r in p["markers"]}) == 2, "named zones")
    require(len(load(folder/"trace.json")["traceEvents"]) > 181, "invalid trace")
    with (folder/"frames.csv").open() as f:
        require(len(list(csv.DictReader(f))) == 181, "truncated CSV")
    memory = load(folder/"memory.json")
    require({r["name"] for r in memory["dump"]["regions"]} ==
            {"frame", "overlay", "vertices", "albedo", "normal", "aux", "environment"}, "incomplete dump")
    require(memory["dump"]["fingerprint"] == p["dump_id"], "unmatched capture")
    check_image(folder/"graphics"/"overlay.png", 1280, 720)
    for name in VIEWS:
        check_image(folder/"graphics"/(name+".png"), 640, 360)
    summary = load(folder/"summary.json")
    require(summary["measured"] == 176 and summary["metrics"]["cpu_ns"]["p95"] > 0, summary)
    pfm = None
    if Mac:
        check_image(proof/"observatory.png", 1280, 720)
        pfm = check_pfm(proof/"linear.pfm")
        require(p["output"] == "offscreen-float" and p["output_headroom"] == 4, p["output"])
        for key in ["gpu_ns", "shadow_ns", "world_ns", "overlay_ns", "audio_ns"]:
            require(summary["metrics"][key]["p95"] > 0, key+" has no measurements")
        run(*args, "--headless", "--out", scratch/"cpu")
        require((folder/"frame.ram").read_bytes() == (scratch/"cpu/frame.ram").read_bytes(),
                "SDK headless and Metal did not capture identical game data")
        run("compare", folder, scratch/"cpu", ok=False)
    dump = folder/"frame.ram"
    recovery = scratch/"from-dump"
    run("analyze", folder, "--dump", dump, "--out", recovery)
    for name in VIEWS:
        layer = Path("graphics")/(name+".png")
        require((folder/layer).read_bytes() == (recovery/layer).read_bytes(), "layer changed "+name)
    run("compare", folder, recovery, "--max-regression", "0")
    pixel = run("dump", "pixel", dump, "320", "180")
    require(pixel["triangle"] and len(pixel["vertices"]) == 3, "expected mesh at canvas center")
    surface = pixel["surface"]
    require(0 <= surface["ambient_visibility"] <= 1 and len(surface["position"]) == 3
            and len(surface["reflection"]) == 3 and len(surface["uv"]) == 2, surface)
    brighter = run("dump", "pixel", dump, "320", "180", "--exposure-ev", "1")
    require(surface == brighter["surface"] and all(abs(a*2-b) < 1e-5 for a, b
            in zip(pixel["linear"], brighter["linear"])), "unexpected material change with exposure")
    run("dump", "pixel", dump, "320", "180", "--width", "320", ok=False)
    alternate = scratch/"other-frame"
    run("profile", "--project", "examples/observatory", "--ticks", "24", "--headless",
        "--ram-dump", "--capture-frame", "23", "--out", alternate)
    run("analyze", folder, "--dump", alternate/"frame.ram", "--out", scratch/"bad", ok=False)
    changes = run("dump", "diff", dump, alternate/"frame.ram")["changes"]
    changed = {c["name"] for c in changes if c["changed_bytes"]}
    require(changed == {"frame", "overlay", "vertices"}, changed)
    run("dump", "render", dump, "--view", "reflection", "--capture", scratch/"reflection.png")
    check_image(scratch/"reflection.png", 640, 360)
    flat, minimal = scratch/"flat", scratch/"minimal"
    run("profile", "--headless", "--ticks", "52", "--out", flat)
    run("profile", "--headless", "--ticks", "1", "--profile-capacity", "1",
        "--no-inspection", "--out", minimal)
    require(not (flat/"frame.ram").exists() and not (minimal/"graphics").exists(), "unexpected dump")
    if browser:
        env = dict(os.environ, RELAY_ENGINE=str(CLI))
        subprocess.run(["node", ROOT/"tests/report.cjs", *[d/"report.html" for d in (folder, flat, minimal)]],
                       check=True, env=env, timeout=100)
    print("Inspected 181 SDK frames, 361 zones, 14 debug layers and 7 initialized memory regions.", flush=True)
    return {"backend": p["backend"], "output": p["output"], "pfm": pfm, "report": "profile/report.html",
            "frames": len(p["samples"]), "warmup": p["warmup"], "markers": len(p["markers"]),
            "measured": summary["measured"], "worst_frame": summary["worst_frame"],
            "profile": {k: summary["metrics"][k] for k in ["allocations", "cpu_ns", "gpu_ns",
                        "scene_ns", "process_bytes", "model_bytes", "vertex_bytes"]},
            "changed_regions": sorted(changed), "picked_triangle": pixel["triangle"],
            "browser_interactions": browser, "headless_metal_match": True if Mac else None}


def multiplayer(proof, scratch):
    report = run("net", "demo", "--local")
    require(report["messages"] == 4 and report["disconnected"] and report["expired"] and
            not report["room"]["joinable"], report)
    settings = ["--offscreen", "--capture", proof/"lan-rooms.png", "--capture-frame", "12"] if Mac else ["--headless"]
    lobby = run("test", "--project", "examples/lan-rooms", *settings)
    require(lobby["checks"] == 3 and lobby["state"]["hosting"] and lobby["state"]["replies"] == 1, lobby)
    if Mac:
        check_image(proof/"lan-rooms.png", 1280, 720)
    project = scratch/"합주실"
    template = run("new", project, "--template", "lan")
    require(template["network"] == {"game": "relay.합주실", "protocol": 1}, template)
    generated = run("test", "--project", project, "--headless")
    require(generated["complete"] and generated["checks"] == 3 and
            generated["state"] == lobby["state"], "generated lobby missed the expected state")
    print("Discovered a loopback room, echoed both channels, removed stale listing.", flush=True)
    return {"loopback": report, "example": lobby["state"], "assertions": lobby["checks"],
            "template": template["network"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT/"dist/proof/tools")
    parser.add_argument("--browser", action="store_true", help="requires Node, Playwright and Chromium")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    for name in ("project", "profile", "sdk-replay", "chart", "replay"):
        run("schema", name)
    with tempfile.TemporaryDirectory() as work:
        scratch = Path(work)
        results = {"platform": platform.system(), "models": models(out, scratch),
                   "graphics": profile(out, scratch, args.browser), "network": multiplayer(out, scratch),
                   "physical_switch_tested": False, "physical_hdr_measured": False, "passed": True}
    (out/"checks.json").write_text(json.dumps(results, indent=2)+"\n")
    print("Tool verification passed.", out)


if __name__ == "__main__":
    main()
