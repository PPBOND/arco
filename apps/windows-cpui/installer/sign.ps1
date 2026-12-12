#Requires -Version 7.0
[CmdletBinding(DefaultParameterSetName='File')]
param(
    [Parameter(Mandatory)][string] $Installer,
    [Parameter(Mandatory, ParameterSetName='File')][string] $KeyFile,
    [Parameter(Mandatory, ParameterSetName='CI')][switch] $FromEnvironment,
    [string] $Minisign = 'minisign.exe'
)
$ErrorActionPreference = 'Stop'
$exe = (Get-Command $Minisign -CommandType Application -ErrorAction Stop).Source
$file = Get-Item -LiteralPath $Installer
$version = $file.VersionInfo.ProductVersion
if ($version -notmatch '^\d+\.\d+\.\d+$' -or $file.Name -cne "Arco-$version-windows-x64-setup.exe") {
    throw 'Installer name must match its embedded Arco release version.'
}
$public = $env:ARCO_UPDATER_PUBKEY
if (!$public) { $public = Get-Content -LiteralPath "$PSScriptRoot/../updater.pub" -Raw }
$tmp = [IO.Directory]::CreateTempSubdirectory('arco-sign-').FullName
$signature = Join-Path $tmp 'installer.minisig'
$pub = Join-Path $tmp 'public.key'
$secret = Join-Path $tmp 'private.key'
try {
    [IO.File]::WriteAllBytes($pub, [Convert]::FromBase64String($public.Trim()))
    $comment = "timestamp:$([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())`tfile:$($file.Name)`tversion:$version"
    if ($FromEnvironment) {
        if (!$env:ARCO_SIGNING_PRIVATE_KEY) { throw 'Missing updater signing key.' }
        [IO.File]::WriteAllBytes($secret, [Convert]::FromBase64String($env:ARCO_SIGNING_PRIVATE_KEY.Trim()))
        $env:ARCO_SIGNING_PRIVATE_KEY = $null
        $password = $env:ARCO_SIGNING_PASSWORD
        $env:ARCO_SIGNING_PASSWORD = $null
        [string]$password | & $exe -S -s $secret -m $file.FullName -x $signature -t $comment
    } else {
        & $exe -S -s $KeyFile -m $file.FullName -x $signature -t $comment
    }
    if ($LASTEXITCODE) { throw 'Minisign signing failed.' }
    & $exe -V -H -p $pub -m $file.FullName -x $signature
    if ($LASTEXITCODE) { throw 'Updater signature does not match the embedded key.' }
    [IO.File]::WriteAllText("$($file.FullName).sig", [Convert]::ToBase64String([IO.File]::ReadAllBytes($signature)))
} finally {
    foreach ($path in $secret, $pub, $signature) {
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Force }
    }
    Remove-Item -LiteralPath $tmp
}
