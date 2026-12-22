export type Provider = "codex" | "claude";

export interface Profile {
  provider: Provider;
  name: string;
  email: string;
  family: string;
  aliases: string[];
  profilePath: string;
  status: string;
  configured: boolean;
  credentialPresent: boolean;
  active: boolean;
  source: "manifest" | "profile-metadata" | "profile-directory";
}

export interface ProviderStore {
  provider: Provider;
  manifestPath: string;
  profilesHome: string;
  activeHome: string;
  issues: string[];
}

export interface ProfileInventory {
  stores: ProviderStore[];
  profiles: Profile[];
}

export interface ActivationResult {
  provider: Provider;
  profile: string;
  restartRequired: boolean;
}

export interface DesktopAppStatus {
  platformSupported: boolean;
  installed: boolean;
  running: boolean;
  fileActivationSupported: boolean;
  credentialStore: string;
  eligibleProfilePaths: string[];
  activeProfilePaths: string[];
  rollbackAvailable: boolean;
  message: string;
}

/** Sanitized company observations. Times are Unix seconds. Missing is never zero. */
export interface QuotaWindow {
  used_percent: number;
  resets_at?: number | null;
  resets_remaining?: number | null;
}
export interface AccountUsage {
  observed_at: number;
  plan?: string | null;
  seat_assigned?: boolean | null;
  seat_type?: string | null;
  five_hour?: QuotaWindow | null;
  weekly?: QuotaWindow | null;
  has_credits?: boolean | null;
  unlimited_credits?: boolean | null;
  credits?: string | null;
  api_tokens?: number | null;
}

export interface CompanyAccount {
  usage?: AccountUsage | null;
  company_id: string;
  provider: string;
  account_ref: string;
  status: "active" | "paused" | "unknown";
  revision: string | null;
  display_name: string | null;
  can_manage: boolean;
}
export interface CompanyView {
  catalog_enabled?: boolean;
  company_id: string | null;
  companies: string[];
  signed_in: boolean;
  session_generation?: number;
  accounts: CompanyAccount[];
  bindings: { provider: Provider; path: string; account_ref: string }[];
}
export interface CompanyAccountEdit {
  company_id: string;
  provider: string;
  account_ref: string;
  desired_status: "active" | "paused";
  expected_revision: string | null;
  request_id: string;
}
export interface AppSnapshot {
  inventory: ProfileInventory;
  desktop: DesktopAppStatus;
}

export interface DesktopActivationOutcome {
  profile: string;
  outgoingProfilesUpdated: number;
  rollbackAvailable: boolean;
  relaunched: boolean;
}
