//! SQL stores only opaque references. No database locks are held during vault I/O.
use crate::{Binding, Committed, Error, Generation, Principal, Publication, PublishRequest};
use sha2::{Digest, Sha256};
use sqlx::{any::AnyRow, AnyPool, Row};
use uuid::Uuid;

pub(crate) fn digest(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_be_bytes());
        h.update(p.as_bytes());
    }
    format!("{:x}", h.finalize())
}
pub(crate) fn actor_ref(a: &Principal) -> String {
    digest(&[&a.issuer, &a.audience, &a.subject, &a.client_id])
}
pub(crate) fn binding_key(b: &Binding) -> String {
    digest(&[b.company(), b.id()])
}
fn config(b: &Binding) -> String {
    digest(&[
        &b.account.provider,
        &b.account.account_ref,
        &b.vault_alias,
        &b.secret_name,
        b.version(),
    ])
}

pub(crate) fn fingerprint(a: &Principal, source: &Binding, r: &PublishRequest) -> String {
    digest(&[
        &actor_ref(a),
        &r.source_ref,
        &config(source),
        &r.expected_generation.to_string(),
    ])
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        if e.as_database_error()
            .is_some_and(|e| e.is_unique_violation())
        {
            Error::Conflict
        } else {
            Error::Unavailable
        }
    }
}
#[derive(Clone)]
pub struct Journal {
    pub(crate) pool: AnyPool,
    postgres: bool,
}
pub(crate) enum Reservation {
    New(Publication),
    Pending,
    Existing(Committed),
}
pub(crate) enum Record {
    Intent(Publication),
    Done(Committed),
}
fn decode(row: &AnyRow, expected: Option<&str>) -> Result<Record, Error> {
    let fp: String = row.try_get("fingerprint")?;
    if expected.is_some_and(|x| x != fp) {
        return Err(Error::Conflict);
    }
    let previous: i64 = row.try_get("predecessor")?;
    if let Some(version) = row.try_get::<Option<String>, _>("version_ref")? {
        return Ok(Record::Done(Committed {
            generation: previous.checked_add(1).ok_or(Error::Conflict)?,
            version,
        }));
    }
    Ok(Record::Intent(Publication {
        expected: previous,
        fence: parse(row.try_get("fence")?)?,
    }))
}
fn parse(s: String) -> Result<Uuid, Error> {
    Uuid::parse_str(&s).map_err(|_| Error::Unavailable)
}
fn generation(row: &AnyRow, b: &Binding) -> Result<Generation, Error> {
    if row.try_get::<String, _>("config_ref")? != config(b) {
        return Err(Error::Conflict);
    }
    let f: String = row.try_get("pending")?;
    Ok(Generation::new(
        row.try_get("generation")?,
        if f.is_empty() { None } else { Some(parse(f)?) },
    ))
}
const HEAD: &str = "SELECT config_ref,generation,version_ref,pending
             FROM op_vault_head
             WHERE binding_key=?";
const ENTRY: &str = "SELECT fingerprint,predecessor,fence,version_ref
             FROM op_vault_write
             WHERE binding_key=?
             AND operation_ref=?";
