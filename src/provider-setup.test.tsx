// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ProviderSetup } from "./ProviderSetup";
import type { CompanyAccount, CompanyView } from "./types";

const { native } = vi.hoisted(() => ({ native: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: native }));

let container: HTMLDivElement;
let root: Root;

function button(text: string): HTMLButtonElement {
  const found = Array.from(container.querySelectorAll("button")).find(
    (item) => item.textContent === text,
  );
  if (!found) throw new Error(`Missing button: ${text}`);
  return found;
}

function signedInView(accounts: CompanyAccount[]): CompanyView {
  return {
    company_id: "opensoft-qa",
    companies: ["opensoft-qa"],
    signed_in: true,
    bindings: [],
    accounts,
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

it("keeps the Z.ai Coding Plan separate from company API setup", async () => {
  native.mockResolvedValue(undefined);
  await act(async () => root.render(<ProviderSetup />));
  await act(async () => button("Choose provider").click());
  const coding = Array.from(
    container.querySelectorAll('input[type="radio"]'),
  )[1] as HTMLInputElement;
  await act(async () => coding.click());
  expect(container.textContent).toContain("does not enable a shared OmniRoute");
  expect(container.textContent).not.toContain("Open Z.ai API keys");
  await act(async () => button("Open Coding Plan guide").click());
  expect(native).toHaveBeenCalledWith("open_provider_setup", {
    provider: "zai",
    action: "coding",
  });
});

it.each([
  ["OpenAI", "openai"],
  ["Anthropic", "anthropic"],
  ["Google", "google"],
  ["xAI", "xai"],
  ["DeepSeek", "deepseek"],
  ["Mistral", "mistral"],
  ["Alibaba", "qwen"],
  ["Moonshot", "kimi"],
  ["Cohere", "cohere"],
])("opens the reviewed guide action for %s", async (name, provider) => {
  native.mockResolvedValue(undefined);
  await act(async () => root.render(<ProviderSetup />));
  await act(async () => button("Choose provider").click());
  const choice = Array.from(container.querySelectorAll("button")).find((item) =>
    item.textContent?.startsWith(name),
  );
  if (!choice) throw new Error(`Missing provider ${name}`);
  await act(async () => choice.click());
  await act(async () => button("Open official setup guide").click());
  expect(native).toHaveBeenCalledWith("open_provider_setup", {
    provider,
    action: "guide",
  });
});

async function enterEmail() {
  const email = container.querySelector(
    'input[type="email"]',
  ) as HTMLInputElement;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )?.set?.call(email, "qa@example.invalid");
    email.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

it("enrolls only the selected company Codex login and clears stale results", async () => {
  let company = "company-a";
  native.mockImplementation(async (name: string) => {
    if (name === "company_accounts")
      return {
        ...signedInView([]),
        company_id: company,
        session_generation: 1,
      };
    return { state: "pending", revision: 1, reason_code: null };
  });
  const profile = {
    name: "dev",
    family: "work",
    email: "qa@example.invalid",
    aliases: [],
    profilePath: "work/dev",
    status: "planned",
    configured: true,
    credentialPresent: true,
    active: false,
    source: "manifest" as const,
  };
  await act(async () =>
    root.render(
      <ProviderSetup
        profiles={[
          { ...profile, provider: "codex" },
          { ...profile, provider: "claude", email: "other@example.invalid" },
          {
            ...profile,
            provider: "codex",
            family: "personal",
            email: "private@example.invalid",
          },
        ]}
      />,
    ),
  );
  await act(async () => button("Choose provider").click());
  await act(async () => button("OpenAIGPTCodex subscriptions").click());
  expect(container.querySelector('input[type="email"]')).toBeNull();
  await act(async () => button("Check company accounts").click());
  expect(
    Array.from(container.querySelectorAll("datalist option"), (o) =>
      o.getAttribute("value"),
    ),
  ).toEqual(["qa@example.invalid"]);
  await enterEmail();
  await act(async () => button("Request Codex enrollment").click());
  expect(native).toHaveBeenLastCalledWith("company_create_setup_request", {
    submission: {
      request_id: expect.any(String),
      provider: "codex",
      declared_identity: "qa@example.invalid",
      account_mode: "subscription",
      environment: "qa",
      intended_use: "desktop",
    },
    companyId: company,
    sessionGeneration: 1,
  });
  expect(container.textContent).toContain("Request pending");
  company = "company-b";
  await act(async () => button("Check company accounts").click());
  expect(container.textContent).not.toContain("Request pending");
  expect(
    container.querySelector<HTMLInputElement>('input[type="email"]')?.value,
  ).toBe("");
});

it("shows an existing Codex subscription under OpenAI without offering an API route", async () => {
  native.mockResolvedValue(
    signedInView([
      {
        company_id: "opensoft-qa",
        provider: "codex",
        account_ref: "qa-codex-undo-01",
        display_name: "QA Codex max002",
        status: "active",
        revision: "20",
        can_manage: false,
      },
    ]),
  );
  await act(async () => root.render(<ProviderSetup />));
  await act(async () => button("Choose provider").click());
  const openai = Array.from(container.querySelectorAll("button")).find((item) =>
    item.textContent?.startsWith("OpenAI"),
  );
  if (!openai) throw new Error("Missing OpenAI provider");
  await act(async () => openai.click());
  await act(async () => button("Check company accounts").click());
  expect(container.textContent).toContain("Company Codex subscription status");
  expect(container.textContent).toContain("QA Codex max002 · active");
  expect(container.textContent).toContain(
    "does not create an OpenAI Platform API connection",
  );
  expect(container.textContent).not.toContain("Request review");
  expect(native).toHaveBeenCalledWith("company_accounts");
  expect(
    native.mock.calls.some(
      ([command]) => command === "company_create_setup_request",
    ),
  ).toBe(false);
});

it("reads a published Z.ai status without claiming browser sign-in activated it", async () => {
  native.mockResolvedValue(
    signedInView([
      {
        company_id: "opensoft-qa",
        provider: "zai",
        account_ref: "qa-zai",
        display_name: "QA Z.ai",
        status: "paused",
        revision: "2",
        can_manage: false,
      },
    ]),
  );
  await act(async () => root.render(<ProviderSetup />));
  await act(async () => button("Choose provider").click());
  await act(async () => button("Check company accounts").click());
  expect(container.textContent).toContain("QA Z.ai · paused");
  expect(container.textContent).toContain(
    "website sign-in alone does not activate",
  );
  expect(native).toHaveBeenCalledWith("company_accounts");
});

it("retries a Z.ai setup request with the same ID after an uncertain response", async () => {
  let attempts = 0;
  native.mockImplementation((command: string) => {
    if (command === "company_accounts")
      return Promise.resolve({
        company_id: "opensoft-qa",
        companies: ["opensoft-qa"],
        signed_in: true,
        session_generation: 2,
        bindings: [],
        accounts: [],
      });
    if (command === "company_create_setup_request") {
      attempts++;
      if (attempts === 1) return Promise.reject("response lost");
      return Promise.resolve({
        revision: 1,
        state: "pending",
        reason_code: null,
      });
    }
    return Promise.resolve(undefined);
  });
  await act(async () => root.render(<ProviderSetup />));
  await act(async () => button("Choose provider").click());
  await act(async () => button("Check company accounts").click());
  await enterEmail();
  await act(async () => button("Request review").click());
  expect(container.textContent).toContain("response lost");
  await act(async () => root.render(<ProviderSetup companyEpoch={1} />));
  await act(async () => button("Check company accounts").click());
  await act(async () => button("Retry same request").click());
  const calls = native.mock.calls.filter(
    ([command]) => command === "company_create_setup_request",
  );
  expect(calls).toHaveLength(2);
  expect(calls[0][1]).toEqual(calls[1][1]);
  expect(calls[0][1].submission).toMatchObject({
    provider: "zai",
    account_mode: "standard_api",
    declared_identity: "qa@example.invalid",
    environment: "qa",
    intended_use: "omniroute_qa",
  });
  expect(container.textContent).toContain("Request pending");
  expect(container.textContent).toContain("cannot start a model call");
});

it("clears an old company result and discards a late readback on identity change", async () => {
  let resolve!: (value: unknown) => void;
  native.mockImplementation(
    () =>
      new Promise((done) => {
        resolve = done;
      }),
  );
  await act(async () => root.render(<ProviderSetup companyEpoch={1} />));
  await act(async () => button("Choose provider").click());
  await act(async () => button("Check company accounts").click());
  await act(async () => root.render(<ProviderSetup companyEpoch={2} />));
  await act(async () =>
    resolve({
      company_id: "company-a",
      companies: ["company-a"],
      signed_in: true,
      bindings: [],
      accounts: [
        {
          company_id: "company-a",
          provider: "zai",
          account_ref: "private-a",
          display_name: "Private A",
          status: "active",
          revision: "1",
          can_manage: false,
        },
      ],
    }),
  );
  expect(container.textContent).not.toContain("Private A");
  expect(button("Check company accounts").disabled).toBe(false);
});

it("requests a company panel refresh when its status check expires the session", async () => {
  const onStatusCheckFailed = vi.fn();
  native.mockRejectedValue("Company session expired. Sign in again");
  await act(async () =>
    root.render(<ProviderSetup onStatusCheckFailed={onStatusCheckFailed} />),
  );
  await act(async () => button("Choose provider").click());
  await act(async () => button("Check company accounts").click());
  expect(onStatusCheckFailed).toHaveBeenCalledOnce();
  expect(container.textContent).toContain("Company session expired");
});
