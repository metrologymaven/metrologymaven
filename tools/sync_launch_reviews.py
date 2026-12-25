"""Reconcile launch-review issues from a successful review-due JSON report.

Only issues opened by the workflow with its own marker and label are managed.
A malformed entry or a deleted announcement never implies that a review exists.
"""
import datetime
import json
import os
from pathlib import Path
import re
import subprocess
import sys

LABEL = "launch-review"
MARKER = re.compile(r"<!-- launch-review:([a-z0-9-]{3,32}) -->")


def gh(*args):
    proc = subprocess.run(["gh", *args], check=True, text=True, capture_output=True, timeout=120)
    return proc.stdout


def plan(report, issues):
    """Produce CLI arguments in milestone order, without making tracker calls."""
    if not isinstance(report.get("findings"), list) or not isinstance(report.get("reviewed"), list):
        raise ValueError("missing launch review report")
    overdue = {}
    for row in report["findings"]:
        if row["code"] == "review_overdue":
            overdue[row["milestone"]] = datetime.date.fromisoformat(row["announced"]).isoformat()
    reviewed = set(report["reviewed"])
    if reviewed.intersection(overdue):
        raise ValueError("inconsistent review report")
    managed = {}
    for issue in issues:
        marker = MARKER.match(issue.get("body") or "")
        if marker and "pull_request" not in issue and issue["user"]["login"] == "github-actions[bot]":
            managed.setdefault(marker[1], []).append(issue)

    actions = []
    for milestone in sorted(set(overdue).union(reviewed)):
        if not re.fullmatch(r"[a-z0-9-]{3,32}", milestone):
            raise ValueError("invalid milestone")
        existing = sorted(managed.get(milestone, []), key=lambda item: item["number"])
        if milestone in overdue:
            title = f"Post-launch review for {milestone}"
            body = (
                f"<!-- launch-review:{milestone} -->\n"
                f"The announcement for `{milestone}` was published on {overdue[milestone]}. "
                "Its review is more than 30 days past the announcement.\n\n"
                "Copy `launch/reviews/TEMPLATE.md` into a new Markdown file in that folder. "
                "Record the announcement date, link the issues and list any proposed criteria changes."
            )
            if not existing:
                actions.append(("issue", "create", "--label", LABEL, "--title", title, "--body", body))
                continue
            issue = existing.pop(0)
            number = str(issue["number"])
            if issue["state"] == "closed":
                actions.append(("issue", "reopen", number))
            if issue["title"] != title or issue["body"] != body:
                actions.append(("issue", "edit", number, "--title", title, "--body", body))
        for duplicate in existing:
            if duplicate["state"] == "open":
                actions.append(("issue", "close", str(duplicate["number"])))
    return actions


def main(path):
    report = json.loads(Path(path).read_text(encoding="utf-8"))
    repo = os.environ["GITHUB_REPOSITORY"]
    endpoint = f"repos/{repo}/issues?labels={LABEL}&state=all&per_page=100"
    pages = json.loads(gh("api", "--paginate", "--slurp", endpoint))
    actions = plan(report, (issue for page in pages for issue in page))
    if any(cmd[:2] == ("issue", "create") for cmd in actions):
        labels = json.loads(gh("api", "--paginate", "--slurp", f"repos/{repo}/labels?per_page=100"))
        if not any(label["name"] == LABEL for page in labels for label in page):
            gh("label", "create", LABEL, "--repo", repo, "--color", "197668",
               "--description", "Post-launch reviews due")
    for action in actions:
        gh(*action, "--repo", repo)


if __name__ == "__main__":
    main(sys.argv[1])
