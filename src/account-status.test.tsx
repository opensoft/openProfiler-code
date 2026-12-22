// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CompanyAccounts } from "./CompanyAccounts";
import type { CompanyAccountEdit, CompanyView } from "./types";

const { native } = vi.hoisted(() => ({ native: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: native }));

let container: HTMLDivElement;
let root: Root;

function button(text: string) {
  const match = Array.from(container.querySelectorAll("button")).find(
    (element) => element.textContent === text,
  );
  if (!match) throw new Error(`Missing button: ${text}`);
  return match;
}

function inventory(status: "active" | "paused"): CompanyView {
  return {
    company_id: "fixture-company",
    companies: ["fixture-company", "fixture-second"],
    signed_in: true,
    accounts: [
      {
        company_id: "fixture-company",
        account_ref: "account-a",
        display_name: "Fixture account",
        can_manage: true,
        provider: "claude",
        revision: status === "active" ? "1" : "2",
        status,
      },
    ],
    bindings: [],
  };
}

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  native.mockReset();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

describe("company accounts", () => {
  it("clears expired access, reloads the matrix after sign-in and never replays the action", async () => {
    const view = { ...inventory("active"), session_generation: 11 };
    const account = { provider: "claude", account_ref: "account-a" };
    const cell = {
      account,
      target: "worker",
      level: "use",
      manage: false,
      until: 2000000000,
      temporary: { restores: "read" },
      pending: null,
      can_review: false,
    };
    const matrix = {
      company_id: view.company_id,
      actor: "reviewer",
      revision: "1-1",
      managed: [account],
      columns: [
        {
          id: "worker",
          label: "Medx",
          workload: {
            factory_instance: "Medx",
            environment: "qa",
            role: "runner",
          },
        },
      ],
      cells: [cell],
      history: [],
    };
    native
      .mockResolvedValueOnce(view)
      .mockResolvedValueOnce(matrix)
      .mockRejectedValueOnce("Company session expired. Sign in again")
      .mockResolvedValueOnce(undefined)
      .mockResolvedValueOnce({ ...view, session_generation: 13 })
      .mockResolvedValueOnce({
        ...matrix,
        revision: "1-2",
        cells: [{ ...cell, level: "read", until: null, temporary: undefined }],
      });
    await act(async () =>
      root.render(<CompanyAccounts profiles={[]} desktopActivePaths={[]} />),
    );
    for (const label of [
      "Company access +",
      "Use account",
      "End temporary access",
      "Confirm end",
    ]) {
      await act(async () => button(label).click());
    }
    expect(container.textContent).toContain("Sign in again");
    expect(container.textContent).not.toContain("Fixture account");
    expect(container.textContent).not.toContain("Sign out");
    expect(document.activeElement).toBe(button("Sign in to company"));
    await act(async () => button("Sign in to company").click());
    expect(button("View status")).toBeTruthy();
    expect(container.textContent).not.toContain("Confirm end");
    const calls = native.mock.calls.filter(
      ([name]) => name === "company_access",
    );
    expect(calls).toHaveLength(3);
    expect(calls[1][1].action.change.kind).toBe("end_temporary");
    expect(calls[2][1]).toEqual({
      companyId: view.company_id,
      sessionGeneration: 13,
      action: null,
    });
  });
  it.each(["active", "paused", "unknown"] as const)(
    "shows a %s account without edit controls unless explicitly granted",
    async (status) => {
      const view = inventory("active");
      const reader = { ...view.accounts[0], status, can_manage: false };
      if (status === "unknown") reader.revision = null;
      const legacy = {
        ...reader,
        account_ref: "older-service",
        can_manage: undefined,
      };
      native.mockResolvedValue({ ...view, accounts: [reader, legacy] });
      await act(async () =>
        root.render(<CompanyAccounts profiles={[]} desktopActivePaths={[]} />),
      );
      expect(container.querySelectorAll("li")).toHaveLength(2);
      expect(container.querySelector("li button")).toBeNull();
      expect(container.textContent).toContain("Read only");
      expect(button("Refresh status").disabled).toBe(false);
    },
  );

  it("keeps management specific to the current account and clears a revoked retry", async () => {
    const view = inventory("active");
    const reader = {
      ...view.accounts[0],
      account_ref: "other",
      can_manage: false,
    };
    view.accounts.push(reader);
    const revoked = {
      ...view,
      accounts: view.accounts.map((a) => ({
        ...a,
        can_manage: a.account_ref === "other",
      })),
    };
    native
      .mockResolvedValueOnce(view)
      .mockRejectedValueOnce(
        "The save result is unavailable. Retry the same change to check it",
      )
      .mockResolvedValueOnce(revoked);
    await act(async () =>
      root.render(<CompanyAccounts profiles={[]} desktopActivePaths={[]} />),
    );
    expect(container.querySelectorAll("li button")).toHaveLength(1);
    await act(async () => button("Pause").click());
    expect(container.querySelector("li:first-child button")).toBeNull();
    expect(container.textContent).not.toContain("Retry save");
    expect(container.textContent).not.toContain("Retry the same change");
    expect(button("Pause").disabled).toBe(false);
    expect(
      native.mock.calls.filter(([name]) => name === "company_set_status"),
    ).toHaveLength(1);
  });

  it("lets managers initialize an unknown account", async () => {
    const view = inventory("paused");
    view.accounts[0].status = "unknown";
    view.accounts[0].revision = null;
    native.mockResolvedValue(view);
    await act(async () =>
      root.render(<CompanyAccounts profiles={[]} desktopActivePaths={[]} />),
    );
    expect(button("Set active").disabled).toBe(false);
    expect(button("Pause").disabled).toBe(false);
  });

  it("can reopen or cancel a pending sign-in and ignores its late error", async () => {
    const signedOut = {
      ...inventory("active"),
      signed_in: false,
      accounts: [],
    };
    let rejectSignIn!: (reason: string) => void;
    native.mockImplementation((command) => {
      switch (command) {
        case "company_accounts":
          return Promise.resolve(signedOut);
        case "company_sign_in":
          return new Promise((_, reject) => {
            rejectSignIn = reject;
          });
        case "company_reopen_sign_in":
        case "company_sign_out":
          return Promise.resolve();
        default:
          throw new Error(command);
      }
    });
    await act(async () =>
      root.render(<CompanyAccounts profiles={[]} desktopActivePaths={[]} />),
    );
    await act(async () => button("Sign in to company").click());
    expect(container.querySelector('[role="status"]')?.textContent).toContain(
      "Waiting for sign-in",
    );
    await act(async () => button("Open browser again").click());
    expect(native).toHaveBeenCalledWith("company_reopen_sign_in");
    await act(async () => button("Cancel sign-in").click());
    expect(native).toHaveBeenCalledWith("company_sign_out");
    await act(async () => rejectSignIn("The first browser tab timed out"));
    expect(button("Sign in to company").disabled).toBe(false);
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("removes retry instructions if the refresh after an uncertain save expires", async () => {
    native
      .mockResolvedValueOnce(inventory("active"))
      .mockRejectedValueOnce(
        "The save result is unavailable. Retry the same change to check it",
      )
      .mockRejectedValueOnce("Company session expired");
    await act(async () =>
      root.render(<CompanyAccounts profiles={[]} desktopActivePaths={[]} />),
    );
    await act(async () => button("Pause").click());
    expect(container.textContent).toContain("Company session expired");
    expect(container.textContent).not.toContain("Retry");
    expect(button("Sign in to company").disabled).toBe(false);
  });

  it.each(["transport error", "malformed acknowledgement"])(
    "retries a pause with the same request and revision after a %s",
    async (failure) => {
      let status: "active" | "paused" = "active";
      let outage = false;
      const edits: CompanyAccountEdit[] = [];
      native.mockImplementation(async (command, args) => {
        if (command === "company_accounts") {
          if (outage) throw new Error("Company status is unavailable");
          return inventory(status);
        }
        if (command !== "company_set_status") throw new Error(command);
        edits.push(args.edit);
        status = "paused";
        if (edits.length === 1) {
          outage = true;
          if (failure === "transport error") {
            throw "The save result is unavailable. Retry the same change to check it";
          }
          return { outcome: "unexpected" };
        }
        outage = false;
        return { outcome: "unchanged" };
      });
      await act(async () =>
        root.render(<CompanyAccounts profiles={[]} desktopActivePaths={[]} />),
      );
      await act(async () => button("Pause").click());
      expect(container.textContent).not.toContain("Fixture account");
      await act(async () => button("Retry save").click());
      expect(container.textContent).toContain("Paused");
      expect(edits[0]).toMatchObject({
        expected_revision: "1",
        desired_status: "paused",
      });
      expect(edits[1]).toEqual(edits[0]);
      expect(container.textContent).not.toContain("Retry save");
    },
  );

  it.each([
    ["stale_revision", "The account changed."],
    ["request_id_conflict", "This request ID was already used"],
  ])("reports %s and reloads the current status", async (outcome, message) => {
    native
      .mockResolvedValueOnce(inventory("active"))
      .mockResolvedValueOnce({ outcome })
      .mockResolvedValueOnce(inventory("paused"));
    await act(async () =>
      root.render(<CompanyAccounts profiles={[]} desktopActivePaths={[]} />),
    );
    await act(async () => button("Pause").click());
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      message,
    );
    expect(container.textContent).toContain("Paused");
    expect(container.textContent).not.toContain("Retry save");
    expect(button("Reactivate").disabled).toBe(false);
  });

  it.each([true, false])(
    "compares native path variants for credential presence (Windows: %s)",
    async (windowsPaths) => {
      const snapshot = inventory("active");
      snapshot.accounts[0].provider = "codex";
      snapshot.bindings = [
        { provider: "codex", account_ref: "account-a", path: "work/profile" },
      ];
      native.mockResolvedValueOnce(snapshot);
      await act(async () =>
        root.render(
          <CompanyAccounts
            profiles={[
              {
                provider: "codex",
                name: "Profile",
                email: "",
                family: "Work",
                aliases: [],
                profilePath: "Work/Profile",
                status: "",
                configured: true,
                credentialPresent: true,
                active: false,
                source: "manifest",
              },
            ]}
            desktopActivePaths={["WORK\\PROFILE"]}
            windowsPaths={windowsPaths}
          />,
        ),
      );
      expect(container.textContent).toContain(
        windowsPaths
          ? "Local credential present · Selected on this device"
          : "No local credential",
      );
    },
  );

  it("drops a late inventory response after the operator switches companies", async () => {
    const onCompanyViewChanged = vi.fn();
    let resolveOld: (value: CompanyView) => void = () => undefined;
    let oldRefresh = 0;
    let second = false;
    native.mockImplementation(async (command, args) => {
      if (command === "company_select") {
        expect(args).toEqual({ companyId: "fixture-second" });
        second = true;
        return;
      }
      if (second)
        return {
          ...inventory("active"),
          company_id: "fixture-second",
          signed_in: false,
          accounts: [],
        };
      if (oldRefresh++ === 0) return inventory("active");
      return new Promise<CompanyView>((resolve) => {
        resolveOld = resolve;
      });
    });
    await act(async () =>
      root.render(
        <CompanyAccounts
          profiles={[]}
          desktopActivePaths={[]}
          onCompanyViewChanged={onCompanyViewChanged}
        />,
      ),
    );
    await act(async () => button("Refresh status").click());
    const beforeSwitch = onCompanyViewChanged.mock.calls.length;
    const select = container.querySelector("select");
    if (!select) throw new Error("Missing company selector");
    await act(async () => {
      select.value = "fixture-second";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => resolveOld(inventory("paused")));
    expect(onCompanyViewChanged.mock.calls.length).toBeGreaterThan(
      beforeSwitch,
    );
    expect(container.textContent).toContain(
      "Company accounts · fixture-second",
    );
    expect(container.textContent).not.toContain("Fixture account");
  });

  it("notifies the setup panel on sign-out and clears status after an external expiry", async () => {
    const changed = vi.fn();
    native.mockResolvedValueOnce(inventory("active"));
    await act(async () =>
      root.render(
        <CompanyAccounts
          profiles={[]}
          desktopActivePaths={[]}
          onCompanyViewChanged={changed}
          refreshEpoch={0}
        />,
      ),
    );
    const beforeSignOut = changed.mock.calls.length;
    native.mockResolvedValueOnce(undefined).mockResolvedValueOnce({
      ...inventory("active"),
      signed_in: false,
      accounts: [],
    });
    await act(async () => button("Sign out").click());
    expect(changed.mock.calls.length).toBeGreaterThan(beforeSignOut);
    expect(container.textContent).not.toContain("Fixture account");

    native.mockResolvedValueOnce(inventory("active"));
    await act(async () =>
      root.render(
        <CompanyAccounts
          profiles={[]}
          desktopActivePaths={[]}
          onCompanyViewChanged={changed}
          refreshEpoch={1}
        />,
      ),
    );
    expect(container.textContent).toContain("Fixture account");
    native.mockResolvedValueOnce({
      ...inventory("active"),
      signed_in: false,
      accounts: [],
    });
    await act(async () =>
      root.render(
        <CompanyAccounts
          profiles={[]}
          desktopActivePaths={[]}
          onCompanyViewChanged={changed}
          refreshEpoch={2}
        />,
      ),
    );
    expect(container.textContent).not.toContain("Fixture account");
  });

  it("clears the old inventory when the authority stops answering", async () => {
    native.mockResolvedValueOnce(inventory("active"));
    native.mockRejectedValueOnce(new Error("Company status is unavailable"));
    await act(async () =>
      root.render(<CompanyAccounts profiles={[]} desktopActivePaths={[]} />),
    );
    expect(container.textContent).toContain("Fixture account");
    await act(async () => button("Refresh status").click());
    expect(container.textContent).not.toContain("Fixture account");
    expect(container.textContent).toContain("Company status is unavailable");
  });
});

describe("company profile import", () => {
  beforeEach(() => {
    native.mockResolvedValue(null);
  });
  const view = { ...inventory("active"), catalog_enabled: true };
  const entry = {
    profile_id: "one",
    name: "example",
    provider: "claude",
    display_name: "Work profile",
    aliases: ["short-name"],
    destination: "managed/example",
  };
  const listing = {
    stage: "list",
    profiles: [entry],
    unavailable_local: false,
  };
  const review = { stage: "review", changes: [{ ...entry, action: "add" }] };
  async function open() {
    await act(async () =>
      root.render(<CompanyAccounts profiles={[]} desktopActivePaths={[]} />),
    );
    expect(native).toHaveBeenCalledTimes(1);
    await act(async () => button("Browse company profiles").click());
  }
  async function select() {
    await act(async () =>
      container
        .querySelector<HTMLInputElement>('input[type="checkbox"]')!
        .click(),
    );
    await act(async () => button("Review import").click());
  }
  it("reviews only selected metadata, requires confirmation and reports pending credentials", async () => {
    native
      .mockResolvedValueOnce(view)
      .mockResolvedValueOnce(listing)
      .mockResolvedValueOnce(review)
      .mockResolvedValueOnce({
        stage: "result",
        items: [{ profile_id: "one", outcome: "credential_pending" }],
        interrupted: false,
      });
    await open();
    expect(button("Review import").disabled).toBe(true);
    await select();
    expect(container.textContent).toContain("managed/example");
    expect(container.textContent).toContain("short-name");
    expect(native).toHaveBeenCalledTimes(3);
    const request = native.mock.calls[2][1].request;
    expect(request).toMatchObject({
      company: "fixture-company",
      action: "preview",
      ids: ["one"],
    });
    await act(async () => button("Apply import").click());
    expect(native.mock.calls[3][1].request).toEqual({
      company: request.company,
      flow: request.flow,
      action: "apply",
    });
    expect(container.textContent).toContain("Credential pending");
    expect(container.textContent).not.toContain("Work profile");
  });

  it("drops protected rows on cancellation and scope changes, even after a late preview", async () => {
    let finish!: (r: typeof review) => void;
    const late = new Promise<typeof review>((resolve) => {
      finish = resolve;
    });
    native
      .mockResolvedValueOnce(view)
      .mockResolvedValueOnce(listing)
      .mockReturnValueOnce(late)
      .mockResolvedValueOnce(null);
    await open();
    await select();
    await act(async () => button("Cancel import").click());
    await act(async () => finish(review));
    expect(container.textContent).not.toContain("Work profile");
    expect(container.textContent).not.toContain("Apply import");
    expect(native.mock.calls.map((c) => c[1]?.request?.action)).not.toContain(
      "apply",
    );
    expect(native.mock.calls[3][1].request.action).toBe("cancel");
  });

  it("removes rows before a company change and drops a late catalog listing", async () => {
    let finish!: (r: typeof listing) => void;
    const late = new Promise<typeof listing>((resolve) => {
      finish = resolve;
    });
    native.mockImplementation(async (command, args) => {
      if (command === "company_accounts") return view;
      if (command === "company_profiles" && args.request.action === "browse")
        return late;
      return null;
    });
    await open();
    const picker = container.querySelector("select")!;
    await act(async () => {
      picker.value = "second";
      picker.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => finish(listing));
    expect(container.textContent).not.toContain("Work profile");
    expect(
      native.mock.calls.some((c) => c[1]?.request?.action === "cancel"),
    ).toBe(true);
  });

  it("discards a rejected apply and requires a new browse", async () => {
    native
      .mockResolvedValueOnce(view)
      .mockResolvedValueOnce(listing)
      .mockResolvedValueOnce(review)
      .mockRejectedValueOnce("Review expired");
    await open();
    await select();
    await act(async () => button("Apply import").click());
    expect(container.textContent).toContain("Review expired");
    expect(container.textContent).not.toContain("Work profile");
    expect(container.textContent).not.toContain("Apply import");
    expect(button("Browse company profiles").disabled).toBe(false);
  });

  it("does not apply a selection containing only conflicts or unchanged records", async () => {
    native
      .mockResolvedValueOnce(view)
      .mockResolvedValueOnce({ ...listing, unavailable_local: true })
      .mockResolvedValueOnce({
        ...review,
        changes: [{ ...entry, action: "conflict" }],
      });
    await open();
    expect(container.textContent).toContain("remain managed");
    await select();
    expect(container.textContent).toContain("Conflict");
    expect(button("Apply import").disabled).toBe(true);
  });
});
