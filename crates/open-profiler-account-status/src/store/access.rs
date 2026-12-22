//! The publisher owns membership and the renewable baseline. Access decisions
//! are serialized on the same company row, independently of lease renewal.
use super::{authorized, snapshot_value, Engine, Fault, Store};
use crate::model::{self, AccountKey, Grant, Principal, Projection, WorkloadScope};
use serde::{Deserialize, Serialize};
use sqlx::AnyConnection;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Read,
    Use,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Planning,
    Job,
    Turn,
    Validation,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Action {
    operation_id: Uuid,
    revision: String,
    account: AccountKey,
    target: String,
    change: Change,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Request {
        level: Level,
        purpose: Purpose,
        hours: u16,
    },
    Review {
        request_id: Uuid,
        approve: bool,
    },
    EndTemporary {},
    Revoke {},
}
#[derive(Clone, Deserialize, Serialize)]
struct Event {
    actor: String,
    action: Action,
    at: i64,
}
#[derive(Clone, Deserialize, Serialize)]
struct Pending {
    id: Uuid,
    requested_by: String,
    level: Level,
    purpose: Purpose,
    hours: u16,
    at: i64,
}
#[derive(Deserialize, Serialize)]
struct Approval {
    level: Level,
    until: i64,
    reviewer: String,
}
#[derive(Deserialize, Serialize)]
struct Rule {
    account: AccountKey,
    target: String,
    workload: WorkloadScope,
    baseline: Option<bool>,
    withdrawn: bool,
    pending: Option<Pending>,
    approval: Option<Approval>,
}
#[derive(Deserialize, Serialize, Default)]
struct Policy {
    version: i64,
    rules: Vec<Rule>,
}
#[derive(Serialize)]
struct Column {
    id: String,
    label: String,
    workload: Option<WorkloadScope>,
}
#[derive(Serialize)]
struct Temporary {
    restores: Option<Level>,
}
#[derive(Serialize)]
struct Cell {
    account: AccountKey,
    target: String,
    level: Option<Level>,
    manage: bool,
    until: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temporary: Option<Temporary>,
    pending: Option<Pending>,
    can_review: bool,
}
#[derive(Serialize)]
pub struct Matrix {
    company_id: String,
    revision: String,
    actor: String,
    columns: Vec<Column>,
    cells: Vec<Cell>,
    managed: Vec<AccountKey>,
    history: Vec<Event>,
}

impl Matrix {
    /// The original desktop decodes a closed set of history actions.
    pub(crate) fn for_client(mut self, supports_end: bool) -> Self {
        if !supports_end {
            self.history
                .retain(|event| !matches!(event.action.change, Change::EndTemporary {}));
        }
        self
    }
}

fn identity<'a>(scope: &'a Projection, id: &str) -> Option<&'a Principal> {
    scope.members.iter().find(|p| p.fingerprint() == id)
}
fn work<'a>(scope: &'a Projection, p: &Principal) -> Option<&'a WorkloadScope> {
    scope
        .grants
        .iter()
        .find(|g| g.principal == *p)?
        .workload
        .as_ref()
}
fn grant<'a>(scope: &'a Projection, p: &Principal, k: &AccountKey) -> Option<&'a Grant> {
    scope.grant(p, &k.provider, &k.account_ref)
}
fn manages(scope: &Projection, p: &Principal, k: &AccountKey) -> bool {
    grant(scope, p, k).is_some_and(Grant::can_manage)
}
fn base(scope: &Projection, p: &Principal, k: &AccountKey) -> Option<bool> {
    grant(scope, p, k).map(|g| g.use_account)
}
fn level(allowed: Option<bool>) -> Option<Level> {
    allowed.map(|v| if v { Level::Use } else { Level::Read })
}

