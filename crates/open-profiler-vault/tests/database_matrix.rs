use opensoft_open_profiler_vault::*;
use sqlx::AnyPool;
use std::sync::Mutex;
use uuid::Uuid;

const NEXT: &str = "11111111111111111111111111111111";
struct SimulatedLoss(Mutex<Vec<Uuid>>);
impl Publisher for SimulatedLoss {
    type Prepared = ();
    async fn prepare(&self, _: &Binding, _: &Binding) -> Result<(), Error> {
        Ok(())
    }
    async fn put(&self, _: &Binding, _: (), fence: Uuid) -> Result<String, Error> {
        self.0.lock().unwrap().push(fence);
        Err(Error::Unavailable)
    }
    async fn discover(&self, _: &Binding, fence: Uuid) -> Result<String, Error> {
        if self.0.lock().unwrap().as_slice() == [fence] {
            Ok(NEXT.into())
        } else {
            Err(Error::Conflict)
        }
    }
}
async fn connect() -> AnyPool {
    let url = std::env::var("OPENPROFILER_TEST_DB_URL").expect("disposable database required");
    let parsed = reqwest::Url::parse(&url).expect("database URL");
    assert_eq!(parsed.host_str(), Some("127.0.0.1"));
    let pool = AnyPool::connect(&url).await.unwrap();
    let product: String = sqlx::query_scalar("SELECT VERSION()")
        .fetch_one(&pool)
        .await
        .unwrap();
    let engine = if product.contains("MariaDB") {
        "mariadb"
    } else if product.starts_with("PostgreSQL") {
        "postgres"
    } else if product.starts_with("8.") {
        "mysql"
    } else {
        panic!("unsupported fixture database")
    };
    assert_eq!(
        engine,
        std::env::var("OPENPROFILER_TEST_DB_ENGINE").unwrap()
    );
    pool
}
fn binding(company: &str, name: &str) -> Binding {
    Binding::gateway(
        company,
        "canonical",
        Account {
            provider: "example".into(),
            account_ref: "approved".into(),
        },
        "fixture",
        name,
        "00000000000000000000000000000000",
    )
    .unwrap()
}
#[tokio::test]
#[ignore = "requires an isolated loopback database"]
async fn restart_uses_the_same_fence_and_accepts_one_successor() {
    sqlx::any::install_default_drivers();
    let company = Uuid::new_v4().to_string();
    let b = binding(&company, "destination");
    let source = binding(&company, "source");
    let actor = Principal {
        issuer: "https://example.invalid".into(),
        subject: "test".into(),
        client_id: "fixture".into(),
        audience: "publisher".into(),
    };
    let store = SimulatedLoss(Mutex::new(Vec::new()));
    let pool = connect().await;
    let pool2 = connect().await;
    let rollback = std::env::var("OPENPROFILER_TEST_EMPTY_VAULT").as_deref() == Ok("1");
    if rollback {
        let schema = if std::env::var("OPENPROFILER_TEST_DB_ENGINE").unwrap() == "postgres" {
            "current_schema()"
        } else {
            "database()"
        };
        let sql=format!("SELECT COUNT(*) FROM information_schema.tables WHERE table_schema={schema} AND table_name LIKE 'op_vault_%'");
        let existing: i64 = sqlx::query_scalar(&sql).fetch_one(&pool).await.unwrap();
        assert_eq!(
            existing, 0,
            "only a fresh isolated fixture can exercise rollback"
        );
    }
    let first = Journal::migrate(pool.clone()).await.unwrap();
    first.provision(&b).await.unwrap();
    let second = Journal::migrate(pool2.clone()).await.unwrap();
    second.provision(&b).await.unwrap();
    let a = PublishRequest {
        operation_id: Uuid::new_v4(),
        expected_generation: 0,
        source_ref: "reviewed".into(),
    };
    let b2 = PublishRequest {
        operation_id: Uuid::new_v4(),
        ..a.clone()
    };
    let (x, y) = tokio::join!(
        first.publish(&store, &actor, &b, &source, &a),
        second.publish(&store, &actor, &b, &source, &b2)
    );
    let winner = match (x, y) {
        (Err(Error::Unavailable), Err(Error::Conflict)) => a,
        (Err(Error::Conflict), Err(Error::Unavailable)) => b2,
        results => panic!("unexpected dispositions {results:?}"),
    };
    assert!(first.current(&b).await.is_err());
    assert_eq!(store.0.lock().unwrap().len(), 1);
    pool.close().await;
    pool2.close().await;
    let restart = connect().await;
    let restored = Journal::migrate(restart.clone()).await.unwrap();
    restored.provision(&b).await.unwrap();
    assert!(restored.current(&b).await.is_err());
    assert_eq!(
        restored.publish(&store, &actor, &b, &source, &winner).await,
        Err(Error::Conflict)
    );
    let committed = restored
        .reconcile(&store, &b, winner.operation_id)
        .await
        .unwrap();
    assert_eq!(committed.generation, 1);
    assert_eq!(committed.version, NEXT);
    assert_eq!(restored.current(&b).await.unwrap().0.version(), NEXT);
    assert_eq!(
        restored
            .publish(&store, &actor, &b, &source, &winner)
            .await
            .unwrap(),
        committed
    );
    assert_eq!(
        restored
            .reconcile(&store, &b, winner.operation_id)
            .await
            .unwrap(),
        committed
    );
    for stale in [
        PublishRequest {
            operation_id: Uuid::new_v4(),
            ..winner.clone()
        },
        PublishRequest {
            expected_generation: 1,
            ..winner.clone()
        },
        PublishRequest {
            source_ref: "changed".into(),
            ..winner.clone()
        },
    ] {
        assert_eq!(
            restored.publish(&store, &actor, &b, &source, &stale).await,
            Err(Error::Conflict)
        );
    }
    assert!(restored
        .provision(&binding(&company, "other"))
        .await
        .is_err());
    assert_eq!(store.0.lock().unwrap().len(), 1);
    // Rollback is opt-in and permitted only on a dedicated empty fixture.
    if rollback {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM op_vault_head")
            .fetch_one(&restart)
            .await
            .unwrap();
        assert_eq!(count, 1);
        for statement in include_str!("../migrations/001_vault.down.sql")
            .split(';')
            .filter(|q| !q.trim().is_empty())
        {
            sqlx::query(statement).execute(&restart).await.unwrap();
        }
        let clean = Journal::migrate(restart).await.unwrap();
        clean.provision(&b).await.unwrap();
        assert_eq!(clean.current(&b).await.unwrap().1, 0);
    }
}
