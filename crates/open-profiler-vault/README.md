# Hosted vault broker

The hosted status writer can run one explicitly configured company binding and
its aliases. It supports gateway API keys for jobs or turns. The default service
has no broker routes. The local broker CLI, desktop activation and credential
renewal are separate. A successful gateway call does not revoke a reusable key.

## Deployment boundary

Before enabling delivery, review the gateway, caller audience, company policy,
source mapping and Azure grants. Require protected ingress to the writer and
isolate the gateway. Keep policy files and evidence outside the repository.
No real provider or Azure qualification is implied by these instructions.

Set `STATUS_VAULT_FILE` to an absolute, protected, read-only policy file on the
status writer. The service rejects a changed or expired policy. Restart the
writer with the reviewed replacement to load changes. Use a separate broker
audience with the existing issuer. Keep both the issuer and gateway on HTTPS.
Run a single active writer and keep administrative database access separate.

| Server setting                  | Meaning                                                                                                                         |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| `company`, `binding`, `aliases` | The canonical 003 binding and its accepted names. Every name shares the same journal.                                           |
| `account`                       | Exact `provider` and `account_ref` from the approved profile and its 002 registration.                                          |
| `audience`, `expires_at`        | A dedicated single token audience and UTC policy deadline in epoch seconds.                                                     |
| `mode`, `operations`            | Only `gateway_api_key` and a nonempty subset of `turn` and `job`.                                                               |
| `tenant`, `client`, `vault`     | Approved workload tenant and client UUIDs and the company vault name. The webhook supplies the projected token file.            |
| `target`                        | Protected `secret_name` and initial immutable `version`. Deployment never advances that seed.                                   |
| `sources`                       | Map of approved source IDs to separately pinned secret names and versions from verified onboarding.                             |
| `grants`                        | Entries contain `actor` with `subject` and `client_id` plus an explicit `permissions` list. No inherited status-manager rights. |
| `gateway_url`                   | Dedicated HTTPS execution URL on the trusted server. Redirects, automatic retries and proxy discovery are disabled.             |
| `gateway_timeout_seconds`       | Optional HTTP timeout from 1 through 25 seconds. The default is 8. The complete operation still has a 30-second deadline.       |
| `gateway_ca_pem`                | Optional single PEM certificate for a private gateway CA. When set, the gateway trusts only this CA.                            |

Keep the CA public certificate in the protected server policy. Never include
its private key. Omit the field to use the standard public roots. The server
rejects an empty, null, malformed or multi-certificate value. The dedicated
trust setting applies only to gateway requests. Hostname checks remain active.
Load a changed CA by replacing the reviewed policy and restarting the writer.

Use [workload identity](https://learn.microsoft.com/en-us/azure/aks/workload-identity-overview)
with only the required [read](https://learn.microsoft.com/en-us/rest/api/keyvault/secrets/get-secret/get-secret?view=rest-keyvault-secrets-2025-07-01),
[set](https://learn.microsoft.com/en-us/rest/api/keyvault/secrets/set-secret/set-secret?view=rest-keyvault-secrets-2025-07-01)
and [version metadata](https://learn.microsoft.com/en-us/rest/api/keyvault/secrets/get-secret-versions/get-secret-versions?view=rest-keyvault-secrets-2025-07-01)
operations. Give engineers and CPC no vault role. The server-approved immutable
source and target versions must carry the same `op-binding` tag. It is the
lowercase SHA-256 of company, canonical binding ID, provider and account
reference in order. Prefix each UTF-8 value with its length in bytes as an
unsigned 64-bit big-endian integer. The tag checks the reviewed mapping. The
provider account must be verified independently before onboarding.

## Request contract

Send authenticated JSON POST requests to
`/v1/companies/{company}/bindings/{binding}/{action}`. All require a nonzero
UUID `operation_id`. A mismatched company, subject, client or permission is
denied. Responses contain a correlation reference, never a provider credential.

| Action      | Permission | Additional input and result                                                                                                                               |
| ----------- | ---------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `view`      | view       | Current generation only.                                                                                                                                  |
| `use`       | use        | `expected_account` and `operation_kind`. Requires fresh 002 use rights and active status before and after the read. Executes once and returns `executed`. |
| `publish`   | publish    | `source_ref` and `expected_generation`. Returns committed generation.                                                                                     |
| `reconcile` | maintain   | Original publish operation ID. Returns the recovered generation only after unique version resolution.                                                     |
| `audit`     | maintain   | Up to 100 recent redacted events for this binding.                                                                                                        |

The installed gateway receives the API key as a bearer header and the fixed
company, binding, provider, account, operation ID and kind as JSON. It must
validate the provider identity and execute the requested operation immediately,
then return HTTP 204 with `x-openprofiler-operation` and `x-openprofiler-account`
matching the operation and approved account. No gateway body reaches the client.
The separate embedded gateway interface supports expiring single-use handles.

## Recovery

The SQL writer reserves a unique operation and a random fence before a vault
write. The target version carries that fence in `op-fence`. A lost response
blocks use. A maintainer reconciles by that operation ID, following bounded
version pages and reading the exact matching version. Zero or multiple matches
remain quarantined for investigation. Never retry a blind write or fall back to
the latest version. Roll back service exposure by removing the route
configuration while preserving journal and audit data. Destructive down
migrations are restricted to fresh disposable tests.

See [qualification](qualification.md) for the test boundaries and live gate.
