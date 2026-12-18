mod support;
use opensoft_open_profiler_vault::*;
use std::sync::{Arc, Mutex};
use support::{exposed, request, CANARY};

const ISSUER: &str = "https://issuer.example.invalid";
fn actor() -> Principal {
    Principal {
        issuer: ISSUER.into(),
        audience: "vault-api".into(),
        subject: "engineer".into(),
        client_id: "bench".into(),
    }
}

fn input() -> UseRequest {
    serde_json::from_value(request()).unwrap()
}

#[derive(Copy, Clone)]
enum Fault {
    LowerRevision,
    Missing,
    ResolveOffline,
    AdmissionOffline,
    Stale,
    OtherSubject,
    OtherClient,
    OtherCompany,
    OtherProvider,
    OtherAccount,
    OtherOperation,
    OtherKind,
    OtherAudience,
    OtherIssuer,
}

struct State {
    fault: Option<Fault>,
    principal: Principal,
    rights: Vec<Permission>,
    verdict: Verdict,
    secret_name: String,
    admissions: usize,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<State>>);

impl Authority for Fake {
    async fn resolve(&self, _: &Principal, _: &str, _: &str) -> Result<Option<Scope>, Error> {
        let s = self.0.lock().unwrap();
        match s.fault {
            Some(Fault::ResolveOffline) => return Err(Error::Unavailable),
            Some(Fault::Missing) => return Ok(None),
            _ => {}
        }
        Ok(Some(Scope {
            principal: s.principal.clone(),
            binding: Binding::gateway(
                "red",
                "build",
                input().expected_account,
                "private",
                &s.secret_name,
                "0123456789abcdef0123456789abcdef",
            )?,
            permissions: s.rights.clone(),
        }))
    }
    async fn admit(&self, op: &Admission) -> Result<Decision, Error> {
        let (verdict, fault) = {
            let mut s = self.0.lock().unwrap();
            s.admissions += 1;
            (s.verdict, s.fault)
        };
        let mut scope = op.clone();
        match fault {
            Some(Fault::AdmissionOffline) => return Err(Error::Unavailable),
            Some(Fault::Stale) => tokio::time::sleep(std::time::Duration::from_secs(8)).await,
            Some(Fault::OtherSubject) => scope.principal.subject = "service".into(),
            Some(Fault::OtherClient) => scope.principal.client_id = "other".into(),
            Some(Fault::OtherIssuer) => scope.principal.issuer = "https://other.invalid".into(),
            Some(Fault::OtherAudience) => scope.principal.audience = "service".into(),
            Some(Fault::OtherCompany) => scope.company = "blue".into(),
            Some(Fault::OtherProvider) => scope.account.provider = "other".into(),
            Some(Fault::OtherAccount) => scope.account.account_ref = "secondary".into(),
            Some(Fault::OtherOperation) => scope.operation_id = uuid::Uuid::from_u128(1),
            Some(Fault::OtherKind) => scope.operation_kind = OperationKind::Job,
            _ => {}
        }
        let status = match verdict {
            Verdict::Allow => "active",
            Verdict::Paused => "paused",
            Verdict::Unknown => "unknown",
        };
        let revision = if matches!(fault, Some(Fault::LowerRevision)) {
            "6"
        } else {
            "7"
        };
        let reply = serde_json::json!({
            "operation_id":scope.operation_id,
            "operation_kind":scope.operation_kind,
            "decision":verdict,
            "account":{"company_id":scope.company,"provider":scope.account.provider,
                 "account_ref":scope.account.account_ref,"revision":revision,"status":status,"display_name":null}
        });
        Decision::from_status(scope.principal, serde_json::from_value(reply).unwrap())
    }
}

fn setup(rights: Vec<Permission>, verdict: Verdict) -> (Fake, Broker<Fake>) {
    let state = Fake(Arc::new(Mutex::new(State {
        fault: None,
        principal: actor(),
        rights,
        verdict,
        secret_name: CANARY.into(),
        admissions: 0,
    })));
    let broker = Broker::new(state.clone(), "red", ISSUER, "vault-api").unwrap();
    (state, broker)
}

