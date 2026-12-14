"""Regression tests for the TV trace joins. Run with python -B -m unittest test_review_battle."""
import tempfile
import unittest
from pathlib import Path

from review_battle import action_rows, collect


class ReviewTest(unittest.TestCase):
    def setUp(self):
        self.lines = []
        self.n = 0
        self.note(0, "baseline", "cursor:0")

    def log(self, text):
        self.lines.append(f"BATTLE {text} level=arena")

    def note(self, seq, kind, detail, at=100):
        self.n += 1
        self.log(f"vfx start seq={seq} recipe=review:202:1:{self.n}:{kind}:0 "
                 f"part={detail} at_ms={at} play_ms={at}")

    def run_export(self):
        self.note(3, "frame", "n:9/s:110/dt:33.3/submit:118", 110)
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "test.log"
            log.write_text("\n".join(self.lines), encoding="utf-8")
            key, rows, warnings = collect(log)
        self.assertEqual(key, ("202", 1))
        return rows, warnings

    def test_shared_roll_does_not_duplicate_the_owners_throw(self):
        self.log("action_span actor=mage after_seq=0 through_seq=3 kind=cast result=applied")
        self.note(1, "event", "kind:spell_cast/actor:mage")
        for seq in (2, 3):
            self.note(seq, "event", f"kind:damage/target:t{seq}")
            self.note(seq, "roll", f"kind:Damage/cast:1/total:{seq}")
        self.log("vfx start seq=2 at_ms=101 recipe=dice.damage part=tray duration_ms=250 hit=none")
        self.log("vfx start seq=3 at_ms=105 recipe=perf:frame part=gpu-us duration_ms=7600 hit=none")
        self.note(2, "view", "bars:true/audio:muted/take:draw")
        rows, warnings = self.run_export()
        self.assertFalse(warnings)
        perf = next(r for r in rows if r[9] == "perf")
        self.assertEqual((perf[4], perf[5], perf[11]), (0, "", "models:3/us:7600"))
        actions = list(action_rows(rows))
        self.assertEqual([r[12] for r in actions], ["", "9", ""])
        self.assertEqual([r[23:26] for r in actions[1:]], [("2", "1", 2), ("3", "1", 2)])

    def test_step_uses_the_move_instead_of_the_current_cursor(self):
        self.note(2, "travel", "id:a/start:80/end:150")
        self.note(3, "plant", "actor:a/stage:95")
        self.log("audio play seq=0 at_ms=142 cause=step visual_ms=100 sound=step_grass")
        rows, _ = self.run_export()
        foot = next(r for r in rows if r[9] == "audio")
        self.assertEqual(foot[4], 2)
        self.assertIn("plant:a/logged_seq:0", foot[11])

    def test_simultaneous_footfalls_stay_unlinked(self):
        for seq, actor in enumerate(("a", "b"), 1):
            self.note(seq, "travel", f"id:{actor}/start:80/end:150")
            self.note(seq, "plant", f"actor:{actor}/stage:95")
        self.log("audio play seq=0 at_ms=142 cause=step visual_ms=100 sound=step_grass")
        rows, warnings = self.run_export()
        self.assertEqual(next(r[4] for r in rows if r[9] == "audio"), 0)
        self.assertEqual(warnings["simultaneous plants, step left unlinked"], 1)
