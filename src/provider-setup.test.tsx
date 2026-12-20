// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ProviderSetup } from "./ProviderSetup";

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

it("reads a published Z.ai status without claiming browser sign-in activated it", async () => {
  native.mockResolvedValue({
    company_id: "opensoft-qa",
    companies: ["opensoft-qa"],
    signed_in: true,
    bindings: [],
    accounts: [
      {
        company_id: "opensoft-qa",
        provider: "zai",
        account_ref: "qa-zai",
        display_name: "QA Z.ai",
        status: "paused",
        revision: "2",
        can_manage: false,
      },
    ],
  });
  await act(async () => root.render(<ProviderSetup />));
  await act(async () => button("Choose provider").click());
  await act(async () => button("Check company accounts").click());
  expect(container.textContent).toContain("QA Z.ai · paused");
  expect(container.textContent).toContain(
    "website sign-in alone does not activate",
  );
  expect(native).toHaveBeenCalledWith("company_accounts");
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