impl Rule {
    fn matches(&self, k: &AccountKey, id: &str) -> bool {
        self.target == id && self.account == *k
    }
    fn current(&self, scope: &Projection) -> bool {
        identity(scope, &self.target).is_some_and(|p| {
            work(scope, p) == Some(&self.workload) && base(scope, p, &self.account) == self.baseline
        }) && scope.accounts.iter().any(|r| r.account == self.account)
    }
    fn active(&self, scope: &Projection, now: i64) -> Option<&Approval> {
        self.approval.as_ref().filter(|a| {
            a.until > now
                && self.current(scope)
                && identity(scope, &a.reviewer)
                    .and_then(|p| grant(scope, p, &self.account))
                    .is_some_and(|g| g.can_manage() && (a.level == Level::Read || g.use_account))
        })
    }
    fn fallback(&self) -> Option<Level> {
        if self.withdrawn {
            None
        } else {
            level(self.baseline)
        }
    }
    fn permission(&self, scope: &Projection, now: i64) -> Option<Level> {
        self.active(scope, now)
            .map(|a| a.level)
            .or_else(|| self.fallback())
    }
}
impl Policy {
    fn revision(&self, scope: &Projection) -> String {
        format!("{}-{}", scope.generation, self.version)
    }
    fn reconcile(&mut self, scope: &Projection, now: i64) {
        for rule in &mut self.rules {
            if !rule.current(scope) {
                rule.pending = None;
                rule.approval = None;
                if let Some(p) = identity(scope, &rule.target) {
                    if let Some(w) = work(scope, p) {
                        rule.workload = w.clone();
                        rule.baseline = base(scope, p, &rule.account);
                    }
                }
            }
            if rule.active(scope, now).is_none() {
                rule.approval = None;
            }
            if rule.pending.as_ref().is_some_and(|r| {
                r.at + 7 * 86400 <= now
                    || identity(scope, &r.requested_by).is_none_or(|p| {
                        r.requested_by != rule.target && !manages(scope, p, &rule.account)
                    })
            }) {
                rule.pending = None;
            }
        }
        self.rules
            .retain(|r| r.withdrawn || r.approval.is_some() || r.pending.is_some());
    }
    fn change(
        &mut self,
        scope: &Projection,
        actor: &Principal,
        reviewer: bool,
        action: &Action,
        now: i64,
    ) -> Result<(), Fault> {
        let key = &action.account;
        let who = actor.fingerprint();
        let manager = reviewer && manages(scope, actor, key);
        let target = identity(scope, &action.target).ok_or(Fault::NotFound)?;
        let workload = work(scope, target).ok_or(Fault::NotFound)?;
        if !manager && actor != target {
            return Err(Fault::NotFound);
        }
        if !scope.accounts.iter().any(|r| r.account == *key) {
            return Err(Fault::NotFound);
        }
        let prior = base(scope, target, key);
        let index = self
            .rules
            .iter()
            .position(|r| r.matches(key, &action.target));
        // Unknown and unassigned accounts must be indistinguishable to a
        // workload. First-time visibility is proposed by a manager.
        if !manager && prior.is_none() && index.is_none() {
            return Err(Fault::NotFound);
        }
        let idx = match index {
            Some(i) => i,
            None => {
                if self.rules.len() >= 8000 {
                    return Err(Fault::Invalid);
                }
                self.rules.push(Rule {
                    account: key.clone(),
                    target: action.target.clone(),
                    workload: workload.clone(),
                    baseline: prior,
                    withdrawn: false,
                    pending: None,
                    approval: None,
                });
                self.rules.len() - 1
            }
        };
        let rule = &mut self.rules[idx];
        let before = rule.permission(scope, now);
        match action.change {
            Change::Request {
                level,
                purpose,
                hours,
            } => {
                if !(1..=720).contains(&hours) {
                    return Err(Fault::Invalid);
                }
                if rule.pending.is_some()
                    || rule.approval.is_some()
                    || before == Some(Level::Use)
                    || (level == Level::Read && before.is_some())
                {
                    return Err(Fault::AccessStale);
                }
                rule.pending = Some(Pending {
                    id: action.operation_id,
                    requested_by: who,
                    level,
                    purpose,
                    hours,
                    at: now,
                });
            }
            Change::Review {
                request_id,
                approve,
            } => {
                if !manager {
                    return Err(Fault::Action);
                }
                let request = rule
                    .pending
                    .take()
                    .filter(|r| r.id == request_id)
                    .ok_or(Fault::AccessStale)?;
                if request.requested_by == who
                    || actor == target
                    || identity(scope, &request.requested_by)
                        .is_none_or(|person| person.subject == actor.subject)
                    || actor.subject == target.subject
                {
                    return Err(Fault::Action);
                }
                if approve {
                    if request.level == Level::Use
                        && !grant(scope, actor, key).is_some_and(|g| g.use_account)
                    {
                        return Err(Fault::Action);
                    }
                    rule.approval = Some(Approval {
                        level: request.level,
                        until: now + i64::from(request.hours) * 3600,
                        reviewer: who,
                    });
                }
            }
            Change::EndTemporary {} => {
                if !manager {
                    return Err(Fault::Action);
                }
                // Expiry can race a confirmation without changing the revision.
                // Never turn an expired grant into a withdrawal of the baseline.
                if rule.active(scope, now).is_none() {
                    return Err(Fault::AccessStale);
                }
                rule.approval = None;
            }
            Change::Revoke {} => {
                if !manager {
                    return Err(Fault::Action);
                }
                if before.is_none() && rule.pending.is_none() {
                    return Err(Fault::AccessStale);
                }
                rule.approval = None;
                rule.pending = None;
                rule.withdrawn = true;
            }
        }
        self.version = self.version.checked_add(1).ok_or(Fault::Unavailable)?;
        Ok(())
    }

