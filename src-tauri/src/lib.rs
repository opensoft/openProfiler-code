#[cfg(windows)]
use opensoft_open_profiler_core::{
    activate_codex_desktop_profile_with_account as activate_desktop,
    codex_desktop_rollback_account_id,
    codex_desktop_status_from_inventory as inspect_desktop_credentials,
    confirm_codex_desktop_profile as confirm_desktop,
    rollback_codex_desktop_profile_with_account as rollback_desktop, CodexDesktopActivationResult,
    CodexDesktopStatus,
};
use opensoft_open_profiler_core::{
    activate_profile_with_account as activate, codex_profile_account_id, discover_profiles,
    ActivationResult, DiscoveryConfig, ProfileInventory, Provider,
};
use serde::Serialize;
use tauri::{Manager, State};

mod account_status;
use account_status::CompanyState;
mod provider_setup;
#[cfg(windows)]
use std::env;
#[cfg(windows)]
use std::path::PathBuf;

#[cfg(windows)]
mod windows_desktop;
#[cfg(windows)]
mod windows_webview;

#[tauri::command]
async fn activate_profile(
    app: tauri::AppHandle,
    provider: Provider,
    profile_path: String,
) -> Result<ActivationResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<CompanyState>();
        let _guard = state
            .activation
            .lock()
            .map_err(|_| "Activation unavailable")?;
        let config = DiscoveryConfig::from_env().map_err(|error| error.to_string())?;
        let codex_id =
            (provider == Provider::Codex).then(|| codex_profile_account_id(&config, &profile_path));
        let checked_id = codex_id.as_ref().map(|id| id.as_deref());
        let policy_path = state.authorize(
            &config,
            provider,
            &profile_path,
            checked_id.flatten(),
            "activation",
        )?;
        activate(
            &config,
            provider,
            &profile_path,
            checked_id,
            Some(&policy_path),
        )
        .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "Activation unavailable".to_string())?
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopAppStatus {
    platform_supported: bool,
    installed: bool,
    running: bool,
    file_activation_supported: bool,
    credential_store: String,
    eligible_profile_paths: Vec<String>,
    active_profile_paths: Vec<String>,
    rollback_available: bool,
    message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopActivationOutcome {
    profile: String,
    outgoing_profiles_updated: usize,
    rollback_available: bool,
    relaunched: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AppSnapshot {
    inventory: ProfileInventory,
    desktop: DesktopAppStatus,
}

fn app_snapshot_blocking() -> Result<AppSnapshot, String> {
    let config = DiscoveryConfig::from_env().map_err(|error| error.to_string())?;
    let inventory = discover_profiles(&config);

    #[cfg(not(windows))]
    {
        Ok(AppSnapshot {
            inventory,
            desktop: DesktopAppStatus {
                platform_supported: false,
                installed: false,
                running: false,
                file_activation_supported: false,
                credential_store: "unavailable".to_string(),
                eligible_profile_paths: Vec::new(),
                active_profile_paths: Vec::new(),
                rollback_available: false,
                message: "GPT app switching requires the native Windows openProfiler app"
                    .to_string(),
            },
        })
    }

    #[cfg(windows)]
    {
        let home = desktop_home(&config)?;
        let credential_status = inspect_desktop_credentials(&config, &home, &inventory);
        let app = windows_desktop::inspect();
        let message = if !app.installed {
            "The Windows ChatGPT desktop app was not detected".to_string()
        } else {
            credential_status.message.clone()
        };
        Ok(AppSnapshot {
            inventory,
            desktop: desktop_status_view(credential_status, app, message),
        })
    }
}

#[tauri::command]
async fn app_snapshot() -> Result<AppSnapshot, String> {
    tauri::async_runtime::spawn_blocking(app_snapshot_blocking)
        .await
        .map_err(|error| format!("profile scan task failed: {error}"))?
}

#[tauri::command]
fn activate_codex_desktop_profile(
    state: State<'_, CompanyState>,
    profile_path: String,
) -> Result<DesktopActivationOutcome, String> {
    #[cfg(not(windows))]
    {
        let _ = (state, profile_path);
        Err("GPT app switching requires the native Windows openProfiler app".to_string())
    }

    #[cfg(windows)]
    {
        let config = DiscoveryConfig::from_env().map_err(|error| error.to_string())?;
        let home = desktop_home(&config)?;
        let app = windows_desktop::inspect();
        if !app.installed {
            return Err("The Windows ChatGPT desktop app was not detected".to_string());
        }

        let _guard = state
            .activation
            .lock()
            .map_err(|_| "Activation unavailable")?;
        let codex_id = codex_profile_account_id(&config, &profile_path);
        let policy_path = state.authorize(
            &config,
            Provider::Codex,
            &profile_path,
            codex_id.as_deref(),
            "desktop_switch",
        )?;
        let codex_id = codex_id
            .as_deref()
            .ok_or("The saved profile has no reusable GPT login")?;
        windows_desktop::stop_gracefully().map_err(|error| error.to_string())?;
        let result = activate_desktop(
            &config,
            &profile_path,
            &home,
            Some(codex_id),
            Some(&policy_path),
        );
        let activation = match result {
            Ok(activation) => activation,
            Err(error) => {
                if app.running {
                    let _ = windows_desktop::launch(&app.app_user_model_id);
                }
                return Err(error.to_string());
            }
        };
        windows_desktop::launch(&app.app_user_model_id).map_err(|error| {
            format!(
                "The profile was switched and can be rolled back, but the GPT desktop app could not be relaunched: {error}"
            )
        })?;
        Ok(desktop_activation_outcome(activation, true))
    }
}

#[tauri::command]
fn rollback_codex_desktop_profile(
    state: State<'_, CompanyState>,
) -> Result<DesktopActivationOutcome, String> {
    #[cfg(not(windows))]
    {
        let _ = state;
        Err("GPT app switching requires the native Windows openProfiler app".to_string())
    }

    #[cfg(windows)]
    {
        let _guard = state
            .activation
            .lock()
            .map_err(|_| "Activation unavailable")?;
        let config = DiscoveryConfig::from_env().map_err(|error| error.to_string())?;
        let home = desktop_home(&config)?;
        let app = windows_desktop::inspect();
        let previous =
            codex_desktop_rollback_account_id(&home).map_err(|error| error.to_string())?;
        state.authorize_undo(&config, previous.as_deref())?;
        windows_desktop::stop_gracefully().map_err(|error| error.to_string())?;
        let result = rollback_desktop(&home, Some(previous.as_deref()));
        match result {
            Ok(_) => {
                let relaunched =
                    app.installed && windows_desktop::launch(&app.app_user_model_id).is_ok();
                Ok(DesktopActivationOutcome {
                    profile: String::new(),
                    outgoing_profiles_updated: 0,
                    rollback_available: false,
                    relaunched,
                })
            }
            Err(error) => {
                if app.running {
                    let _ = windows_desktop::launch(&app.app_user_model_id);
                }
                Err(error.to_string())
            }
        }
    }
}

#[tauri::command]
fn confirm_codex_desktop_profile() -> Result<(), String> {
    #[cfg(not(windows))]
    {
        Err("GPT app switching requires the native Windows openProfiler app".to_string())
    }

    #[cfg(windows)]
    {
        let config = DiscoveryConfig::from_env().map_err(|error| error.to_string())?;
        let home = desktop_home(&config)?;
        confirm_desktop(&home).map_err(|error| error.to_string())
    }
}

#[cfg(windows)]
fn desktop_home(config: &DiscoveryConfig) -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("OPENPROFILER_CODEX_DESKTOP_HOME") {
        return Ok(PathBuf::from(path));
    }
    config
        .providers
        .iter()
        .find(|provider| provider.provider == Provider::Codex)
        .map(|provider| provider.active_home.clone())
        .ok_or_else(|| "Codex profile discovery is not configured".to_string())
}

#[cfg(windows)]
fn desktop_status_view(
    status: CodexDesktopStatus,
    app: windows_desktop::DesktopApp,
    message: String,
) -> DesktopAppStatus {
    DesktopAppStatus {
        platform_supported: true,
        installed: app.installed,
        running: app.running,
        file_activation_supported: status.file_activation_supported,
        credential_store: status.credential_store,
        eligible_profile_paths: status.eligible_profile_paths,
        active_profile_paths: status.active_profile_paths,
        rollback_available: status.rollback_available,
        message,
    }
}

#[cfg(windows)]
fn desktop_activation_outcome(
    result: CodexDesktopActivationResult,
    relaunched: bool,
) -> DesktopActivationOutcome {
    DesktopActivationOutcome {
        profile: result.profile,
        outgoing_profiles_updated: result.outgoing_profiles_updated,
        rollback_available: result.rollback_available,
        relaunched,
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    let runtime = windows_webview::prepare();
    tauri::Builder::default()
        .setup(move |app| {
            // Tauri builds the configured window before invoking setup.
            #[cfg(windows)]
            drop(runtime);
            let local_data = app.path().app_local_data_dir()?;
            app.manage(CompanyState::from_env(&local_data));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_snapshot,
            account_status::company_accounts,
            account_status::enrollment::company_enrollment,
            account_status::enrollment::verify_subscription,
            account_status::enrollment::cancel_subscription_check,
            account_status::access::company_access,
            account_status::company_create_setup_request,
            account_status::company_setup_request_status,
            account_status::catalog::company_profiles,
            account_status::company_set_status,
            account_status::company_sign_in,
            account_status::company_reopen_sign_in,
            account_status::company_select,
            account_status::company_sign_out,
            provider_setup::open_provider_setup,
            activate_profile,
            activate_codex_desktop_profile,
            rollback_codex_desktop_profile,
            confirm_codex_desktop_profile
        ])
        .run(tauri::generate_context!())
        .expect("error while running openProfiler");
}
