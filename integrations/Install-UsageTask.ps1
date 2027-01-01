#requires -Version 7.3
[CmdletBinding(SupportsShouldProcess)]
param([Parameter(Mandatory)][string]$ConfigPath)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$config = Get-Content -Raw -LiteralPath $ConfigPath | ConvertFrom-Json -AsHashtable

function Read-Setting([string]$Name, [string]$Pattern) {
    if ($config[$Name] -isnot [string] -or $config[$Name] -cnotmatch $Pattern) {
        throw "Missing or invalid publisher setting $Name"
    }
    $config[$Name]
}

$distro = Read-Setting Distribution '\A[a-zA-Z0-9][a-zA-Z0-9_.-]*\z'
$user = Read-Setting LinuxUser '\A[a-z_][a-z0-9_-]*\z'
if ($user -eq 'root') { throw 'Use the unprivileged publisher account' }
$bench = Read-Setting Container '\A[a-zA-Z0-9][a-zA-Z0-9_.-]*\z'
$folder = Read-Setting Directory '\A[a-zA-Z0-9_][a-zA-Z0-9_.-]*\z'
$tenant = [guid]::ParseExact($config.Tenant, 'D').ToString()
$subscription = [guid]::ParseExact($config.Subscription, 'D').ToString()
$python = Read-Setting PythonW '\A[A-Za-z]:\\[^"\r\n]+\\pythonw\.exe\z'
$taskName = 'openProfiler QA - Codex usage'
if ($config.ContainsKey('Instance')) {
    $taskName += ' - ' + (Read-Setting Instance '\A[a-zA-Z0-9_-]+\z')
}

$linuxHome = "/home/$user"
$root = "$linuxHome/.local/state/openprofiler/qa/$folder"
$wsl = "$env:SystemRoot\System32\wsl.exe"
$prefix = @('-d', $distro, '-u', $user, '--cd', $linuxHome, '--exec',
            '/usr/bin/docker', 'exec')
$run = @('-u', $user, '-e', "HOME=$linuxHome", '-w', $root, $bench,
         '/usr/bin/python3', '-I', '-B')
$scope = @('--tenant', $tenant, '--subscription', $subscription)
# The Windows process must be a GUI executable from the first instruction.
# Each argument after -c is a distinct argv element. Never use shell=True.
$launch = 'import subprocess as s,sys;sys.exit(s.run(sys.argv[1:],stdin=s.DEVNULL,stdout=s.DEVNULL,stderr=s.DEVNULL,creationflags=s.CREATE_NO_WINDOW).returncode)'
$command = ($prefix + $run + "$root/usage_runner.py" + $scope) -join ' '
$arguments = '-I -S -B -c "' + $launch + '" "' + $wsl + '" ' + $command

if (-not $IsWindows) { throw 'Run in Windows PowerShell 7 on the publisher workstation' }
if (-not (Test-Path -LiteralPath $python -PathType Leaf) -or
    (Get-AuthenticodeSignature -LiteralPath $python).Status -ne 'Valid') {
    throw 'A signed Windows pythonw.exe is required'
}
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$existing = Get-ScheduledTask -TaskPath '\' | Where-Object TaskName -eq $taskName
function Test-PublisherArguments([string]$Value) {
    # Match the complete WSL invocation, including the legacy direct collector.
    $expected = ($prefix + $run) -join ' '
    $tail = [regex]::Escape(" $expected $root/") + '(qa_usage|usage_runner)\.py(?= |;|$)'
    return $Value -cmatch $tail
}
if ($existing) {
    $owner = $existing.Principal.UserId
    if ($existing.State -ne 'Ready' -or $existing.Principal.LogonType -ne 'Interactive' -or
        $existing.Principal.RunLevel -ne 'Limited' -or
        $owner -notin @($identity.Name, $identity.User.Value, $env:USERNAME) -or
        @($existing.Actions).Count -ne 1 -or
        -not (Test-PublisherArguments $existing.Actions[0].Arguments)) {
        throw 'Existing task is busy, disabled or belongs to a different publisher'
    }
}
$action = New-ScheduledTaskAction -Execute $python -Argument $arguments -WorkingDirectory $env:USERPROFILE
if (-not $PSCmdlet.ShouldProcess($taskName, "Install publisher helpers and task for $bench/$folder")) {
    return
}

# Install from the checked-out code pin. No checkout is needed at task runtime.
$bundle = @{}
foreach ($file in 'codex_enrollment.py', 'codex_usage.py', 'usage_runner.py') {
    $bundle[$file] = [Convert]::ToBase64String([IO.File]::ReadAllBytes((Join-Path $PSScriptRoot $file)))
}
$installer = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'usage_runner.py') -Raw
$bundle | ConvertTo-Json -Compress | & $wsl @prefix -i @run -c $installer --install @scope
if ($LASTEXITCODE -ne 0) { throw 'Publisher setup failed. Task registration unchanged.' }

if ($existing) {
    Set-ScheduledTask -TaskName $taskName -TaskPath '\' -Action $action | Out-Null
} else {
    $principal = New-ScheduledTaskPrincipal -UserId $identity.User.Value -LogonType Interactive -RunLevel Limited
    $triggers = @(
        New-ScheduledTaskTrigger -AtLogOn -User $identity.User.Value
        New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(7) -RepetitionInterval (New-TimeSpan -Minutes 7)
    )
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -MultipleInstances IgnoreNew -ExecutionTimeLimit (New-TimeSpan -Minutes 6) -RestartCount 1 -RestartInterval (New-TimeSpan -Minutes 1)
    Register-ScheduledTask -TaskName $taskName -TaskPath '\' -Action $action -Principal $principal -Trigger $triggers -Settings $settings -Description 'Refresh approved QA usage every seven minutes in the publisher session.' | Out-Null
}
$stored = Get-ScheduledTask -TaskName $taskName -TaskPath '\'
if ($stored.Actions[0].Execute -ne $python -or $stored.Actions[0].Arguments -cne $arguments) {
    throw 'Registered action did not match the requested launcher'
}
$stored | Get-ScheduledTaskInfo | Select-Object TaskName, NextRunTime
