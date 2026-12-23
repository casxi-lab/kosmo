"""Runs the tests of the shell's overlays, then the one of the page keys with
the commit back at the place where only a change of the application reaches it."""
import subprocess
import sys
from pathlib import Path

TEST = "palette_commits_the_picture_that_a_page_key_scrolls_to"
FILE = Path("desktop/shell/src/overlay.rs")
COMMIT = "self.overlay.commit_kept(session, renderer)?;\n"
NOTE = "        // A key that scrolls has a frame although the application is as before.\n"
OLD = "            }\n        }\n" + NOTE + "        " + COMMIT
NEW = "            }\n            " + COMMIT + "        }\n"


def run(*args):
    done = subprocess.run(["cargo", "test", "--locked", "--manifest-path", "desktop/Cargo.toml",
                           "-p", "kosmo-shell", "--lib", *args],
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    print(done.stdout[-6000:], flush=True)
    return done


bad = []
done = run()
good = done.returncode == 0 and f"{TEST} ... ok" in done.stdout
print(f"RESULT all as they are: {'pass' if good else 'DO NOT PASS'}", flush=True)
bad += [] if good else ["as it is"]
before = FILE.read_text()
if before.count(OLD) != 1:
    sys.exit(f"RESULT the place is there {before.count(OLD)} times")
FILE.write_text(before.replace(OLD, NEW))
done = run(TEST)
seen = done.returncode != 0 and "1 failed" in done.stdout
print(f"RESULT the commit only after a change: {'fails' if seen else 'NOT SEEN'}", flush=True)
bad += [] if seen else ["fault"]
FILE.write_text(before)
sys.exit(1 if bad else 0)
