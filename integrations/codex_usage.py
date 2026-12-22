"""Create the optional company usage feed from approved Codex profiles on Linux.

Run only on the trusted publisher. The command writes a redacted JSON array to
stdout. The caller publishes a complete successful output atomically.
"""

import argparse
import json
from pathlib import Path
import re
import sys
import time

from codex_enrollment import EnrollmentError, observe_seat


def normalize(limits):
    """Allowlist the Codex app-server fields. Never guess a window by position."""
    plan = limits.get("planType")
    if plan not in ("team", "business", "self_serve_business_prolite", "plus", "pro"):
        raise EnrollmentError("Unsupported verified plan")
    result = {"observed_at": int(time.time()), "plan": plan}
    for field in ("primary", "secondary"):
        window = limits.get(field)
        if not isinstance(window, dict):
            continue
        minutes = window.get("windowDurationMins")
        if type(minutes) is not int or minutes not in (300, 10080):
            continue
        name = "five_hour" if minutes == 300 else "weekly"
        used = window.get("usedPercent")
        if name in result or type(used) not in (float, int) or not 0 <= used <= 100:
            raise EnrollmentError("Ambiguous usage window")
        result[name] = {"used_percent": used}
        reset = window.get("resetsAt")
        if type(reset) is int and 0 < reset <= 253402300799:
            result[name]["resets_at"] = reset
    credits = limits.get("credits")
    if isinstance(credits, dict):
        for src, dest in (("hasCredits", "has_credits"), ("unlimited", "unlimited_credits")):
            if type(credits.get(src)) is bool:
                result[dest] = credits[src]
        balance = credits.get("balance")
        if isinstance(balance, str) and re.fullmatch(r"[0-9]{1,16}(?:\.[0-9]{1,8})?", balance):
            result["credits"] = balance
    return result


def collect(catalog, family, names):
    if not names or len(set(names)) != len(names):
        raise EnrollmentError("Distinct company profile names required")
    company = family + "-qa"
    output = []
    seen = set()
    for name in names:
        seat, limits = observe_seat(catalog, family, name, company=company, refresh=False)
        ref = seat["account"]["account_ref"]
        if ref in seen:
            raise EnrollmentError("Duplicate company profile")
        seen.add(ref)
        output.append({"company_id": company, "provider": "codex", "account_ref": ref,
                       "usage": normalize(limits)})
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--catalog", type=Path, required=True)
    parser.add_argument("--family", required=True)
    parser.add_argument("profiles", nargs="+")
    args = parser.parse_args()
    try:
        catalog = json.loads(args.catalog.read_text())
        result = collect(catalog, args.family, args.profiles)
    except (OSError, EnrollmentError, KeyError, TypeError, ValueError, AttributeError):
        sys.exit("Could not verify all requested company profiles. No usage published.")
    print(json.dumps(result, allow_nan=False))


if __name__ == "__main__":
    main()
