#!/usr/bin/env python3
"""Grade the two automatic device reports for the bundled Night Relay chart."""
import argparse
import json
import math
from pathlib import Path

MODES = {"2d": ("rhythm", 60, 240), "3d": ("spatial", 60, 480)}


def grade(data, mode):
    profile, target, block = MODES[mode]
    budget = 1e9 / target
    failures = []

    def expect(test, message):
        if not test:
            failures.append(message)

    def number(field):
        v = data.get(field)
        if type(v) in (int, float) and math.isfinite(v) and v >= 0:
            return v
        failures.append(f"{field} is missing or invalid")
        return 0

    if not isinstance(data, dict):
        raise ValueError("expected a JSON report object")
    expect(data.get("version") == 1 and data.get("platform") == "switch", "wrong format")
    expect(data.get("mode") == mode and data.get("profile") == profile, "wrong game profile")
    expect(data.get("inspection_frame") is None, "remove the .capture marker and run again for timing")
    expect(data.get("complete") is True and number("checks") == 1, "incomplete replay")
    for field in ("failure", "host_error", "session_error"):
        expect(field in data and data[field] is None, f"{field} reported")
    state = data.get("state")
    if not isinstance(state, dict):
        raise ValueError("missing state")
    for key, value in {"score": 98000, "perfect": 98, "miss": 0, "screen": "results",
                       "wall": mode == "3d", "render": mode, "song_sample": 1728000}.items():
        expect(state.get(key) == value, f"unexpected state.{key}")
    expect(number("chart_id") == 2403353812784845113, "unexpected chart")
    for field in ("music_underruns", "device_underruns", "input_drops", "rejected_commands"):
        expect(number(field) == 0, f"nonzero {field}")
    expect(number("audio_frames") >= 1728000 and number("audio_block") == block, "audio incomplete")
    expect(0 < number("mean_queue_ns") <= number("max_queue_ns"), "invalid audout queue data")
    for field in ("cpu", "gpu", "frame"):
        p95, p99 = number(f"{field}_p95_ns"), number(f"{field}_p99_ns")
        expect(0 < p95 <= p99, f"missing or inconsistent {field} timings")
        # Presentation is quantized by the display clock. Allow 5% interval jitter.
        expect(p95 <= budget * (1.05 if field == "frame" else 1), f"{field} p95 over budget")
    frames, span, fps = number("frames"), number("frame_span_ns"), number("fps")
    expect(36e9 <= span <= number("elapsed_ns"), "missing full-song frame timings")
    expect(abs(fps - (frames - 1) * 1e9 / max(span, 1)) < 0.01, "inconsistent fps")
    expect(fps >= 0.99 * target, f"below {target} fps target")
    limit = min(number("heap_limit_bytes"), number("budget_mib") * (1 << 20))
    expect(0 < number("heap_peak_bytes") <= limit, "heap budget exceeded or unmeasured")
    expect(number("peak_bytes") > 0 and number("gpu_bytes") > 0, "missing memory data")
    expect(number("min_render_height") in ([720] if mode == "2d" else [720, 540, 450, 360]),
           "unexpected render resolution")
    return {"passed": not failures, "mode": mode, "failures": failures,
            "target_fps": target, "fps": fps, "report": data}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="SD card's switch directory or copy")
    args = parser.parse_args()
    results = []
    for mode in MODES:
        path = args.directory / f"night-relay-{mode}.json"
        try:
            raw = json.loads(path.read_text())
            # Reject NaN, Infinity and float overflow before embedding a report.
            json.dumps(raw, allow_nan=False)
            results.append(grade(raw, mode))
        except (ValueError, OSError, OverflowError) as e:
            results.append({"passed": False, "mode": mode, "failures": [str(e)]})
    passed = all(r["passed"] for r in results)
    print(json.dumps({"passed": passed, "reports": results,
                      "scope": "Switch playback and frame budgets",
                      "physical_latency_measured": False}, allow_nan=False, indent=2))
    return int(not passed)


if __name__ == "__main__":
    raise SystemExit(main())
