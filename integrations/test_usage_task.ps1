# Exercise the installer's actual launch arguments without WSL or a registered task.
$ErrorActionPreference = 'Stop'
$pythonExe = (Get-Command python.exe -CommandType Application | Select-Object -First 1).Source
$pythonDir = Split-Path $pythonExe
$settingsFile = New-TemporaryFile
try {
    @{
        PythonW = Join-Path $pythonDir 'pythonw.exe'
        Distribution = 'Example-26.04'
        LinuxUser = 'operator'
        Container = 'test-bench'
        Directory = 'usage-fixture'
        Tenant = [guid]::NewGuid().ToString()
        Subscription = [guid]::NewGuid().ToString()
        Instance = [guid]::NewGuid().ToString()
    } | ConvertTo-Json | Set-Content -LiteralPath $settingsFile.FullName
    . "$PSScriptRoot/Install-UsageTask.ps1" -ConfigPath $settingsFile.FullName -WhatIf
    if ($action.Execute -cne (Join-Path $pythonDir 'pythonw.exe')) { throw 'Expected windowless host' }
    $arguments = $action.Arguments
    if (-not (Test-PublisherArguments $arguments) -or
        (Test-PublisherArguments $arguments.Replace('test-bench', 'another-bench')) -or
        (Test-PublisherArguments $arguments.Replace('usage-fixture', 'USAGE-fixture'))) {
        throw 'Wrong publisher owner check'
    }
    if (-not $arguments.EndsWith('"' + $wsl + '" ' + $command) -or
        $command -notlike '*--exec /usr/bin/docker exec * /usr/bin/python3 -I -B */usage_runner.py --tenant * --subscription *') {
        throw 'Wrong WSL command'
    }
    $prefixArgs = $arguments.Substring(0, $arguments.IndexOf('"' + $wsl + '"'))
    foreach ($code in 0, 17) {
        $probe = 'import ctypes,sys;sys.exit(99 if ctypes.windll.kernel32.GetConsoleWindow() else ' + $code + ')'
        $childArgs = $prefixArgs + '"' + $pythonExe + '" -I -S -c "' + $probe + '"'
        $child = Start-Process -FilePath $action.Execute -ArgumentList $childArgs -WindowStyle Hidden -Wait -PassThru
        if ($child.ExitCode -ne $code) { throw "Wrong exit status or attached console $($child.ExitCode)" }
    }
} finally {
    Remove-Item -LiteralPath $settingsFile.FullName
}