#[tokio::test]
async fn only_an_explicit_use_grant_and_an_active_operation_reach_release() {
    use Permission::*;
    for (subject, rights) in [
        ("reader", vec![View]),
        ("engineer", vec![Use]),
        ("publisher", vec![Publish]),
        ("maintainer", vec![Maintain]),
        ("operator", vec![View, Publish, Maintain]),
        ("status-manager", vec![]),
    ] {
        let caller = Principal {
            subject: subject.into(),
            ..actor()
        };
        for verdict in [Verdict::Allow, Verdict::Paused, Verdict::Unknown] {
            let (state, broker) = setup(rights.clone(), verdict);
            state.0.lock().unwrap().principal = caller.clone();
            let mut output = Vec::new();
            let result = match broker.begin_use(&caller, "red", "build", input()).await {
                Ok(use_once) => {
                    use_once
                        .release(|_, _| {
                            output.extend_from_slice(CANARY.as_bytes());
                            Ok(())
                        })
                        .await
                }
                Err(err) => Err(err),
            };
            let allowed = rights.contains(&Use) && verdict == Verdict::Allow;
            assert_eq!(
                result.is_ok(),
                allowed,
                "only the user of the active account may execute"
            );
            assert_eq!(exposed(&output), allowed);
            if !allowed {
                assert!(output.is_empty(), "denied release wrote bytes");
            }
            if !rights.contains(&Use) {
                assert_eq!(state.0.lock().unwrap().admissions, 0);
            }
        }
    }
}

#[tokio::test]
async fn independent_permissions_never_expand_to_another_role() {
    use Permission::*;
    let all = [View, Use, Publish, Maintain];
    for granted in all {
        let (_, broker) = setup(vec![granted], Verdict::Allow);
        for checked in all {
            assert_eq!(
                broker
                    .check_grant(&actor(), "red", "build", checked)
                    .await
                    .is_ok(),
                checked == granted
            );
        }
    }
}

#[tokio::test]
async fn scope_is_checked_before_any_admission() {
    let (state, broker) = setup(vec![Permission::Use], Verdict::Allow);
    for caller in [
        Principal {
            subject: "status-manager".into(),
            ..actor()
        },
        Principal {
            issuer: "https://other.invalid".into(),
            ..actor()
        },
        Principal {
            audience: "service".into(),
            ..actor()
        },
        Principal {
            client_id: "worker".into(),
            ..actor()
        },
    ] {
        assert!(matches!(
            broker.begin_use(&caller, "red", "build", input()).await,
            Err(Error::Denied)
        ));
    }
    for (company, id) in [
        ("blue", "build"),
        ("red", "other"),
        ("red", "../build"),
        ("red", "https://external.invalid/secret"),
    ] {
        assert!(matches!(
            broker.begin_use(&actor(), company, id, input()).await,
            Err(Error::Denied)
        ));
    }
    let mut wrong = input();
    wrong.expected_account.account_ref = "other".into();
    assert!(matches!(
        broker.begin_use(&actor(), "red", "build", wrong).await,
        Err(Error::Denied)
    ));
    let mut invalid = input();
    invalid.operation_id = uuid::Uuid::nil();
    assert!(matches!(
        broker.begin_use(&actor(), "red", "build", invalid).await,
        Err(Error::Invalid)
    ));
    assert_eq!(state.0.lock().unwrap().admissions, 0);
}

