#!/usr/bin/env python3
"""Keep the acceptance ledger honest against docs/product-milestones.md.

The acceptance boxes live in prose across one document, and what stands
between each of them and being ticked lives in several others. That makes "meets
our requirements" unfalsifiable: nobody can say what is left without reading
everything, and a box can be ticked on a feeling.

The ledger gives each box a row. `asserted_by` names the test that would fail if
the claim stopped holding, and this script refuses a ticked box that has none.
`blocker` says what stands in the way -- not how hard the code is, but whether
finishing it needs a live account, independent review, root, a reboot
or an exclusive machine window.
That distinction is what separates work that can be finished from work that can
only be prepared, and it belongs in a file rather than in someone's head.

    scripts/acceptance-ledger.py           # verify
    scripts/acceptance-ledger.py --sync    # adopt new or relocated boxes and refresh the progress headline
"""

import argparse
import json
import re
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MILESTONES = ROOT / "docs/product-milestones.md"
LEDGER = ROOT / "docs/acceptance-ledger.json"

# Whether an open row blocks its declared release scope. The
# criteria are in docs/release-procedure.md; "no" always carries a reason,
# because a "no" without one is how a release quietly shrinks its own scope.
RELEASE = {"yes", "no"}
DEFAULT_SCOPE = "onedrive-1.0"
RELEASE_SCOPES = {"onedrive-1.0": "OneDrive 1.0", "full-icloud": "full iCloud"}


def release_scope(row: dict) -> str:
    # Existing ledgers did not carry a scope: their documented contract was
    # explicitly OneDrive 1.0, never all future providers.
    return row.get("release_scope", DEFAULT_SCOPE)


BLOCKERS = {
    "autonomous",
    "needs-live-account",
    "needs-independent-review",
    "needs-root",
    "needs-reboot",
    "needs-machine-window",
    "out-of-agreed-scope",
    "unclassified",
}


def boxes() -> list[dict]:
    """Every acceptance checkbox, with the milestone it belongs to."""
    found = []
    milestone = None
    scope = DEFAULT_SCOPE
    open_box = False
    for number, line in enumerate(MILESTONES.read_text().splitlines(), 1):
        scope_marker = re.match(r"^<!-- acceptance-release-scope: ([a-z0-9.-]+) -->$", line)
        if scope_marker:
            scope = scope_marker.group(1)
            open_box = False
            continue
        heading = re.match(r"^## (\d)\. (.+)$", line)
        if heading:
            milestone = (int(heading.group(1)), heading.group(2))
            open_box = False
            continue
        box = re.match(r"^- \[([ x])\] (.+)$", line)
        if box and milestone:
            found.append(
                {
                    "milestone": milestone[0],
                    "milestone_title": milestone[1],
                    "line": number,
                    "done": box.group(1) == "x",
                    "text": re.sub(r"\s+", " ", box.group(2)).strip(),
                }
            )
            if scope != DEFAULT_SCOPE:
                found[-1]["release_scope"] = scope
            open_box = True
            continue
        # A wrapped box continues on the indented lines directly beneath it.
        # Taking only the first line truncated two of the longest claims --
        # including the one naming the 24-hour churn gate -- so the ledger held
        # half a sentence and would not have noticed the other half being
        # reworded. A blank line, a heading or an unindented line ends the item;
        # without that, the last box swallowed the prose paragraph after it.
        if open_box and re.match(r"^ {2,}\S", line):
            found[-1]["text"] = re.sub(
                r"\s+", " ", found[-1]["text"] + " " + line
            ).strip()
            continue
        open_box = False
    return found


def classification(row: dict) -> str:
    """A row's blocker as a sortable name.

    A row whose `blocker` is null is already reported as a problem above, but the
    summary is printed first and `sorted` on a mix of `None` and `str` raises
    TypeError. The guard then dies with a traceback instead of saying which row
    is unclassified -- a script that fails illegibly is barely better than one
    that does not fail, and this one is what CI shows a person first.
    """
    return row.get("blocker") or "unclassified"


