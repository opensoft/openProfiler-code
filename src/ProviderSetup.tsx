import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import providerCatalog from "./provider-catalog.json";
import type { CompanyAccount, CompanyView } from "./types";

const providers = providerCatalog.providers;

type ProviderId = string;
type ZaiMode = "standard" | "coding";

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
  const request = useRef(0);

  useEffect(() => {
    ++request.current;
    setCompanyResult(null);
    setChecking(false);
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
      if (current === request.current)
        setCompanyResult({ epoch: companyEpoch, view });
    } catch (reason) {
      if (current === request.current) {
        setError(String(reason));
        onStatusCheckFailed?.();
      }
    } finally {
      if (current === request.current) setChecking(false);
    }
  }

  const provider = providers.find((item) => item.id === selected)!;
  const companyView =
    companyResult?.epoch === companyEpoch ? companyResult.view : null;
  const companyAccounts: CompanyAccount[] =
    companyView?.accounts.filter((account) => account.provider === selected) ??
    [];

  return (
    <section className="provider-setup" aria-label="Set up provider account">
      <div className="provider-setup__header">
        <div>
          <p className="eyebrow">Provider accounts</p>
          <h2>Provider setup guides</h2>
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
                  setError("");
                }}
              >
                <strong>{item.name}</strong>
                <span>{item.models}</span>
                <span>Guide only</span>
              </button>
            ))}
          </div>

          <div className="provider-setup__steps">
            <h3>{provider.name} setup</h3>
            <p>
              Setup guidance and company status readback are available. Account
              enrollment and credential connection are pending.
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
                <p>
                  Use the official {provider.name} guide to create or access
                  your provider account. Company connection steps depend on its
                  API and plan.
                </p>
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
              <h4>Company account status</h4>
              <p>
                A company administrator must verify the provider account and
                publish its approved account and credential binding. A provider
                website sign-in alone does not activate it for Hermes or the
                factories. Direct API accounts are separate from Codex and
                Claude subscription profiles.
              </p>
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
                  No {provider.name} account is assigned to this company
                  sign-in.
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
