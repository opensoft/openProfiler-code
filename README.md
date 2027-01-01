# openProfiler implementation

This repository contains the Tauri desktop app, React frontend, Rust core,
credential broker, hosted account status service and integration tests.

Start with the [openProfiler assembly](https://github.com/opensoft/openProfiler).
It pins this repository at `code/` alongside the
[specifications](https://github.com/opensoft/openProfiler-spec).
Follow the [development prerequisites](https://github.com/opensoft/openProfiler#development)
and run these commands from the root of this repository (`code/` in the assembly).

```sh
pnpm install --frozen-lockfile
pnpm test
pnpm build
cargo test -p opensoft-open-profiler-core
cargo test -p opensoft-open-profiler-broker
```

## Company account list

Expand a provider in **Company accounts**, then select one of its accounts.
Counts include only accounts returned for the selected company and signed-in
user. OpenAI groups Codex subscriptions and OpenAI API accounts. Anthropic
groups Claude subscriptions and Anthropic API accounts. Names are for display.
The service still distinguishes the provider and permanent account reference.

Account managers see [reported usage](crates/open-profiler-account-status/README.md#optional-account-usage)
when available. The two meters show the remaining percentage for each window.
Reset dates use the device time zone. The countdown updates while the view is
open. **Refresh status** retrieves newer readings. Values older than 15 minutes
and percentages for windows whose reset has passed are hidden. The company
status remains authoritative for eligibility regardless of the readings.

For a trusted Windows publisher, follow the [QA task installation and recovery guide](integrations/usage-publisher.md).

## Add a company account in QA

Select **Add account** in the header. Sign in to the company and choose either
Codex or Claude for a subscription, or the separate API card for a provider.
On Windows or Linux, the subscription check needs the provider's native CLI
on PATH. Complete the sign-in in your browser. The check uses a temporary
profile and leaves your existing profiles and sessions alone. API providers
open their official console. Keep passwords and API keys out of the app.

Request verification and give the request ID to your company reviewer.
Use **Add account → Resume a request** to continue after independent review.
Choose a label and the users who need status visibility or use, then request
registration. The company publisher must authorize the assignments. Refresh
after publication to check status. A manager can then request time-limited
workload access in Company access. Registration leaves the account inactive
until someone explicitly activates it. It does not store a provider login or
enable an OmniRoute connection.

See [hosted service setup](crates/open-profiler-account-status/README.md)
and the [broker CLI contract](https://github.com/opensoft/openProfiler-spec/blob/main/docs/broker-cli.md).
Application CI runs here. Windows signing, installer builds and releases run
from the assembly at its pinned code revision.

Review the [contribution guide](https://github.com/opensoft/openProfiler/blob/main/CONTRIBUTING.md)
and [security policy](SECURITY.md). Licensed under [Apache 2.0](LICENSE).
See [NOTICE](NOTICE).

## Hosted vault qualification

The [optional hosted broker](crates/open-profiler-vault/README.md) is under
qualification for v0.4.0. Delivery is disabled by default. The
[qualification record](crates/open-profiler-vault/qualification.md) tracks
the separate live vault and provider gate.

## Company profile catalog in v0.3.0

The Windows preview and the headless helper share the
[catalog planner](crates/open-profiler-catalog/src/hosted.rs).
The [hosted service](crates/open-profiler-account-status/README.md) must have
a catalog configured for the company. Use a separate public PKCE client with
the same issuer and loopback callback policy as the desktop. Its access token
must have only the catalog audience. The publisher must link the verified
subject and this client to the allowed profiles and account visibility.

For an enrolled desktop, add `catalog_client_id` to the company's existing
configuration. Leave `client_id` in place for status. For example, add the
following fields to a single company that owns the two reserved roots.
Retain any other enrolled roots and bindings.

```json
{
  "catalog_client_id": "example-catalog-reader",
  "managed_roots": [
    { "provider": "claude", "path": "managed/example" },
    { "provider": "codex", "path": "managed/example" }
  ]
}
```

Use non-overlapping subdirectories under `managed/` per company. A destination
must be inside an enrolled root and separate from existing status bindings.
The two providers must share one configuration directory with the standard
openBenches or legacy manifest locations. Individual manifest overrides and
split native and WSL configuration directories are unsupported for import.

1. Select the company, choose **Browse company profiles** and complete the
   separate catalog sign-in. Status sign-in alone does not grant catalog access.
2. Select up to 100 profiles. **Review import** shows add, update, unchanged
   and conflicting entries. **Cancel import** leaves files untouched.
3. **Apply import** rechecks the selection with the service and compares local
   state before each atomic write to `openprofiler-managed-v1.json` under the
   resolved configuration directory. Conflicts are skipped. If interrupted,
   browse again and review the remaining changes.
4. Expect **Credential pending** on new and updated entries. Import does
   not change a login, grant permission to use a profile or set account status.
   Withdrawn entries stay managed. No credential delivery is included.

Without a catalog client the existing desktop remains status-only. The
[headless interface](crates/open-profiler-catalog/src/bin/openprofiler-catalog-local.rs)
accepts reviewed metadata from an authenticated client without a desktop or
any credential input. Keep live qualification evidence outside this repository.
