param([string]$Executable = (Join-Path $PSScriptRoot 'arco-windows-cpui.exe'))
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSVersion.Major -lt 7) { throw 'PowerShell 7 is required.' }
$binary = (Resolve-Path -LiteralPath $Executable).Path
$node = (Get-Command node.exe -ErrorAction Stop).Source
$run = Join-Path ([IO.Path]::GetTempPath()) ('arco-cpui-' + [guid]::NewGuid().ToString('N'))
& $node (Join-Path $PSScriptRoot 'fixture.mjs') $run
if ($LASTEXITCODE) { throw 'Failed to create the demo history (Node 24 or newer is required).' }
$profileDir = Join-Path $run 'profile'
$process = Start-Process -FilePath $binary -WorkingDirectory (Join-Path $run 'workspace') -WindowStyle Normal -Environment @{
    HOME = $profileDir
    USERPROFILE = $profileDir
    CODEX_HOME = Join-Path $profileDir '.codex'
    LOCALAPPDATA = Join-Path $profileDir 'localappdata'
    APPDATA = Join-Path $profileDir 'appdata'
    ARCO_HOME = Join-Path $run 'data'
} -PassThru
Write-Output "Opened the demo window (PID $($process.Id)). Fixture files: $run"
