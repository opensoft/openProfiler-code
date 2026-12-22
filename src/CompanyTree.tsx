import { useEffect, useState } from "react";
import directory from "./provider-catalog.json";
import type {
  AccountUsage,
  CompanyAccount,
  CompanyView,
  Profile,
  QuotaWindow,
} from "./types";
import "./company-tree.css";

const labels = { active: "Active", paused: "Paused", unknown: "Unknown" };
const makers = new Map(directory.providers.map((p) => [p.id, p.name]));
const brand = (provider: string) =>
  makers.get(
    provider === "codex"
      ? "openai"
      : provider === "claude"
        ? "anthropic"
        : provider,
  ) ?? provider;
const channel = (provider: string) =>
  provider === "codex" ? "Codex" : provider === "claude" ? "Claude" : "API";
const title = (a: CompanyAccount) => a.display_name || a.account_ref;
const sort = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: "base",
});
const missing = "Not reported";
const now = () => Math.floor(Date.now() / 1000);
const time = (at: number) =>
  new Date(at * 1000).toLocaleString(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  });
const level = (value?: string | null) =>
  value
    ?.split("_")
    .map((word) => word.charAt(0).toUpperCase() + word.slice(1))
    .join(" ") || missing;
const windows = [
  ["five_hour", "5-hour", "5h"],
  ["weekly", "Weekly", "Week"],
] as const;
const stale = (usage: AccountUsage, clock: number) =>
  clock - usage.observed_at >= 15 * 60;
const expired = (window: QuotaWindow, clock: number) =>
  window.resets_at != null && window.resets_at <= clock;
const left = (window: QuotaWindow) =>
  Math.round((100 - window.used_percent) * 100) / 100;
const percent = (window: QuotaWindow) =>
  left(window) === 0 && window.used_percent < 100
    ? "<0.01%"
    : left(window) + "%";

function countdown(seconds: number) {
  if (seconds < 60) return "Under a minute";
  const minutes = Math.ceil(seconds / 60);
  const hours = Math.floor(minutes / 60);
  return [
    hours >= 24 && Math.floor(hours / 24) + "d",
    hours % 24 > 0 && (hours % 24) + "h",
    minutes % 60 > 0 && (minutes % 60) + "m",
  ]
    .filter(Boolean)
    .join(" ");
}
function balance(usage: AccountUsage) {
  if (usage.unlimited_credits) return "Unlimited";
  if (usage.credits != null) return usage.credits;
  if (usage.has_credits === true) return "Available";
  if (usage.has_credits === false) return "None";
  return missing;
}
function WindowDetail({
  name,
  window,
  clock,
}: {
  name: string;
  window?: QuotaWindow | null;
  clock: number;
}) {
  const past = window && expired(window, clock);
  return (
    <div className="acct-window">
      <div className="acct-line">
        <strong>{name}</strong>
        <span>
          {!window
            ? missing
            : past
              ? "Reset passed"
              : percent(window) + " left"}
        </span>
      </div>
      {window && !past && (
        <>
          <meter
            aria-label={name + " remaining"}
            min={0}
            max={100}
            low={20}
            high={40}
            optimum={100}
            value={left(window)}
          />
          <dl>
            <div>
              <dt>Resets</dt>
              <dd>{window.resets_at ? time(window.resets_at) : missing}</dd>
            </div>
            <div>
              <dt>Time left</dt>
              <dd>
                {window.resets_at
                  ? countdown(window.resets_at - clock)
                  : missing}
              </dd>
            </div>
            <div>
              <dt>Resets left</dt>
              <dd>{window.resets_remaining?.toLocaleString() ?? missing}</dd>
            </div>
          </dl>
        </>
      )}
      {past && <p>Waiting for a new reading.</p>}
    </div>
  );
}
function UsageDetails({
  usage,
  clock,
  subscription,
}: {
  usage?: AccountUsage | null;
  clock: number;
  subscription: boolean;
}) {
  if (!usage)
    return (
      <p className="acct-note">
        {subscription
          ? "No seat, credit or usage data reported for this account."
          : "No API credit or token balance reported for this account."}
      </p>
    );
  const stamp = <span>Usage checked {time(usage.observed_at)}</span>;
  if (stale(usage, clock))
    return (
      <p className="acct-note">
        {stamp} · Reading expired. Refresh status to check for newer data.
      </p>
    );
  const seat =
    usage.seat_assigned === false
      ? "Unassigned"
      : usage.seat_assigned
        ? "Assigned"
        : missing;
  return (
    <>
      <dl className="acct-facts">
        <div>
          <dt>Plan</dt>
          <dd>{level(usage.plan)}</dd>
        </div>
        {(subscription || usage.seat_assigned != null) && (
          <div>
            <dt>Seat</dt>
            <dd>
              {seat}
              {usage.seat_assigned
                ? " · " +
                  (usage.seat_type
                    ? level(usage.seat_type)
                    : "Type not reported")
                : ""}
            </dd>
          </div>
        )}
        <div>
          <dt>Credits</dt>
          <dd>{balance(usage)}</dd>
        </div>
        <div>
          <dt>API tokens left</dt>
          <dd>{usage.api_tokens?.toLocaleString() ?? missing}</dd>
        </div>
      </dl>
      {(subscription || usage.five_hour || usage.weekly) && (
        <div className="acct-windows">
          {windows.map(([key, name]) => (
            <WindowDetail
              key={key}
              name={name}
              window={usage[key]}
              clock={clock}
            />
          ))}
        </div>
      )}
      <p className="acct-note">{stamp} · Times shown in your local time zone</p>
    </>
  );
}

