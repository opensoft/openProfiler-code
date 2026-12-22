import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { CompanyAccess, type Matrix } from "./CompanyAccess";
import directory from "./provider-catalog.json";
import type { CompanyView, Profile } from "./types";
import "./add-account.css";

type Submission = {
  request_id: string;
  provider: string;
  account_mode: "subscription" | "standard_api";
  declared_identity: string;
  environment: "qa";
  intended_use: "desktop" | "omniroute_qa";
};
type Proposal = {
  label: string;
  users: { target: string; use_account: boolean }[];
};
type Ticket = {
  company_id: string;
  submission: Submission;
  state: "approved" | "pending" | "rejected";
  reason_code: string | null;
  proposal: Proposal | null;
  registered: boolean;
  account_ref: string | null;
};
type Stage = "Provider" | "Sign in" | "Verify" | "Register" | "Access";
const stages: Stage[] = ["Provider", "Sign in", "Verify", "Register", "Access"];
const subs = [
  { id: "codex", name: "Codex", company: "OpenAI" },
  { id: "claude", name: "Claude", company: "Anthropic" },
];
const title = (provider: string) =>
  subs.find((p) => p.id === provider)?.name ??
  directory.providers.find((p) => p.id === provider)?.name + " API";
const describe = (ticket: Ticket) =>
  ticket.registered
    ? "Registered"
    : ticket.proposal
      ? "With publisher"
      : ticket.state === "approved"
        ? "Ready to register"
        : ticket.state === "rejected"
          ? "Declined"
          : "In review";
const screen = (ticket: Ticket): Stage =>
  ticket.registered
    ? "Access"
    : ticket.state === "approved"
      ? "Register"
      : "Verify";
const changed =
  "Your company sign-in changed. Start again with the current company.";

export function AddAccount({
  profiles,
  onClose,
}: {
  profiles: Profile[];
  onClose: () => void;
}) {
  const [show, setShow] = useState(false);
  return (
    <>
      <button
        className="button button--primary add-launch"
        type="button"
        onClick={() => setShow(true)}
      >
        <span aria-hidden="true">＋</span> Add account
      </button>
      {show && (
        <Wizard
          profiles={profiles}
          close={() => {
            setShow(false);
            onClose();
          }}
        />
      )}
    </>
  );
}