#[tokio::test]
async fn changes_during_preparation_stop_the_handoff() {
    let changes: [fn(&mut State); 7] = [
        |s| s.fault = Some(Fault::LowerRevision),
        |s| s.verdict = Verdict::Paused,
        |s| s.verdict = Verdict::Unknown,
        |s| s.rights.clear(),
        |s| s.rights = vec![Permission::Maintain],
        |s| s.secret_name = "another-version-source".into(),
        |s| s.principal.subject = "substitute".into(),
    ];
    for change in changes {
        let (state, broker) = setup(vec![Permission::Use], Verdict::Allow);
        let pending = broker
            .begin_use(&actor(), "red", "build", input())
            .await
            .unwrap();
        change(&mut state.0.lock().unwrap());
        assert_eq!(
            pending.release(|_, _| panic!("unauthorized release")).await,
            Err(Error::Denied)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn late_unavailable_and_mismatched_replies_fail_closed_at_both_boundaries() {
    use Fault::*;
    for fault in [
        Missing,
        ResolveOffline,
        AdmissionOffline,
        Stale,
        OtherSubject,
        OtherClient,
        OtherCompany,
        OtherProvider,
        OtherAccount,
        OtherOperation,
        OtherKind,
        OtherAudience,
        OtherIssuer,
    ] {
        let (state, broker) = setup(vec![Permission::Use], Verdict::Allow);
        let pending = broker
            .begin_use(&actor(), "red", "build", input())
            .await
            .unwrap();
        state.0.lock().unwrap().fault = Some(fault);
        let expected = if matches!(fault, ResolveOffline | AdmissionOffline | Stale) {
            Error::Unavailable
        } else {
            Error::Denied
        };
        assert_eq!(
            pending.release(|_, _| panic!("unauthorized release")).await,
            Err(expected)
        );
        assert_eq!(
            broker
                .begin_use(&actor(), "red", "build", input())
                .await
                .err(),
            Some(expected)
        );
    }
}

#[tokio::test]
async fn handoff_uses_original_operation_and_propagates_delivery_failure() {
    let (state, broker) = setup(vec![Permission::Use], Verdict::Allow);
    let pending = broker
        .begin_use(&actor(), "red", "build", input())
        .await
        .unwrap();
    let result = pending
        .release(|binding, op| {
            assert_eq!((binding.company(), binding.id()), ("red", "build"));
            assert!(op.principal == actor() && op.account == *binding.account());
            assert_eq!(op.operation_id, input().operation_id);
            assert!(op.operation_kind == OperationKind::Turn);
            Err(Error::Unavailable)
        })
        .await;
    assert_eq!(result, Err(Error::Unavailable));
    assert_eq!(state.0.lock().unwrap().admissions, 2);
}

#[test]
fn reject_paths_urls_and_unapproved_locator_syntax() {
    for (vault, name) in [
        ("https://example.invalid", "secret"),
        ("..", "key"),
        ("a/b", "key"),
        ("good", "key?version=1"),
        ("good", "../other"),
        ("good", ""),
        ("good", "/secrets/k"),
    ] {
        assert!(Binding::gateway(
            "red",
            "build",
            input().expected_account,
            vault,
            name,
            "0123456789abcdef0123456789abcdef"
        )
        .is_err());
    }
}

#[test]
fn active_requires_a_consistent_decision_and_valid_revision() {
    let good = serde_json::json!({
        "operation_id":input().operation_id,"operation_kind":"turn","decision":"allow",
        "account":{"company_id":"red","provider":"example","account_ref":"primary","status":"active","revision":"7"}
    });
    let validate = |reply| Decision::from_status(actor(), serde_json::from_value(reply).unwrap());
    assert!(validate(good.clone()).is_ok());
    for malformed in [
        None,
        Some(""),
        Some("0"),
        Some("-7"),
        Some("+7"),
        Some("7.1"),
        Some("18446744073709551616"),
    ] {
        let mut value = good.clone();
        value["account"]["revision"] = serde_json::json!(malformed);
        assert!(matches!(validate(value), Err(Error::Unavailable)));
    }
    for status in ["paused", "unknown"] {
        let mut value = good.clone();
        value["account"]["status"] = status.into();
        assert!(matches!(validate(value), Err(Error::Unavailable)));
    }
    let mut injected = good;
    injected["principal"] = "service".into();
    assert!(serde_json::from_value::<StatusReply>(injected).is_err());
}

#[tokio::test]
async fn withdrawal_blocks_pending_and_subsequent_use_even_when_active_again() {
    let (state, broker) = setup(vec![Permission::Use], Verdict::Allow);
    let pending = broker
        .begin_use(&actor(), "red", "build", input())
        .await
        .unwrap();
    {
        let mut current = state.0.lock().unwrap();
        current.rights.clear();
        current.verdict = Verdict::Paused;
    }
    assert_eq!(
        pending.release(|_, _| panic!("revoked handoff")).await,
        Err(Error::Denied)
    );
    state.0.lock().unwrap().verdict = Verdict::Allow;
    let mut next = input();
    next.operation_id = uuid::Uuid::from_u128(2);
    assert!(matches!(
        broker.begin_use(&actor(), "red", "build", next).await,
        Err(Error::Denied)
    ));
    assert_eq!(state.0.lock().unwrap().admissions, 1);
}
