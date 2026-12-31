"""Issues for agents carry one kind, their evidence, and features stay within their share."""
from pathlib import Path
import runpy
import unittest

ROOT = Path(__file__).resolve().parent.parent
KIND = runpy.run_path(str(ROOT / "scripts/check-issue-kind"))


def issue(number, *labels, body="### Repro\n\nSee #12.", closed="2026-12-01T00:00:00Z"):
    return {"number": number, "body": body, "labels": [{"name": label} for label in labels],
            "state": "CLOSED" if closed else "OPEN", "stateReason": "COMPLETED" if closed else "", "closedAt": closed}


def ready(*labels, body="### Repro\n\nSee #12.", number=1000):
    return issue(number, "ready-for-agent", *labels, body=body, closed=None)


def history(new, total=50):
    return [issue(number, "feature" if number < new else "repair") for number in range(total)]


class IssueKind(unittest.TestCase):
    def problems(self, subject, others=()):
        return KIND["problems"](subject, list(others))

    def test_an_issue_needs_exactly_one_kind(self):
        self.assertTrue(self.problems(ready()))
        self.assertTrue(self.problems(ready("feature", "prevention")))
        self.assertFalse(self.problems(ready("feature")))

    def test_a_repair_says_who_found_it_and_how_to_repeat_it(self):
        for kind in ("repair", "feature-repair"):
            self.assertFalse(self.problems(ready(kind, "found-by-user")))
            self.assertTrue(self.problems(ready(kind)))
            self.assertTrue(self.problems(ready(kind, "found-by-user", body="It breaks.")))

    def test_prevention_names_its_evidence(self):
        self.assertFalse(self.problems(ready("prevention", body="Stops #12.")))
        self.assertFalse(self.problems(ready("prevention", body="https://github.com/o/r/actions/runs/5")))
        self.assertTrue(self.problems(ready("prevention", body="Tidier code.")))

    def test_a_feature_waits_when_the_share_is_used(self):
        self.assertFalse(self.problems(ready("feature"), history(9)))
        self.assertTrue(self.problems(ready("feature"), history(10)))
        self.assertFalse(self.problems(ready("repair", "found-by-user"), history(50)))
        self.assertFalse(self.problems(ready("prevention"), history(50)))
        older = [issue(number + 100, "feature", closed="2026-11-01T00:00:00Z") for number in range(20)]
        self.assertFalse(self.problems(ready("feature"), history(9) + older))

    def test_waiting_and_repairing_features_use_the_share(self):
        waiting = [ready("feature", number=900)]
        self.assertTrue(self.problems(ready("feature"), history(9, 49) + waiting))
        repaired = [issue(901, "feature-repair", closed="2026-12-02T00:00:00Z")]
        self.assertTrue(self.problems(ready("feature"), history(9, 49) + repaired))

    def test_parts_of_one_issue_count_once(self):
        parts = [issue(200 + number, "repair", body="Part of #7.", closed="2026-12-02T00:00:00Z") for number in range(40)]
        self.assertTrue(self.problems(ready("feature"), history(10, 49) + parts))
        features = [issue(300 + number, "feature", body="Part of #8.", closed="2026-12-02T00:00:00Z") for number in range(9)]
        self.assertFalse(self.problems(ready("feature"), history(0) + features))

    def test_a_feature_cannot_avoid_the_share(self):
        for body in ("Part of #3.", "Part of #999.", "Part of #1000."):
            self.assertTrue(self.problems(ready("feature", body=body), history(10)), body)
        mixed = [issue(500, "feature", "repair", closed="2026-12-02T00:00:00Z")]
        self.assertTrue(self.problems(ready("feature"), history(9, 49) + mixed))

    def test_only_finished_and_ready_issues_count(self):
        dropped = {**issue(600, "feature", "ready-for-agent"), "stateReason": "NOT_PLANNED", "closedAt": "2026-12-03T00:00:00Z"}
        idle = issue(601, "feature", closed=None)
        self.assertFalse(self.problems(ready("feature"), [*history(9, 49), dropped, idle]))
        self.assertFalse(self.problems(ready("feature", number=5), history(10)))


if __name__ == "__main__":
    unittest.main()
