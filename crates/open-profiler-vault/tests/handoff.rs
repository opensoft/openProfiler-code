mod support;
use opensoft_open_profiler_vault::*;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    Arc,
};
use support::{exposed, request, CANARY};
use tokio::time::{advance, Duration};
use uuid::Uuid;

const VERSION: &str = "0123456789abcdef0123456789abcdef";
fn actor() -> Principal {
    Principal {
        issuer: "https://login.invalid".into(),
        audience: "broker".into(),
        subject: "engineer".into(),
        client_id: "bench".into(),
    }
}
fn input() -> UseRequest {
    serde_json::from_value(request()).unwrap()
}
fn operation() -> Admission {
    let r = input();
    Admission {
        principal: actor(),
        company: "red".into(),
        account: r.expected_account,
        operation_id: r.operation_id,
        operation_kind: r.operation_kind,
    }
}

#[derive(Default)]
struct State {
    admissions: AtomicUsize,
    reads: AtomicUsize,
    sent: AtomicUsize,
    deny_read: AtomicBool,
    paused: AtomicBool,
    withdrawn: AtomicBool,
    pause_during_read: AtomicBool,
    moved: AtomicBool,
    slow: AtomicBool,
}
#[derive(Clone, Default)]
struct Fixture(Arc<State>);

impl Authority for Fixture {
    async fn resolve(&self, caller: &Principal, _: &str, _: &str) -> Result<Option<Scope>, Error> {
        if self.0.withdrawn.load(SeqCst) {
            return Ok(None);
        }
        let v = if self.0.moved.load(SeqCst) {
            "1123456789abcdef0123456789abcdef"
        } else {
            VERSION
        };
        let binding = Binding::gateway(
            "red",
            "build",
            input().expected_account,
            "primary",
            "service-key",
            v,
        )?;
        Ok(Some(Scope {
            principal: caller.clone(),
            binding,
            permissions: vec![Permission::Use],
        }))
    }
    async fn admit(&self, q: &Admission) -> Result<Decision, Error> {
        self.0.admissions.fetch_add(1, SeqCst);
        if self.0.paused.load(SeqCst) {
            return Err(Error::Denied);
        }
        let reply = serde_json::json!({
            "account":{"company_id":"red","provider":"example","account_ref":"primary","status":"active","revision":"5"},
            "operation_id":q.operation_id,"operation_kind":q.operation_kind,"decision":"allow"
        });
        Decision::from_status(q.principal.clone(), serde_json::from_value(reply).unwrap())
    }
}

impl VersionedVault for Fixture {
    async fn read(&self, binding: &Binding) -> Result<GatewaySecret, Error> {
        assert_eq!(binding.version(), VERSION);
        self.0.reads.fetch_add(1, SeqCst);
        if self.0.deny_read.load(SeqCst) {
            return Err(Error::Denied);
        }
        if self.0.pause_during_read.load(SeqCst) {
            self.0.paused.store(true, SeqCst);
        }
        if self.0.slow.load(SeqCst) {
            tokio::time::sleep(Duration::from_secs(40)).await;
        }
        GatewaySecret::new(CANARY.to_owned(), None)
    }
}
impl TrustedGateway for Fixture {
    fn execute(&self, binding: &Binding, op: &Admission, secret: &str) -> Result<(), Error> {
        assert!(op == &operation() && binding.id() == "build" && secret == CANARY);
        self.0.sent.fetch_add(1, SeqCst);
        Ok(())
    }
}
impl Fixture {
    fn broker(&self) -> Broker<Self> {
        Broker::new(self.clone(), "red", "https://login.invalid", "broker").unwrap()
    }
    fn gateway<'a>(&self, b: &'a Broker<Self>) -> Delivery<'a, Self, Self, Self> {
        Delivery::new(b, self.clone(), self.clone(), "executor").unwrap()
    }
}
type Service<'a> = Delivery<'a, Fixture, Fixture, Fixture>;
async fn issue(s: &Service<'_>) -> Uuid {
    s.issue(&actor(), "red", "build", input())
        .await
        .expect("approved issue")
}

#[tokio::test]
async fn exactly_one_redeemer_can_reach_the_gateway() {
    let f = Fixture::default();
    let b = f.broker();
    let g = f.gateway(&b);
    let id = issue(&g).await;
    assert!(!exposed(id.to_string().as_bytes()));
    assert_eq!(f.0.reads.load(SeqCst), 0);
    assert!(g.issue(&actor(), "red", "build", input()).await.is_err());
    let op = operation();
    let (a, b) = tokio::join!(
        g.redeem(id, "executor", "build", &op),
        g.redeem(id, "executor", "build", &op)
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    assert_eq!(f.0.admissions.load(SeqCst), 4);
    assert_eq!(f.0.reads.load(SeqCst), 1);
    assert_eq!(f.0.sent.load(SeqCst), 1);
    assert!(g.issue(&actor(), "red", "build", input()).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn denied_context_never_opens_the_vault() {
    for case in 0..12 {
        let f = Fixture::default();
        let b = f.broker();
        let g = f.gateway(&b);
        let id = issue(&g).await;
        let mut op = operation();
        let mut aud = "executor";
        let mut binding = "build";
        match case {
            0 => aud = "another-service",
            1 => binding = "another-binding",
            2 => op.account.account_ref = "another-account".into(),
            3 => op.company = "blue".into(),
            4 => op.principal.subject = "someone-else".into(),
            5 => op.operation_id = Uuid::new_v4(),
            6 => op.operation_kind = OperationKind::Job,
            7 => advance(Duration::from_secs(31)).await,
            8 => f.0.paused.store(true, SeqCst),
            9 => f.0.withdrawn.store(true, SeqCst),
            10 => f.0.moved.store(true, SeqCst),
            _ => op.principal.audience = "wrong-client".into(),
        }
        let err = g.redeem(id, aud, binding, &op).await.unwrap_err();
        assert!(!exposed(format!("{err:?} {err}").as_bytes()));
        assert_eq!(f.0.reads.load(SeqCst), 0, "case {case}");
        assert_eq!(f.0.sent.load(SeqCst), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn vault_denial_expiry_or_pause_during_read_consumes_the_handle_without_delivery() {
    for case in 0..3 {
        let f = Fixture::default();
        let b = f.broker();
        let g = f.gateway(&b);
        let id = issue(&g).await;
        match case {
            0 => f.0.deny_read.store(true, SeqCst),
            1 => f.0.slow.store(true, SeqCst),
            _ => f.0.pause_during_read.store(true, SeqCst),
        }
        for _ in 0..2 {
            let err = g
                .redeem(id, "executor", "build", &operation())
                .await
                .unwrap_err();
            assert!(!exposed(format!("{err:?} {err}").as_bytes()));
        }
        assert_eq!(f.0.reads.load(SeqCst), 1);
        assert_eq!(f.0.sent.load(SeqCst), 0);
    }
}
#[test]
fn no_floating_versions_or_unsafe_provider_values() {
    for v in [
        "",
        "latest",
        "../secret",
        "a?version=2",
        "0123456789abcdef0123456789abcdeZ",
    ] {
        assert!(Binding::gateway(
            "red",
            "build",
            input().expected_account,
            "primary",
            "key",
            v
        )
        .is_err());
    }
    for value in ["", "two\nlines", "Bearer key", "\0"] {
        assert!(GatewaySecret::new(value.into(), None).is_err());
    }
    assert!(GatewaySecret::new(CANARY.into(), Some(1)).is_err());
}
