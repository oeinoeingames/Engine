#!/usr/bin/env python3
"""Measure button-to-audio latency from stereo PCM with a common sample clock."""
import argparse
import json
import math
import statistics
import wave
from pathlib import Path


def measure(path, threshold=0.04, max_ms=300, min_pairs=5):
    if not (0 < threshold < 1 and 0 < max_ms < 1000 and min_pairs > 0):
        raise ValueError("expected 0 < threshold < 1, 0 < max_ms < 1000 and min_pairs > 0")
    with wave.open(str(path), "rb") as recording:
        rate, width = recording.getframerate(), recording.getsampwidth()
        if recording.getnchannels() != 2 or width not in (2, 3, 4) or rate < 8000:
            raise ValueError("record 16/24/32-bit stereo PCM at 8 kHz or higher")
        level = math.ceil(threshold * (1 << (width * 8 - 1)))
        holdoff = math.ceil(max_ms * rate / 1000)
        triggers, responses = [], []
        frame = 0
        while data := recording.readframes(4096):
            if len(data) % (2 * width):
                raise ValueError("truncated PCM frame")
            for offset in range(0, len(data), 2 * width):
                for lane, hits in enumerate((triggers, responses)):
                    i = offset + lane * width
                    sample = int.from_bytes(data[i:i + width], "little", signed=True)
                    if abs(sample) >= level and (not hits or frame - hits[-1] > holdoff):
                        hits.append(frame)
                frame += 1
        if frame != recording.getnframes():
            raise ValueError("truncated WAV recording")
    pairs, unmatched, earlier = [], [], []
    j = 0
    for press in triggers:
        while j < len(responses) and responses[j] < press:
            earlier.append(responses[j])
            j += 1
        if j < len(responses) and responses[j] - press <= holdoff:
            pairs.append(responses[j] - press)
            j += 1
        else:
            unmatched.append(press)
    earlier.extend(responses[j:])
    ms = [1000 * d / rate for d in pairs]
    return {
        "passed": len(pairs) >= min_pairs and not unmatched and not earlier,
        "scope": "recorded left trigger to right response threshold crossing",
        "sample_rate": rate, "threshold": threshold, "max_ms": max_ms,
        "pairs": len(pairs), "minimum_pairs": min_pairs, "samples": pairs,
        "median_ms": statistics.median(ms) if ms else None,
        "p95_ms": sorted(ms)[math.ceil(0.95 * len(ms)) - 1] if ms else None,
        "min_ms": min(ms, default=None), "max_observed_ms": max(ms, default=None),
        "unmatched_triggers": unmatched, "unmatched_responses": earlier,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recording", type=Path)
    parser.add_argument("--threshold", type=float, default=0.04)
    parser.add_argument("--max-ms", type=float, default=300)
    parser.add_argument("--min-pairs", type=int, default=5)
    args = parser.parse_args()
    try:
        report = measure(args.recording, args.threshold, args.max_ms, args.min_pairs)
    except (ValueError, EOFError, OSError, wave.Error) as error:
        report = {"passed": False, "error": str(error)}
    print(json.dumps(report, indent=2))
    return int(not report["passed"])


if __name__ == "__main__":
    raise SystemExit(main())
