# Catalog tools for feature 003

The [hosted API](../open-profiler-account-status/README.md#company-profiles-for-openbenches) authenticates and authorizes requests. The openBenches client owns company selection, HTTPS, pagination and consent. The local helper owns conflict detection and atomic metadata writes. It has no launch, sign-in or credential delivery function.

Build a reviewed revision with `cargo build --locked --release -p opensoft-open-profiler-catalog --bin openprofiler-catalog-local`. Verify the resulting executable against an independently approved artifact digest before use. Configure the same home and profile roots used by the local launchers. The config directory must already exist. Custom manifest overrides are refused to avoid skipping personal conflict checks. Hosted destinations must use the reserved `managed/` prefix.

## Local protocol v1

Use a fresh private pipe for each review. Send one JSON line containing just the preview's `company`, `revision`, `profiles`, `request_id` and `expires_at`. Never pass a token, credential or review reference. The first response contains `version` and ordered `changes`, each with `profile_id` and `action` of `add`, `update`, `unchanged` or `conflict`. End input to cancel without writing.

After consent, send the exact matching JSON line obtained from the authenticated apply endpoint. The helper rechecks expiry and local state and returns `version`, `items` and `interrupted`. Each item has a `profile_id` and `outcome` of `credential_pending`, `unchanged` or `conflict`. On interruption or missing acknowledgment, refresh and preview again. The registry cannot authorize use. Require separate fresh admission before any managed launch.

See [qualification](qualification.md) for protected evidence requirements and the separate release decision.

## Recovery after a forced stop

Review and confirm the same selection again. Each fully committed profile
survives. On Linux with unnamed file support, an interrupted write leaves no
partial file in the configuration directory. On Windows and other filesystems
that require a name, a retry of the same write checks its reserved staging
path and the exact prefix of the intended bytes before replacing it. A
different selection may have a different staging path. Preview and cancel
never clean up files. Do not delete unrelated temporary files or rely on
this recovery to identify temporary files created by older builds.
