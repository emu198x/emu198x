#!/usr/bin/env python3
"""Check the vAmigaTS comparison and gate without the suite or an emulator."""

from __future__ import annotations

import csv
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import compare
import run


def frame_with(
    colour: tuple[int, int, int], at: tuple[int, int] | None = None
) -> bytearray:
    """A black 768x576 frame, optionally with one golden-window pixel set."""
    frame = bytearray(compare.FRAME_WIDTH * compare.FRAME_HEIGHT * 3)
    if at is not None:
        index = compare.frame_index(*at)
        assert index is not None
        frame[index : index + 3] = bytes(colour)
    return frame


def golden_with(
    colour: tuple[int, int, int], at: tuple[int, int] | None = None
) -> bytearray:
    golden = bytearray(compare.GOLDEN_WIDTH * compare.GOLDEN_HEIGHT * 3)
    if at is not None:
        gx, gy = at
        index = (gy * compare.GOLDEN_WIDTH + gx) * 3
        golden[index : index + 3] = bytes(colour)
    return golden


class CompareTests(unittest.TestCase):
    def test_matching_frame_passes(self) -> None:
        # $8AF drawn by Emu198x as nibble * 17; an older vAmiga golden stores
        # it one step off nibble * 16.
        result = compare.compare(
            frame_with((0x88, 0xAA, 0xFF), (300, 100)),
            golden_with((0x7F, 0x9F, 0xEF), (300, 100)),
        )
        self.assertEqual(result.differing, 0)
        self.assertEqual(result.palette, "plain")

    def test_one_pixel_shift_fails(self) -> None:
        # A check must be able to fail: the same pixel one column over differs
        # in two places.
        result = compare.compare(
            frame_with((0xFF, 0xFF, 0xFF), (301, 100)),
            golden_with((0xF0, 0xF0, 0xF0), (300, 100)),
        )
        self.assertEqual(result.differing, 2)

    def test_cutout_limits_the_comparison(self) -> None:
        golden = golden_with((0xF0, 0xF0, 0xF0), (300, 100))
        outside = (compare.TEXTURE_X, compare.TEXTURE_Y, compare.TEXTURE_X + 300, 311)
        result = compare.compare(frame_with((0, 0, 0)), golden, outside)
        self.assertEqual(result.differing, 0)
        self.assertLess(result.compared, compare.GOLDEN_WIDTH * compare.GOLDEN_HEIGHT)

    def test_adjusted_palette_is_identified_from_the_golden(self) -> None:
        colour = 0x8AF
        shade = compare.adjusted_rgb(colour)
        golden = bytearray(
            bytes(shade) * (compare.GOLDEN_WIDTH * compare.GOLDEN_HEIGHT)
        )
        frame = bytearray(
            bytes((0x88, 0xAA, 0xFF)) * (compare.FRAME_WIDTH * compare.FRAME_HEIGHT)
        )
        result = compare.compare(frame, golden)
        self.assertEqual(result.palette, "adjusted")
        self.assertEqual(result.differing, 0)
        wrong = bytearray(
            bytes((0x88, 0xAA, 0xEE)) * (compare.FRAME_WIDTH * compare.FRAME_HEIGHT)
        )
        self.assertEqual(compare.compare(wrong, golden).differing, result.compared)

    def test_superhires_frame_is_halved(self) -> None:
        wide = bytes(range(6)) * (compare.FRAME_WIDTH * compare.FRAME_HEIGHT)
        halved = compare.frame_from_rgb(wide)
        self.assertEqual(len(halved), compare.FRAME_WIDTH * compare.FRAME_HEIGHT * 3)
        self.assertEqual(halved[:6], bytes((0, 1, 2, 0, 1, 2)))


