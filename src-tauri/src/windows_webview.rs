//! Recover a machine-wide Evergreen installation when the registered runtime
//! is missing (for example, a Windows image serviced ahead of EdgeUpdate).
use std::env;
use std::fs;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use webview2_com::{
    take_pwstr, Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString,
};
use windows_core::{HRESULT, PCWSTR, PWSTR};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    Security::{
        Cryptography::{szOID_ORGANIZATION_NAME, CertGetNameStringW, CERT_NAME_ATTR_TYPE},
        WinTrust::*,
    },
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::Registry::*,
    UI::Shell::{FOLDERID_ProgramFilesX86, SHGetKnownFolderPath},
};

const FOLDER: &str = "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER";

/// Lives only until Tauri has constructed its configured window. In particular,
/// never propagate a recovered runtime path to a provider launched by the user.
pub struct StartupOverride;

impl Drop for StartupOverride {
    fn drop(&mut self) {
        env::remove_var(FOLDER);
    }
}

pub fn prepare() -> Option<StartupOverride> {
    let runtime = recover(version(None), configured, machine_runtime)?;
    Some(install(&runtime))
}

fn install(runtime: &Path) -> StartupOverride {
    env::set_var(FOLDER, runtime);
    StartupOverride
}

fn recover(
    result: Result<String, HRESULT>,
    has_policy: impl FnOnce() -> bool,
    find: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    if result.err()? == HRESULT::from_win32(ERROR_FILE_NOT_FOUND) && !has_policy() {
        return find();
    }
    None
}

fn version(path: Option<&Path>) -> Result<String, HRESULT> {
    let wide = path.map(wide_path);
    let folder = wide.as_ref().map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr()));
    let mut value = PWSTR::null();
    // The buffer lives through the loader call. take_pwstr frees the COM result.
    unsafe { GetAvailableCoreWebView2BrowserVersionString(folder, &mut value) }
        .map_err(|e| e.code())?;
    Ok(take_pwstr(value))
}

fn configured() -> bool {
    [
        FOLDER,
        "WEBVIEW2_CHANNEL_SEARCH_KIND",
        "WEBVIEW2_RELEASE_CHANNELS",
        "WEBVIEW2_RELEASE_CHANNEL_PREFERENCE",
    ]
    .iter()
    .any(|key| env::var_os(key).is_some())
        || [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
            .into_iter()
            .any(|hive| {
                let mut key = null_mut();
                let policy = windows_sys::core::w!(r"SOFTWARE\Policies\Microsoft\Edge\WebView2");
                // An unreadable policy must not be treated as absent.
                let status = unsafe { RegOpenKeyExW(hive, policy, 0, KEY_READ, &mut key) };
                if status == ERROR_SUCCESS {
                    unsafe { RegCloseKey(key) };
                }
                status != ERROR_FILE_NOT_FOUND
            })
}

fn parse_version(name: &str) -> Option<[u16; 4]> {
    let mut parts = name.split('.');
    let mut numbers = [0; 4];
    for part in &mut numbers {
        let value = parts.next()?;
        *part = value.parse().ok()?;
        if part.to_string() != value {
            return None;
        }
    }
    parts.next().is_none().then_some(numbers)
}

fn machine_runtime() -> Option<PathBuf> {
    // Use the OS known folder, never a caller-supplied ProgramFiles variable,
    // a per-user directory, a browser channel or an arbitrary registry path.
    let mut root = null_mut();
    if unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFilesX86, 0, null_mut(), &mut root) } != 0 {
        return None;
    }
    let base = PathBuf::from(take_pwstr(PWSTR(root))).join(r"Microsoft\EdgeWebView\Application");
    if !base.is_absolute() || !base.ancestors().all(plain_directory) {
        return None;
    }
    // Do not silently downgrade to an older copy when the latest is unusable.
    let mut newest = None;
    for entry in fs::read_dir(&base).ok()? {
        let entry = entry.ok()?;
        let Some(number) = entry.file_name().to_str().and_then(parse_version) else {
            continue;
        };
        if newest.as_ref().is_none_or(|(best, _)| number > *best) {
            newest = Some((number, entry.path()));
        }
    }
    let (number, directory) = newest?;
    let bridge = directory.join("EBWebView").join(match env::consts::ARCH {
        "x86_64" => "x64",
        "x86" => "x86",
        "aarch64" => "arm64",
        _ => return None,
    });
    if !plain_directory(&directory)
        || !plain_directory(&directory.join("EBWebView"))
        || !plain_directory(&bridge)
        || !microsoft_signed(&directory.join("msedgewebview2.exe"))
        || !microsoft_signed(&bridge.join("EmbeddedBrowserWebView.dll"))
        || parse_version(&version(Some(&directory)).ok()?)? != number
    {
        return None;
    }
    Some(directory)
}

