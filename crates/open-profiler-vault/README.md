# Hosted gateway authorization

This library is separate from the desktop broker and has no public service route.
The service authenticates the caller and installs one trusted authority, Azure
workload identity, vault and gateway for each company. Keep these components in
the server process. Never accept a vault locator, gateway, principal, decision
or credential from a client.

1. Resolve the canonical binding and committed version from server configuration.
   Supply a 32-character hexadecimal Azure secret version. No read follows latest.
2. Call `Delivery::issue` for the authenticated caller and exact operation. The
   short-lived handle is sensitive. Keep it out of logs and command arguments.
3. Redeem using the authenticated gateway audience and original operation. A
   single process consumes each handle before I/O. Failure or cancellation burns
   it. The gateway must execute immediately and return only a safe disposition.
4. Use a fresh admission for each attempt. A restart discards outstanding handles.
   There is no distributed deduplication or durable operation journal here.

The [AKS workload identity](https://learn.microsoft.com/en-us/azure/aks/workload-identity-overview)
must have access only to the required versions through
[Key Vault secret read](https://learn.microsoft.com/en-us/rest/api/keyvault/secrets/get-secret/get-secret?view=rest-keyvault-secrets-2025-07-01).
Configure the authorized tenant and workload client IDs on the server. The adapter
uses the projected service account file from the identity webhook, the Azure
public cloud endpoints and HTTPS with redirects disabled. It does not use
developer sign-ins or desktop credentials. The first mode supports printable
ASCII API keys for trusted gateway execution.

Run `cargo test --locked -p opensoft-open-profiler-vault` for synthetic checks.
Security review, service wiring and live vault qualification are pending.
