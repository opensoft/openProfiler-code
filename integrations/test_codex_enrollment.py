import unittest
from pathlib import Path
from unittest.mock import patch

import codex_enrollment as enrollment


def tenant():
    owner = {"type": "tenant", "id": "sample"}
    return {
        "owner": owner,
        "providerId": "openai",
        "accounts": [
            {
                "owner": owner, "providerId": "openai", "products": ["codex"],
                "profileRefs": [{"provider": "openai", "name": name}],
                "accountId": "seat-" + name, "login": {"email": name + "@example.invalid"},
                "subscription": {"billingModel": "subscription", "plan": "business"},
                "status": "planned",
            }
            for name in ("one", "two")
        ],
    }


class CodexTests(unittest.TestCase):
    def setUp(self):
        self.data = tenant()
        self.initial = {"accounts": [], "grants": [], "members": [], "generation": 7, "expires_at": 1000}

    def verify(self, name, **kwargs):
        return enrollment.verify_seat(self.data, "sample", name, company="sample-qa", **kwargs)

    @patch("codex_enrollment._profile", return_value=Path("/fixture"))
    @patch("codex_enrollment.check_subscription")
    def test_seats_stay_separate_and_projection_replay_is_inert(self, check, _profile):
        seats = [self.verify(n) for n in ("one", "two")]
        self.assertEqual(check.call_count, 2)
        result = enrollment.extend_projection(self.initial, seats)
        self.assertEqual(result, dict(self.initial, generation=8, accounts=seats))
        self.assertEqual(enrollment.extend_projection(result, seats), result)
        self.assertNotIn("@", str(result))
        changed = dict(seats[0], display_name="someone else")
        with self.assertRaises(enrollment.EnrollmentError):
            enrollment.extend_projection(result, [changed])

    def test_wrong_tenant_duplicate_login_and_inactive_seat_stop_before_cli(self):
        for change in ({"owner": {}}, {"status": "retired"}, {"login": {"email": "two@example.invalid"}}):
            self.data = tenant()
            self.data["accounts"][0].update(change)
            with self.assertRaises(enrollment.EnrollmentError):
                self.verify("one")

    @patch("codex_enrollment._profile")
    @patch("codex_enrollment.check_subscription")
    def test_request_requires_matching_independent_review(self, check, _profile):
        request = {
            "company_id": "sample-qa", "revision": 2, "reviewer": "r", "requester": "q",
            "state": "approved", "review": {"decision": "approved", "identity_evidence_ref": "i",
                                          "ownership_evidence_ref": "o", "entitlement_evidence_ref": "e"},
            "submission": dict(request_id="id", provider="codex", account_mode="subscription",
                               declared_identity="one@example.invalid", environment="qa", intended_use="desktop"),
        }
        for change in ({"company_id": "foreign"}, {"reviewer": "q"}, {"state": "pending"}, {"review": {}}):
            with self.assertRaises(enrollment.EnrollmentError):
                self.verify("one", request=dict(request, **change))
        with self.assertRaises(enrollment.EnrollmentError):
            self.verify("two", request=request)
        check.assert_not_called()
        self.verify("one", request=request)
        check.assert_called_once()

    @patch("codex_enrollment.subprocess.Popen")
    @patch("codex_enrollment._rpc")
    def test_no_workspace_or_cached_plan_fallback(self, rpc, popen):
        user = {"type": "chatgpt", "email": "one@example.invalid", "planType": "team"}
        usage = {"planType": "team", "primary": {"usedPercent": 90}}
        for account, limits in ((user, {}), (user, dict(usage, planType="free")),
                                (dict(user, email="two@example.invalid"), usage)):
            rpc.side_effect = [None, None, {"account": account}, {"rateLimits": limits}]
            with self.assertRaises(enrollment.EnrollmentError):
                enrollment.check_subscription(Path("/fixture"), user["email"], "business")
        variant = "self_serve_business_prolite"
        rpc.side_effect = [None, None, {"account": dict(user, planType=variant)},
                           {"rateLimits": dict(usage, planType=variant)}]
        enrollment.check_subscription(Path("/fixture"), user["email"], "business")
        self.assertEqual(popen.call_args.kwargs["env"]["CODEX_HOME"], "/fixture")
        self.assertNotIn("OPENAI_API_KEY", popen.call_args.kwargs["env"])

    @patch("codex_enrollment._profile", return_value=Path("/fixture"))
    @patch("codex_enrollment.check_subscription")
    def test_usage_is_allowlisted_and_bound_to_the_verified_seat(self, check, _profile):
        from codex_usage import collect
        check.return_value = {
            "planType": "business", "email": "not for output", "limitName": "private",
            "primary": {"windowDurationMins": 10080, "usedPercent": 0},
            "secondary": {"windowDurationMins": 300, "usedPercent": 82.5, "resetsAt": 1900000000},
            "credits": {"balance": "0.00", "hasCredits": False, "unlimited": False, "debug": "private"},
        }
        with patch("codex_usage.time.time", return_value=1800000000):
            self.assertEqual(collect(self.data, "sample", ["one"]), [{
                "company_id": "sample-qa", "provider": "codex", "account_ref": "seat-one",
                "usage": {"observed_at": 1800000000, "plan": "business",
                          "five_hour": {"used_percent": 82.5, "resets_at": 1900000000},
                          "weekly": {"used_percent": 0}, "credits": "0.00",
                          "has_credits": False, "unlimited_credits": False},
            }])
        self.assertIs(check.call_args.kwargs["refresh"], False)
        with self.assertRaises(enrollment.EnrollmentError):
            collect(self.data, "sample", ["one", "one"])
        with self.assertRaises(enrollment.EnrollmentError):
            collect(self.data, "other", ["one"])

    def test_no_inferred_seats_balances_or_window_duration(self):
        from codex_usage import normalize
        usage = normalize({"planType": "pro", "primary": {"usedPercent": 22},
                           "credits": {"balance": "private", "hasCredits": "false"}})
        self.assertEqual(set(usage), {"observed_at", "plan"})
        for used in (-1, 101, True, "20", float("nan")):
            with self.assertRaises(enrollment.EnrollmentError):
                normalize({"planType": "team", "primary": {"windowDurationMins": 300, "usedPercent": used}})


if __name__ == "__main__":
    unittest.main()