fn plain_directory(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn microsoft_signed(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return false;
    }
    let wide = wide_path(path);
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.as_ptr(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // The file and its path stay alive until CLOSE. Inspect the signer of the
    // verified chain, then release the state even on a trust or publisher error.
    unsafe {
        let trusted =
            WinVerifyTrustEx(null_mut(), &mut action, &mut data) == 0 && microsoft_publisher(&data);
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrustEx(null_mut(), &mut action, &mut data);
        trusted
    }
}

unsafe fn microsoft_publisher(data: &WINTRUST_DATA) -> bool {
    let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
    if provider.is_null() {
        return false;
    }
    let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
    if signer.is_null() {
        return false;
    }
    let Some(cert) = WTHelperGetProvCertFromChain(signer, 0).as_ref() else {
        return false;
    };
    if cert.pCert.is_null() {
        return false;
    }
    let mut org = [0u16; 64];
    let count = CertGetNameStringW(
        cert.pCert,
        CERT_NAME_ATTR_TYPE,
        0,
        szOID_ORGANIZATION_NAME.cast(),
        org.as_mut_ptr(),
        org.len() as u32,
    );
    count > 1
        && org[..count as usize - 1]
            .iter()
            .copied()
            .eq("Microsoft Corporation".encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_unmanaged_installations_trigger_recovery() {
        let missing = Err(HRESULT::from_win32(ERROR_FILE_NOT_FOUND));
        let no_probe = || panic!("unexpected machine scan");
        assert!(recover(Ok("1.2.3.4".into()), || panic!(), no_probe).is_none());
        assert!(recover(Err(HRESULT::from_win32(5)), || false, no_probe).is_none());
        assert!(recover(missing.clone(), || true, no_probe).is_none());
        assert!(recover(missing.clone(), || false, || None).is_none());
        let path = PathBuf::from("verified");
        assert_eq!(
            recover(missing, || false, || Some(path.clone())),
            Some(path)
        );
    }

    #[test]
    fn versions_are_numeric_and_canonical() {
        assert!(parse_version("101.0.10.0") > parse_version("101.0.9.9"));
        assert_eq!(parse_version("159.0.4402.55"), Some([159, 0, 4402, 55]));
        for invalid in [
            "",
            "..",
            "1.2.3",
            "1.2.3.4.5",
            "1.2.x.4",
            "01.2.3.4",
            "+1.2.3.4",
            "1.2.3.65536",
            "1.2.3.4-beta",
        ] {
            assert_eq!(parse_version(invalid), None);
        }
    }

    #[test]
    fn recovery_setting_is_scoped_to_startup() {
        // Change the environment only in a dedicated copy of this test process.
        const CHILD: &str = "OPENPROFILER_TEST_WEBVIEW_CHILD";
        if env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(env::current_exe().unwrap())
                .arg("recovery_setting_is_scoped_to_startup")
                .env(CHILD, "1")
                .env_remove(FOLDER)
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        assert!(env::var_os(FOLDER).is_none());
        let path = Path::new(r"C:\test\verified");
        let guard = install(path);
        assert_eq!(env::var_os(FOLDER).as_deref(), Some(path.as_os_str()));
        drop(guard);
        assert!(env::var_os(FOLDER).is_none());
    }

    #[test]
    fn reject_unsigned_files_and_directories() {
        assert!(!microsoft_signed(&env::current_exe().unwrap()));
        assert!(!microsoft_signed(&env::temp_dir()));
    }
}
