# Feature 003 catalog qualification

This file records the release decision only. A local fixture, successful CI run or an unsigned claim of live use cannot qualify a candidate.

## Reversible rehearsal

1. Obtain approval for the exact 40-character candidate commit, the two independent QA company connections, two verified subjects and an external private evidence directory. Use separate disposable profile roots. Keep existing personal homes, provider credentials and the production source outside the rehearsal.
2. For each company capture a reviewed baseline from the current authorized reader. Page the hosted catalog with the same subject. Compare the complete sets before importing. Use opaque, consistently keyed 64-character lowercase hex fingerprints over the company, provider, stable account and profile IDs, aliases, destination, expected identity, grants and binding reference. Stop on any drift. Keep the mapping review and any raw output outside Git.
3. In each isolated root snapshot the existing manifest and independent personal data. Cancel a preview, test a conflict and a changed grant, then import the approved set with a deliberate interruption. Resume and rerun twice. Compare the resulting managed records with the same mapping. Check unauthorized lookup, membership withdrawal, reactivation, authority outage, company switching and offline personal access. Newly imported entries must remain credential pending.
4. Restore the exact previous manifest in the disposable root. Keep managed-root protections, discard cached decisions and require fresh grants. Compare the restored manifest and personal fingerprints. Verify no unauthorized alias can launch. Leave the original source in place. Obtain an independent review of the two receipts and rollback evidence.

## Protected inputs

Keep these version 1 JSON files in the external directory. The [verifier](src/bin/verify-catalog-evidence.rs) defines the closed schemas. Use Unix seconds for all times. Use a single build revision and compatibility reference across the bundle. Company-specific catalog revisions can differ.

- `company-1.json` and `company-2.json` each contain `version`, `mode` set to `live`, `revision`, `compatibility_ref`, `company_ref`, `subject_ref`, `observed_at`, `source_revision`, `reviewed_mapping`, the three fingerprint arrays `baseline`, `visible`, `applied`, the manifest fingerprints and the control results. Use independent opaque references for each company and subject. Compare sets without depending on order.
- `approval.json` contains `version`, `mode` set to `live`, `revision`, `compatibility_ref`, `decision_ref`, `reviewed_at`, `expires_at` and `receipts` with the two ordered file SHA-256 digests. Use 64 lowercase hexadecimal characters for fingerprints and references. Review within 24 hours of observation. Approval expires within 24 hours of review.
- Obtain the SHA-256 of the approved decision file from the independent reviewer through a trusted channel. Set `OPENPROFILER_APPROVAL_SHA256` from that channel. Computing the trust value from an unverified bundle would allow self-approval. The verifier checks integrity and consistency. It relies on the reviewer for live provenance.

Run from the code checkout with `OPENPROFILER_EVIDENCE` pointing to the protected absolute directory. No private receipt, company identifier, account or profile metadata belongs in this file.

```sh
cargo run --locked -p opensoft-open-profiler-catalog --bin verify-catalog-evidence -- \
  --require-live --evidence "$OPENPROFILER_EVIDENCE" \
  --record crates/open-profiler-catalog/qualification.md
```

<!-- verified catalog decision -->

Qualified for two independent companies at Unix time 1797690260.

- Revision `579301327a219e8f071950ce8a8e4f4e3f108fad`
- Compatibility reference `f6990bf01c57a6cb08a26e5c6a92e2328d53b636264050bba3690747f6797753`
- Decision reference `9596334725b04976256765440a36f8ad0a828b6aa34e4cb5b855a35efff4a66c`
