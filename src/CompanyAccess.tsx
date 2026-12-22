import { invoke } from "@tauri-apps/api/core";
import { useState, useEffect, useRef } from "react";
import type { CompanyAccount, CompanyView } from "./types";
import "./access.css";

type Account = Pick<CompanyAccount, "provider" | "account_ref">;
type Level = "read" | "use";
type Purpose = "planning" | "job" | "turn" | "validation";
type Scope = {
  factory_instance: string;
  role: string;
  environment: string;
  host?: string;
  persona?: string;
};
type Column = { id: string; label: string; workload: Scope | null };
type RequestDetails = { level: Level; purpose: Purpose; hours: number };
type Change =
  | ({ kind: "request" } & RequestDetails)
  | { kind: "review"; request_id: string; approve: boolean }
  | { kind: "end_temporary" }
  | { kind: "revoke" };
type Action = {
  operation_id: string;
  revision: string;
  account: Account;
  target: string;
  change: Change;
};
type Pending = RequestDetails & {
  id: string;
  requested_by: string;
  at: number;
};
type Cell = {
  account: Account;
  target: string;
  level: Level | null;
  manage: boolean;
  temporary?: { restores: Level | null };
  until: number | null;
  pending: Pending | null;
  can_review: boolean;
};
export type Matrix = {
  company_id: string;
  actor: string;
  revision: string;
  managed: Account[];
  columns: Column[];
  cells: Cell[];
  history: { actor: string; at: number; action: Action }[];
};
const same = (a: Account, b: Account) =>
  a.account_ref === b.account_ref && a.provider === b.provider;
const at = (value: number) => new Date(value * 1000).toLocaleString();
const name = (key: Account, view: CompanyView) =>
  view.accounts.find((a) => same(key, a))?.display_name || key.account_ref;
const describe = (level: Level) =>
  level === "read" ? "View status" : "Use account";
function scope(c: Column) {
  const w = c.workload;
  return w
    ? [w.environment, w.role, w.host, w.persona].filter(Boolean).join(" · ")
    : "User";
}
function decision(change: Change) {
  switch (change.kind) {
    case "request":
      return (
        "Requested " +
        describe(change.level).toLowerCase() +
        " · " +
        change.purpose +
        " · " +
        change.hours +
        "h"
      );
    case "review":
      return change.approve ? "Approved" : "Rejected";
    case "end_temporary":
      return "Ended temporary access";
    case "revoke":
      return "Revoked all access";
  }
}
function label(cell?: Cell) {
  if (!cell?.level) return "No access";
  if (cell.manage)
    return cell.level === "use" ? "Manage and use" : "Manage status";
  return describe(cell.level);
}
type Selection = { account: Account; column: Column; cell?: Cell };

