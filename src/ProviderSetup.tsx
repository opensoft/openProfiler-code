import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import providerCatalog from "./provider-catalog.json";
import type { CompanyAccount, CompanyView } from "./types";

const providers = providerCatalog.providers;

type ProviderId = string;
type ZaiMode = "standard" | "coding";
type SetupSubmission = {
  request_id: string;
  provider: "zai";
  account_mode: "standard_api";
  declared_identity: string;
  environment: "qa";
  intended_use: "omniroute_qa";
};
type SetupRecord = {
  revision: number;
  state: "pending" | "approved" | "rejected";
  reason_code: string | null;
};

export function ProviderSetup({
  companyEpoch = 0,
  onStatusCheckFailed,
}: {
  companyEpoch?: number;
  onStatusCheckFailed?: () => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const [selected, setSelected] = useState<ProviderId>("zai");
  const [zaiMode, setZaiMode] = useState<ZaiMode>("standard");
  const [checking, setChecking] = useState(false);
  const [companyResult, setCompanyResult] = useState<{
    epoch: number;
    view: CompanyView;
  } | null>(null);
  const [error, setError] = useState("");
  const [accountEmail, setAccountEmail] = useState("");
  const [setupSubmission, setSetupSubmission] =
    useState<SetupSubmission | null>(null);
  const [setupRecord, setSetupRecord] = useState<SetupRecord | null>(null);
  const [setupSession, setSetupSession] = useState<string | null>(null);
  const [setupBusy, setSetupBusy] = useState(false);
  const request = useRef(0);

  useEffect(() => {
    ++request.current;
    setCompanyResult(null);
    setChecking(false);
    setSetupBusy(false);
  }, [companyEpoch]);

  async function open(action: "signup" | "keys" | "coding" | "guide") {
    setError("");
    try {
      await invoke("open_provider_setup", { provider: selected, action });
    } catch (reason) {
      setError(String(reason));
    }
  }

  async function checkCompany() {
    const current = ++request.current;
    setChecking(true);
    setError("");
    setCompanyResult(null);
    try {
      const view = await invoke<CompanyView>("company_accounts");
      if (current === request.current) {
        const identity = `${view.company_id}/${view.session_generation}`;
        if (!view.signed_in || (setupSession && setupSession !== identity)) {
          setSetupSubmission(null);
          setSetupRecord(null);
          setSetupSession(null);
          setAccountEmail("");
        }
        setCompanyResult({ epoch: companyEpoch, view });
      }
    } catch (reason) {
      if (current === request.current) {
        setError(String(reason));
        onStatusCheckFailed?.();
      }
    } finally {
      if (current === request.current) setChecking(false);
    }
  }

  async function submitSetup() {
    if (!companyView?.signed_in || selected !== "zai" || zaiMode !== "standard")
      return;
    const current = request.current;
    setSetupSession(
      `${companyView.company_id}/${companyView.session_generation}`,
    );
    const submission = setupSubmission ?? {
      request_id: crypto.randomUUID(),
      provider: "zai" as const,
      account_mode: "standard_api" as const,
      declared_identity: accountEmail.trim(),
      environment: "qa" as const,
      intended_use: "omniroute_qa" as const,
    };
    setSetupSubmission(submission);
    setSetupBusy(true);
    setError("");
    try {
      const record = await invoke<SetupRecord>("company_create_setup_request", {
        submission,
      });
      if (current === request.current) setSetupRecord(record);
    } catch (reason) {
      if (current === request.current) setError(String(reason));
    } finally {
      if (current === request.current) setSetupBusy(false);
    }
  }

  async function refreshSetup() {
    if (!setupSubmission) return;
    const current = request.current;
    setSetupBusy(true);
    setError("");
    try {
      const record = await invoke<SetupRecord>("company_setup_request_status", {
        submission: setupSubmission,
      });
      if (current === request.current) setSetupRecord(record);
    } catch (reason) {
      if (current === request.current) setError(String(reason));
    } finally {
      if (current === request.current) setSetupBusy(false);
    }
  }

  const provider = providers.find((item) => item.id === selected)!;
  const companyView =
    companyResult?.epoch === companyEpoch ? companyResult.view : null;
  const companyAccounts: CompanyAccount[] =
    companyView?.accounts.filter(
      (account) =>
        account.provider === (selected === "openai" ? "codex" : selected),
    ) ?? [];
  const accountLabel =
    selected === "openai"
      ? "Codex subscription profile"
      : `${provider.name} account`;

  return (
    <section className="provider-setup" aria-label="Set up provider account">
      <div className="provider-setup__header">
        <div>
          <p className="eyebrow">Provider accounts</p>
          <h2>Set up a provider account</h2>
          <p>
            Choose a model maker, sign in on its official site, then check the
            company account record.
          </p>
        </div>
        <button
          className="button button--primary"
          type="button"
          aria-expanded={expanded}
          onClick={() => {
            if (expanded) {
              ++request.current;
              setCompanyResult(null);
              setChecking(false);
              setSetupBusy(false);
            }
            setExpanded(!expanded);
          }}
        >
          {expanded ? "Close guides" : "Choose provider"}
        </button>
      </div>

      {expanded && (
        <div className="provider-setup__body">
          <div
            className="provider-setup__picker"
            role="group"
            aria-label="Model maker"
          >
            {providers.map((item) => (
              <button
                className={`provider-setup__choice${selected === item.id ? " provider-setup__choice--selected" : ""}`}
                type="button"
                key={item.id}
                aria-pressed={selected === item.id}
                onClick={() => {
                  ++request.current;
                  setSelected(item.id);
                  setCompanyResult(null);
                  setChecking(false);
                  setSetupBusy(false);
                  setError("");
                  setSetupSubmission(null);
                  setSetupRecord(null);
                  setSetupSession(null);
                }}
              >
                <strong>{item.name}</strong>
                <span>{item.models}</span>
                <span>
                  {item.id === "zai"
                    ? "QA review request"
                    : item.id === "openai"
                      ? "Codex status"
                      : "Guide only"}
                </span>
              </button>
            ))}
          </div>

          <div className="provider-setup__steps">
            <h3>{provider.name} setup</h3>
            <p>
              Z.ai Standard API requests can enter company review. Credential
              enrollment and connection publication are separate steps. Other
              providers currently offer setup guidance.
            </p>
            {selected === "zai" ? (
              <>
                <fieldset className="provider-setup__mode">
                  <legend>How will you use Z.ai?</legend>
                  <label>
                    <input
                      type="radio"
                      name="zai-mode"
                      checked={zaiMode === "standard"}
                      onChange={() => setZaiMode("standard")}
                    />
                    Standard API for an approved company route
                  </label>
                  <label>
                    <input
                      type="radio"
                      name="zai-mode"
                      checked={zaiMode === "coding"}
                      onChange={() => setZaiMode("coding")}
                    />
                    GLM Coding Plan for supported coding tools
                  </label>
                </fieldset>
                {zaiMode === "standard" ? (
                  <>
                    <p>
                      Sign up or sign in at Z.ai, then create a Standard API key
                      in its account portal. Keep the key in the approved
                      company vault.
                    </p>
                    <div className="actions">
                      <button
                        className="button"
                        type="button"
                        onClick={() => void open("signup")}
                      >
                        Open Z.ai sign in
                      </button>
                      <button
                        className="button"
                        type="button"
                        onClick={() => void open("keys")}
                      >
                        Open Z.ai API keys
                      </button>
                    </div>
                    {companyView?.signed_in && (
                      <div className="provider-setup__status">
                        <h4>Request a company connection</h4>
                        <p>
                          Enter the Z.ai account email for QA OmniRoute review.
                          Do not enter an API key. This request cannot start a
                          model call or change account status.
                        </p>
                        <label>
                          Z.ai account email
                          <input
                            type="email"
                            required
                            maxLength={256}
                            value={accountEmail}
                            disabled={setupSubmission !== null}
                            onChange={(event) =>
                              setAccountEmail(event.target.value)
                            }
                          />
                        </label>
                        <div className="actions">
                          {!setupRecord && (
                            <button
                              className="button"
                              type="button"
                              disabled={
                                setupBusy ||
                                (!setupSubmission &&
                                  !accountEmail.includes("@"))
                              }
                              onClick={() => void submitSetup()}
                            >
                              {setupSubmission
                                ? "Retry same request"
                                : "Request review"}
                            </button>
                          )}
                          {setupSubmission && (
                            <button
                              className="button"
                              type="button"
                              disabled={setupBusy}
                              onClick={() => void refreshSetup()}
                            >
                              Refresh request
                            </button>
                          )}
                        </div>
                        {setupRecord && (
                          <p role="status">
                            Request {setupRecord.state} (revision{" "}
                            {setupRecord.revision}).
                            {setupRecord.state === "rejected"
                              ? ` Review reason: ${setupRecord.reason_code ?? "unspecified"}.`
                              : setupRecord.state === "approved"
                                ? " Company account registration, vault credential, and route approval are separate pending steps."
                                : " A different company reviewer must verify the account, company ownership, and plan."}
                          </p>
                        )}
                        {setupRecord?.state === "rejected" && (
                          <button
                            className="button"
                            type="button"
                            onClick={() => {
                              setSetupSubmission(null);
                              setSetupRecord(null);
                            }}
                          >
                            Correct and request again
                          </button>
                        )}
                      </div>
                    )}
                  </>
                ) : (
                  <>
                    <p>
                      Z.ai limits the Coding Plan to supported tools. This
                      choice does not enable a shared OmniRoute or factory
                      route.
                    </p>
                    <button
                      className="button"
                      type="button"
                      onClick={() => void open("coding")}
                    >
                      Open Coding Plan guide
                    </button>
                  </>
                )}
              </>
            ) : (
              <>
                {selected === "openai" ? (
                  <p>
                    Existing Codex subscriptions appear below as company
                    profiles. The official guide covers a separate OpenAI
                    Platform API account; its route needs its own setup and
                    approval.
                  </p>
                ) : (
                  <p>
                    Use the official {provider.name} guide to create or access
                    your provider account. Company connection steps depend on
                    its API and plan.
                  </p>
                )}
                <button
                  className="button"
                  type="button"
                  onClick={() => void open("guide")}
                >
                  Open official setup guide
                </button>
              </>
            )}

            <div className="provider-setup__status">
              <h4>
                {selected === "openai"
                  ? "Company Codex subscription status"
                  : "Company account status"}
              </h4>
              {selected === "openai" ? (
                <p>
                  This readback shows the registered Codex subscription status.
                  It does not create an OpenAI Platform API connection for
                  OmniRoute or factories.
                </p>
              ) : (
                <p>
                  A company administrator must verify the provider account and
                  publish its approved account and credential binding. A
                  provider website sign-in alone does not activate it for Hermes
                  or the factories. Direct API accounts are separate from Codex
                  and Claude subscription profiles.
                </p>
              )}
              <button
                className="button"
                type="button"
                disabled={checking}
                onClick={() => void checkCompany()}
              >
                {checking ? "Checking…" : "Check company accounts"}
              </button>
              {companyView && !companyView.signed_in && (
                <p role="status">
                  Sign in to your company above, then check again.
                </p>
              )}
              {companyView?.signed_in && companyAccounts.length === 0 && (
                <p role="status">
                  No {accountLabel} is assigned to this company sign-in.
                </p>
              )}
              {companyView?.signed_in && companyAccounts.length > 0 && (
                <ul>
                  {companyAccounts.map((account) => (
                    <li key={account.account_ref}>
                      {account.display_name || account.account_ref} ·{" "}
                      {account.status}
                    </li>
                  ))}
                </ul>
              )}
            </div>
            {error && <p role="alert">{error}</p>}
          </div>
        </div>
      )}
    </section>
  );
}
