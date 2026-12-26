#!/usr/bin/env python3
"""Verify SDK package activation, save continuity, rollback and diagnostics."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import release


GAMES = ("lantern-trail", "prism-vault")


def command(work, *args, stdin=None, env=None):
    return subprocess.run(args, cwd=work, input=stdin, env=env, capture_output=True,
                          text=True, encoding="utf-8", timeout=120)


def tool(work, *args, stdin=None, succeeds=True):
    result = command(work, sys.executable, release.ROOT / "scripts/release.py", *args, stdin=stdin)
    if succeeds:
        release.require(result.returncode == 0, result.stderr or result.stdout)
        return json.loads(result.stdout)
    release.require(result.returncode != 0, f"expected release operation to fail: {args[0]}")
    return result.stderr


def find_manifest(root, game):
    target = release.host_platform()
    matches = [p for p in root.resolve().rglob("manifest.json")
               if p.parent.name == target and p.parents[2].name == game]
    release.require(len(matches) == 1, f"expected one release under {root} for {game} on {target}")
    return matches[0]


def snapshot(directory):
    return {p.relative_to(directory).as_posix(): release.hash_file(p)[0]
            for p in directory.rglob("*") if p.is_file()}


def replay(work, install, release_info, storage, fixture, *, migrating_settings=False):
    binary = install / "builds" / release_info["build_id"] / "payload" / release_info["entrypoint"]
    trace = release.read_json(release.ROOT / "examples" / release_info["game"] / "replays" / fixture)
    if migrating_settings:
        for check in trace["checks"]:
            if check["expect"].get("settings_load") == "current":
                check["expect"]["settings_load"] = "migrated"
    request = {"trace": trace}
    env = {**os.environ, "RELAY_STORAGE_DIR": str(storage)}
    result = command(work, binary, "--engine-test", stdin=json.dumps(request), env=env)
    release.require(result.returncode == 0, result.stdout or result.stderr)
    report = json.loads(result.stdout)
    release.require(report.get("passed") and report.get("complete"), report)
    return report["state"]


def exercise(work, old_manifest, new_manifest, *, settings_v3_upgrade=False):
    old = release.load_manifest(old_manifest)
    new = release.load_manifest(new_manifest)
    game = old["game"]
    install_root = work / "installed"
    install = install_root / game
    options = ("--root", install_root)
    active = tool(work, "install", old_manifest, *options)
    release.require(active["build_id"] == old["build_id"], "unexpected baseline build")
    storage = work / "save"
    checkpoint = replay(work, install, old, storage, "checkpoint.json")
    original = snapshot(storage)
    release.require(bool(original), "baseline game did not persist progress")

    corrupt = work / "corrupt"
    corrupt.mkdir()
    shutil.copyfile(new_manifest, corrupt / "manifest.json")
    archive = corrupt / new["archive"]
    shutil.copyfile(new_manifest.parent / new["archive"], archive)
    with archive.open("ab") as stream:
        stream.write(b"checksum-test")
    active_state = install / "state.json"
    before = active_state.read_bytes()
    failure = tool(work, "update", corrupt / "manifest.json", *options, succeeds=False)
    release.require("checksum or size mismatch" in failure and before == active_state.read_bytes()
                    and snapshot(storage) == original, "invalid update changed active build or saves")

    active = tool(work, "update", new_manifest, *options)
    release.require(active["build_id"] == new["build_id"] and snapshot(storage) == original,
                    "valid update failed or changed saved files")
    rollback_probe = work / "rollback-save"
    shutil.copytree(storage, rollback_probe)
    updated_state = replay(work, install, new, storage, "resume.json",
                           migrating_settings=settings_v3_upgrade)
    after_resume = snapshot(storage)

    active = tool(work, "rollback", *options, "--game", game)
    release.require(active["build_id"] == old["build_id"] and snapshot(storage) == after_resume,
                    "rollback failed or changed saved files")
    restored_state = replay(work, install, old, rollback_probe, "resume.json")
    compared_state = dict(updated_state)
    if settings_v3_upgrade:
        release.require(compared_state.pop("render_resolution", None) == "720p",
                        "legacy settings did not default to 720p")
        if "settings_load" in restored_state:
            release.require(compared_state["settings_load"] == "migrated"
                            and restored_state["settings_load"] == "current",
                            "unexpected settings load states during migration")
            compared_state["settings_load"] = restored_state["settings_load"]
    release.require(restored_state == compared_state, "rolled back game resumed differently")

    tool(work, "launch", *options, "--game", game, "--", "--engine-test", stdin="{", succeeds=False)
    reports = list((install / "diagnostics").glob("*.json"))
    release.require(len(reports) == 1, "expected one local diagnostic")
    diagnostic = release.read_json(reports[0])
    release.require(diagnostic["build_id"] == old["build_id"] and diagnostic["exit_code"] != 0
                    and (diagnostic["stdout_tail"] or diagnostic["stderr_tail"]),
                    "diagnostic missing rolled back build ID or failure output")
    return {"game": game, "previous": old, "updated": new, "checkpoint": checkpoint,
            "resumed": updated_state, "saved_files": original, "corrupt_update_rejected": True,
            "rollback_matches": True, "diagnostic": diagnostic}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--updated", type=Path, required=True)
    parser.add_argument("--game", choices=GAMES, action="append")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--settings-v3-upgrade", action="store_true",
                        help="check the settings schema v2 to v3 render resolution migration")
    args = parser.parse_args()
    results = []
    for game in args.game or GAMES:
        old = find_manifest(args.baseline, game)
        new = find_manifest(args.updated, game)
        with tempfile.TemporaryDirectory(prefix=f"relay-{game}-upgrade-") as directory:
            results.append(exercise(Path(directory), old, new,
                                    settings_v3_upgrade=args.settings_v3_upgrade))
    args.out.parent.mkdir(parents=True, exist_ok=True)
    release.write_json(args.out, {"passed": True, "games": results})
    print(args.out)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"verify-release: {error}")
