"""Prepare a publisher-only Add account publication from independently approved inputs.

No network, CLI, browser, or provider secrets. The caller supplies authenticated
review and registration readbacks and the exact tenant-approved user decisions.
Never turn a requester's proposed permissions into publisher consent.
"""

from __future__ import annotations

import copy
import hashlib
import re


def _fingerprint(principal):
    subject = principal["subject"].encode()
    return hashlib.sha256(
        len(subject).to_bytes(8, "big") + subject + principal["client_id"].encode()
    ).hexdigest()


def prepare_registration(company, current, record, ticket, *, tenant, approved_users):
    """Return the body for PUT /v1/control/companies/{company}/setup-registrations.

    tenant is the reviewed tenant row, with company_id, account_ref, provider,
    declared_identity, account_mode, environment, intended_use and label.
    approved_users maps principal fingerprints to 'read' or 'use'. Pass an
    explicit empty mapping to publish an account with no user assignments.
    """
    claim = record["submission"]
    review = record.get("review") or {}
    proposal = ticket.get("proposal")
    if (record["company_id"] != company or ticket["company_id"] != company
            or tenant["company_id"] != company or ticket["submission"] != claim
            or not proposal or ticket["registered"] or ticket["state"] != "approved"
            or record["state"] != "approved" or record["revision"] != 2
            or record["reviewer"] == record["requester"] or not record["reviewer"]
            or review.get("decision") != "approved" or not review.get("review_id")
            or not all(review.get(field + "_evidence_ref")
                       for field in ("identity", "ownership", "entitlement"))):
        raise ValueError("Matching, independently reviewed registration required")
    if (claim["environment"] != "qa" or proposal["label"] != tenant["label"]
            or any(tenant[k] != claim[k] for k in (
                "provider", "declared_identity", "account_mode", "environment", "intended_use"))
            or not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]{0,127}", tenant["account_ref"])):
        raise ValueError("Tenant and approved provider account differ")
    account = {"provider": claim["provider"], "account_ref": tenant["account_ref"]}
    if any(row["account"] == account or (
            row["account"]["provider"] == account["provider"]
            and (row.get("display_name") or "").casefold() == proposal["label"].casefold())
            for row in current["accounts"]):
        raise ValueError("Resolve existing registration first")
    members = {_fingerprint(p): p for p in current["members"]}
    workloads = {_fingerprint(g["principal"]) for g in current["grants"] if g.get("workload")}
    expected = {u["target"]: "use" if u["use_account"] else "read" for u in proposal["users"]}
    if (expected != approved_users or len(expected) != len(proposal["users"])
            or expected.keys() & workloads or not expected.keys() <= members.keys()
            or record["requester"] not in members):
        raise ValueError("Explicit approval required for every current user assignment")
    result = copy.deepcopy(current)
    result["generation"] += 1
    result["accounts"].append({"account": account, "display_name": tenant["label"]})
    for target, level in sorted(approved_users.items()):
        result["grants"].append({"account": account, "principal": members[target].copy(),
                                "manage": False, "use_account": level == "use", "workload": None})
    return {"projection": result,
            "link": {"review_id": review["review_id"], "submission": copy.deepcopy(claim),
                     "account_ref": account["account_ref"], "proposal": copy.deepcopy(proposal)}}