    fn matrix(
        &self,
        company: &str,
        scope: &Projection,
        actor: &Principal,
        reviewer: bool,
        events: Vec<Event>,
        now: i64,
    ) -> Matrix {
        let who = actor.fingerprint();
        let managed: Vec<_> = scope
            .grants
            .iter()
            .filter(|g| reviewer && g.principal == *actor && g.can_manage())
            .map(|g| g.account.clone())
            .collect();
        let mut columns = vec![];
        let mut cells = vec![];
        for p in &scope.members {
            let id = p.fingerprint();
            let w = work(scope, p);
            let mut include = false;
            for g in scope
                .grants
                .iter()
                .filter(|g| g.principal == *p && (actor == p || managed.contains(&g.account)))
            {
                include = true;
                cells.push(Cell {
                    account: g.account.clone(),
                    target: id.clone(),
                    level: level(Some(g.use_account)),
                    manage: g.can_manage(),
                    until: None,
                    pending: None,
                    temporary: None,
                    can_review: false,
                });
            }
            if actor == p || (w.is_some() && !managed.is_empty()) || include {
                let label = if let Some(w) = w {
                    w.factory_instance.clone()
                } else if actor == p {
                    "You".into()
                } else {
                    format!("{} · {}", p.client_id, &id[..8])
                };
                columns.push(Column {
                    id,
                    label,
                    workload: w.cloned(),
                });
            }
        }
        for rule in self
            .rules
            .iter()
            .filter(|r| r.target == who || managed.contains(&r.account))
        {
            cells.retain(|c| !rule.matches(&c.account, &c.target));
            let can_review = rule.pending.as_ref().is_some_and(|r| {
                r.requested_by != who
                    && managed.contains(&rule.account)
                    && (r.level == Level::Read || base(scope, actor, &rule.account) == Some(true))
            });
            cells.push(Cell {
                account: rule.account.clone(),
                target: rule.target.clone(),
                level: rule.permission(scope, now),
                manage: false,
                temporary: rule.active(scope, now).map(|_| Temporary {
                    restores: rule.fallback(),
                }),
                until: rule.active(scope, now).map(|a| a.until),
                pending: rule.pending.clone(),
                can_review,
            });
        }
        let history = events
            .into_iter()
            .filter(|e| e.action.target == who || managed.contains(&e.action.account))
            .collect();
        Matrix {
            company_id: company.into(),
            revision: self.revision(scope),
            actor: who,
            columns,
            cells,
            managed,
            history,
        }
    }
}

