import { CompanyAccess } from "./CompanyAccess";
import { CompanyProfiles } from "./CompanyProfiles";
import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";
import type {
  CompanyAccount,
  CompanyAccountEdit,
  CompanyView,
  Profile,
} from "./types";

const labels = { active: "Active", paused: "Paused", unknown: "Unknown" };
const uncertainSave =
  "The save result is unavailable. Retry the same change to check it";

type EditOutcome =
  "updated" | "unchanged" | "stale_revision" | "request_id_conflict";

function canRetry(view: CompanyView, edit: CompanyAccountEdit) {
  return (
    view.signed_in &&
    view.company_id === edit.company_id &&
    view.accounts.some(
      (account) =>
        account.company_id === edit.company_id &&
        account.provider === edit.provider &&
        account.account_ref === edit.account_ref &&
        account.can_manage === true,
    )
  );
}

export function CompanyAccounts({
  profiles,
  desktopActivePaths,
  windowsPaths = false,
  onCompanyViewChanged,
  refreshEpoch = 0,
}: {
  profiles: Profile[];
  desktopActivePaths: string[];
  windowsPaths?: boolean;
  onCompanyViewChanged?: () => void;
  refreshEpoch?: number;
}) {
  const [view, setView] = useState<CompanyView | null>(null);
  const [checked, setChecked] = useState<Date | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [signingIn, setSigningIn] = useState(false);
  const sessionRequest = useRef(0);
  const [pending, setPending] = useState<CompanyAccountEdit | null>(null);
  const request = useRef(0);

  const refresh = useCallback(async () => {
    const current = ++request.current;
    try {
      const data = await invoke<CompanyView>("company_accounts");
      if (current !== request.current) return;
      onCompanyViewChanged?.();
      setView(data);
      setChecked(data.signed_in ? new Date() : null);
      setPending((edit) => (edit && canRetry(data, edit) ? edit : null));
      return data;
    } catch (reason) {
      if (current !== request.current) return;
      onCompanyViewChanged?.();
      const message = String(reason);
      setView((old) =>
        old
          ? {
              ...old,
              accounts: [],
              bindings: [],
              signed_in:
                old.signed_in && !message.includes("Company session expired"),
            }
          : null,
      );
      setChecked(null);
      setError(message);
      if (message.includes("Company session expired")) {
        setPending(null);
        return null;
      }
    }
  }, [onCompanyViewChanged]);

  useEffect(() => {
    if (
      import.meta.env.DEV &&
      new URLSearchParams(window.location.search).has("fixture")
    )
      return;
    void refresh();
    return () => {
      ++request.current;
    };
  }, [refresh]);

  useEffect(() => {
    if (refreshEpoch > 0) void refresh();
  }, [refreshEpoch, refresh]);

  async function session(action: "company_sign_in" | "company_sign_out") {
    onCompanyViewChanged?.();
    const current = ++sessionRequest.current;
    ++request.current;
    setView((old) =>
      old ? { ...old, accounts: [], bindings: [], signed_in: false } : null,
    );
    setChecked(null);
    setError("");
    setPending(null);
    setBusy(true);
    setSigningIn(action === "company_sign_in");
    try {
      await invoke(action);
      if (current === sessionRequest.current) await refresh();
    } catch (reason) {
      if (current === sessionRequest.current) setError(String(reason));
    } finally {
      if (current === sessionRequest.current) {
        setSigningIn(false);
        setBusy(false);
      }
    }
  }

  async function reopenSignIn() {
    const current = sessionRequest.current;
    try {
      await invoke("company_reopen_sign_in");
      if (current === sessionRequest.current) setError("");
    } catch (reason) {
      if (current === sessionRequest.current) setError(String(reason));
    }
  }

  async function selectCompany(companyId: string) {
    onCompanyViewChanged?.();
    ++request.current;
    setView((old) =>
      old
        ? {
            ...old,
            accounts: [],
            bindings: [],
            company_id: companyId,
            signed_in: false,
          }
        : null,
    );
    setChecked(null);
    setError("");
    setPending(null);
    setBusy(true);
    try {
      await invoke("company_select", { companyId });
      await refresh();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function save(edit: CompanyAccountEdit) {
    setBusy(true);
    setError("");
    try {
      const result = await invoke<{ outcome: EditOutcome }>(
        "company_set_status",
        { edit },
      );
      let message = "";
      switch (result?.outcome) {
        case "updated":
        case "unchanged":
          break;
        case "stale_revision":
          message =
            "The account changed. Review its current status before saving again.";
          break;
        case "request_id_conflict":
          message =
            "This request ID was already used for a different change. Review the current status before saving again.";
          break;
        default:
          throw uncertainSave;
      }
      setPending(null);
      const latest = await refresh();
      if (latest && message) setError(message);
    } catch (reason) {
      const message = String(reason);
      setPending(
        message.startsWith("The save result is unavailable.") ? edit : null,
      );
      const latest = await refresh();
      if (latest === null) return;
      setError(
        latest &&
          !canRetry(latest, edit) &&
          message.startsWith("The save result is unavailable.")
          ? "The save result is unavailable. You can no longer edit this account."
          : message,
      );
    } finally {
      setBusy(false);
    }
  }

  function change(
    account: CompanyAccount,
    desired_status: "active" | "paused",
  ) {
    if (account.can_manage !== true) return;
    void save({
      company_id: account.company_id,
      provider: account.provider,
      account_ref: account.account_ref,
      expected_revision: account.revision,
      request_id: crypto.randomUUID(),
      desired_status,
    });
  }

  if (!view?.company_id && !error) return null;

  const pathKey = (path: string) =>
    windowsPaths ? path.replaceAll("\\", "/").toLowerCase() : path;
  const selectedPaths = desktopActivePaths.map(pathKey);

  return (
    <section className="company-accounts" aria-label="Company accounts">
      <div className="company-accounts__header">
        <h2>
          Company accounts{view?.company_id ? ` · ${view.company_id}` : ""}
        </h2>
        <div className="company-accounts__actions">
          {view && view.companies.length > 1 ? (
            <label>
              <span>Company</span>
              <select
                disabled={busy}
                value={view.company_id ?? ""}
                onChange={(event) => void selectCompany(event.target.value)}
              >
                {view.companies.map((company) => (
                  <option key={company}>{company}</option>
                ))}
              </select>
            </label>
          ) : null}
          {view?.signed_in ? (
            <>
              <button
                className="button"
                type="button"
                disabled={busy}
                onClick={() => {
                  setError("");
                  void refresh();
                }}
              >
                Refresh status
              </button>
              <button
                className="button"
                type="button"
                disabled={busy}
                onClick={() => void session("company_sign_out")}
              >
                Sign out
              </button>
            </>
          ) : signingIn ? (
            <>
              <button
                className="button"
                type="button"
                onClick={() => void reopenSignIn()}
              >
                Open browser again
              </button>
              <button
                className="button"
                type="button"
                onClick={() => void session("company_sign_out")}
              >
                Cancel sign-in
              </button>
            </>
          ) : (
            <button
              className="button button--primary"
              type="button"
              disabled={busy}
              onClick={() => void session("company_sign_in")}
            >
              Sign in to company
            </button>
          )}
          {pending && view?.signed_in ? (
            <button
              className="button"
              type="button"
              disabled={busy}
              onClick={() => void save(pending)}
            >
              Retry save
            </button>
          ) : null}
        </div>
      </div>
      {signingIn ? (
        <p role="status">Waiting for sign-in in your browser.</p>
      ) : null}
      {view?.signed_in && checked && !busy && !error ? (
        <CompanyAccess
          key={
            view.company_id +
            "/" +
            view.session_generation +
            "/" +
            checked.getTime()
          }
          view={view}
        />
      ) : null}
      {view?.catalog_enabled && view.company_id && !busy && !error ? (
        <CompanyProfiles key={view.company_id} company={view.company_id} />
      ) : null}
      {checked ? <p>Checked {checked.toLocaleTimeString()}</p> : null}
      {error ? <p role="alert">{error}</p> : null}
      {view?.signed_in && checked && !view.accounts.length ? (
        <p>No assigned company accounts.</p>
      ) : null}
      {view?.accounts.length ? (
        <ul className="company-accounts__list">
          {view.accounts.map((account) => {
            const paths = view.bindings
              .filter(
                (b) =>
                  b.provider === account.provider &&
                  b.account_ref === account.account_ref,
              )
              .map((b) => pathKey(b.path));
            const locals = profiles.filter(
              (p) =>
                p.provider === account.provider &&
                paths.includes(pathKey(p.profilePath)),
            );
            const selected = locals.some(
              (p) =>
                p.active ||
                (p.provider === "codex" &&
                  selectedPaths.includes(pathKey(p.profilePath))),
            );
            return (
              <li
                className="company-accounts__account"
                key={`${account.provider}/${account.account_ref}`}
              >
                <div className="company-accounts__details">
                  <strong>{account.display_name || account.account_ref}</strong>
                  <span>
                    {" "}
                    · {account.provider} · {labels[account.status]}
                    {account.revision ? ` · Revision ${account.revision}` : ""}
                  </span>
                  <span>
                    {account.provider === "codex" ||
                    account.provider === "claude"
                      ? locals.some((p) => p.credentialPresent)
                        ? "Local credential present"
                        : "No local credential"
                      : "Hosted credential managed separately"}
                    {selected ? " · Selected on this device" : ""}
                  </span>
                </div>
                {account.can_manage === true ? (
                  <div className="company-accounts__actions">
                    {account.status !== "active" ? (
                      <button
                        className="button"
                        type="button"
                        disabled={busy || !!pending}
                        onClick={() => change(account, "active")}
                      >
                        {account.status === "unknown"
                          ? "Set active"
                          : "Reactivate"}
                      </button>
                    ) : null}
                    {account.status !== "paused" ? (
                      <button
                        className="button"
                        type="button"
                        disabled={busy || !!pending}
                        onClick={() => change(account, "paused")}
                      >
                        Pause
                      </button>
                    ) : null}
                  </div>
                ) : (
                  <span>Read only</span>
                )}
              </li>
            );
          })}
        </ul>
      ) : null}
    </section>
  );
}
