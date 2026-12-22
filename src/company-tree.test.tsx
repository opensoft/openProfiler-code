// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CompanyTree } from "./CompanyTree";
import type { CompanyAccount, CompanyView, AccountUsage } from "./types";

const observed_at = 1_900_000_000;
const sample: AccountUsage = {
  observed_at,
  plan: "business",
  seat_assigned: true,
  seat_type: "standard",
  credits: "18.05",
  api_tokens: 2500,
  five_hour: {
    used_percent: 27.25,
    resets_at: observed_at + 120,
    resets_remaining: 0,
  },
  weekly: {
    used_percent: 90,
    resets_at: observed_at + 86400 + 7200,
    resets_remaining: 4,
  },
};
const row = (
  provider = "codex",
  name = "Max002",
  usage?: AccountUsage,
): CompanyAccount => ({
  company_id: "demo",
  provider,
  account_ref: name,
  display_name: name,
  can_manage: true,
  status: "active",
  revision: "5",
  usage,
});
let host: HTMLDivElement;
let root: Root;
const change = vi.fn();
const summaries = () =>
  Array.from(host.querySelectorAll<HTMLElement>(".acct-provider>summary"));
const accounts = () =>
  Array.from(host.querySelectorAll<HTMLElement>(".acct-item>summary"));
async function draw(...rows: CompanyAccount[]) {
  const view: CompanyView = {
    company_id: "demo",
    companies: ["demo"],
    signed_in: true,
    session_generation: 8,
    accounts: rows,
    bindings: [],
  };
  await act(async () =>
    root.render(
      <CompanyTree
        view={view}
        profiles={[]}
        desktopActivePaths={[]}
        windowsPaths={false}
        disabled={false}
        change={change}
      />,
    ),
  );
}
beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.useFakeTimers();
  vi.setSystemTime(observed_at * 1000);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.clearAllMocks();
  vi.useRealTimers();
});

it("groups only assigned accounts, keeping API and subscription rows distinct", async () => {
  await draw(
    row("openai", "API"),
    row("codex", "Max002", sample),
    ...Array.from({ length: 8 }, (_, i) => row("codex", "team-" + (i + 1))),
    row("claude"),
    { ...row("anthropic", "API"), status: "paused" },
  );
  expect(host.querySelector(".acct-caption")?.textContent).toBe(
    "12 accounts · 2 providers",
  );
  expect(
    summaries().map((n) => n.querySelector("strong")?.textContent),
  ).toEqual(["Anthropic", "OpenAI"]);
  expect(summaries()[1].querySelector(".acct-count")?.textContent).toBe("10");
  expect(summaries()[0].textContent).toContain("1 paused");
  expect(host.querySelector("details[open]")).toBeNull();
  await act(async () => summaries()[1].click());
  expect(host.querySelectorAll(".acct-provider[open] .acct-item")).toHaveLength(
    10,
  );
  const max = accounts().find((n) => n.textContent?.includes("Max002Codex"))!;
  expect(max.textContent).toContain("5h 72.75% left");
  await act(async () => max.click());
  expect(host.querySelectorAll(".acct-item[open]")).toHaveLength(1);
  const details = host.querySelector(".acct-item[open]")!;
  for (const value of [
    "Business",
    "Assigned · Standard",
    "18.05",
    (2500).toLocaleString(),
    "Weekly",
    "10% left",
    "1d 2h",
    "Resets left0",
    "Resets left4",
    new Date((observed_at + 120) * 1000).toLocaleString(undefined, {
      dateStyle: "medium",
      timeStyle: "short",
    }),
  ])
    expect(details.textContent).toContain(value);
  expect(change).not.toHaveBeenCalled();
  await act(async () => details.querySelector("button")!.click());
  expect(change).toHaveBeenCalledWith(
    expect.objectContaining({ provider: "codex", account_ref: "Max002" }),
    "paused",
  );
});
it("ticks without a provider call, removes expired windows and hides stale balances", async () => {
  await draw(row("codex", "Max002", sample));
  expect(host.textContent).toContain("2m");
  await act(async () => vi.advanceTimersByTime(60000));
  expect(host.textContent).toContain("1m");
  await act(async () => vi.advanceTimersByTime(60000));
  expect(host.textContent).toContain("Reset passed");
  expect(host.textContent).not.toContain("72.75%");
  expect(host.querySelectorAll("meter")).toHaveLength(1);
  await act(async () => vi.advanceTimersByTime(780000));
  expect(host.textContent).toContain("Reading expired");
  expect(host.textContent).not.toContain("18.05");
  expect(host.querySelectorAll("meter")).toHaveLength(0);
  expect(change).not.toHaveBeenCalled();
});
it("distinguishes zero, unlimited and missing and clears revoked details", async () => {
  const max = row("codex", "Max002", {
    observed_at,
    plan: "team",
    weekly: { used_percent: 100 },
    credits: "0.00",
    api_tokens: 0,
  });
  await draw(max);
  expect(host.textContent).toContain("SeatNot reported");
  expect(host.textContent).toContain("API tokens left0");
  expect(host.textContent).toContain("0.00");
  expect(host.textContent).toContain("0% left");
  expect(host.textContent).toContain("Resets leftNot reported");
  await draw({ ...max, can_manage: false });
  expect(host.textContent).not.toContain("0.00");
  expect(host.textContent).not.toContain("0% left");
  expect(host.querySelector("button")).toBeNull();
  await draw(row("openai", "API", { observed_at, unlimited_credits: true }));
  expect(host.textContent).toContain("Unlimited");
  expect(host.querySelector(".acct-window")).toBeNull();
  await draw(row("claude"));
  expect(host.textContent).toContain("No seat, credit or usage data reported");
});
it("preserves disclosure state and updates status on refresh", async () => {
  await draw(row());
  await act(async () => {
    summaries()[0].click();
    accounts()[0].click();
  });
  await draw({ ...row(), status: "paused" });
  expect(host.querySelectorAll("details[open]")).toHaveLength(2);
  expect(host.querySelector(".acct-item[open] button")?.textContent).toBe(
    "Reactivate",
  );
  expect(host.querySelector(".acct-status")?.textContent).toBe("Paused");
});
