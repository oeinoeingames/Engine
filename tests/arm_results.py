"""Compare desktop replays of input recorded by the freestanding ARM game."""
import json
from pathlib import Path
import sys
import subprocess
import tempfile

proof = Path(sys.argv[1])
root = Path(__file__).resolve().parents[1]
arm = root / "platform/switch/build-arm"
cli = root / "target/release/engine"


def diagnostic(*args):
    result = subprocess.run([cli, *args, "--json"], capture_output=True, text=True, check=True)
    return json.loads(result.stdout)


def check_dump(mode):
    # These files are produced by the Linux test host with the real freestanding
    # Rust game and zero hardware timings. Do not package them as device data.
    dump = arm/f"captured-{mode}.ram"
    profile = arm/f"trace-{mode}.profile.json"
    report = json.loads(profile.read_text())
    inspection = diagnostic("dump", "inspect", dump)
    names = {r["name"] for r in inspection["regions"]}
    expected = {"frame", "overlay"}
    if mode == "3d":
        expected |= {"vertices", "albedo", "normal"}
    if (names != expected or report["inspection_frame"] != 412
            or inspection["header"]["sample"] != 329600 or inspection["header"]["frame"] != 412
            or report["dump_id"] != inspection["fingerprint"]
            or report["details"][412]["sample"] != 329600):
        raise SystemExit(f"ARM {mode} dump is inconsistent")
    with tempfile.TemporaryDirectory() as target:
        result = diagnostic("analyze", profile, "--dump", dump, "--out", target)
        if (not result["passed"] or result["frames"] != 2221 or result["selected_frame"] != 412
                or not (Path(target)/"report.html").is_file()
                or (mode == "3d" and not (Path(target)/"graphics/occlusion.png").is_file())):
            raise SystemExit(f"ARM {mode} profile conversion failed")
    print(f"ARM64 {mode} frame 412 opened on desktop, {len(names)} initialized buffers")



for mode in ("2d", "3d"):
    check_dump(mode)
    capture = json.loads((proof/f"arm-{mode}.json").read_text())
    result = json.loads((proof/f"arm-result-{mode}.json").read_text())
    state = result["state"]
    expected = dict(screen="results", render=mode, perfect=98, score=98000,
                    miss=0, good=0, max_combo=98, wall=(mode == "3d"))
    if (not result["passed"] or not result["complete"] or result["checks"] != 1
            or result["source"] != capture["source"]
            or any(state[key] != value for key, value in expected.items())):
        raise SystemExit(f"ARM recording mismatch in {mode}: {result}")
    print(f"ARM64 {mode} input replayed on desktop: {len(capture['events'])} inputs, {state['score']} points")
