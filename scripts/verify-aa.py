"""Run a paused camera through live AA changes and compare Metal captures."""
import json
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
PLAYER = DIST / "sdk/Alpine.app/Contents/MacOS/engine"
TRACE = json.loads((ROOT / "examples/alpine/replays/aa.json").read_text())


def replay(check=None):
    request = {"trace": TRACE, "offscreen": check is not None}
    if check:
        mode = check["expect"]["aa"]
        path = DIST / f"aa-{mode}-{check['tick']}.png"
        request.update(capture=str(path), capture_frame=check["tick"])
    run = subprocess.run([PLAYER, "--engine-test"], text=True, input=json.dumps(request),
                         stdout=subprocess.PIPE, check=True, timeout=90)
    report = json.loads(run.stdout)
    if not report["passed"] or not report["complete"]:
        raise RuntimeError(report)
    if check:
        return path


if __name__ == "__main__":
    replay()
    images = {}
    for check in TRACE["checks"]:
        mode = check["expect"]["aa"]
        path = replay(check)
        if mode in images and path.read_bytes() != images[mode].read_bytes():
            raise RuntimeError("same camera and AA produced different pixels after switching")
        images[mode] = path
    if images["off"].read_bytes() == images["fxaa"].read_bytes():
        raise RuntimeError("FXAA did not change the diagonal edges")
    for mode, path in images.items():
        print(mode, path)
