"""Synthetic fixtures verify analysis code. They contain no device measurements."""
import tempfile
import unittest
import wave
from pathlib import Path

from scripts.check_switch import grade
from scripts.measure_latency import measure


class ReportTests(unittest.TestCase):
    def test_device_gate_rejects_missing_metrics_and_slow_frames(self):
        test = dict(version=1, platform="switch", mode="2d", profile="rhythm", checks=1,
                    complete=True, host_error=None, failure=None, session_error=None,
                    chart_id=2403353812784845113, fps=60, frame_span_ns=37000000000,
                    elapsed_ns=37100000000, frames=2221, audio_frames=1776000,
                    audio_block=240, mean_queue_ns=9500000, max_queue_ns=10000000,
                    music_underruns=0, device_underruns=0, input_drops=0, rejected_commands=0,
                    heap_limit_bytes=512 << 20, heap_peak_bytes=32 << 20, budget_mib=512,
                    gpu_bytes=12 << 20, peak_bytes=45 << 20, min_render_height=720,
                    state=dict(screen="results", score=98000, perfect=98, miss=0, wall=False,
                               render="2d", song_sample=1728000))
        for field in ("cpu", "gpu", "frame"):
            test[field + "_p95_ns"] = 15000000
            test[field + "_p99_ns"] = 16200000
        self.assertTrue(grade(test, "2d")["passed"])
        for bad in [dict(inspection_frame=0), dict(device_underruns=1), dict(frame_p95_ns=20000000),
                    dict(heap_peak_bytes=1 << 30), dict(fps=45), dict(gpu_p95_ns=0),
                    dict(cpu_p95_ns=None), dict(complete=False), dict(state={})]:
            self.assertFalse(grade(test | bad, "2d")["passed"])
        self.assertFalse(grade(test, "3d")["passed"])

    def test_paired_impulses_at_exact_sample_positions(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "synth.wav"
            rate = 48000
            for width in (2, 3, 4):
                for missing in (True, False):
                    pcm = bytearray(width * 2 * rate * 3)
                    for i, delay in enumerate([478, 479, 480, 481, 482]):
                        t = rate * i // 2 + 100
                        pcm[(2*t+1)*width-1] = 64
                        if not missing or i != 2:
                            pcm[(2*(t+delay)+2)*width-1] = 240
                    with wave.open(str(path), "wb") as f:
                        f.setparams((2, width, rate, 0, "NONE", ""))
                        f.writeframes(pcm)
                    result = measure(path)
                    self.assertEqual(result["passed"], not missing)
                    if not missing:
                        self.assertEqual(result["samples"], [478, 479, 480, 481, 482])
                        self.assertEqual(result["median_ms"], 10.0)
                        self.assertAlmostEqual(result["p95_ms"], 482 / 48)