impl Journal {
    pub async fn migrate(pool: AnyPool) -> Result<Self, Error> {
        let version: String = sqlx::query_scalar("SELECT VERSION()")
            .fetch_one(&pool)
            .await?;
        let postgres = version.starts_with("PostgreSQL");
        for stmt in include_str!("../migrations/001_vault.up.sql")
            .split(';')
            .filter(|s| !s.trim().is_empty())
        {
            sqlx::query(stmt).execute(&pool).await?;
        }
        Ok(Self { pool, postgres })
    }
    pub(crate) fn sql(&self, sql: &str) -> String {
        if !self.postgres {
            return sql.into();
        }
        let mut i = 0;
        let mut result = String::new();
        for c in sql.chars() {
            if c == '?' {
                i += 1;
                result.push_str(&format!("${i}"))
            } else {
                result.push(c)
            }
        }
        result
    }
    pub async fn provision(&self, b: &Binding) -> Result<(), Error> {
        let insert =
            "INSERT INTO op_vault_head(binding_key,config_ref,generation,version_ref,pending)
             VALUES (?,?,0,?,'')";
        let suffix = if self.postgres {
            " ON CONFLICT (binding_key) DO NOTHING"
        } else {
            " ON DUPLICATE KEY UPDATE binding_key=binding_key"
        };
        sqlx::query(&self.sql(&format!("{insert}{suffix}")))
            .bind(binding_key(b))
            .bind(config(b))
            .bind(b.version())
            .execute(&self.pool)
            .await?;
        let row = sqlx::query(&self.sql(HEAD))
            .bind(binding_key(b))
            .fetch_one(&self.pool)
            .await?;
        generation(&row, b)?;
        Ok(())
    }
    pub async fn current(&self, b: &Binding) -> Result<(Binding, i64), Error> {
        let row = sqlx::query(&self.sql(HEAD))
            .bind(binding_key(b))
            .fetch_one(&self.pool)
            .await?;
        let g = generation(&row, b)?;
        if g.pending().is_some() {
            return Err(Error::Conflict);
        }
        let version: String = row.try_get("version_ref")?;
        let active = Binding::gateway(
            b.company(),
            b.id(),
            b.account.clone(),
            &b.vault_alias,
            &b.secret_name,
            &version,
        )?;
        Ok((active, g.number()))
    }
    pub(crate) async fn lookup(
        &self,
        b: &Binding,
        id: Uuid,
        expected: Option<&str>,
    ) -> Result<Option<Record>, Error> {
        let row = sqlx::query(&self.sql(ENTRY))
            .bind(binding_key(b))
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(|r| decode(r, expected)).transpose()
    }
    pub(crate) async fn reserve(
        &self,
        b: &Binding,
        fp: &str,
        r: &PublishRequest,
    ) -> Result<Reservation, Error> {
        let ticket = Publication::new(r.expected_generation)?;
        let key = binding_key(b);
        let op = r.operation_id.to_string();
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query(&self.sql(&format!("{HEAD} FOR UPDATE")))
            .bind(&key)
            .fetch_one(&mut *tx)
            .await?;
        let mut gen = generation(&row, b)?;
        if let Some(prior) = sqlx::query(&self.sql(&format!("{ENTRY} FOR UPDATE")))
            .bind(&key)
            .bind(&op)
            .fetch_optional(&mut *tx)
            .await?
        {
            return Ok(match decode(&prior, Some(fp))? {
                Record::Done(c) => Reservation::Existing(c),
                Record::Intent(_) => Reservation::Pending,
            });
        }
        gen.claim(&ticket)?;
        let sql = self.sql(
            "INSERT INTO op_vault_write(binding_key,operation_ref,fingerprint,predecessor,fence)
             VALUES (?,?,?,?,?)",
        );
        sqlx::query(&sql)
            .bind(&key)
            .bind(op)
            .bind(fp)
            .bind(ticket.expected)
            .bind(ticket.fence.to_string())
            .execute(&mut *tx)
            .await?;
        let sql = self.sql(
            "UPDATE op_vault_head
             SET pending=?
             WHERE binding_key=?
             AND generation=?
             AND pending=''",
        );
        let n = sqlx::query(&sql)
            .bind(ticket.fence.to_string())
            .bind(key)
            .bind(ticket.expected)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if n != 1 {
            return Err(Error::Conflict);
        }
        tx.commit().await?;
        Ok(Reservation::New(ticket))
    }
    pub(crate) async fn finish(
        &self,
        b: &Binding,
        id: Uuid,
        p: &Publication,
        v: &str,
    ) -> Result<Committed, Error> {
        if v.len() != 32
            || !v.bytes().all(|x| x.is_ascii_hexdigit())
            || v.eq_ignore_ascii_case(b.version())
        {
            return Err(Error::Conflict);
        }
        let version = v.to_ascii_lowercase();
        let key = binding_key(b);
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query(&self.sql(&format!("{HEAD} FOR UPDATE")))
            .bind(&key)
            .fetch_one(&mut *tx)
            .await?;
        let mut gen = generation(&row, b)?;
        gen.accept(p)?;
        let sql = self.sql(
            "UPDATE op_vault_write
             SET version_ref=?
             WHERE binding_key=?
             AND operation_ref=?
             AND fence=?
             AND predecessor=?
             AND version_ref IS NULL",
        );
        let n = sqlx::query(&sql)
            .bind(&version)
            .bind(&key)
            .bind(id.to_string())
            .bind(p.fence.to_string())
            .bind(p.expected)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if n != 1 {
            return Err(Error::Conflict);
        }
        let sql = self.sql(
            "UPDATE op_vault_head
             SET version_ref=?,generation=?,pending=''
             WHERE binding_key=?
             AND generation=?
             AND pending=?",
        );
        let n = sqlx::query(&sql)
            .bind(&version)
            .bind(gen.number())
            .bind(key)
            .bind(p.expected)
            .bind(p.fence.to_string())
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if n != 1 {
            return Err(Error::Conflict);
        }
        tx.commit().await?;
        Ok(Committed {
            generation: gen.number(),
            version,
        })
    }
}
