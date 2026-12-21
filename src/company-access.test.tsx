// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CompanyAccess } from "./CompanyAccess";
import type { CompanyView } from "./types";
const { native } = vi.hoisted(() => ({ native: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: native }));
let dom: HTMLDivElement;
let root: Root;
const account = { account_ref: "seat-a", provider: "codex" };
const view: CompanyView = {
  company_id: "north",
  companies: ["north"],
  signed_in: true,
  session_generation: 8,
  bindings: [],
  accounts: [
    {
      ...account,
      company_id: "north",
      can_manage: true,
      status: "active",
      revision: "1",
      display_name: "Engineering",
    },
  ],
};
const cell = {
  account,
  target: "worker",
  level: "read",
  can_review: false,
  pending: null,
  until: null,
  manage: false,
};
const data = {
  company_id: "north",
  revision: "1-3",
  actor: "human",
  managed: [account],
  history: [],
  columns: [
    { id: "human", label: "You", workload: null },
    {
      id: "worker",
      label: "Medx",
      workload: { environment: "qa", role: "runner" },
    },
  ],
  cells: [cell, { ...cell, target: "human", manage: true, level: "use" }],
};
const pending = {
  id: "request",
  hours: 8,
  level: "use",
  purpose: "job",
  requested_by: "worker",
  at: 900,
};
function click(label: string) {
  const button = Array.from(dom.querySelectorAll("button")).find((x) =>
    x.textContent?.includes(label),
  );
  if (!button) throw new Error("Missing button " + label);
  return act(async () => button.click());
}
beforeEach(async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  native.mockReset().mockResolvedValue(data);
  dom = document.createElement("div");
  document.body.append(dom);
  root = createRoot(dom);
  await act(async () => root.render(<CompanyAccess view={view} />));
});
afterEach(async () => {
  await act(async () => root.unmount());
  dom.remove();
});
it("shows access and requests an upgrade for an exact workload", async () => {
  await click("Company access");
  expect(dom.textContent).toContain("Manage and use");
  await click("View status");
  await click("Request access");
  expect(native).toHaveBeenLastCalledWith("company_access", {
    companyId: "north",
    sessionGeneration: 8,
    action: {
      operation_id: expect.any(String),
      revision: "1-3",
      target: "worker",
      account,
      change: { kind: "request", hours: 24, purpose: "planning", level: "use" },
    },
  });
});
it("requires confirmation and clears stale data on conflict", async () => {
  await click("Company access");
  await click("View status");
  await click("Revoke access");
  expect(native).toHaveBeenCalledTimes(1);
  expect(dom.textContent).toContain(
    "Remove all access for Medx to Engineering",
  );
  native.mockRejectedValueOnce("Access changed");
  await click("Confirm revocation");
  expect(native.mock.lastCall?.[1].action.change).toEqual({ kind: "revoke" });
  expect(dom.textContent).toContain("Access changed");
  expect(dom.querySelector("table")).toBeNull();
});
it.each([true, false])(
  "reviews a specific request with approve=%s",
  async (approve) => {
    native.mockResolvedValueOnce({
      ...data,
      cells: [{ ...cell, pending, can_review: true }],
    });
    await click("Company access");
    await click("Medx · Engineering");
    await click(approve ? "Approve for" : "Reject");
    expect(native.mock.lastCall?.[1].action.change).toEqual({
      kind: "review",
      request_id: "request",
      approve,
    });
  },
);
it("does not offer self-approval", async () => {
  native.mockResolvedValueOnce({
    ...data,
    cells: [{ ...cell, pending: { ...pending, requested_by: "human" } }],
  });
  await click("Company access");
  await click("View status");
  expect(dom.textContent).toContain("independent reviewer");
  expect(dom.textContent).not.toContain("Approve for");
});
it("avoids mutation controls for a read-only viewer", async () => {
  native.mockResolvedValueOnce({ ...data, managed: [] });
  await click("Company access");
  expect(dom.querySelector("td button")).toBeNull();
});
it("drops a result after sign-out", async () => {
  let finish!: (v: unknown) => void;
  native.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await click("Company access");
  await act(async () =>
    root.render(
      <CompanyAccess key="signed-out" view={{ ...view, signed_in: false }} />,
    ),
  );
  await act(async () => finish(data));
  expect(dom.textContent).toBe("");
});
