"""Codex subscription checks for a trusted company publisher on Linux.

Only the official CLI uses the selected profile's login. Keep the publisher's
credentials and transport out of the provider process. Never use a workspace
ID as the individual seat key.
"""
from __future__ import annotations

import copy
import json
import os
import re
import select
import subprocess
import time
from pathlib import Path


class EnrollmentError(Exception):
    """Safe operator message. Never include raw provider errors."""


def _one(items):
    matches = list(items)
    if len(matches) != 1:
        raise EnrollmentError("missing or ambiguous account")
    return matches[0]


def _profile(home, family, name, email):
    manifest = home / ".config/workbenches/openai-profiles.json"
    rows = json.loads(manifest.read_text())["profiles"]
    row = _one(r for r in rows if r["name"] == name and r["family"] == family)
    root = (home / ".chatgpt-profiles/profiles").resolve(strict=True)
    folder = root / row["profilePath"]
    if (row["email"] != email or family == "personal"
            or not folder.is_relative_to(root / family)
            or folder.resolve(strict=True) != folder or ".." in folder.parts):
        raise EnrollmentError("local profile conflicts with the company registration")
    for file in (folder / "config.toml", folder / ".profile.json", folder / "auth.json"):
        if file.is_symlink() or not file.is_file() or file.stat().st_nlink != 1:
            raise EnrollmentError("a separate configured profile and sign-in are required")
    local = json.loads((folder / ".profile.json").read_text())
    for key in ("name", "profilePath", "family", "email"):
        if local.get(key) != row[key]:
            raise EnrollmentError("profile metadata mismatch")
    return folder


def _rpc(child, number, method, params):
    request = {"method": method, "params": params}
    if number is not None:
        request["id"] = number
    child.stdin.write(json.dumps(request).encode() + b"\n")
    deadline = time.monotonic() + 35
    while number is not None:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([child.stdout], [], [], remaining)[0]:
            raise EnrollmentError("Codex verification timed out")
        msg = json.loads(child.stdout.readline(1024 * 1024))
        if msg.get("id") == number:
            if "error" in msg:
                raise EnrollmentError("Codex could not confirm the login and plan")
            return msg["result"]


def check_subscription(folder, email, plan, *, refresh=True):
    """Query account and live entitlement without opening a conversation."""
    command = [
        "codex", "-c", 'forced_login_method="chatgpt"',
        "-c", 'cli_auth_credentials_store="file"',
        "-c", 'chatgpt_base_url="https://chatgpt.com/backend-api"',
        "app-server", "--stdio",
    ]
    env = {"HOME": str(Path.home()), "PATH": os.environ["PATH"], "CODEX_HOME": str(folder)}
    with subprocess.Popen(command, cwd="/", env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0) as child:
        try:
            _rpc(child, 1, "initialize", {"clientInfo": {"name": "openprofiler", "version": "1"}})
            _rpc(child, None, "initialized", {})
            info = _rpc(child, 2, "account/read", {"refreshToken": refresh})
            account = info.get("account") or {}
            if account.get("type") != "chatgpt" or account.get("email") != email:
                raise EnrollmentError("expected ChatGPT login required")
            usage = _rpc(child, 3, "account/rateLimits/read", {}).get("rateLimits") or {}
            plans = {
                "business": ("team", "business", "self_serve_business_prolite"),
                "pro": ("pro",),
                "plus": ("plus",),
            }
            if (account.get("planType") not in plans.get(plan, ())
                    or usage.get("planType") != account["planType"]
                    or not (usage.get("primary") or usage.get("secondary"))):
                raise EnrollmentError("subscription could not be confirmed")
            return usage
        finally:
            child.stdin.close()
            try:
                child.wait(5)
            except subprocess.TimeoutExpired:
                child.kill()


def verify_seat(catalog, family, name, *, company, request=None):
    """Reconcile a named tenant seat with its live profile, before publishing.

    For a desktop request, supply the authenticated current reviewer readback.
    An existing tenant inventory import is initiated directly by the publisher.
    """
    seat, _ = observe_seat(catalog, family, name, company=company, request=request)
    return seat


def observe_seat(catalog, family, name, *, company, request=None, refresh=True):
    """Return the matched registration and transient limits to the trusted caller."""
    owner = {"type": "tenant", "id": family}
    if (company != family + "-qa"
            or not re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,62}", family)
            or not re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,63}", name)
            or catalog["owner"] != owner or catalog["providerId"] != "openai"):
        raise EnrollmentError("wrong tenant or provider")
    ref = {"provider": "openai", "name": name}
    seat = _one(a for a in catalog["accounts"] if ref in a["profileRefs"] and a["owner"] == owner)
    email = seat["login"]["email"]
    key = seat["accountId"]
    if (seat["providerId"] != "openai" or "codex" not in seat["products"]
            or seat["status"] not in {"planned", "active"}
            or seat["subscription"]["billingModel"] != "subscription"
            or not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]{0,127}", key)):
        raise EnrollmentError("ineligible subscription")
    _one(a for a in catalog["accounts"] if a["accountId"] == key or
         (a["owner"] == owner and a["login"]["email"].casefold() == email.casefold()))
    if request is not None:
        _reviewed(request, company, email)
    folder = _profile(Path.home(), family, name, email)
    limits = check_subscription(folder, email, seat["subscription"]["plan"], refresh=refresh)
    return {"account": {"provider": "codex", "account_ref": key},
            "display_name": "Codex " + name}, limits


def _reviewed(record, company, email):
    review = record.get("review") or {}
    if (record.get("company_id") != company or record.get("state") != "approved" or record.get("revision") != 2
            or not record.get("reviewer") or not record.get("requester")
            or record["requester"] == record["reviewer"]
            or review.get("decision") != "approved"
            or not all(review.get(k + "_evidence_ref") for k in ("identity", "ownership", "entitlement"))):
        raise EnrollmentError("independent approval required")
    claim = record["submission"]
    if claim != dict(request_id=claim["request_id"], provider="codex", account_mode="subscription",
                     environment="qa", intended_use="desktop", declared_identity=email):
        raise EnrollmentError("approval does not match the Codex login")


def extend_projection(current, seats):
    """Append registrations only. An exact retry leaves generation unchanged."""
    result = copy.deepcopy(current)
    for seat in seats:
        if seat["account"]["provider"] != "codex":
            raise EnrollmentError("unexpected provider")
        for prior in result["accounts"]:
            if prior["account"] == seat["account"]:
                if prior != seat:
                    raise EnrollmentError("registration changed")
                break
            if (prior["account"]["provider"] == "codex"
                    and prior.get("display_name") == seat["display_name"]):
                raise EnrollmentError("profile already registered under another reference")
        else:
            result["accounts"].append(copy.deepcopy(seat))
    if result != current:
        result["generation"] += 1
    return result
