"""Offline tests for the scheduled launch-review issue reconciler."""
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from sync_launch_reviews import main, plan


class LaunchReviews(unittest.TestCase):
    due = {"reviewed": [], "findings": [
        {"code": "review_overdue", "milestone": "report-alpha", "announced": "2027-01-10"}
    ]}

    def issue(self):
        create, = plan(self.due, [])
        self.assertEqual(create[:4], ("issue", "create", "--label", "launch-review"))
        return {"title": create[5], "body": create[7], "number": 14,
                "user": {"login": "github-actions[bot]"}, "state": "open"}

    def test_idempotent_edit_reopen_and_deduplicate(self):
        issue = self.issue()
        self.assertEqual(plan(self.due, [issue]), [])
        self.assertEqual(plan(self.due, [issue, dict(issue, number=15)]), [("issue", "close", "15")])
        self.assertEqual(plan(self.due, [dict(issue, state="closed")]), [("issue", "reopen", "14")])
        edit, = plan(self.due, [dict(issue, title="old title")])
        self.assertEqual(edit[:3], ("issue", "edit", "14"))

    def test_close_only_when_review_exists(self):
        issue = self.issue()
        reviewed = {"findings": [], "reviewed": ["report-alpha"]}
        self.assertEqual(plan(reviewed, [issue]), [("issue", "close", "14")])
        self.assertEqual(plan(reviewed, [dict(issue, user={"login": "alice"})]), [])
        self.assertEqual(plan(reviewed, [dict(issue, pull_request={})]), [])
        self.assertEqual(plan({"findings": [{"code": "section_missing"}], "reviewed": []}, [issue]), [])
        with self.assertRaises(ValueError):
            plan({"error": {"code": "BadDate"}}, [issue])

    @patch.dict("os.environ", {"GITHUB_REPOSITORY": "example/demo"})
    def test_label_created_only_if_absent(self):
        import json
        for labels, expected in [([[]], 1), ([[{"name": "launch-review"}]], 0)]:
            with patch.object(Path, "read_text", return_value=json.dumps(self.due)), \
                 patch("sync_launch_reviews.gh", side_effect=["[[]]", json.dumps(labels), "", ""]) as gh:
                main("fixture.json")
                self.assertEqual(sum(c.args[:2] == ("label", "create") for c in gh.call_args_list), expected)
                self.assertEqual(gh.call_args_list[-1].args[:2], ("issue", "create"))


if __name__ == "__main__":
    unittest.main()