class ScriptTests(unittest.TestCase):
    def parse(self, text: str) -> run.Script:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "t.retrosh"
            path.write_text(text)
            return run.parse(path)

    def test_models(self) -> None:
        script = self.parse(
            "regression setup A500_ECS_1MB /tmp/kick13.rom\nwait 9 seconds\n"
        )
        self.assertEqual(run.model_for(script, "a2000"), "a2000")
        script = self.parse(
            "regression setup A500_OCS_1MB /tmp/k.rom\nmem set SLOW_RAM 0\namiga set VIDEO_FORMAT NTSC\n"
        )
        self.assertEqual(run.model_for(script, "a2000"), "a500-ntsc")

    def test_unsupported_commands_skip(self) -> None:
        script = self.parse(
            "regression setup A500_OCS_1MB /tmp/k.rom\ncpu set revision 68020\nkeyboard press 40\n"
        )
        self.assertEqual(sorted(script.unsupported), ["cpu 68020", "input"])

    def test_68010_runs_in_the_68000_socket(self) -> None:
        script = self.parse(
            "regression setup A500_ECS_1MB /tmp/kick13.rom\ncpu set revision 68010\n"
        )
        self.assertEqual(script.unsupported, [])
        self.assertEqual(script.cpu, "68010")
        self.assertEqual(self.parse("regression setup A500_ECS_1MB /tmp/k.rom\n").cpu, "")

    def test_cutout(self) -> None:
        script = self.parse("screenshot set cutout x1=196 y1=36 x2=908 y2=314\n")
        self.assertEqual(script.cutout, (196, 36, 908, 314))


class GateTests(unittest.TestCase):
    def check(
        self, rows: list[tuple[str, str, int]], baseline: list[tuple[str, str, int]]
    ) -> subprocess.CompletedProcess[str]:
        tmp = Path(tempfile.mkdtemp())
        for name, data in (("results.csv", rows), ("baseline.csv", baseline)):
            with open(tmp / name, "w", newline="") as handle:
                writer = csv.writer(handle)
                writer.writerow(["script", "status", "differing"])
                writer.writerows(data)
        return subprocess.run(
            [
                sys.executable,
                str(HERE / "check.py"),
                str(tmp / "results.csv"),
                "--baseline",
                str(tmp / "baseline.csv"),
            ],
            check=False,
            capture_output=True,
            text=True,
        )

    def test_lost_pass_fails(self) -> None:
        done = self.check(
            [("A/x/a.retrosh", "FAIL", 5), ("A/x/b.retrosh", "PASS", 0)],
            [("A/x/a.retrosh", "PASS", 0), ("A/x/b.retrosh", "PASS", 0)],
        )
        self.assertEqual(done.returncode, 1)
        self.assertIn("no longer passes: A/x/a.retrosh", done.stdout)

    def test_unrun_pass_fails(self) -> None:
        done = self.check(
            [("A/x/b.retrosh", "PASS", 0)], [("A/x/a.retrosh", "PASS", 0)]
        )
        self.assertEqual(done.returncode, 1)
        self.assertIn("(not run)", done.stdout)

    def test_new_pass_is_reported_but_allowed(self) -> None:
        done = self.check(
            [("A/x/a.retrosh", "PASS", 0)], [("A/x/a.retrosh", "FAIL", 9)]
        )
        self.assertEqual(done.returncode, 0)
        self.assertIn("newly passes: A/x/a.retrosh", done.stdout)

    def test_failing_scripts_moving_away_are_reported_not_failed(self) -> None:
        done = self.check(
            [("A/x/a.retrosh", "FAIL", 900), ("B/y/b.retrosh", "FAIL", 10)],
            [("A/x/a.retrosh", "FAIL", 100), ("B/y/b.retrosh", "FAIL", 50)],
        )
        self.assertEqual(done.returncode, 0)
        self.assertIn("1 closer, 1 further, 0 unchanged", done.stdout)
        self.assertIn("A/x: 100 -> 900", done.stdout)
        self.assertIn("+800 A/x/a.retrosh (100 -> 900)", done.stdout)


class KickstartTest(unittest.TestCase):
    def test_a_256k_rom_fills_a_512k_space_and_others_are_used_as_they_are(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            rom = Path(tmp) / "kick.rom"
            rom.write_bytes(bytes(range(256)) * 1024)
            doubled = run.full_size_kickstart(rom, Path(tmp))
            self.assertEqual(doubled.read_bytes(), rom.read_bytes() * 2)
            self.assertEqual(run.full_size_kickstart(doubled, Path(tmp)), doubled)


if __name__ == "__main__":
    unittest.main()
