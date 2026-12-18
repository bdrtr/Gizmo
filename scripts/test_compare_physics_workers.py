"""Run with python3 -m unittest discover -s scripts -p test_compare_physics_workers.py."""

import io
import unittest
from unittest.mock import patch

import compare_physics_workers as profile


OUTPUT = """Fizik adımı: p95 7.100 ms | p99 8.000 ms
Medyan fizik adımı: 6.100 ms
Son durum hash: abcdef1234567890
Sürekli temas bildirimi: true | toplam çarpışma olayı: 120
Çözücü 4.200 ms | alt adımlardaki toplam ada 1600.0
Ada süreleri toplamı: sıralama 0.700 ms | hazırlık 2.000 ms
"""


STAGES = """En yavaş          2   8.000   0.500   1.000   6.000   0.501  -0.001
Kalan            19   5.000   0.500   1.000   3.000   0.400   0.100
"""


ISLANDS = """Ada En yavaş     0.500  4.000  1.000  0.500
Ada Kalan        0.200  2.000  0.500  0.300
"""


class ComparisonTests(unittest.TestCase):
    def compare(self, outputs, *args):
        argv = ["compare", "--baseline", "old", "--binary", "new", "--persisting", *args]
        with patch("sys.argv", argv), patch("sys.stdout", new_callable=io.StringIO) as out:
            with patch.object(profile.subprocess, "check_output", side_effect=outputs) as run:
                profile.main()
                return [list(map(str, call.args[0])) for call in run.call_args_list], out.getvalue()

    def test_rotates_pools_and_alternates_builds(self):
        eight = "Fizik havuzu: 8 iş parçacığı\n" + OUTPUT
        outputs = [OUTPUT, OUTPUT, eight, eight, eight, eight, OUTPUT, OUTPUT]
        calls, table = self.compare(outputs, "--rounds", "2", "--workers", "8")
        self.assertEqual([c[0] for c in calls], ["old", "new", "old", "new", "new", "old", "new", "old"])
        self.assertEqual([i for i, c in enumerate(calls) if "--workers" in c], [2, 3, 4, 5])
        self.assertTrue(all("--persisting" in c for c in calls))
        self.assertIn("120 events", table)
        self.assertIn("0.700", table)

    def test_pairs_rounds_even_when_current_runs_first(self):
        # Round two runs current first. Round three ties at timer precision.
        outputs = [OUTPUT.replace("6.100", value)
                   for value in ("4.000", "3.000", "1.500", "1.000", "0.000", "0.000")]
        _, table = self.compare(outputs, "--rounds", "3", "--workers")
        self.assertEqual(table.splitlines()[-1].split(),
                         ["default", "+0.0000", "1/3", "-1.000", "+0.500", "+0.000"])

    def test_single_build_omits_paired_report(self):
        with patch("sys.argv", ["compare", "--persisting", "--rounds", "1", "--workers"]):
            with patch("sys.stdout", new_callable=io.StringIO) as out:
                with patch.object(profile.subprocess, "check_output", return_value=OUTPUT):
                    profile.main()
                self.assertNotIn("Paired", out.getvalue())

    def test_slow_steps_pairs_before_taking_medians(self):
        # Paired deltas are -1, +3, -1. Subtracting the two medians would give +1.
        outputs = [OUTPUT + STAGES.replace("6.000", value)
                   for value in ("6.000", "5.000", "4.000", "1.000", "3.000", "2.000")]
        _, table = self.compare(outputs, "--frames", "21", "--slow-steps", "--workers")
        rows = [line.split() for line in table.splitlines() if "delta " in line and "default" in line]
        self.assertEqual([row[2] for row in rows], ["slowest", "rest"])
        self.assertEqual([row[6] for row in rows], ["-1.0000", "0.0000"])
        self.assertIn("-0.0010", table)

    def test_island_report_accepts_older_baseline_without_inventing_deltas(self):
        old = OUTPUT + STAGES
        _, table = self.compare([old, old + ISLANDS], "--frames", "21", "--slow-steps",
                                "--rounds", "1", "--workers")
        islands = table.split("Solver wall time")[1]
        self.assertIn("current", islands)
        self.assertNotIn("baseline", islands)
        self.assertNotIn("delta", islands)

    def test_island_report_compares_matching_groups(self):
        old = OUTPUT + STAGES + ISLANDS
        _, table = self.compare([old, old.replace("4.000", "3.750")], "--frames", "21",
                                "--slow-steps", "--rounds", "1", "--workers")
        islands = table.split("Solver wall time")[1]
        rows = [line.split() for line in islands.splitlines() if "delta" in line]
        self.assertEqual([row[4] for row in rows], ["-0.2500", "0.0000"])

    def test_incomplete_island_table_is_rejected(self):
        with self.assertRaises(ValueError):
            profile.parse_islands(ISLANDS.splitlines()[0])

    def test_slow_steps_rejects_missing_duplicate_or_malformed_groups(self):
        for output in ("", STAGES * 2, STAGES.replace("19", "20"), STAGES.replace("-0.001", "")):
            with self.subTest(output=output), self.assertRaises(ValueError):
                profile.parse_stages(output, 21)

    def test_slow_steps_requires_twenty_frames(self):
        with patch("sys.stderr", new_callable=io.StringIO) as err, self.assertRaises(SystemExit):
            self.compare([], "--slow-steps", "--frames", "19")
        self.assertIn("at least 20", err.getvalue())

    def test_default_only_checks_both_outputs(self):
        for old, new in [("120", "119"), ("abcdef", "bbcdef")]:
            with self.subTest(field=old), self.assertRaisesRegex(SystemExit, "Round 1, current"):
                self.compare([OUTPUT, OUTPUT.replace(old, new)], "--rounds", "1", "--workers")

    def test_wrong_event_mode_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "reporting mode"):
            self.compare([OUTPUT.replace("true", "false")], "--workers")

    def test_unexpected_worker_pool_is_rejected(self):
        four = "Fizik havuzu: 4 iş parçacığı\n" + OUTPUT
        for requested, output in [(8, OUTPUT), (8, four), (None, four)]:
            with self.subTest(requested=requested, output=output):
                with patch.object(profile.subprocess, "check_output", return_value=output):
                    with self.assertRaisesRegex(ValueError, "worker pool"):
                        profile.measure("new", 20, 180, requested, True)