type Props = {
  view: CompanyView;
  profiles: Profile[];
  desktopActivePaths: string[];
  windowsPaths: boolean;
  disabled: boolean;
  change: (account: CompanyAccount, desired: "active" | "paused") => void;
};

export function CompanyTree({
  view,
  profiles,
  desktopActivePaths,
  windowsPaths,
  disabled,
  change,
}: Props) {
  const [clock, setClock] = useState(now);
  const timed = view.accounts.some((a) => a.can_manage && a.usage);
  useEffect(() => {
    if (!timed) return;
    setClock(now());
    const tick = () => setClock(now());
    const timer = window.setInterval(tick, 15000);
    document.addEventListener("visibilitychange", tick);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [timed, view]);

  const pathKey = (path: string) =>
    windowsPaths ? path.replaceAll("\\", "/").toLowerCase() : path;
  const selectedPaths = new Set(desktopActivePaths.map(pathKey));
  const groups = new Map<string, CompanyAccount[]>();
  for (const a of view.accounts) {
    const name = brand(a.provider);
    const rows = groups.get(name) ?? [];
    rows.push(a);
    groups.set(name, rows);
  }
  return (
    <div className="acct-tree">
      <div className="acct-caption">
        {view.accounts.length}{" "}
        {view.accounts.length === 1 ? "account" : "accounts"} · {groups.size}{" "}
        {groups.size === 1 ? "provider" : "providers"}
      </div>
      {[...groups]
        .sort(([a], [b]) => sort.compare(a, b))
        .map(([name, rows]) => {
          const count = (state: CompanyAccount["status"]) =>
            rows.filter((a) => a.status === state).length;
          return (
            <details key={name} className="acct-provider">
              <summary>
                <strong>{name}</strong>
                <span className="acct-count">{rows.length}</span>
                <span className="acct-summary">
                  {count("active")} active
                  {count("paused") > 0 && " · " + count("paused") + " paused"}
                  {count("unknown") > 0 &&
                    " · " + count("unknown") + " unknown"}
                </span>
              </summary>
              <ul>
                {rows
                  .sort(
                    (a, b) =>
                      sort.compare(title(a), title(b)) ||
                      sort.compare(a.provider, b.provider) ||
                      sort.compare(a.account_ref, b.account_ref),
                  )
                  .map((account) => {
                    const {
                      provider,
                      account_ref,
                      status,
                      can_manage: manager,
                    } = account;
                    const paths = new Set(
                      view.bindings
                        .filter(
                          (b) =>
                            b.provider === provider &&
                            b.account_ref === account_ref,
                        )
                        .map((b) => pathKey(b.path)),
                    );
                    const locals = profiles.filter(
                      (p) =>
                        p.provider === provider &&
                        paths.has(pathKey(p.profilePath)),
                    );
                    const selected = locals.some(
                      (p) =>
                        p.active ||
                        (p.provider === "codex" &&
                          selectedPaths.has(pathKey(p.profilePath))),
                    );
                    const sub = provider === "codex" || provider === "claude";
                    const usage = manager ? account.usage : null;
                    const fresh = usage && !stale(usage, clock);
                    return (
                      <li key={provider + "/" + account_ref}>
                        <details className="acct-item">
                          <summary>
                            <strong>{title(account)}</strong>
                            {!title(account)
                              .toLowerCase()
                              .startsWith(
                                channel(provider).toLowerCase() + " ",
                              ) && (
                              <span className="acct-channel">
                                {channel(provider)}
                              </span>
                            )}
                            {selected && (
                              <span className="acct-current">Selected</span>
                            )}
                            <span className="acct-summary">
                              {fresh &&
                                windows.map(([key, , short]) => {
                                  const w = usage[key];
                                  return w && !expired(w, clock) ? (
                                    <span key={key}>
                                      {short} {percent(w)} left
                                    </span>
                                  ) : null;
                                })}
                              {fresh && !sub && usage.credits != null && (
                                <span>{balance(usage)} credits</span>
                              )}
                              <span className={"acct-status is-" + status}>
                                {labels[status]}
                              </span>
                            </span>
                          </summary>
                          <div className="acct-body">
                            {manager ? (
                              <UsageDetails
                                usage={usage}
                                clock={clock}
                                subscription={sub}
                              />
                            ) : (
                              <p>Read only</p>
                            )}
                            <div className="acct-line acct-footer">
                              <div>
                                <p>
                                  {sub
                                    ? locals.some((p) => p.credentialPresent)
                                      ? "Local credential present"
                                      : "No local credential"
                                    : "Hosted credential managed separately"}
                                  {selected && " · Selected on this device"}
                                </p>
                                <p>
                                  {account_ref}
                                  {account.revision
                                    ? " · Revision " + account.revision
                                    : ""}
                                </p>
                              </div>
                              {manager === true && (
                                <div className="company-accounts__actions">
                                  {status !== "active" && (
                                    <button
                                      className="button"
                                      type="button"
                                      disabled={disabled}
                                      onClick={() => change(account, "active")}
                                    >
                                      {status === "unknown"
                                        ? "Set active"
                                        : "Reactivate"}
                                    </button>
                                  )}
                                  {status !== "paused" && (
                                    <button
                                      className="button"
                                      type="button"
                                      disabled={disabled}
                                      onClick={() => change(account, "paused")}
                                    >
                                      Pause
                                    </button>
                                  )}
                                </div>
                              )}
                            </div>
                          </div>
                        </details>
                      </li>
                    );
                  })}
              </ul>
            </details>
          );
        })}
    </div>
  );
}
