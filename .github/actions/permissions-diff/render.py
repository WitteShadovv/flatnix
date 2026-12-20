#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""The report of the permissions-diff action (docs/updates.md 2.4).

  render.py collect OUT PR HEAD-SHA NAME (DIFF.json | --error MSG) ...
                                            write the report (run.sh)
  render.py markdown REPORT                 the job summary or comment
  render.py widened REPORT                  exit 0 if an app was added or widened
  render.py check REPORT [--pull-request N] [--head-sha SHA]
                                            validate an untrusted report and
                                            print its pull request number

The report is a JSON file that run.sh writes in the pull request's job.
Everything in it (app IDs, package names, change texts, the configuration
names) comes from code the pull request controls, so it is data: it is
validated before use and every string of it is printed inside a fenced
code block, where Markdown, HTML and @mentions do nothing. Python standard
library only; Python 3.10 or later.
"""

import json
import re
import sys

MARKER = "<!-- flatnix-permissions-diff -->"
REPORT_VERSION = 1
# GitHub refuses comments over 65536 characters; leave room for the frame.
MAX_MARKDOWN = 60000
MAX_REPORT_BYTES = 4 * 1024 * 1024
MAX_NAME = 200
STATUSES = ("added", "removed", "widened", "widened-and-narrowed", "narrowed", "changed")
DIRECTIONS = ("widen", "narrow", "other")
LABELS = {
    "added": "new",
    "removed": "removed",
    "widened": "WIDENED",
    "widened-and-narrowed": "WIDENED (and narrowed)",
    "narrowed": "narrowed",
    "changed": "changed",
}
SHA = re.compile(r"[0-9a-f]{40}([0-9a-f]{24})?")


class Invalid(Exception):
    pass


def _str(v, what, limit=4096):
    if not isinstance(v, str):
        raise Invalid(f"{what}: not a string")
    if len(v) > limit:
        raise Invalid(f"{what}: longer than {limit} characters")
    return v


def _opt_str(v, what):
    return None if v is None else _str(v, what)


def validate_diff(diff, what):
    """The output of `flatnix-permissions-diff --json`, checked field by field."""
    if not isinstance(diff, list):
        raise Invalid(f"{what}: not a list")
    out = []
    for i, d in enumerate(diff):
        w = f"{what}[{i}]"
        if not isinstance(d, dict):
            raise Invalid(f"{w}: not an object")
        status = d.get("status")
        if status not in STATUSES:
            raise Invalid(f"{w}: unknown status")
        changes = d.get("changes", [])
        if not isinstance(changes, list):
            raise Invalid(f"{w}.changes: not a list")
        cs = []
        for j, c in enumerate(changes):
            if not isinstance(c, dict) or c.get("direction") not in DIRECTIONS:
                raise Invalid(f"{w}.changes[{j}]: malformed")
            cs.append(
                {"direction": c["direction"], "change": _str(c.get("change"), f"{w}.changes[{j}]")}
            )
        out.append(
            {
                "app": _str(d.get("app"), f"{w}.app", 512),
                "status": status,
                "oldPackage": _opt_str(d.get("oldPackage"), f"{w}.oldPackage"),
                "newPackage": _opt_str(d.get("newPackage"), f"{w}.newPackage"),
                "renamedFrom": _opt_str(d.get("renamedFrom"), f"{w}.renamedFrom"),
                "changes": cs,
            }
        )
    return out


def validate(report):
    if not isinstance(report, dict) or report.get("version") != REPORT_VERSION:
        raise Invalid("not a permissions-diff report of a known version")
    pr = report.get("pullRequest")
    if pr is not None and (type(pr) is not int or pr <= 0):
        raise Invalid("pullRequest: not a positive integer")
    head = report.get("headSha")
    if head is not None and not (isinstance(head, str) and SHA.fullmatch(head)):
        raise Invalid("headSha: not a commit hash")
    confs = report.get("configurations")
    if not isinstance(confs, list) or len(confs) > 100:
        raise Invalid("configurations: not a list of at most 100")
    out = []
    for i, c in enumerate(confs):
        if not isinstance(c, dict):
            raise Invalid(f"configurations[{i}]: not an object")
        name = _str(c.get("name"), f"configurations[{i}].name", MAX_NAME)
        if "error" in c:
            out.append({"name": name, "error": _str(c["error"], f"configurations[{i}].error")})
        else:
            out.append(
                {"name": name, "diff": validate_diff(c.get("diff"), f"configurations[{i}].diff")}
            )
    return {"version": REPORT_VERSION, "pullRequest": pr, "headSha": head, "configurations": out}


def load(path):
    with open(path, "rb") as f:
        data = f.read(MAX_REPORT_BYTES + 1)
    if len(data) > MAX_REPORT_BYTES:
        raise Invalid(f"{path}: larger than {MAX_REPORT_BYTES} bytes")
    try:
        return validate(json.loads(data.decode("utf-8")))
    except (UnicodeDecodeError, json.JSONDecodeError) as e:
        raise Invalid(f"{path}: {e}") from None


# ---------------------------------------------------------------------------
# Markdown


def clean(s):
    """One line of text with no control characters (a newline in an app ID
    must not start a line of its own)."""
    return "".join(ch if ch.isprintable() else "�" for ch in s)


def fence(lines):
    """A fenced code block that no line of `lines` can close."""
    longest = max((len(m) for line in lines for m in re.findall(r"`+", line)), default=0)
    f = "`" * max(3, longest + 1)
    return "\n".join([f + "text", *lines, f])


def counts(diff):
    def n(*s):
        return sum(1 for d in diff if d["status"] in s)

    return {
        "widened": n("widened", "widened-and-narrowed"),
        "narrowed": n("narrowed"),
        "changed": n("changed"),
        "added": n("added"),
        "removed": n("removed"),
    }


def widens(diff):
    c = counts(diff)
    return c["widened"] + c["added"] > 0


def text_lines(diff):
    """The text format of flatnix-permissions-diff."""
    lines = []
    for d in diff:
        old, new = d["oldPackage"], d["newPackage"]
        pkg = f"{old} -> {new}" if old and new and old != new else (new or old or "?")
        renamed = f", renamed from {d['renamedFrom']}" if d["renamedFrom"] else ""
        lines.append(clean(f"{d['app']} ({pkg}{renamed}): {LABELS[d['status']]}"))
        lines.extend("    " + clean(c["change"]) for c in d["changes"])
    return lines


def markdown(report, limit=MAX_MARKDOWN):
    confs = report["configurations"]
    head = [MARKER, "### flatnix: sandbox permission changes", ""]
    if not confs:
        return "\n".join([*head, "No configurations were compared.", ""])
    rows = [
        "| # | Widened | Narrowed | Other | New | Removed |",
        "|---|---:|---:|---:|---:|---:|",
    ]
    for i, c in enumerate(confs, 1):
        if "error" in c:
            rows.append(f"| {i} | error | | | | |")
        else:
            k = counts(c["diff"])
            rows.append(
                f"| {i} | {k['widened']} | {k['narrowed']} | {k['changed']} "
                f"| {k['added']} | {k['removed']} |"
            )
    body = [*head, *rows, ""]
    tail = [
        "Widened means a grant was added, a restriction removed, a bus name raised "
        "or an option relaxed (flatnix docs/updates.md, section 2.2). This report "
        "is built from the pull request's own code: it helps review, it does not "
        "prove anything about a pull request whose author wants to hide a change.",
        "",
    ]
    for i, c in enumerate(confs, 1):
        section = [f"#### {i}", "", fence([clean(c["name"])]), ""]
        if "error" in c:
            section += ["Not compared:", "", fence([clean(x) for x in c["error"].splitlines()]), ""]
        elif not c["diff"]:
            section += ["No sandbox permission changes.", ""]
        else:
            section += [fence(text_lines(c["diff"])), ""]
        text = "\n".join(section)
        if len("\n".join(body)) + len(text) + 200 > limit:
            body += [
                f"The report is too long; configurations {i} to {len(confs)} are left out. "
                "The job's artifact has all of it.",
                "",
            ]
            break
        body.append(text)
    body += tail
    out = "\n".join(body)
    if len(out) > limit:
        # The first configuration alone is too long: cut inside its block.
        # The cut may leave a fence open; a fence longer than any in the text
        # closes it (an unopened one would only add an empty block).
        cut = out[: limit - 400]
        cut = cut[: cut.rfind("\n")]
        longest = max((len(m) for m in re.findall(r"`{3,}", cut)), default=3)
        out = "\n".join(
            [cut, "`" * (longest + 1), "", "(cut: the job's artifact has the whole report)", ""]
        )
    return out


# ---------------------------------------------------------------------------
# CLI


def collect(argv):
    """collect OUT PR HEAD-SHA NAME (DIFF.json | --error MSG) ..."""
    out, pr, head, rest = argv[0], argv[1], argv[2], argv[3:]
    confs = []
    while rest:
        name = rest.pop(0)
        if rest and rest[0] == "--error":
            confs.append({"name": name, "error": rest[1]})
            del rest[:2]
        else:
            with open(rest.pop(0), encoding="utf-8") as f:
                confs.append({"name": name, "diff": json.load(f)})
    report = {
        "version": REPORT_VERSION,
        "pullRequest": int(pr) if pr else None,
        "headSha": head or None,
        "configurations": confs,
    }
    report = validate(report)
    with open(out, "w", encoding="utf-8") as f:
        json.dump(report, f, indent=1)
        f.write("\n")
    return 0


def main(argv):
    if not argv:
        print(__doc__, file=sys.stderr)
        return 2
    cmd, args = argv[0], argv[1:]
    try:
        if cmd == "collect":
            return collect(args)
        if cmd == "markdown":
            sys.stdout.write(markdown(load(args[0])))
            return 0
        if cmd == "widened":
            r = load(args[0])
            return 0 if any("diff" in c and widens(c["diff"]) for c in r["configurations"]) else 1
        if cmd == "check":
            r = load(args[0])
            opts = dict(zip(args[1::2], args[2::2], strict=False))
            pr = opts.get("--pull-request")
            if pr is not None and r["pullRequest"] != int(pr):
                raise Invalid("the report is for another pull request")
            sha = opts.get("--head-sha")
            if sha is not None and r["headSha"] != sha:
                raise Invalid("the report is for another commit")
            if r["pullRequest"] is not None:
                print(r["pullRequest"])
            return 0
    except Invalid as e:
        print(f"permissions-diff: invalid report: {e}", file=sys.stderr)
        return 3
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
