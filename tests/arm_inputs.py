"""Produce C vectors from the same checked-in input fixture used by the Mac tests."""
import json
from pathlib import Path
trace = json.loads((Path(__file__).resolve().parents[1] / "examples/night-relay/replays/perfect.json").read_text())
buttons = ["lane0","lane1","lane2","lane3","confirm","back","pause","toggle_stage","quit","suspend","resume","toggle_wall"]
print("static const uint32_t duration = %d;" % trace["duration"])
print("static const uint32_t input_count = %d;" % len(trace["events"]))
print("static const uint32_t inputs[][2] = {")
for event in trace["events"]:
    print("{%d, %d}," % (event["sample"],buttons.index(event["action"])))
print("};")
