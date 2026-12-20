# Hosted vault qualification

## Database and Azure exercises

Run the CI matrix for PostgreSQL, MariaDB and MySQL using fresh loopback
instances. The suite checks the actual database product. Run the rollback
case first with `OPENPROFILER_TEST_EMPTY_VAULT=1` only on a fresh fixture.
In each matrix job, the Azure contract test uses local responses for the
production request builders and parsers. It never contacts Azure.

The manual Azure exercise requires a disposable company QA vault with the
reserved `op040qa-` prefix and an approved service workload. It creates
two randomly named synthetic versions per invocation. The fixture requires
`OPENPROFILER_ISOLATED_QA=synthetic-only`, `OPENPROFILER_TEST_AZURE_VAULT`,
`OPENPROFILER_TEST_DB_ENGINE` and a protected `OPENPROFILER_TEST_DB_FILE`
pointing to the disposable loopback database URL for `profile`. Workload
identity supplies the tenant, client and projected service account.
Run once with each engine in the protected environment.

```sh
cargo test --locked -p opensoft-open-profiler-vault --lib \
  azure::live::workload_version_roundtrip -- --ignored --exact
```

This tests workload exchange, a synthetic pinned source, publication, a lost
acknowledgement, reconnect, version discovery and exact readback. The test
also rejects another company locally. Record real Azure authorization denials
and approved provider execution independently. Retire isolated resources
after the exercise and verify role cleanup.

## Release decision

Run the three database suites first. Local test values, an emulator or a successful
build do not establish access to a live vault or provider. Only an authorized,
isolated service workload may run the live exercise. Keep native credential
delivery disabled. Never use personal login files as source material.

For a single reviewed build, collect private version 1 receipts named
`postgres.json`, `mariadb.json` and `mysql.json`. Bind the same revision,
compatibility reference, run and mode to the independent approval. Include the
observed vault, workload identity, provider, denial audit, role checks, operation
race, restart, rollback and custody evidence in the private review. Include only
digests and counters in the closed receipt format. Compare actual protected
observations before issuing a decision. Each observation expires after 24 hours.

Set `OPENPROFILER_VAULT_REVISION` to the exact reviewed code commit.
Obtain `OPENPROFILER_APPROVAL_SHA256` from the reviewer separately.
Run from the code repository with a protected absolute evidence directory.

```sh
cargo run --locked -p opensoft-open-profiler-vault --bin verify-vault-evidence -- \
  --require-live --evidence "$OPENPROFILER_EVIDENCE" \
  --record crates/open-profiler-vault/qualification.md
```

<!-- verified vault decision -->

Pending live qualification.
