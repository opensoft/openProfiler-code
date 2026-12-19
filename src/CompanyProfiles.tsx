import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";

interface Entry {
  profile_id: string;
  display_name: string;
  provider: string;
  name: string;
  aliases: string[];
  destination: string;
}

const changes = {
  add: "Add",
  update: "Update",
  unchanged: "Unchanged",
  conflict: "Conflict · skipped",
};
const outcomes = {
  credential_pending: "Credential pending",
  unchanged: "Unchanged",
  conflict: "Skipped · destination conflict",
};

type View =
  | { stage: "list"; profiles: Entry[]; unavailable_local: boolean }
  | { stage: "review"; changes: (Entry & { action: keyof typeof changes })[] }
  | {
      stage: "result";
      items: { profile_id: string; outcome: keyof typeof outcomes }[];
      interrupted: boolean;
    };
type Action = "browse" | "preview" | "apply";

function cancel(company: string, flow: string) {
  void invoke("company_profiles", {
    request: { company, flow, action: "cancel" },
  }).catch(() => {});
}

export function CompanyProfiles({ company }: { company: string }) {
  const active = useRef<string | null>(null);
  const [view, setView] = useState<View | null>(null);
  const [busy, setBusy] = useState<Action | null>(null);
  const [error, setError] = useState("");
  const [selected, setSelected] = useState<string[]>([]);

  function close() {
    if (active.current) cancel(company, active.current);
    active.current = null;
    setSelected([]);
    setView(null);
    setBusy(null);
  }
  useEffect(
    () => () => {
      if (active.current) cancel(company, active.current);
      active.current = null;
    },
    [company],
  );

  // Never leave a protected list on screen indefinitely.
  useEffect(() => {
    if (!view) return;
    const timer = setTimeout(() => {
      if (active.current) cancel(company, active.current);
      active.current = null;
      setView(null);
      setSelected([]);
      if (view.stage !== "result")
        setError("Catalog review expired. Browse again.");
    }, 240000);
    return () => clearTimeout(timer);
  }, [view, company]);

  async function send(action: Action) {
    const flow = action === "browse" ? crypto.randomUUID() : active.current;
    if (!flow) return;
    active.current = flow;
    setBusy(action);
    setError("");
    setView(null);
    try {
      const response = await invoke<View>("company_profiles", {
        request: {
          company,
          flow,
          action,
          ...(action === "preview" ? { ids: selected } : {}),
        },
      });
      if (active.current !== flow) return;
      setView(response);
      if (response.stage === "result") active.current = null;
      setSelected([]);
    } catch (reason) {
      if (active.current !== flow) return;
      close();
      setError(String(reason));
    } finally {
      if (active.current === flow || active.current === null) setBusy(null);
    }
  }

  const rows =
    view?.stage === "list"
      ? view.profiles
      : view?.stage === "review"
        ? view.changes
        : [];
  return (
    <section aria-label="Company profiles" className="catalog">
      <div className="company-accounts__header">
        <strong>Company profiles</strong>
        {!busy && !view && (
          <button
            className="button"
            type="button"
            onClick={() => void send("browse")}
          >
            Browse company profiles
          </button>
        )}
      </div>
      {error && <p role="alert">{error}</p>}
      {busy && (
        <p role="status">
          {busy === "browse"
            ? "Sign in to the company catalog in your browser."
            : busy === "preview"
              ? "Checking the selected profiles…"
              : "Applying your reviewed changes…"}
        </p>
      )}
      {view?.stage === "list" && (
        <>
          {view.unavailable_local && (
            <p>
              Some previous imports are no longer listed. Their local paths
              remain managed.
            </p>
          )}
          <p>
            {rows.length
              ? "Choose up to 100 profiles to review. Imports save metadata only. They do not sign you in or change account status."
              : "No company profiles are assigned to this sign-in."}
          </p>
        </>
      )}
      {view?.stage === "review" && (
        <p>
          Review the provider, aliases and destination. Conflicts are skipped. A
          new import still needs a verified credential.
        </p>
      )}
      {rows.length > 0 && (
        <ul className="company-accounts__list">
          {rows.map((item) => {
            const id = item.profile_id;
            const checked = selected.includes(id);
            return (
              <li key={id} className="company-accounts__account">
                {view?.stage === "list" && (
                  <input
                    id={"profile-" + id}
                    type="checkbox"
                    checked={checked}
                    disabled={!checked && selected.length >= 100}
                    onChange={() =>
                      setSelected((old) =>
                        checked ? old.filter((i) => i !== id) : [...old, id],
                      )
                    }
                  />
                )}
                <div className="company-accounts__details">
                  <label
                    htmlFor={
                      view?.stage === "list" ? "profile-" + id : undefined
                    }
                  >
                    {item.display_name} · {item.provider}
                  </label>
                  <span>{[item.name, ...item.aliases].join(" · ")}</span>
                  <span>{item.destination}</span>
                </div>
                {"action" in item && (
                  <strong>
                    {changes[item.action as keyof typeof changes]}
                  </strong>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {view?.stage === "result" && (
        <div role="status">
          <p>
            {view.interrupted
              ? "Import interrupted. Review again to resume."
              : "Import review complete."}
          </p>
          {view.items.map((item) => (
            <p key={item.profile_id}>
              {item.profile_id} · {outcomes[item.outcome]}
            </p>
          ))}
        </div>
      )}
      <div className="company-accounts__actions">
        {view?.stage === "list" && rows.length > 0 && (
          <button
            type="button"
            className="button button--primary"
            disabled={!selected.length}
            onClick={() => void send("preview")}
          >
            Review import
          </button>
        )}
        {view?.stage === "review" && (
          <button
            type="button"
            className="button button--primary"
            disabled={
              !view.changes.some(
                (c) => c.action === "add" || c.action === "update",
              )
            }
            onClick={() => void send("apply")}
          >
            Apply import
          </button>
        )}
        {(view || busy) && busy !== "apply" && (
          <button type="button" className="button" onClick={close}>
            {view?.stage === "result" ||
            (view?.stage === "list" && !rows.length)
              ? "Close"
              : "Cancel import"}
          </button>
        )}
      </div>
    </section>
  );
}