export function CompanyAccess({
  view,
  focused = false,
  initiallyOpen = false,
  onSessionLost,
}: {
  view: CompanyView;
  focused?: boolean;
  initiallyOpen?: boolean;
  onSessionLost?: () => void;
}) {
  const [show, setShow] = useState(focused || initiallyOpen);
  const [data, setData] = useState<Matrix | null>(null);
  const [selection, setSelection] = useState<Selection | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [filter, setFilter] = useState("");
  const [notice, setNotice] = useState("");
  const seq = useRef(0);
  useEffect(
    () => () => {
      ++seq.current;
    },
    [],
  );
  const company = view.company_id;
  const generation = view.session_generation;
  const load = async (action: Action | null = null) => {
    const request = ++seq.current;
    setBusy(true);
    setError("");
    setSelection(null);
    setNotice("");
    setData(null);
    try {
      const result = await invoke<Matrix>("company_access", {
        companyId: company,
        sessionGeneration: generation,
        action,
      });
      if (request !== seq.current) return;
      if (!result || result.company_id !== company)
        throw Error("Access did not match the selected company.");
      const included = (account: Account) =>
        view.accounts.some((a) => same(a, account));
      setData(
        focused
          ? {
              ...result,
              managed: result.managed.filter(included),
              cells: result.cells.filter((c) => included(c.account)),
              history: result.history.filter((e) => included(e.action.account)),
            }
          : result,
      );
      if (action)
        setNotice(decision(action.change) + " · " + name(action.account, view));
    } catch (err) {
      if (seq.current !== request) return;
      const message = String(err);
      if (
        onSessionLost &&
        /company session (expired|changed)|company sign-in changed|sign in to your company/i.test(
          message,
        )
      ) {
        onSessionLost();
        return;
      }
      setError(message);
    } finally {
      if (seq.current === request) setBusy(false);
    }
  };
  useEffect(() => {
    if (focused || initiallyOpen) void load();
  }, [focused, initiallyOpen]);
  const toggle = () => {
    if (show) {
      ++seq.current;
      setBusy(false);
      setData(null);
      setSelection(null);
      setError("");
      setNotice("");
    } else void load();
    setShow(!show);
  };
  if (!company || !view.signed_in || generation === undefined) return null;
  const rows = view.accounts.filter((a) =>
    [a.provider, a.account_ref, a.display_name]
      .join(" ")
      .toLowerCase()
      .includes(filter.trim().toLowerCase()),
  );
  const approver = (a: Account) => data?.managed.some((m) => same(m, a));
  const actor = (id: string) =>
    data?.columns.find((c) => c.id === id)?.label ?? "Former member";
  const find = (a: Account, id: string) =>
    data?.cells.find((cell) => cell.target === id && same(a, cell.account));
  const pending = data?.cells.filter((cell) => cell.pending) ?? [];
  const act = (change: Change) => {
    if (!selection || !data || busy) return;
    const {
      account: { provider, account_ref },
      column,
    } = selection;
    void load({
      account: { provider, account_ref },
      target: column.id,
      revision: data.revision,
      operation_id: crypto.randomUUID(),
      change,
    });
  };
  return (
    <section className="access" aria-label="Company access management">
      <div className="access-top">
        <button
          type="button"
          className="button"
          aria-expanded={show}
          onClick={toggle}
        >
          Company access {show ? "−" : "+"}
        </button>
        {show && (
          <button
            type="button"
            className="button"
            disabled={busy}
            onClick={() => void load()}
          >
            Refresh access
          </button>
        )}
      </div>
      {show && (
        <>
          {busy && <p role="status">Checking company access…</p>}
          {error && <p role="alert">{error}</p>}
          {notice && <p role="status">{notice}</p>}
          {data && (
            <>
              <div className="access-top">
                <div>
                  <h3>Access matrix</h3>
                  <p>
                    {company} · {view.accounts.length} accounts ·{" "}
                    {pending.length} pending
                  </p>
                </div>
                <input
                  type="search"
                  aria-label="Filter accounts"
                  placeholder="Filter accounts"
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                />
              </div>
              <p>
                {data.managed.length
                  ? "Select a workload permission to request, review or change access."
                  : "Your current permissions are shown below."}{" "}
                Use still requires an active account and a valid provider
                sign-in.
              </p>
              {pending.length > 0 && (
                <div className="access-pending" aria-label="Pending requests">
                  {pending.map((cell) => {
                    const column = data.columns.find(
                      (c) => c.id === cell.target,
                    );
                    const detail = cell.pending!;
                    if (!column) return null;
                    return (
                      <button
                        className="button"
                        type="button"
                        key={detail.id}
                        onClick={() =>
                          setSelection({ cell, column, account: cell.account })
                        }
                      >
                        {column.label} · {name(cell.account, view)} ·{" "}
                        {describe(detail.level)} · {detail.hours}h
                      </button>
                    );
                  })}
                </div>
              )}
              <div
                className="access-scroll"
                tabIndex={0}
                role="region"
                aria-label="Account permissions"
              >
                <table>
                  <thead>
                    <tr>
                      <th scope="col">Account</th>
                      {data.columns.map((c) => (
                        <th key={c.id} scope="col">
                          {c.label}
                          <small>{scope(c)}</small>
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {rows.map((a) => (
                      <tr key={a.provider + "/" + a.account_ref}>
                        <th scope="row">
                          {name(a, view)}
                          <small>
                            {a.provider} · {a.status}
                          </small>
                        </th>
                        {data.columns.map((column) => {
                          const cell = find(a, column.id);
                          const editable = approver(a) && column.workload;
                          const title =
                            column.id === data.actor || approver(a)
                              ? label(cell)
                              : "Restricted";
                          return (
                            <td key={column.id}>
                              {editable ? (
                                <button
                                  type="button"
                                  className="button"
                                  aria-label={
                                    column.label +
                                    " · " +
                                    name(a, view) +
                                    " · " +
                                    title
                                  }
                                  aria-pressed={
                                    selection?.column.id === column.id &&
                                    same(selection.account, a)
                                  }
                                  onClick={() =>
                                    setSelection({ account: a, column, cell })
                                  }
                                >
                                  {title}
                                </button>
                              ) : (
                                title
                              )}
                              {cell?.pending && <small>Pending</small>}
                              {cell?.until && (
                                <small>Until {at(cell.until)}</small>
                              )}
                            </td>
                          );
                        })}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
              {!rows.length && <p>No matching accounts.</p>}
              {selection && (
                <AccessEditor
                  key={
                    selection.account.provider +
                    "/" +
                    selection.account.account_ref +
                    "/" +
                    selection.column.id
                  }
                  selection={selection}
                  name={name(selection.account, view)}
                  submit={act}
                  close={() => setSelection(null)}
                  actor={actor}
                  reviewer={!!approver(selection.account)}
                />
              )}
              <details>
                <summary>Recent activity · {data.history.length}</summary>
                <ol>
                  {data.history.map(({ at: date, actor: id, action }) => (
                    <li key={action.operation_id}>
                      <strong>{decision(action.change)}</strong> ·{" "}
                      {actor(action.target)} · {name(action.account, view)}
                      <small>
                        {at(date)} · {actor(id)}
                      </small>
                    </li>
                  ))}
                </ol>
              </details>
            </>
          )}
        </>
      )}
    </section>
  );
}

function AccessEditor({
  selection,
  name,
  actor,
  reviewer,
  submit,
  close,
}: {
  selection: Selection;
  name: string;
  actor: (id: string) => string;
  reviewer: boolean;
  submit: (change: Change) => void;
  close: () => void;
}) {
  const { column, cell, account } = selection;
  const pending = cell?.pending;
  const [level, setLevel] = useState<Level>(cell?.level ? "use" : "read");
  const [purpose, setPurpose] = useState<Purpose>("planning");
  const [hours, setHours] = useState(24);
  const [confirm, setConfirm] = useState<"end_temporary" | "revoke" | null>(
    null,
  );
  const temporary = cell?.until ? cell.temporary : undefined;
  const fallback = temporary && temporary.restores;
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.focus();
  }, []);
  return (
    <div
      className="access-editor"
      tabIndex={-1}
      ref={ref}
      role="region"
      aria-label="Workload permission"
    >
      <div className="access-top">
        <h3>
          {column.label} · {name}
        </h3>
        <button type="button" className="button" onClick={close}>
          Close
        </button>
      </div>
      <p>
        {scope(column)} · {account.provider} / {account.account_ref} ·{" "}
        {label(cell)}
      </p>
      {pending && !confirm ? (
        <>
          <p>
            {actor(pending.requested_by)} requested{" "}
            <strong>{describe(pending.level)}</strong> for {pending.purpose} ·{" "}
            {pending.hours} hours · {at(pending.at)}
          </p>
          {cell.can_review ? (
            <div className="access-buttons">
              <button
                type="button"
                className="button button--primary"
                onClick={() =>
                  submit({
                    kind: "review",
                    request_id: pending.id,
                    approve: true,
                  })
                }
              >
                Approve for {pending.hours}h
              </button>
              <button
                type="button"
                className="button"
                onClick={() =>
                  submit({
                    kind: "review",
                    request_id: pending.id,
                    approve: false,
                  })
                }
              >
                Reject
              </button>
            </div>
          ) : (
            <p>
              Waiting for an independent reviewer with the required permissions.
            </p>
          )}
        </>
      ) : null}
      {reviewer &&
        !confirm &&
        !pending &&
        !cell?.until &&
        cell?.level !== "use" && (
          <>
            <p>
              A different authorized reviewer must approve requests you submit.
            </p>
            <div className="access-buttons">
              <label>
                Access
                <select
                  value={level}
                  onChange={(e) => setLevel(e.target.value as Level)}
                >
                  {!cell?.level && <option value="read">View status</option>}
                  <option value="use">Use account</option>
                </select>
              </label>
              <label>
                Purpose
                <select
                  value={purpose}
                  onChange={(e) => setPurpose(e.target.value as Purpose)}
                >
                  {["planning", "job", "turn", "validation"].map((v) => (
                    <option key={v} value={v}>
                      {v}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                Duration
                <select
                  value={hours}
                  onChange={(e) => setHours(Number(e.target.value))}
                >
                  {[1, 8, 24, 168, 720].map((n) => (
                    <option key={n} value={n}>
                      {n} hours
                    </option>
                  ))}
                </select>
              </label>
              <button
                type="button"
                className="button button--primary"
                onClick={() =>
                  submit({ kind: "request", purpose, level, hours })
                }
              >
                Request access
              </button>
            </div>
          </>
        )}
      {reviewer &&
        (cell?.level || pending) &&
        (confirm ? (
          <div className="access-confirm" role="alert">
            <p>
              {confirm === "end_temporary" ? (
                <>
                  End temporary access for <strong>{column.label}</strong> to{" "}
                  <strong>{name}</strong> now?{" "}
                  {fallback === "read"
                    ? "The workload will still see account status but cannot start new work."
                    : fallback === "use"
                      ? "The workload will retain its assigned use permission."
                      : "The workload will return to no access."}
                </>
              ) : (
                <>
                  Revoke all access for <strong>{column.label}</strong> to{" "}
                  <strong>{name}</strong>? This removes status visibility and
                  use, including assigned permissions, and cancels pending
                  requests.
                </>
              )}
            </p>
            <div className="access-buttons">
              <button
                type="button"
                className="button"
                onClick={() => setConfirm(null)}
              >
                Cancel
              </button>
              <button
                type="button"
                className={
                  confirm === "revoke"
                    ? "button withdraw"
                    : "button button--primary"
                }
                onClick={() => submit({ kind: confirm })}
              >
                {confirm === "end_temporary"
                  ? "Confirm end"
                  : "Confirm revocation"}
              </button>
            </div>
          </div>
        ) : (
          <div className="access-buttons">
            {temporary && (
              <button
                type="button"
                className="button"
                onClick={() => setConfirm("end_temporary")}
              >
                End temporary access
              </button>
            )}
            <button
              type="button"
              className="button withdraw"
              onClick={() => setConfirm("revoke")}
            >
              Revoke all access
            </button>
          </div>
        ))}
    </div>
  );
}
