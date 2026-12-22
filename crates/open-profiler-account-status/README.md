# Hosted company account status

Build the service from the repository root with:

```sh
docker build -f crates/open-profiler-account-status/Dockerfile -t openprofiler-account-status .
```

Terminate HTTPS on the deployment's ingress and keep the container listener on the private service network. Configure the service with:

| Setting                | Value                                                                                                                                                                 |
| ---------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `STATUS_LISTEN`        | Listener address and port. The image uses `0.0.0.0:8080`.                                                                                                             |
| `STATUS_DB_ENGINE`     | `postgres`, `mariadb`, or `mysql`. MariaDB uses the MySQL URL scheme.                                                                                                 |
| `STATUS_DB_URL_FILE`   | Mounted file containing the writer connection URI. The service requires certificate and hostname verification. Supply the driver's CA file parameter for private PKI. |
| `STATUS_IDENTITY_FILE` | Mounted JSON containing `issuer`, `audience`, `jwks_url`, and `publishers`, a company-to-principals map. Principals have `subject` and `client_id`.                   |
| `/readyz`              | Returns 204 for a reachable writer after migrations and startup.                                                                                                      |

The optional `setup_reviewers` field in `STATUS_IDENTITY_FILE` maps a
company to explicit reviewer principals. A reviewer must also be a current
member of that company's binding projection and cannot approve their own
request. The setup request API accepts Codex and Claude desktop subscriptions and
the ten listed Standard API providers in QA. It stores declared account email and opaque evidence references,
never a key, and does not modify the account projection or vault. See the
[setup request contract](https://github.com/opensoft/openProfiler-spec/blob/main/specs/008-provider-account-setup/contracts/setup-request-v1.md).

Publish each company's complete, short-lived binding projection with
`PUT /v1/control/companies/{company_id}/binding-projection` using a configured
publisher's bearer token. The document includes a monotonic positive `generation`,
an `expires_at` Unix timestamp (at most 24 hours ahead), `members` of type
principal, `accounts` of shape `{"account":{"provider":"claude","account_ref":"account-a"},"display_name":"Account A"}`,
and `grants` each containing `principal`, `account`, `use_account`, `manage`,
and `workload`. For a workload, `workload` contains `environment`,
`factory_instance`, `role`, and optional `host` and `persona`. Use a distinct
authenticated principal for each workload scope. For a human supply null
`workload`. Acknowledge grant changes after the service accepts the new revision.
Maintain publisher renewal before expiry and keep provider credentials in the
existing provider runtimes.

Each account in a list response includes a boolean `can_manage` for the
authenticated caller. Only a human with the matching management grant sees
`true`. A missing flag means read-only on newer desktops. Upgrade the service
before upgrading manager desktops. The service checks the current grant on
every write, including retries. Account use and management remain independent.

For the desktop, set `OPENPROFILER_COMPANY_CONFIG` to a locally provisioned
JSON file. Configure the public OIDC client with PKCE S256 and loopback
`http://127.0.0.1:<ephemeral-port>/callback` redirects. The service audience must
be in the access token. This example uses non-secret placeholders.

```json
{
  "company_id": "example",
  "service_origin": "https://accounts.example.invalid",
  "authorization_endpoint": "https://identity.example.invalid/realms/example/protocol/openid-connect/auth",
  "token_endpoint": "https://identity.example.invalid/realms/example/protocol/openid-connect/token",
  "client_id": "openprofiler-desktop",
  "managed_roots": [{ "provider": "claude", "path": "company" }],
  "profiles": [
    { "provider": "claude", "path": "company/03", "account_ref": "account-a" }
  ]
}
```

For multiple companies, put the same configuration objects in a top-level `companies` array. Each company needs a distinct ID and distinct managed profile roots. Selecting a company clears the previous sign-in and starts a new session.

Provision bindings for every managed alias and keep managed profiles inside a
declared root. For Codex include the verified `codex_account_id` in each
binding. The native backend uses in-memory access tokens and asks users to sign
in again when the session expires. The company view remains usable even when
a particular workstation has no local login for a listed account.

## Company profiles for openBenches

The service mounts the three profile routes only when `STATUS_CATALOG_FILE` points to a settings file. The existing account endpoints keep their own audience. Use a dedicated user access token for the catalog with the configured issuer, subject, client ID and only the catalog audience. A publisher or factory identity cannot use these endpoints.

### Client flow

Send a single `Authorization: Bearer <access-token>` header over HTTPS. Use `Content-Type: application/json` for both POST requests. All responses use `Cache-Control: no-store`. Clear the previous company view on identity changes or failed refreshes.

1. Call `GET /v1/companies/{company}/profiles?provider=claude&limit=50`. The optional provider is `claude` or `codex`. The limit defaults to 50 and ranges from 1 to 100. The response contains `company`, `revision`, `profiles` and `next_cursor`. Pass the opaque cursor as `cursor` with the same filter until it is null.
2. Call `POST /v1/companies/{company}/profiles/preview` with 1–100 distinct profile IDs. Include the list revision so a concurrent catalog edit forces a refresh.

```json
{ "profile_ids": ["engineering"], "revision": "<list revision>" }
```

The response contains the selected metadata, company, revision, a server-generated `request_id`, an opaque `review_ref` and `expires_at` in Unix seconds. Review expires after at most five minutes or when either grant source expires, whichever comes first. Compare metadata with local destinations and show conflicts before confirmation. Discard the reference on cancellation.

3. After confirmation call `POST /v1/companies/{company}/profiles/apply` with the two exact values from preview.

```json
{ "review_ref": "<preview reference>", "request_id": "<preview request ID>" }
```

Apply rechecks authorization and returns only the reviewed metadata with company, revision, expiry and request ID. Retry a lost response with the same pair. Recheck local files and the reviewed selection before atomic per-profile writes. Keep existing personal profiles and credentials untouched. New managed entries remain credential pending. Neither preview nor apply authorizes a launch, returns a credential, or changes shared status.

Treat 400 as invalid input or a stale cursor, 401 as requiring a valid user token and 403 as requiring the correct company link or permissions. A hidden ID and a missing ID both return 404. On 409 discard the review and start again. On 503 stop managed import until authority recovers. An authorized empty list is a successful 200. Errors include a safe `code` and `correlation_ref`.

### Service configuration

Mount private inputs read-only. The service loads settings and the key at startup. This example shows the settings file for one company.

```json
{
  "audience": "openprofiler-catalog",
  "key_file": "/run/secrets/catalog-signing-key",
  "companies": [
    {
      "company": "example",
      "repository": "example/private-profiles",
      "broker_ref": "example-broker",
      "required_team": 72,
      "catalog_file": "/run/catalog/example/catalog.json",
      "policy_file": "/run/catalog/example/policy.json"
    }
  ]
}
```

Use a dedicated random 32-byte binary key shared by replicas. Changing it invalidates outstanding reviews and cursors. The issuer comes from `STATUS_IDENTITY_FILE`. Omit `required_team` when no GitHub team check is required.

A trusted publisher supplies the version 1 private catalog and an independent policy snapshot. Both are reread on each request. The catalog contains `version`, `company` and `profiles`. Each profile contains `profile_id`, `provider`, `account_ref`, `name`, `aliases`, `display_name`, `expected_identity`, `destination` and `binding_ref`. Keep credential values out of both files. Use the following policy structure with publisher-generated values.

```json
{
  "issuer": "https://identity.example.invalid/realms/example",
  "company": "example",
  "repository": "example/private-profiles",
  "catalog_sha256": "<lowercase SHA-256 of the exact catalog bytes>",
  "generation": 11,
  "expires_at": 0,
  "links": [
    {
      "subject": "example-subject",
      "client_id": "openbenches",
      "github_id": 314,
      "teams": [72],
      "profile_ids": ["engineering"]
    }
  ]
}
```

Replace the expired placeholder with a future Unix timestamp within 24 hours. Publish exactly one verified numeric GitHub link per subject and client. Refresh the policy alongside each complete account projection, including renewals. Match the writer's generation and catalog digest. A mismatch stops reads until the snapshots agree. Visibility requires both the profile assignment and a human account grant for the same provider and account reference. An account can be visible while paused.

## Register an approved account

Deploy the new service on all replicas before accepting registration proposals.
In addition to the existing setup routes, the signed-in desktop needs GET on
the setup collection and GET and PUT on the individual registration resource.
Keep control routes private. Use the publisher's reviewed tenant account and
explicit user decisions with `integrations/account_registration.py`. Its
`prepare_registration` output is the body for the publisher-only
`PUT /v1/control/companies/{company}/setup-registrations`. Persist the new
approved projection in the renewal policy as part of the publishing procedure.
The service checks the subscription or API identity against the reviewed
request, preserves existing decisions and registers a new Unknown account.
Management grants, temporary workload access, credential enrollment and
connection approval are separate operations. See the
[registration contract](https://github.com/opensoft/openProfiler-spec/blob/main/specs/008-provider-account-setup/contracts/registration-v1.md).

## Enroll a Codex subscription

A company member selects OpenAI, checks company accounts and enters the
ChatGPT email in the desktop. A reviewer looks up the request ID, verifies
company ownership, the exact login and its subscription, and records the
three evidence references. A pending or approved request alone grants nothing.

The Linux publisher adapter in `integrations/codex_enrollment.py` expects a
trusted Codex CLI, the current workBenches OpenAI manifest and a separately
maintained tenant OpenAI account catalog. Select the target from the publisher's
trusted configuration. Only the CLI handles the local sign-in. It may refresh
that profile. A rate limit read checks the live plan without starting a turn.

```python
from codex_enrollment import verify_seat, extend_projection

seat = verify_seat(catalog, family, profile_name, company=company,
                   request=reviewer_readback)
updated = extend_projection(current_projection, [seat])
```

Use the reviewer's authenticated GET response for a desktop request. An
authorized publisher reconciling its own pre-existing company inventory
can instead supply explicit tenant profile names directly, without a desktop
request. Never feed the inventory path from an unreviewed user submission.
Reconcile existing references before importing, including legacy names.
Stop if the target already has a different registration or a prior decision.
Do not publish an incomplete batch. Check the current generation and submit
the resulting full projection to the control PUT above. Reconcile the
account list with any separate renewal policy and confirm the next renewal.
On an uncertain response, compare the published generation and content
before retrying. Existing decisions must be preserved.

Each new account uses the tenant's individual account reference. Distinct
members of a workspace can share a Codex workspace ID. This adapter does
not install local activation or Undo bindings based on that ID. The
publisher adds no grants. New rows are Unknown until a manager separately
receives authority and makes a decision. An unassigned account stays out of
user lists.

## Company Access Management

Set `access_reviewers` in the service identity file to a map of company IDs to
lists of human principals. The default is empty. Each reviewer also needs
current status management on the individual account. Use approval requires
the reviewer's own use right. The existing publisher controls these prerequisites.
Restart all service replicas with compatible migrations before delegating changes.

In the signed-in desktop expand **Company access**. Select a workload and
account to request a time-limited grant, review a request, or confirm revocation.
Choose **End temporary access** to return to the permissions shown in the
confirmation. A workload with a status-only assignment can still read status
but cannot start another turn. A previous withdrawal stays in force.
Choose **Revoke all access** to remove both status visibility and use for
that workload and account. Neither action stops work already in progress.
A different reviewer is required when an operator submits on behalf of a workload.
A workload can submit directly using the company's authenticated status client.

```python
from openprofiler_status import AccountStatusClient, read_settings

client = AccountStatusClient.from_binding(read_settings(binding_path))
request_id = client.request_access("use", "job", 8)
```

Use an existing trusted binding for the exact account. This explicit call
uses the workload identity. The request ID does not grant admission.
The workload must still call `admit` immediately before each operation.

GET `/v1/companies/{company}/access` returns the current revision, actor,
columns, effective permissions, pending submissions, and up to 50 recent events
filtered to the caller. POST there with `operation_id` (fresh UUID), `revision`,
`account` (provider and account_ref), `target` (column ID), and `change`.
Use one of the following changes.

- `{"kind":"request","level":"use","purpose":"job","hours":8}` requests
  read or use for 1–720 hours. Purposes are planning, job, turn and validation.
- `{"kind":"review","request_id":"<request UUID>","approve":true}` decides
  the specific pending request. Pending requests expire after seven days.
- `{"kind":"end_temporary"}` ends only an active approval. A missing or expired
  approval returns 409. The server applies the same permissions as expiry.
- `{"kind":"revoke"}` withdraws all access for this workload and account,
  including publisher defaults, and cancels a pending request.

An active approval includes `until` and `temporary.restores` (read, use or null).
Send `OpenProfiler-Access-History: 2` on GET and POST to see early termination
events. Legacy responses omit those events and keep the same effective rights.
Upgrade all serving replicas before enabling this action. Once recorded, the
new event requires a compatible reader even during rollback.

Refresh on 409. Retry an uncertain operation with its exact original body.
Withdrawal survives renewal and reactivation. A later approved exception
expires back to the prior level, including no access after withdrawal.
Recovery must preserve both access tables. Older servers that ignore these
tables are unsafe to serve after access decisions. Drain them before enabling
the feature. Fail closed if recovery cannot enforce withdrawals.

## Optional account usage

Set `STATUS_ACCOUNT_USAGE_FILE` to an absolute local path on the status server.
Mount a trusted publisher's directory read-only into each status replica. The
publisher must replace the file atomically. This optional JSON array is read
on demand. No database changes or provider credentials are needed on the server.

The desktop opts into the existing account list with the
`X-OpenProfiler-Usage: 1` request header. Each returned row may have a
`usage` object only for the caller's current human management grants. Match
the exact company, provider and permanent reference. No lookup by label,
email or alias is allowed. Workloads and read-only callers retain the original
status-only response. Invalid or duplicate input suppresses optional usage and
leaves account status and access controls working. Limit the file to 4 MiB
and 4,096 unique readings. Use Unix seconds for both timestamps.

Illustrative publisher file with synthetic values

```json
[
  {
    "company_id": "example-qa",
    "provider": "codex",
    "account_ref": "seat-02",
    "usage": {
      "observed_at": 1893456000,
      "plan": "business",
      "seat_assigned": true,
      "seat_type": "standard",
      "credits": "12.50",
      "five_hour": { "used_percent": 25, "resets_at": 1893463200 },
      "weekly": { "used_percent": 40, "resets_at": 1893628800 }
    }
  }
]
```

Only `observed_at` is required within a reading. Each supplied window requires
`used_percent` from 0 to 100. Include `resets_remaining` only for an explicit
remaining allowance from the provider. A rolling window does not imply a
specific number of resets. Include `seat_type` only with a confirmed
`seat_assigned: true`. A plan name alone cannot establish assignment.
For balances, `credits` is a nonnegative decimal string in provider credits,
`has_credits` and `unlimited_credits` are optional booleans, and
`api_tokens` is a nonnegative integer balance. Omit unknown fields instead of
writing zeros. Never include credentials, emails, workspace names, prompt
content or provider response bodies.

### Codex publisher

On the trusted Linux QA publisher, use approved company profiles with the
existing tenant catalog and CLI. Run from the code root. This example prints
the sanitized array to standard output after all requested profiles verify.

```sh
python3 -B integrations/codex_usage.py --catalog /private/tenant/ai/accounts/openai.json --family example max-002 team-008
```

Use the existing protected publisher workflow to deliver a successful
snapshot. Keep the previous file on failure. Publish more often than every
15 minutes for fresh balances. The collector uses the verified login and
account limits readback. It matches 300 and 10,080 minute durations explicitly,
even if the order is reversed. It cannot infer seat inventory, remaining reset
allowances or API tokens. Other providers and billing systems can supply these
through the same closed schema in
[`usage.rs`](../open-profiler-catalog/src/usage.rs). Each account should have
one merged reading with a conservative observation time. The service never
launches the collector or changes account status based on a balance.
