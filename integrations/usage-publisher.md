# Restore a Windows QA usage publisher

This integration belongs on the trusted publisher workstation. Installing the desktop app on a manager's PC does not provision a publisher. The scheduled task runs inside the signed-in Windows user's WSL distribution and Docker bench.

## Recovery inputs

Keep these inputs in private operator storage, outside the checkout.

- The tenant's reviewed `qa_usage.py`, any provider extensions and allowlists, and its approved `company.json`. Restore them in the bench at `/home/<LinuxUser>/.local/state/openprofiler/qa/<Directory>/` with owner-only permissions (0700 directory, 0600 files). Restore the private publisher separately from the public tools. Keep its existing policy checks, lock, atomic publication and readback. Never restore the shared Azure CLI profile from a project artifact.
- A working bench sign-in with access to the intended QA subscription, the QA VPN and Kubernetes context, and the provider profiles expected by that publisher. The publisher must use the inherited Azure CLI environment for its Kubernetes requests and keep credentials out of provider processes and logs.
- A local JSON settings file. Replace the example values with the approved QA settings. Use the UUIDs of the target tenant and subscription. Use a signed Windows Python installation, PowerShell 7.3 or later, WSL and a running bench with Python 3.10+, Azure CLI and kubectl. The Windows and bench usernames can differ.

```json
{
  "Distribution": "Ubuntu-26.04",
  "LinuxUser": "operator",
  "Container": "cloud-bench",
  "Directory": "usage-example",
  "PythonW": "C:\\Python314\\pythonw.exe",
  "Tenant": "00000000-0000-0000-0000-000000000001",
  "Subscription": "00000000-0000-0000-0000-000000000002"
}
```

## Install or repair

Use the assembly's pinned `code/integrations` directory. On Windows, copy the following four files together to a trusted local deployment directory if the checkout is on a network share. Run the commands there as the interactive publisher user. Never change the machine execution policy to install the task.

- `Install-UsageTask.ps1`
- `usage_runner.py`
- `codex_usage.py`
- `codex_enrollment.py`

```powershell
$configPath = Join-Path $env:LOCALAPPDATA 'UsagePublisher\qa.json'
.\Install-UsageTask.ps1 -ConfigPath $configPath -WhatIf
.\Install-UsageTask.ps1 -ConfigPath $configPath
```

Installation checks the selected tenant and subscription in an isolated Azure CLI profile, installs the three public Python files under the collector lock and registers **openProfiler QA - Codex usage**. Reinstall while idle. An existing matching task keeps its account, triggers and settings. New tasks start at sign-in and repeat every seven minutes. For an independent qualification task use a unique `Instance` suffix in the settings and a separate test directory.

The task uses `pythonw.exe` and starts WSL with `CREATE_NO_WINDOW`. Its exit status follows the collector. Every run selects and verifies the intended Azure tenant and subscription using a temporary private CLI profile in bench shared memory. The shared CLI default is left alone. If the sign-in expires, renew the approved bench sign-in and retry.

## Verify

```powershell
$name = 'openProfiler QA - Codex usage'
Get-ScheduledTask -TaskPath '\' -TaskName $name
Get-ScheduledTaskInfo -TaskPath '\' -TaskName $name
```

Wait for a complete scheduled cycle. Check the new last-run time, result 0, no visible terminal or focus change, and a fresh publisher receipt matching the QA feed revision. If a check fails, wait for the task to return to Ready and reinstall the last known good bundle with the same private settings. Keep the publisher's private state and the previous verified feed.
