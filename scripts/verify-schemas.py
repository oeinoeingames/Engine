#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["jsonschema>=4.21,<5"]
# ///
"""Check the published JSON Schemas and test them against real engine files."""
import argparse
import json
from pathlib import Path
import subprocess
import tomllib

from jsonschema import Draft202012Validator

ROOT = Path(__file__).resolve().parents[1]
EXAMPLES = ROOT/"examples"
PROOF = ROOT/"dist/proof"


def check(proof):
    inputs = {
        "project": [EXAMPLES/name/"engine.toml" for name in ("night-relay", "orrery")],
        "chart": [EXAMPLES/"night-relay/assets/chart.json", EXAMPLES/"orrery/assets/notes.json"],
        "sdk-replay": sorted(EXAMPLES/name/"replays"/trace for name, trace in [
            ("alpine", "aa.json"), ("alpine", "lake.json"), ("ui-gallery", "menu.json"),
            ("lan-rooms", "rooms.json"), ("observatory", "transit.json"), ("signal-run", "basic.json"),
            ("lantern-trail", "journey.json"), ("prism-vault", "restore-the-vault.json"),
        ]),
        "replay": sorted((EXAMPLES/"night-relay/replays").glob("*.json")),
        "profile": [],
    }
    if proof:
        inputs["replay"].extend(PROOF/name for name in (
            "input.json", "arm-2d.json", "arm-3d.json", "device-2d.json", "device-3d.json"))
        inputs["profile"].append(PROOF/"tools/profile/profile.json")
        for mode in ("2d", "3d"):
            inputs["profile"].extend([
                PROOF/f"device-profile-{mode}/profile.json",
                ROOT/f"platform/switch/build-arm/trace-{mode}.profile.json",
            ])
    counts = {}
    for name, paths in inputs.items():
        schema = json.loads((ROOT/f"schemas/{name}.schema.json").read_bytes())
        Draft202012Validator.check_schema(schema)
        if proof:
            data = json.loads(subprocess.check_output(
                [ROOT/"target/release/engine", "schema", name, "--json"], cwd=ROOT, timeout=15))
            if not data["passed"] or data["schema"] != schema:
                raise RuntimeError(f"stale embedded schema for {name}")
        validator = Draft202012Validator(schema)
        for path in paths:
            value = tomllib.loads(path.read_text()) if path.suffix == ".toml" else json.loads(path.read_bytes())
            error = next(validator.iter_errors(value), None)
            if error:
                raise ValueError(f"{path.relative_to(ROOT)} {error.json_path} {error.message[:250]}")
        counts[name] = len(paths)
    return {"passed": True, "schemas": len(inputs), "inputs": sum(counts.values()), "files": counts}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--proof", action="store_true", help="also verify the release CLI and full Mac/ARM output")
    args = parser.parse_args()
    result = json.dumps(check(args.proof), indent=2)+"\n"
    if args.proof:
        (PROOF/"schemas.json").write_text(result)
    print(result, end="")
