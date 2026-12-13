#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Executable,
    [string] $OutputDirectory = (Join-Path $PSScriptRoot '../../../target/windows-bundle'),
    [string] $MakeNsis = 'makensis.exe',
    [string] $CertificateThumbprint
)
$ErrorActionPreference = 'Stop'
$program = Get-Item -LiteralPath $Executable
$version = $program.VersionInfo.ProductVersion
if ($version -notmatch '^\d+\.\d+\.\d+$' -or $program.VersionInfo.ProductName -ne 'Arco') {
    throw 'Expected an Arco executable with a release version.'
}
$compiler = (Get-Command $MakeNsis -CommandType Application -ErrorAction Stop).Source
$dir = [IO.Directory]::CreateDirectory($OutputDirectory).FullName
$standalone = Join-Path $dir "Arco-$version-windows-x64.exe"
$installer = Join-Path $dir "Arco-$version-windows-x64-setup.exe"
$icon = Join-Path $PSScriptRoot '../../desktop/src-tauri/icons/icon.ico'
$iconId = (Get-FileHash -LiteralPath $icon -Algorithm SHA256).Hash.Substring(0, 12).ToLowerInvariant()
$defines = @("/DVERSION=$version", "/DOUTPUT=$installer", "/DPROGRAM=$standalone", "/DICON_ID=$iconId")
Copy-Item -LiteralPath $program.FullName -Destination $standalone -Force
if ($CertificateThumbprint) {
    if ($CertificateThumbprint -notmatch '^[a-fA-F0-9]{40}$') { throw 'Invalid signing certificate thumbprint.' }
    $signTool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" |
        Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
    if (!$signTool) { throw 'Install the Windows SDK signing tools.' }
    function Invoke-ArcoSignature([string] $Path) {
        & $signTool sign /sha1 $CertificateThumbprint /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 $Path
        if ($LASTEXITCODE) { throw "Could not sign $Path" }
    }
    Invoke-ArcoSignature $standalone
    $defines += @("/DSIGNTOOL=$signTool", "/DTHUMBPRINT=$CertificateThumbprint")
}
$defines += "/DSIZE_KIB=$([Math]::Ceiling((Get-Item -LiteralPath $standalone).Length / 1KB))"
& $compiler /NOCONFIG /V3 @defines (Join-Path $PSScriptRoot 'Arco.nsi')
if ($LASTEXITCODE -or !(Test-Path -LiteralPath $installer -PathType Leaf)) { throw 'NSIS build failed.' }
if ($CertificateThumbprint) { Invoke-ArcoSignature $installer }
$hashes = foreach ($file in $installer, $standalone) {
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
    "$hash  $([IO.Path]::GetFileName($file))"
}
$hashes | Set-Content -LiteralPath (Join-Path $dir 'SHA256SUMS.txt') -Encoding ascii
$hashes
