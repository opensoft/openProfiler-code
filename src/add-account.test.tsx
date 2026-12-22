// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AddAccount } from "./AddAccount";
import directory from "./provider-catalog.json";
import type { CompanyView } from "./types";

const { native } = vi.hoisted(() => ({ native: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: native }));
let container: HTMLDivElement;
let root: Root;
let session: CompanyView;
const actor = "a".repeat(64);
const account = {
  company_id: "qa",
  provider: "codex",
  account_ref: "seat",
  status: "unknown" as const,
  revision: null,
  display_name: "Seat",
  can_manage: true,
};
function text() {
  return container.textContent ?? "";
}
function element(query: string) {
  const result = container.querySelector<HTMLElement>(query);
  if (!result) throw Error("Missing " + query);
  return result;
}
async function click(name: string) {
  const button = Array.from(container.querySelectorAll("button")).find((b) =>
    b.textContent?.includes(name),
  );
  if (!button || button.disabled)
    throw Error("Unavailable " + name + " " + text());
  await act(async () => button.click());
}
async function change(selector: string, value: string) {
  const node = element(selector);
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      Object.getPrototypeOf(node),
      "value",
    )?.set?.call(node, value);
    node.dispatchEvent(
      new Event(node instanceof HTMLInputElement ? "input" : "change", {
        bubbles: true,
      }),
    );
  });
}
async function begin(provider: string) {
  await click("Add account");
  await click(provider);
  await change("input[type=email]", "work@example.invalid");
}
const matrix = {
  company_id: "qa",
  revision: "v1",
  actor,
  managed: [account],
  columns: [
    { id: actor, label: "You", workload: null },
    {
      id: "b".repeat(64),
      label: "Medx",
      workload: { environment: "qa", role: "runner", factory_instance: "medx" },
    },
  ],
  history: [],
  cells: [],
};

beforeEach(async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  session = {
    company_id: "qa",
    companies: ["qa"],
    session_generation: 4,
    signed_in: true,
    bindings: [],
    accounts: [],
  };
  native.mockReset();
  native.mockImplementation(async (name, args) => {
    if (name === "company_accounts") return session;
    if (name === "verify_subscription") return "Team";
    if (name === "company_create_setup_request")
      return { state: "pending", reason_code: null };
    if (name === "company_enrollment")
      return [
        {
          company_id: "qa",
          submission: args.submission,
          state: "approved",
          registered: false,
          proposal: args.proposal,
        },
      ];
    if (name === "company_access") return matrix;
    if (name === "open_provider_setup") return;
    throw Error("Unexpected command " + name);
  });
  await act(async () =>
    root.render(<AddAccount profiles={[]} onClose={() => {}} />),
  );
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

it.each(["Codex", "Claude"])(
  "verifies %s in isolation before review and sends a separate assignment proposal",
  async (name) => {
    await begin(name);
    await click("Sign in and verify");
    expect(text()).toContain("Team subscription verified");
    expect(
      native.mock.calls.some(([cmd]) => cmd === "company_create_setup_request"),
    ).toBe(false);
    await click("Request verification");
    const call = native.mock.calls.find(
      ([cmd]) => cmd === "company_create_setup_request",
    )![1];
    expect(call).toEqual({
      companyId: "qa",
      sessionGeneration: 4,
      submission: {
        provider: name.toLowerCase(),
        account_mode: "subscription",
        declared_identity: "work@example.invalid",
        environment: "qa",
        intended_use: "desktop",
        request_id: expect.any(String),
      },
    });
    expect(text()).toContain("Waiting for company review");
    await click("Refresh progress");
    await change("input", "team-008");
    await click("Choose company users");
    expect(text()).not.toContain("Medx");
    await change("select", "read");
    await click("Request registration");
    expect(native).toHaveBeenLastCalledWith("company_enrollment", {
      ...call,
      proposal: {
        label: "team-008",
        users: [{ target: actor, use_account: false }],
      },
    });
    expect(text()).toContain("Waiting for the company publisher");
    expect(
      native.mock.calls.some(([cmd]) => cmd === "company_set_status"),
    ).toBe(false);
  },
);
it.each(directory.providers)(
  "opens $name console and requests independent API review without keys",
  async (p) => {
    await begin(p.name + " API");
    await click("Open provider sign-in");
    expect(native).toHaveBeenLastCalledWith("open_provider_setup", {
      provider: p.id,
      action: "console",
    });
    expect(text()).toContain("does not verify");
    expect(container.querySelector("input")).toBeNull();
    await click("Request verification");
    expect(native).toHaveBeenLastCalledWith(
      "company_create_setup_request",
      expect.objectContaining({
        submission: expect.objectContaining({
          provider: p.id,
          account_mode: "standard_api",
          intended_use: "omniroute_qa",
        }),
      }),
    );
  },
);
it("fails closed on wrong login and ignores a cancelled verifier", async () => {
  await begin("Claude");
  native.mockRejectedValueOnce("Different account");
  await click("Sign in and verify");
  expect(text()).toContain("Different account");
  let finish!: (value: string) => void;
  native.mockImplementationOnce(
    () =>
      new Promise<string>((resolve) => {
        finish = resolve;
      }),
  );
  await click("Sign in and verify");
  await click("Cancel verification");
  expect(native).toHaveBeenLastCalledWith("cancel_subscription_check", {
    id: expect.any(String),
  });
  await act(async () => finish("Max"));
  expect(text()).not.toContain("subscription verified");
});
it("preserves the request ID across an uncertain retry and erases the draft on session change", async () => {
  await begin("Codex");
  await click("Sign in and verify");
  native.mockRejectedValueOnce("Response lost");
  await click("Request verification");
  const first = native.mock.calls.at(-1);
  await click("Request verification");
  expect(native.mock.calls.at(-1)).toEqual(first);
  native.mockRejectedValueOnce("Company session expired. Sign in again");
  await click("Refresh progress");
  expect(text()).not.toContain("work@example.invalid");
  expect(text()).toContain("Sign in to company");
});
it("prompts for company login in the wizard when the previous session expired", async () => {
  native.mockRejectedValueOnce("Company session expired");
  await click("Add account");
  native.mockResolvedValueOnce(undefined);
  await click("Sign in to company");
  expect(text()).toContain("Subscriptions");
  expect(native.mock.calls.map(([name]) => name)).toEqual([
    "company_accounts",
    "company_sign_in",
    "company_accounts",
  ]);
});
it("resumes from company history and scopes access to the published reference", async () => {
  session.accounts = [
    account,
    { ...account, account_ref: "other", display_name: "Other account" },
  ];
  const ticket = {
    company_id: "qa",
    submission: {
      provider: "codex",
      declared_identity: "work@example.invalid",
      request_id: "request-123",
    },
    proposal: { label: "team-008", users: [] },
    registered: true,
    state: "approved",
    account_ref: "seat",
  };
  await click("Add account");
  native.mockResolvedValueOnce([ticket]);
  await click("Resume a request");
  native.mockResolvedValueOnce([ticket]);
  await click("team-008");
  expect(text()).toContain("team-008 registered");
  expect(text()).toContain("Medx");
  expect(text()).not.toContain("Other account");
  expect(native).toHaveBeenLastCalledWith("company_access", {
    companyId: "qa",
    sessionGeneration: 4,
    action: null,
  });
});
it("does not render another company's tickets", async () => {
  await click("Add account");
  native.mockResolvedValueOnce([
    {
      company_id: "other",
      submission: { declared_identity: "private@example.invalid" },
    },
  ]);
  await click("Resume a request");
  expect(text()).not.toContain("private");
  expect(text()).toContain("sign-in changed");
});