impl Store {
    pub(super) async fn access_scope(
        &self,
        db: &mut AnyConnection,
        company: &str,
        actor: &Principal,
        write: bool,
    ) -> Result<Projection, Fault> {
        let lock = if write {
            "FOR UPDATE"
        } else if self.engine == Engine::Postgres {
            "FOR SHARE"
        } else {
            "LOCK IN SHARE MODE"
        };
        let row = sqlx::query(&self.sql(&format!(
            "SELECT expires_at,snapshot FROM company_projection WHERE company_id=? {lock}"
        )))
        .bind(company)
        .fetch_optional(&mut *db)
        .await?;
        let scope = authorized(row.as_ref(), actor)?;
        if !scope.valid(model::now()) {
            return Err(Fault::Unavailable);
        }
        Ok(scope)
    }
    async fn policy(&self, db: &mut AnyConnection, company: &str) -> Result<Policy, Fault> {
        let row =
            sqlx::query(&self.sql("SELECT snapshot FROM company_access_state WHERE company_id=?"))
                .bind(company)
                .fetch_optional(&mut *db)
                .await?;
        match row {
            None => Ok(Policy::default()),
            Some(row) => {
                serde_json::from_str(&snapshot_value(&row)?).map_err(|_| Fault::Unavailable)
            }
        }
    }
    async fn save_access(
        &self,
        db: &mut AnyConnection,
        company: &str,
        policy: &Policy,
    ) -> Result<(), Fault> {
        let data = serde_json::to_string(policy).map_err(|_| Fault::Unavailable)?;
        let stmt=match self.engine{
            Engine::Postgres=>"INSERT INTO company_access_state (company_id,snapshot) VALUES(?,?) ON CONFLICT (company_id) DO UPDATE SET snapshot=EXCLUDED.snapshot",
            _=>"INSERT INTO company_access_state (company_id,snapshot) VALUES(?,?) ON DUPLICATE KEY UPDATE snapshot=VALUES(snapshot)"
        };
        sqlx::query(&self.sql(stmt))
            .bind(company)
            .bind(data)
            .execute(&mut *db)
            .await?;
        Ok(())
    }
    pub(super) async fn reconcile_access(
        &self,
        db: &mut AnyConnection,
        company: &str,
        scope: &Projection,
    ) -> Result<(), Fault> {
        let mut policy = self.policy(db, company).await?;
        if policy.rules.is_empty() {
            return Ok(());
        }
        policy.reconcile(scope, model::now());
        self.save_access(db, company, &policy).await
    }
    pub(super) async fn effective_access(
        &self,
        db: &mut AnyConnection,
        company: &str,
        scope: Projection,
    ) -> Result<Projection, Fault> {
        let policy = self.policy(db, company).await?;
        let now = model::now();
        if scope.expires_at <= now {
            return Err(Fault::Unavailable);
        }
        if policy.rules.is_empty() {
            return Ok(scope);
        }
        let mut result = scope.clone();
        for r in policy.rules {
            let Some(target) = identity(&scope, &r.target) else {
                continue;
            };
            if work(&scope, target).is_none() {
                continue;
            }
            result
                .grants
                .retain(|g| g.principal != *target || g.account != r.account);
            if r.current(&scope) {
                if let Some(level) = r.permission(&scope, now) {
                    result.grants.push(Grant {
                        principal: target.clone(),
                        account: r.account,
                        manage: false,
                        use_account: level == Level::Use,
                        workload: Some(r.workload),
                    });
                }
            }
        }
        Ok(result)
    }
    async fn record_access(
        &self,
        db: &mut AnyConnection,
        company: &str,
        version: i64,
        event: &Event,
    ) -> Result<(), Fault> {
        let data = serde_json::to_string(event).map_err(|_| Fault::Unavailable)?;
        sqlx::query(&self.sql("INSERT INTO company_access_event (company_id,operation_id,sequence_no,snapshot) VALUES(?,?,?,?)"))
            .bind(company).bind(event.action.operation_id.to_string()).bind(version).bind(data).execute(&mut *db).await?;
        Ok(())
    }
    pub async fn access(
        &self,
        company: &str,
        actor: &Principal,
        reviewer: bool,
        action: Option<Action>,
    ) -> Result<Matrix, Fault> {
        if !model::key(company) {
            return Err(Fault::Invalid);
        }
        let mut tx = self.pool.begin().await?;
        self.check_writer(&mut tx).await?;
        let scope = self
            .access_scope(&mut tx, company, actor, action.is_some())
            .await?;
        let now = model::now();
        let mut policy = self.policy(&mut tx, company).await?;
        policy.reconcile(&scope, now);
        if let Some(action) = action {
            if action.operation_id.is_nil()
                || !model::provider(&action.account.provider)
                || !model::key(&action.account.account_ref)
                || action.target.len() != 64
                || action.revision.len() > 45
            {
                return Err(Fault::Invalid);
            }
            let who = actor.fingerprint();
            if !(reviewer && manages(&scope, actor, &action.account))
                && (action.target != who
                    || work(&scope, actor).is_none()
                    || !matches!(action.change, Change::Request { .. }))
            {
                return Err(Fault::Action);
            }
            let prior = sqlx::query(&self.sql(
                "SELECT snapshot FROM company_access_event WHERE company_id=? AND operation_id=?",
            ))
            .bind(company)
            .bind(action.operation_id.to_string())
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(row) = prior {
                let old: Event =
                    serde_json::from_str(&snapshot_value(&row)?).map_err(|_| Fault::Unavailable)?;
                if old.actor != who || old.action != action {
                    return Err(Fault::Conflict);
                }
            } else {
                if action.revision != policy.revision(&scope) {
                    return Err(Fault::AccessStale);
                }
                policy.change(&scope, actor, reviewer, &action, now)?;
                if matches!(action.change, Change::EndTemporary {}) {
                    policy.reconcile(&scope, now);
                }
                self.record_access(
                    &mut tx,
                    company,
                    policy.version,
                    &Event {
                        actor: who,
                        action,
                        at: now,
                    },
                )
                .await?;
                self.save_access(&mut tx, company, &policy).await?;
            }
        }
        let rows=sqlx::query(&self.sql("SELECT snapshot FROM company_access_event WHERE company_id=? ORDER BY sequence_no DESC LIMIT 50")).bind(company).fetch_all(&mut *tx).await?;
        let history = rows
            .iter()
            .map(|row| serde_json::from_str(&snapshot_value(row)?).map_err(|_| Fault::Unavailable))
            .collect::<Result<Vec<Event>, _>>()?;
        let result = policy.matrix(company, &scope, actor, reviewer, history, now);
        if scope.expires_at <= model::now() {
            return Err(Fault::Unavailable);
        }
        tx.commit().await?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Registration;
    #[test]
    fn expiry_falls_back_and_scope_changes_invalidate_grants() {
        let p = |s: &str| Principal {
            subject: s.into(),
            client_id: "client".into(),
        };
        let account = AccountKey {
            provider: "codex".into(),
            account_ref: "seat".into(),
        };
        let scope = WorkloadScope {
            environment: "qa".into(),
            factory_instance: "medx".into(),
            role: "runner".into(),
            host: None,
            persona: None,
        };
        let mut s = Projection {
            generation: 1,
            expires_at: 5000,
            members: vec![p("user"), p("worker")],
            accounts: vec![Registration {
                account: account.clone(),
                display_name: None,
            }],
            grants: vec![
                Grant {
                    principal: p("user"),
                    account: account.clone(),
                    manage: true,
                    use_account: true,
                    workload: None,
                },
                Grant {
                    principal: p("worker"),
                    account: account.clone(),
                    manage: false,
                    use_account: false,
                    workload: Some(scope.clone()),
                },
            ],
        };
        let rule = Rule {
            account,
            target: p("worker").fingerprint(),
            workload: scope,
            baseline: Some(false),
            withdrawn: false,
            pending: None,
            approval: Some(Approval {
                level: Level::Use,
                until: 42,
                reviewer: p("user").fingerprint(),
            }),
        };
        assert_eq!(rule.permission(&s, 41), Some(Level::Use));
        assert_eq!(rule.permission(&s, 42), Some(Level::Read));
        let mut state = Policy {
            version: 1,
            rules: vec![rule],
        };
        let end = Action {
            operation_id: Uuid::new_v4(),
            revision: state.revision(&s),
            account: state.rules[0].account.clone(),
            target: p("worker").fingerprint(),
            change: Change::EndTemporary {},
        };
        assert!(matches!(
            state.change(&s, &p("user"), true, &end, 42),
            Err(Fault::AccessStale)
        ));
        assert_eq!(state.version, 1);
        assert!(!state.rules[0].withdrawn);
        state.rules[0].withdrawn = true;
        assert_eq!(state.rules[0].permission(&s, 42), None);
        s.grants[1].workload.as_mut().unwrap().role = "another-role".into();
        state.reconcile(&s, 40);
        assert!(state.rules[0].approval.is_none());
        assert_eq!(state.rules[0].permission(&s, 40), None);
    }
}
