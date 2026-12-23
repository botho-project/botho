"""The versioned provisional rubric keeps its weights on unscored legacy rows."""

from pathlib import Path
import re
import sys
import unittest

_HERE = Path(__file__).resolve().parent
_SKILL_ROOT = _HERE.parent
_REPO_ROOT = _HERE.parents[3]
if str(_REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(_REPO_ROOT))

from anvil.lib.critics import _parse_ip_uspto_dimensions, aggregate
from anvil.lib.review_schema import Kind, Review


class LegacyNullWeightTests(unittest.TestCase):
    def test_every_missing_weight_matches_the_published_rubric(self):
        rubric = _SKILL_ROOT / "rubric.md"
        weights = dict(
            re.findall(r"^\| (\d+) \| [^|]+ \| (\d+) \|", rubric.read_text(), re.M)
        )
        self.assertEqual(len(weights), 9)
        data = {"dimensions": dict.fromkeys(weights)}
        rows = _parse_ip_uspto_dimensions(data, "anvil-ip-provisional-v1")
        self.assertEqual(
            {row.dimension: row.max for row in rows},
            {name: int(value) for name, value in weights.items()},
        )
        self.assertTrue(all(row.score is None for row in rows))

    def test_summary_id_and_explicit_maximum(self):
        rows = _parse_ip_uspto_dimensions(
            {
                "rubric": {"id": "anvil-ip-provisional-v1"},
                "dimensions": {"1": None, "3": {"score": 3, "weight": 4}},
            }
        )
        self.assertEqual([(row.score, row.max) for row in rows], [(None, 8), (3, 4)])

    def test_unversioned_and_other_rubrics_preserve_the_historical_default(self):
        for rubric in (None, "other-version"):
            rows = _parse_ip_uspto_dimensions({"dimensions": {"1": None}}, rubric)
            self.assertEqual((rows[0].score, rows[0].max), (None, 5))

    def test_aggregate_accepts_bare_null_and_rejects_contradictory_weights(self):
        def review(tag, entry):
            scores = _parse_ip_uspto_dimensions(
                {"dimensions": {"1": entry}}, "anvil-ip-provisional-v1"
            )
            return Review(
                schema_version="1",
                kind=Kind.JUDGMENT,
                version_dir="example.1",
                critic_id=tag,
                scores=scores,
                threshold=7,
            )

        owner = review("s112", {"score": 7, "weight": 8})
        for group in ([owner, review("other", None)], [review("other", None), owner]):
            result = aggregate(group)
            self.assertEqual((result.total, result.scores[0].max), (7, 8))
        with self.assertRaisesRegex(ValueError, "inconsistent max"):
            aggregate([owner, review("other", {"score": None, "weight": 9})])


if __name__ == "__main__":
    unittest.main()