function Wizard({
  profiles,
  close,
}: {
  profiles: Profile[];
  close: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const current = useRef(0);
  const verifying = useRef("");
  const [view, setView] = useState<CompanyView | null>(null);
  const [loading, setLoading] = useState("");
  const [error, setError] = useState("");
  const [stage, setStage] = useState<Stage>("Provider");
  const [provider, setProvider] = useState("");
  const [email, setEmail] = useState("");
  const [label, setLabel] = useState("");
  const [draft, setDraft] = useState<Submission | null>(null);
  const [plan, setPlan] = useState("");
  const [record, setRecord] = useState<Ticket | null>(null);
  const [history, setHistory] = useState<Ticket[] | null>(null);
  const [matrix, setMatrix] = useState<Matrix | null>(null);
  const [people, setPeople] = useState<Proposal["users"]>([]);
  const [locked, setLocked] = useState<Proposal | null>(null);
  const busy = !!loading;
  const subscription = subs.some((s) => s.id === provider);
  const company = view?.company_id;
  const scope = {
    companyId: company,
    sessionGeneration: view?.session_generation,
  };
  const ready =
    !!company && view?.signed_in && view.session_generation !== undefined;
  const candidates = profiles.filter(
    (p) => p.provider === provider && p.family !== "personal" && p.email,
  );
  const account = record?.account_ref
    ? view?.accounts.find(
        (a) =>
          a.company_id === company &&
          a.provider === record.submission.provider &&
          a.account_ref === record.account_ref,
      )
    : undefined;

  function reset() {
    setStage("Provider");
    setRecord(null);
    setProvider("");
    setEmail("");
    setLabel("");
    setPlan("");
    setDraft(null);
    setLocked(null);
    setPeople([]);
    setMatrix(null);
    setHistory(null);
    setError("");
  }
  async function perform(message: string, work: (id: number) => Promise<void>) {
    const id = ++current.current;
    setLoading(message);
    setError("");
    try {
      await work(id);
    } catch (reason) {
      if (current.current !== id) return;
      const text = String(reason);
      if (
        /session expired|session changed|sign-in changed|sign in to your company|select the company/i.test(
          text,
        )
      ) {
        reset();
        setView(null);
      }
      setError(text);
    } finally {
      if (current.current === id) setLoading("");
    }
  }
  async function load(id: number, check = false) {
    const next = await invoke<CompanyView>("company_accounts");
    if (current.current !== id) return;
    if (
      check &&
      (!next.signed_in ||
        next.company_id !== company ||
        next.session_generation !== view?.session_generation)
    )
      throw changed;
    setView(next);
  }
  function start() {
    reset();
    setView(null);
    void perform("Checking company sign-in…", (id) => load(id));
  }
  useEffect(() => {
    const node = dialog.current!;
    if (node.showModal) node.showModal();
    else node.setAttribute("open", "");
    start();
    return () => {
      ++current.current;
      if (verifying.current)
        void invoke("cancel_subscription_check", {
          id: verifying.current,
        }).catch(() => {});
      node.close?.();
    };
  }, []);
  useEffect(() => {
    dialog.current?.querySelector<HTMLElement>("h2")?.focus();
  }, [stage]);
  function signIn() {
    reset();
    setView(null);
    void perform("Waiting for company sign-in…", async (id) => {
      await invoke("company_sign_in");
      if (current.current === id) await load(id);
    });
  }
  function cancel() {
    const pending = verifying.current;
    ++current.current;
    if (pending) {
      verifying.current = "";
      void invoke("cancel_subscription_check", { id: pending }).catch(() => {});
      setLoading("");
      return;
    }
    if (loading === "Waiting for company sign-in…") {
      void invoke("company_sign_out").catch(() => {});
    }
    close();
  }
  function choose(id: string) {
    reset();
    setProvider(id);
    setStage("Sign in");
  }
  function submitSignIn() {
    const claim: Submission = {
      request_id: crypto.randomUUID(),
      declared_identity: email.trim(),
      environment: "qa",
      provider,
      account_mode: subscription ? "subscription" : "standard_api",
      intended_use: subscription ? "desktop" : "omniroute_qa",
    };
    void perform(
      subscription
        ? "Complete sign-in in your browser. Checking your subscription…"
        : "Opening the provider console…",
      async (id) => {
        if (subscription) verifying.current = claim.request_id;
        try {
          const checked = subscription
            ? await invoke<string>("verify_subscription", {
                ...scope,
                submission: claim,
              })
            : await invoke("open_provider_setup", {
                provider,
                action: "console",
              }).then(() => "");
          if (current.current !== id) return;
          setPlan(checked);
          setDraft(claim);
          setStage("Verify");
        } finally {
          if (verifying.current === claim.request_id) verifying.current = "";
        }
      },
    );
  }
  function adopt(ticket: Ticket) {
    if (ticket.company_id !== company) throw changed;
    setRecord(ticket);
    setProvider(ticket.submission.provider);
    setDraft(ticket.submission);
    setEmail(ticket.submission.declared_identity);
    setStage(screen(ticket));
    setMatrix(null);
    setPeople([]);
    setLocked(null);
    setLabel(ticket.proposal?.label ?? "");
  }
  function send() {
    if (!draft) return;
    void perform("Submitting for independent review…", async (id) => {
      const response = await invoke<Pick<Ticket, "state" | "reason_code">>(
        "company_create_setup_request",
        { ...scope, submission: draft },
      );
      if (current.current === id)
        adopt({
          ...response,
          company_id: company!,
          submission: draft,
          proposal: null,
          registered: false,
          account_ref: null,
        });
    });
  }
  function retrieve(ticket: Ticket, proposal: Proposal | null = null) {
    void perform(
      proposal
        ? "Sending registration to the company publisher…"
        : "Checking registration…",
      async (id) => {
        const [next] = await invoke<Ticket[]>("company_enrollment", {
          ...scope,
          submission: ticket.submission,
          proposal,
        });
        if (current.current !== id) return;
        if (
          !next ||
          next.submission.request_id !== ticket.submission.request_id ||
          next.company_id !== company
        )
          throw changed;
        if (next.registered) await load(id, true);
        if (current.current === id) adopt(next);
      },
    );
  }
  function resume() {
    void perform("Checking your requests…", async (id) => {
      const entries = await invoke<Ticket[]>("company_enrollment", {
        ...scope,
        submission: null,
        proposal: null,
      });
      if (current.current !== id) return;
      if (entries.some((t) => t.company_id !== company)) throw changed;
      setHistory(entries);
    });
  }
  function users() {
    void perform("Checking eligible users…", async (id) => {
      const data = await invoke<Matrix>("company_access", {
        ...scope,
        action: null,
      });
      if (current.current !== id) return;
      if (data.company_id !== company) throw changed;
      setMatrix(data);
    });
  }
  const picker = (
    <>
      <div className="add-caption">
        <h3>Subscriptions</h3>
        <button
          type="button"
          className="button"
          disabled={busy}
          onClick={resume}
        >
          Resume a request
        </button>
      </div>
      {history && (
        <div className="add-history" aria-label="Your last 50 requests">
          {!history.length && <p>No company requests yet.</p>}
          {history.map((t) => (
            <button
              disabled={busy}
              key={t.submission.request_id}
              onClick={() => retrieve(t)}
            >
              <strong>
                {title(t.submission.provider)} ·{" "}
                {t.proposal?.label ?? t.submission.declared_identity}
              </strong>
              <span>
                {describe(t)} · {t.submission.request_id.slice(0, 8)}
              </span>
            </button>
          ))}
        </div>
      )}
      <div className="add-products">
        {subs.map((s) => (
          <button
            key={s.id}
            aria-label={s.name + " subscription"}
            disabled={busy}
            onClick={() => choose(s.id)}
          >
            <small>{s.company}</small>
            <strong>{s.name}</strong>
            <span>Sign in with your subscription →</span>
          </button>
        ))}
      </div>
      <h3>API providers</h3>
      <p>
        Use a separate provider console for an API account. Keys stay in your
        company vault.
      </p>
      <div className="add-providers">
        {directory.providers.map((p) => (
          <button
            key={p.id}
            aria-label={p.name + " API"}
            disabled={busy}
            onClick={() => choose(p.id)}
          >
            <strong>{p.name} API</strong>
            <span>{p.models}</span>
          </button>
        ))}
      </div>
    </>
  );
  const identity = (
    <div className="add-identity">
      <strong>{title(provider)}</strong>
      <span>{email}</span>
    </div>
  );
  const refresh = record && (
    <button className="button" disabled={busy} onClick={() => retrieve(record)}>
      Refresh progress
    </button>
  );
  return (
    <dialog
      className="add-dialog"
      ref={dialog}
      aria-labelledby="add-title"
      onCancel={(e) => {
        e.preventDefault();
        cancel();
      }}
    >
      <header>
        <div>
          <p className="eyebrow">{company ?? "Company setup"} · QA</p>
          <h2 tabIndex={-1} id="add-title">
            Add account
          </h2>
        </div>
        <button type="button" className="button" onClick={cancel}>
          {verifying.current ? "Cancel verification" : "Close"}
        </button>
      </header>
      <ol className="add-steps">
        {stages.map((s, i) => (
          <li
            key={s}
            aria-current={s === stage ? "step" : undefined}
            className={i < stages.indexOf(stage) ? "completed" : ""}
          >
            <b>{i + 1}</b> {s}
          </li>
        ))}
      </ol>
      <div className="add-body" key={stage}>
        {stage === "Provider" && view && view.companies.length > 1 && (
          <label>
            Company
            <select
              value={company ?? ""}
              disabled={busy}
              onChange={(e) => {
                const companyId = e.target.value;
                reset();
                setView(null);
                void perform("Selecting company…", async (id) => {
                  await invoke("company_select", { companyId });
                  if (id === current.current) await load(id);
                });
              }}
            >
              {view.companies.map((c) => (
                <option key={c}>{c}</option>
              ))}
            </select>
          </label>
        )}
        {!ready && !busy && (
          <div>
            <h3>Sign in to your company</h3>
            <p>
              {view && !company
                ? "Configure your company service in openProfiler first."
                : "Use your company identity to request registration. You’ll sign in to the provider separately."}
            </p>
            {(!view || company) && (
              <button className="button button--primary" onClick={signIn}>
                Sign in to company
              </button>
            )}{" "}
            <button className="button" onClick={start}>
              Check again
            </button>
          </div>
        )}
        {ready && stage === "Provider" && picker}
        {ready && stage === "Sign in" && (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              submitSignIn();
            }}
          >
            <h3>
              {title(provider)} {subscription ? "subscription" : "account"}
            </h3>
            <p>
              {subscription
                ? "Use the provider’s installed CLI to verify this account in a temporary profile. Your current session stays open."
                : "Sign in or sign up in the official console. Return here for company verification. Never paste an API key into openProfiler."}
            </p>
            {provider === "zai" && (
              <p>
                Use Z.ai Standard API only. Coding Plan subscriptions are
                separate.
              </p>
            )}
            {!!candidates.length && (
              <label>
                Use a work profile’s email
                <select
                  disabled={busy}
                  value={candidates.some((c) => c.email === email) ? email : ""}
                  onChange={(e) => setEmail(e.target.value)}
                >
                  <option value="">Enter another email</option>
                  {candidates.map((c) => (
                    <option key={c.profilePath} value={c.email}>
                      {c.name} · {c.email}
                    </option>
                  ))}
                </select>
              </label>
            )}
            <label>
              Provider account email
              <input
                type="email"
                required
                autoComplete="off"
                maxLength={256}
                disabled={busy}
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                placeholder="name@company.com"
              />
            </label>
            <div className="add-actions">
              <button
                type="button"
                className="button"
                disabled={busy}
                onClick={reset}
              >
                Back
              </button>
              <button
                className="button button--primary"
                type="submit"
                disabled={
                  busy || !/^[\w.+-]+@[\w-]+(\.[\w-]+)+$/.test(email.trim())
                }
              >
                {subscription ? "Sign in and verify" : "Open provider sign-in"}
              </button>
            </div>
          </form>
        )}
        {ready && stage === "Verify" && (
          <>
            {identity}
            {!record && (
              <>
                <h3>
                  {plan
                    ? plan + " subscription verified"
                    : "Finish signing in at the provider"}
                </h3>
                <p>
                  {plan
                    ? "Your login and plan match. The temporary profile has been removed."
                    : "Opening the console does not verify the account. Your company reviewer will check the account and API entitlement."}
                </p>
                <p>
                  Send this email, provider and mode to {company} for
                  independent ownership and plan review. No account permissions
                  are granted yet.
                </p>
                <div className="add-actions">
                  <button
                    className="button"
                    disabled={busy}
                    onClick={() => setStage("Sign in")}
                  >
                    Back
                  </button>
                  <button
                    className="button button--primary"
                    disabled={busy}
                    onClick={send}
                  >
                    Request verification
                  </button>
                </div>
              </>
            )}
            {record?.state === "pending" && (
              <>
                <h3>Waiting for company review</h3>
                <p>
                  A different reviewer must confirm the identity, ownership and
                  plan. You can close this window and resume later.
                </p>
                {refresh}
              </>
            )}
            {record?.state === "rejected" && (
              <>
                <h3>Request declined</h3>
                <p>{record.reason_code?.replaceAll("_", " ")}</p>
                <button className="button" onClick={reset}>
                  Start over
                </button>
              </>
            )}
          </>
        )}
        {ready && stage === "Register" && record && (
          <>
            {identity}
            {record.proposal ? (
              <>
                <h3>Waiting for the company publisher</h3>
                <p>
                  {record.proposal.label} · {record.proposal.users.length} user
                  assignments requested. Refresh after publication to confirm
                  access.
                </p>
                {refresh}
              </>
            ) : (
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  const proposal = locked ?? { label, users: people };
                  setLocked(proposal);
                  retrieve(record, proposal);
                }}
              >
                <h3>Company verified · Register account</h3>
                <label>
                  Account label
                  <input
                    required
                    maxLength={48}
                    placeholder="team-008"
                    disabled={busy || !!locked}
                    value={label}
                    onChange={(e) => setLabel(e.target.value)}
                  />
                </label>
                <p>
                  Use letters, numbers, dots, dashes or underscores. The
                  publisher supplies the permanent account reference.
                </p>
                <h3>Assign users</h3>
                {!matrix && (
                  <button
                    className="button"
                    type="button"
                    disabled={busy || !!locked}
                    onClick={users}
                  >
                    Choose company users
                  </button>
                )}
                {matrix?.columns
                  .filter((c) => !c.workload)
                  .map((c) => (
                    <label className="add-person" key={c.id}>
                      {c.label}
                      <select
                        disabled={busy || !!locked}
                        value={
                          people.find((u) => u.target === c.id)?.use_account ===
                          true
                            ? "use"
                            : people.some((u) => u.target === c.id)
                              ? "read"
                              : ""
                        }
                        onChange={(e) => {
                          const rest = people.filter((u) => u.target !== c.id);
                          setPeople(
                            e.target.value
                              ? [
                                  ...rest,
                                  {
                                    target: c.id,
                                    use_account: e.target.value === "use",
                                  },
                                ]
                              : rest,
                          );
                        }}
                      >
                        <option value="">No access</option>
                        <option value="read">View status</option>
                        <option value="use">Use account</option>
                      </select>
                    </label>
                  ))}
                {people.length > 32 && (
                  <p role="alert">Choose up to 32 users per registration.</p>
                )}
                <p>
                  {people.length} users selected. Registration starts with
                  unknown status. Workload access requires separate approval
                  after publication.{" "}
                  {people.length === 0 &&
                    "Without an assignment, you won’t see the account in your list."}
                </p>
                <div className="add-actions">
                  {locked && refresh}
                  <button
                    type="submit"
                    className="button button--primary"
                    disabled={
                      busy ||
                      !/^[a-z0-9][a-z0-9._-]{0,47}$/i.test(label) ||
                      people.length > 32
                    }
                  >
                    {locked ? "Retry registration" : "Request registration"}
                  </button>
                </div>
              </form>
            )}
          </>
        )}
        {ready && stage === "Access" && record && (
          <>
            {identity}
            <h3>{record.proposal?.label} registered</h3>
            {account ? (
              <>
                <p>
                  Company status · {account.status}.{" "}
                  {account.can_manage
                    ? "Select a workload in Company access to request temporary access."
                    : "An authorized account manager can request workload access."}
                </p>
                <CompanyAccess
                  key={account.provider + "/" + account.account_ref}
                  view={{ ...view, accounts: [account] }}
                  focused
                  onSessionLost={() => {
                    ++current.current;
                    reset();
                    setView(null);
                    setLoading("");
                    setError(
                      "Company session expired or changed. Sign in again and check the current assignments.",
                    );
                  }}
                />
              </>
            ) : (
              <p>
                Your user has no current assignment for this account. A company
                publisher must assign access before you can see its status.
              </p>
            )}
            {!subscription && (
              <p>
                API credentials and OmniRoute connections require separate vault
                and route approval.
              </p>
            )}
            <div className="add-actions">
              {refresh}
              <button className="button button--primary" onClick={close}>
                Done
              </button>
            </div>
          </>
        )}
        {record && (
          <p className="add-reference">
            Request · {record.submission.request_id}
          </p>
        )}
        {loading && <p role="status">{loading}</p>}
        {loading === "Waiting for company sign-in…" && (
          <button
            type="button"
            className="button"
            onClick={() => {
              const id = current.current;
              void invoke("company_reopen_sign_in").catch((reason) => {
                if (current.current === id) setError(String(reason));
              });
            }}
          >
            Open browser again
          </button>
        )}
        {error && <p role="alert">{error}</p>}
      </div>
    </dialog>
  );
}
