"""Runs the test of the palette's first picture with two faults that it must see."""
import subprocess
import sys
from pathlib import Path

ARGS = "-p kosmo-shell --lib palette_opens_with_the_picture_of_its_last_round".split()
KEEP = "overlay.keep_frame(surface_id, std::mem::take(&mut out.frames));\n"
FILE = Path("desktop/shell/src/overlay.rs")
FAULTS = [
    ("the frame of the first round is dropped", "        " + KEEP + "        if reveal", "        if reveal"),
    ("the frame of the second round is dropped", "            " + KEEP, ""),
]
bad = []
for name, old, new in [("as it is", "", "")] + FAULTS:
    before = FILE.read_text()
    if old:
        if before.count(old) != 1:
            print(f"RESULT {name}: the place is there {before.count(old)} times", flush=True)
            bad.append(name)
        FILE.write_text(before.replace(old, new))
    done = subprocess.run(["cargo", "test", "--locked", "--manifest-path", "desktop/Cargo.toml", *ARGS],
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    print(done.stdout[-5000:], flush=True)
    seen = done.returncode != 0 and "1 failed" in done.stdout
    passed = done.returncode == 0 and "1 passed" in done.stdout
    good = seen if old else passed
    print(f"RESULT {name}: {'fails' if seen else 'passes' if passed else 'DID NOT RUN'}", flush=True)
    if not good:
        bad.append(name)
    FILE.write_text(before)
sys.exit(1 if bad else 0)
