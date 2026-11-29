"""Offline tests of retrain_forecaster.py's gate and publish (no training).

  uv run --frozen --project sidecar/scripts/retrain python -I sidecar/scripts/retrain/test_retrain.py

The end-to-end run (Rust dump -> this job -> Rust inference) is `cargo test -p kallbet-ai --test retrain`.
"""
import importlib.util
import json
import pathlib
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("retrain_forecaster", HERE / "retrain_forecaster.py")
rf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rf)


def meta(created_at, digest="ab" * 32, **extra):
    return {"name": "logreg-ext", "created_at": created_at, "data_sha256": digest, **extra}


class Gate(unittest.TestCase):
    def test_worse_than_the_anchor_is_refused(self):
        why = rf.gate({"log_loss": 0.62, "anchor_log_loss": 0.61}, None, 0.01)
        self.assertIn("worse than the anchor", why)

    def test_worse_than_the_previous_by_more_than_the_margin_is_refused(self):
        v = {"log_loss": 0.60, "anchor_log_loss": 0.65}
        self.assertIsNone(rf.gate(v, {"validation": {"log_loss": 0.595}}, 0.01))
        self.assertIn("previous model", rf.gate(v, {"validation": {"log_loss": 0.585}}, 0.01))

    def test_an_export_without_validation_only_meets_the_anchor(self):
        self.assertIsNone(rf.gate({"log_loss": 0.6, "anchor_log_loss": 0.65}, {"name": "x"}, 0.01))

    def test_no_validation_match_is_refused(self):
        self.assertIn("no validation Match", rf.gate({"log_loss": None}, None, 0.01))


class Publish(unittest.TestCase):
    def test_versions_are_complete_directories_and_old_ones_are_pruned(self):
        with tempfile.TemporaryDirectory() as tmp:
            models = pathlib.Path(tmp)
            for day in range(1, 5):
                rf.publish(models, "logreg-ext", meta(f"2026-11-0{day}T10:00:00Z"), {}, keep=2)
            names = [p.name for p in (models / "logreg-ext").iterdir()]
            self.assertEqual(sorted(names), ["20261103T100000Z-abababab", "20261104T100000Z-abababab"])
            newest = models / "logreg-ext" / "20261104T100000Z-abababab" / "logreg-ext.json"
            self.assertEqual(json.loads(newest.read_text())["created_at"], "2026-11-04T10:00:00Z")
            self.assertEqual(rf.previous_metadata(models, "logreg-ext")["created_at"], "2026-11-04T10:00:00Z")

    def test_a_failed_write_leaves_nothing_behind(self):
        with tempfile.TemporaryDirectory() as tmp:
            models = pathlib.Path(tmp)
            with self.assertRaises(ValueError):  # NaN is refused by the JSON writer
                rf.publish(models, "logreg-ext", meta("2026-11-01T10:00:00Z", bad=float("nan")), {}, keep=5)
            self.assertEqual(list((models / "logreg-ext").iterdir()), [])


if __name__ == "__main__":
    unittest.main()
