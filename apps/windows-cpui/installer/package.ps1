#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Executable,
    [string] $OutputDirectory = (Join-Path $PSScriptRoot '../../../target/windows-bundle'),
    [string] $MakeNsis = 'makensis.exe',
    [string] $WebView2Loader,
    [string] $CertificateThumbprint,
    [string] $DeskDiveArchive
)
$ErrorActionPreference = 'Stop'
$program = Get-Item -LiteralPath $Executable
$version = $program.VersionInfo.ProductVersion
if ($version -notmatch '^\d+\.\d+\.\d+$' -or $program.VersionInfo.ProductName -ne 'Arco') {
    throw 'Expected an Arco executable with a release version.'
}
$stream = [IO.File]::OpenRead($program.FullName)
try {
    $reader = [System.Reflection.PortableExecutable.PEReader]::new($stream)
    if ($reader.PEHeaders.PEHeader.Subsystem -ne [System.Reflection.PortableExecutable.Subsystem]::WindowsGui) {
        throw 'Expected a Windows GUI executable. A console build opens a terminal at startup.'
    }
} finally {
    if ($reader) { $reader.Dispose() }
    $stream.Dispose()
}
$compiler = (Get-Command $MakeNsis -CommandType Application -ErrorAction Stop).Source
$dir = [IO.Directory]::CreateDirectory($OutputDirectory).FullName
$standalone = Join-Path $dir "Arco-$version-windows-x64.exe"
$installer = Join-Path $dir "Arco-$version-windows-x64-setup.exe"
$icon = Join-Path $PSScriptRoot '../../desktop/icons/icon.ico'
$iconId = (Get-FileHash -LiteralPath $icon -Algorithm SHA256).Hash.Substring(0, 12).ToLowerInvariant()
$defines = @("/DVERSION=$version", "/DOUTPUT=$installer", "/DPROGRAM=$standalone", "/DICON_ID=$iconId")
. (Join-Path $PSScriptRoot 'webview-loader.ps1')
$imports = @(Get-ArcoImportedDll $program.FullName)
$unexpected = $imports -match '^(vcruntime|msvcp)14.*\.dll$'
if ($unexpected) {
    throw "Unexpected Visual C++ runtime imports: $($unexpected -join ', ')"
}
$dll = Resolve-ArcoWebViewLoader $program.FullName $WebView2Loader
$loader = Join-Path $dir 'WebView2Loader.dll'
if ($dll.FullName -ne $loader) { Copy-Item -LiteralPath $dll.FullName -Destination $loader -Force }
$defines += "/DWEBVIEW2_LOADER=$loader"
$deskDive = Join-Path $dir 'DeskDive.zip'
$bundleArgs = @((Join-Path $PSScriptRoot '../../desktop/bundle-deskdive.mjs'), $dir, 'windows-x86_64')
if ($DeskDiveArchive) { $bundleArgs += (Get-Item -LiteralPath $DeskDiveArchive).FullName }
& node @bundleArgs
if ($LASTEXITCODE -or !(Test-Path -LiteralPath $deskDive -PathType Leaf)) { throw 'DeskDive packaging failed.' }
$defines += "/DDESKDIVE_ARCHIVE=$deskDive"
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
$defines += "/DSIZE_KIB=$([Math]::Ceiling(((Get-Item -LiteralPath $standalone).Length + (Get-Item -LiteralPath $loader).Length + (Get-Item -LiteralPath $deskDive).Length) / 1KB))"
& $compiler /NOCONFIG /V3 @defines (Join-Path $PSScriptRoot 'Arco.nsi')
if ($LASTEXITCODE -or !(Test-Path -LiteralPath $installer -PathType Leaf)) { throw 'NSIS build failed.' }
if ($CertificateThumbprint) { Invoke-ArcoSignature $installer }
$portable = Join-Path $dir "Arco-$version-windows-x64-portable.zip"
Compress-Archive -LiteralPath $standalone, $loader, $deskDive -DestinationPath $portable -Force
$artifacts = @($installer, $standalone, $loader, $deskDive, $portable)
$hashes = foreach ($file in $artifacts) {
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
    "$hash  $([IO.Path]::GetFileName($file))"
}
$hashes | Set-Content -LiteralPath (Join-Path $dir 'SHA256SUMS.txt') -Encoding ascii
$hashes
