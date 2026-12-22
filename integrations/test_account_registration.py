import copy
import unittest

from account_registration import prepare_registration, _fingerprint


class Registration(unittest.TestCase):
    def test_requires_an_independent_tenant_and_explicit_approved_users(self):
        member = {"subject": "member", "client_id": "desktop"}
        user = _fingerprint(member)
        current = dict(generation=4, expires_at=500, accounts=[], grants=[], members=[member])
        for provider in ("codex", "claude", "anthropic", "openai"):
            sub = provider in ("codex", "claude")
            identity = dict(provider=provider, declared_identity="qa@example.invalid", environment="qa",
                            account_mode="subscription" if sub else "standard_api",
                            intended_use="desktop" if sub else "omniroute_qa")
            claim = dict(identity, request_id="req")
            tenant = dict(identity, company_id="qa", label="Profile", account_ref="stable")
            ticket = dict(company_id="qa", state="approved", submission=claim, registered=False,
                          proposal=dict(label="Profile", users=[dict(target=user, use_account=False)]))
            review = dict(review_id="review", decision="approved", identity_evidence_ref="i",
                          ownership_evidence_ref="o", entitlement_evidence_ref="e")
            record = dict(company_id="qa", state="approved", revision=2, requester=user,
                          reviewer="reviewer", submission=claim, review=review)
            original = copy.deepcopy(current)
            def build(source=tenant, users=None):
                return prepare_registration("qa", current, record, ticket, tenant=source,
                                            approved_users={user: "read"} if users is None else users)
            body = build()
            self.assertEqual(current, original)
            self.assertEqual(body["projection"]["generation"], 5)
            self.assertFalse(body["projection"]["grants"][0]["use_account"])
            self.assertNotIn("declared_identity", str(body["projection"]))
            with self.assertRaises(ValueError):
                build(users={user: "use"})
            with self.assertRaises(ValueError):
                build(dict(tenant, provider="wrong"))
            with self.assertRaises(ValueError):
                build(dict(tenant, declared_identity="other@example.invalid"))
            record["reviewer"] = user
            with self.assertRaises(ValueError):
                build()
