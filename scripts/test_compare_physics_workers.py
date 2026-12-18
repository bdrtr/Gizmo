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
