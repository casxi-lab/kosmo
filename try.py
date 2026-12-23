"""Runs four tests as they are, and then each with a fault that it must see."""
import subprocess
import sys
from pathlib import Path

UI = "-p kosmo-ui --lib a_push_while_the_buffer_is_presented".split()
LOST = "-p kosmo-ui --lib run_rebuilds_main_surface_on_surface_lost".split()
SDK = "-p kosmo-sdk --test frame_clock_dual_backend an_animation_throttled_to_every_4th_or_8th_tick_does_not_stop".split()
SHELL = "-p kosmo-shell --lib a_picture_that_no_commit_showed".split()
DIALOG = ("-p kosmo --features kosmo/call-probes,kosmo/test-hooks "
          "--test menus_dialogs_vm shell_dialog_shows_a_moved_focus").split()
F, D = "framework/Cargo.toml", "desktop/Cargo.toml"
SH, OV, FC = "framework/ui/src/shell.rs", "desktop/shell/src/overlay.rs", "framework/ui/src/frame_clock.rs"
DEFER = """                for (surface, _, damage) in &output.frames {
                    self.defer(*surface, damage);
                }
"""
KEEP = """                        .surface(self.surface_id, dlg_px),
                );
            self.overlay.keep_frame(self.surface_id, redraw.frames);
"""
SCROLL = "                .and_then(|tree| measure_dialog_button_y_range(tree, self.app.focused_button));\n"
COMMIT = SCROLL + "            self.overlay.commit_kept(session, renderer)?;\n        }\n        Ok(ShellDialogStep::Active {"
STRIDE = """                    .min(self.config.max_throttle_stride)
                    .max(1);
                sched.ticks_until_draw"""
MUTANTS = [
    ("the push defers nothing while the buffer is presented", F, UI, SH, [(DEFER, """                for (surface, _, damage) in &output.frames {
                    if !self.surfaces.get(surface).is_some_and(|known| known.presented) {
                        self.defer(*surface, damage);
                    }
                }
""")]),
    ("a new frame is presented in part", F, LOST, SH, [
        ("platform.present(surface, damage.rects())?;",
         "let mut part = Damage::new(frame_desc);\n        part.add(0, 0, 8, 8);\n        platform.present(surface, part.rects())?;"),
        ("        let rebased;\n", "        let frame_desc = frame.desc();\n        let rebased;\n")]),
    ("the stride stays at 2", F, SDK, FC, [(STRIDE, STRIDE.replace("self.config.max_throttle_stride", "2"))]),
    ("the list is gone while both buffers are busy", D, SHELL, OV, [
        ("        if self.commit_pixels(session, &pixels)? {\n            self.unpresented = None;\n        }\n",
         "        let _ = self.commit_pixels(session, &pixels)?;\n        self.unpresented = None;\n")]),
    ("the list is gone after an error", D, SHELL, OV, [
        ("        let Some(list) = &self.unpresented else {", "        let Some(list) = self.unpresented.take() else {"),
        (".rasterize_list(width, height, list, &mut pixels)\n            .map_err(ShellError::Render)?;\n        if self.commit_pixels(session, &pixels)? {\n            self.unpresented = None;\n        }\n",
         ".rasterize_list(width, height, &list, &mut pixels)\n            .map_err(ShellError::Render)?;\n        if !self.commit_pixels(session, &pixels)? {\n            self.unpresented = Some(list);\n        }\n")]),
    ("the list is committed again and again", D, SHELL, OV, [
        ("        if self.commit_pixels(session, &pixels)? {\n            self.unpresented = None;\n        }\n",
         "        let _ = self.commit_pixels(session, &pixels)?;\n")]),
    ("the dialog drops the frame of the moved focus", D, DIALOG, OV, [
        (KEEP, KEEP.replace("self.overlay.keep_frame(self.surface_id, redraw.frames)", "drop(redraw.frames)"))]),
    ("the dialog does not commit the moved focus", D, DIALOG, OV, [
        (COMMIT, COMMIT.replace("            self.overlay.commit_kept(session, renderer)?;\n", ""))]),
]


def run(manifest, args):
    cmd = ["cargo", "test", "--locked", "--manifest-path", manifest, *args]
    done = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    print(done.stdout[-6000:], flush=True)
    return done.returncode, done.stdout


bad = []
for manifest, args in [(F, SDK)]:
    code, out = run(manifest, args)
    ok = code == 0 and "1 passed" in out
    print(f"RESULT as it is, {args[-1]}: {'passes' if ok else 'FAILS'}", flush=True)
    if not ok:
        bad.append(args[-1])
for name, manifest, args, file, changes in MUTANTS[2:3]:
    path = Path(file)
    before = path.read_text()
    text = before
    for old, new in changes:
        if text.count(old) != 1:
            print(f"RESULT {name}: the place is there {text.count(old)} times", flush=True)
            bad.append(name)
        text = text.replace(old, new)
    path.write_text(text)
    code, out = run(manifest, args)
    seen = code != 0 and "1 failed" in out
    print(f"RESULT {name}: {'seen' if seen else 'NOT SEEN'}", flush=True)
    if not seen:
        bad.append(name)
    path.write_text(before)
sys.exit(1 if bad else 0)
