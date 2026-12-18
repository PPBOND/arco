#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $OldExecutable,
    [Parameter(Mandatory)][string] $NewExecutable,
    [Parameter(Mandatory)][string] $TestRoot,
    [string] $MakeNsis = 'makensis.exe',
    [string] $WebView2Loader
)
$ErrorActionPreference = 'Stop'
$identity = 'ArcoSmoke' + [guid]::NewGuid().ToString('N')
$root = (New-Item -ItemType Directory -Path (Join-Path $TestRoot $identity)).FullName
$app = Join-Path $root 'app/arco-desktop.exe'
$staged = Join-Path $root 'staged.exe'
$setup = Join-Path $root 'upgrade.exe'
$homePath = Join-Path $root 'profile'
$null = New-Item -ItemType Directory -Path (Split-Path -Parent $app), $homePath
$environment = @{
    USERNAME = $identity
    ARCO_MULTI_INSTANCE = '0'
    HOME = $homePath
    USERPROFILE = $homePath
    ARCO_HOME = "$homePath\arco"
    CODEX_HOME = "$homePath\codex"
    CLAUDE_CONFIG_DIR = "$homePath\claude"
    APPDATA = "$homePath\roaming"
    LOCALAPPDATA = "$homePath\local"
}
Write-Output "Isolated upgrade directory $root"
& $MakeNsis /NOCONFIG /V2 "/DOUTPUT=$setup" "/DTEST_USER=$identity" "$PSScriptRoot/upgrade.nsi"
if ($LASTEXITCODE) { throw 'Could not build the upgrade harness.' }
Add-Type -Namespace ArcoSmoke -Name Window -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode)]
public static extern IntPtr FindWindowW(string name, string title);
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern uint GetWindowThreadProcessId(IntPtr handle, out uint pid);
'@

function Start-ArcoFixture {
    $process = Start-Process -FilePath $app -ArgumentList '--autostart' -Environment $environment -WorkingDirectory $root -WindowStyle Hidden -PassThru
    for ($i = 0; $i -lt 200; $i++) {
        if ($process.HasExited) { throw 'Arco exited before activation.' }
        $hwnd = [ArcoSmoke.Window]::FindWindowW('Arco.InstanceActivation', "io.github.eveningstudy.arco.$identity")
        $owner = 0u
        if ($hwnd -ne [IntPtr]::Zero) {
            [void][ArcoSmoke.Window]::GetWindowThreadProcessId($hwnd, [ref]$owner)
            if ($owner -ne $process.Id) { throw 'Unexpected activation window owner.' }
            return $process
        }
        Start-Sleep -Milliseconds 50
    }
    throw 'Missing isolated Arco control window.'
}

function Invoke-ArcoUpgradeFixture {
    param([switch] $Uninstall)
    $params = @{ FilePath = $setup; ArgumentList = '/S' }
    if ($Uninstall) {
        $params = @{ FilePath = "$root\uninstall.exe"; ArgumentList = '/S', "_?=$root" }
    }
    $installer = Start-Process @params -Environment $environment -WorkingDirectory $root -WindowStyle Hidden -PassThru
    if (!$installer.WaitForExit(80000)) { throw 'Setup did not finish.' }
    return $installer.ExitCode
}

. (Join-Path $PSScriptRoot '../webview-loader.ps1')
# Both fixtures use the same verified loader when linked dynamically.
foreach ($program in @($OldExecutable, $NewExecutable)) {
    if ((Get-ArcoImportedDll $program) -contains 'WebView2Loader.dll') {
        $dll = Resolve-ArcoWebViewLoader $program $WebView2Loader
        Copy-Item -LiteralPath $dll.FullName -Destination (Split-Path -Parent $app) -Force
    }
}
$hash = (Get-FileHash -LiteralPath $NewExecutable).Hash
Copy-Item -LiteralPath $OldExecutable -Destination $app
Copy-Item -LiteralPath $NewExecutable -Destination $staged
$old = Start-ArcoFixture
if ((Invoke-ArcoUpgradeFixture) -ne 0 -or !$old.HasExited) { throw 'Old process still running or upgrade failed.' }
if ((Get-FileHash -LiteralPath $app).Hash -ne $hash) { throw 'Wrong program after upgrade.' }
Write-Output 'Running Arco exited and was replaced.'
$new = Start-ArcoFixture
if ((Invoke-ArcoUpgradeFixture -Uninstall) -ne 0 -or !$new.HasExited) { throw 'Restarted Arco could not quit.' }
Write-Output 'Updated Arco acquired the single-instance mutex, started and exited.'

Copy-Item -LiteralPath $OldExecutable -Destination $staged
$lock = [IO.File]::Open($app, 'Open', 'Read', 'Read')
try {
    if ((Invoke-ArcoUpgradeFixture) -eq 0) { throw 'Locked file reported success.' }
} finally { $lock.Dispose() }
if ((Test-Path -LiteralPath $staged) -or (Get-FileHash -LiteralPath $app).Hash -ne $hash) {
    throw 'Locked-file rollback failed.'
}
Write-Output 'Locked program preserved and staging file removed.'

$null = New-Item -ItemType File -Path "$root\check-launch"
if ((Invoke-ArcoUpgradeFixture) -ne 3) { throw 'A failed restart must not report success.' }
Write-Output 'A failed restart returned a distinct exit code.'