def summary(rows: list[dict]) -> dict:
    return {
        "boxes": len(rows),
        "ticked": sum(row["done"] for row in rows),
        "by_blocker": dict(sorted(Counter(map(classification, rows)).items())),
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--sync", action="store_true")
    parser.add_argument(
        "--allow-removal", action="store_true",
        help="allow --sync to discard rows and evidence for removed or reworded criteria",
    )
    parser.add_argument(
        "--blockers",
        action="store_true",
        help="list open blockers and explicit exclusions separately for each release scope",
    )
    args = parser.parse_args()

    current = boxes()
    ledger = json.loads(LEDGER.read_text())
    # The complete criterion text is the identity used to carry evidence
    # across relocations. Never silently choose between two such rows.
    duplicates = [
        f"duplicate criterion in {source}: {text[:80]}"
        for source, rows in (("document", current), ("ledger", ledger["rows"]))
        for text, count in Counter(row["text"] for row in rows).items() if count > 1
    ]
    if duplicates:
        print("\n".join(duplicates))
        return 1
    known = {row["text"]: row for row in ledger["rows"]}

    # Update only the current headline, preserving historical counts.
    document = MILESTONES.read_text()
    headline = re.search(
        r"^## Reading progress [^\n]+\n\n\*\*(\d+ of \d+ acceptance criteria met)\.\*\*",
        document, re.MULTILINE,
    )
    progress = f"{sum(box['done'] for box in current)} of {len(current)} acceptance criteria met"
    stale_headline = headline and headline.group(1) != progress

    added = [box for box in current if box["text"] not in known]
    removed = [text for text in known if text not in {b["text"] for b in current}]

    if args.sync:
        if removed and not args.allow_removal:
            print("Ledger unchanged. These criteria would lose their evidence:")
            for text in removed:
                print(f"  {text}")
            print("Check indentation or migrate the evidence before using --sync --allow-removal.")
            return 1
        rows = []
        for box in current:
            row = known.get(box["text"], {})
            rows.append(
                {
                    **box,
                    "blocker": row.get("blocker", "unclassified"),
                    "blocks_release": row.get("blocks_release"),
                    "release_note": row.get("release_note"),
                    "evidence": row.get("evidence"),
                    "asserted_by": row.get("asserted_by"),
                }
            )
        if stale_headline:
            MILESTONES.write_text(document[:headline.start(1)] + progress + document[headline.end(1):])
        ledger["rows"] = rows
        ledger["totals"] = summary(rows)
        LEDGER.write_text(json.dumps(ledger, indent=2) + "\n")
        print(f"synced: {len(added)} added, {len(removed)} removed")
        return 0

    problems = []
    if stale_headline:
        problems.append(f"stale progress headline: expected {progress}")
    for text in sorted(t["text"] for t in added):
        problems.append(f"box not in the ledger: {text[:80]}")
    for text in sorted(removed):
        problems.append(f"ledger row no longer in the document: {text[:80]}")

    for box in current:
        row = known.get(box["text"])
        if row is None:
            continue
        if any(row.get(key) != box[key] for key in ("milestone", "milestone_title", "line")):
            problems.append(f"stale source location for M{box['milestone']} line {box['line']}: {box['text'][:70]}")
        if release_scope(row) not in RELEASE_SCOPES:
            problems.append(f"unknown release scope: {release_scope(row)!r}")
        if release_scope(row) != release_scope(box):
            problems.append(f"ledger and source disagree on release scope: {box['text'][:70]}")
        if row["done"] != box["done"]:
            problems.append(
                f"ledger and document disagree on whether this is done: {box['text'][:70]}"
            )
        if box["done"] and not row.get("asserted_by"):
            problems.append(
                f"ticked with nothing asserting it: {box['text'][:70]}\n"
                "    Name the test that would fail if this stopped holding, or untick it."
            )
        if row.get("blocker") not in BLOCKERS:
            problems.append(f"unknown blocker {row.get('blocker')!r}: {box['text'][:60]}")
        # Only open rows can block; a ticked one is already out of the way.
        if not box["done"]:
            decision = row.get("blocks_release")
            if decision not in RELEASE:
                problems.append(
                    f"no release decision on an open row: {box['text'][:70]}\n"
                    "    Set blocks_release to \"yes\" or \"no\"; a \"no\" needs a release_note."
                )
            elif decision == "no" and not row.get("release_note"):
                problems.append(
                    f"said not to block a release without saying why: {box['text'][:70]}\n"
                    "    A \"no\" with no reason is how a release loses scope without anyone choosing to."
                )

    # The totals block is written only by --sync, and nothing used to check it, so
    # ticking a box left the summary behind. Anyone reading the JSON rather than
    # running this script then saw a stale count -- which is the exact failure this
    # file exists to prevent, one level up.
    totals = ledger.get("totals", {})
    expected = summary(ledger["rows"])
    for field, value in expected.items():
        if totals.get(field) != value:
            problems.append(
                f"totals.{field} says {totals.get(field)}, the rows say {value}; "
                "run --sync to rewrite the summary"
            )

    counts = expected["by_blocker"]
    print(
        f"{len(current)} acceptance boxes, {sum(b['done'] for b in current)} ticked; "
        + ", ".join(f"{n} {b}" for b, n in sorted(counts.items()))
    )
    if not problems:
        outside = sum(not row["done"] and classification(row) == "out-of-agreed-scope"
                      for row in ledger["rows"])
        print(f"Accepted now: {expected['ticked']}/{len(current)}. "
              f"If all remaining in-scope criteria pass: {len(current) - outside}/{len(current)}.")
    for scope, title in RELEASE_SCOPES.items():
        scoped = [r for r in ledger["rows"] if release_scope(r) == scope]
        blocking = [r for r in scoped if not r["done"] and r.get("blocks_release") == "yes"]
        waived = [r for r in scoped if not r["done"] and r.get("blocks_release") == "no"]
        print(
            f"{len(blocking)} open row(s) block {title}, {len(waived)} do not "
            "(scripts/acceptance-ledger.py --blockers lists them)"
        )
        pending = Counter(classification(row) for row in scoped if not row["done"])
        if pending:
            print(f"Open requirements for {title}: "
                  + ", ".join(f"{n} {name}" for name, n in sorted(pending.items())))
        if args.blockers:
            print(f"\nWhat stands between this and {title}:")
            for row in sorted(blocking, key=lambda r: (r["milestone"], r["line"])):
                print(f"  M{row['milestone']}  {row['text']} [{classification(row)}]")
            print(f"\nOpen, and deliberately not blocking {title}:")
            for row in sorted(waived, key=lambda r: (r["milestone"], r["line"])):
                print(f"  M{row['milestone']}  {row['text']} [{classification(row)}]")
                print(f"        {row.get('release_note', '')[:150]}")
    if problems:
        print("\n" + "\n".join(f"  {p}" for p in problems))
        print(
            "\nRun with --sync to adopt document changes, then classify and give "
            "each row its assertion."
        )
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
