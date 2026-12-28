$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:LOCALAPPDATA 'Programs/ArcoMagpie'
$exe = Join-Path $dir 'arco-magpie.exe'
$receipt = Join-Path $dir 'release.json'
$known = @{
    'abe0c72bc8a3248542215de061c65223a4e7598c2206aa6d8cd5fd4563154b16' = '0.1.1'
    '6976bacbeac08e59b1c6d8b887bcc0c2ab380cf9ca769097f9c6d4dceb8c8920' = '0.2.0'
    '199404d710c8942e8d288abff6b2bcfd6a94766b57529deaf5a2bdd6595e1d8b' = '0.3.0'
    '748fc8d4a521a834830e7dd954cd3dac58451e5b5a26195b550cad0a2a2fc151' = '0.4.0'
    'd94537c2e705608f466ec8b1911c90bad6527a3daeba5b3d4e8fe79360ff778e' = '0.5.0'
    '1f9a15dfd5047a270aa0882d4cf96f24fe89effc28b8159e2daf9a71efb30447' = '0.5.1'
}
$previous = $null
$current = $null
if (Test-Path -LiteralPath $exe) {
    $previous = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
    $current = $known[$previous]
    if (!$current -and (Test-Path -LiteralPath $receipt)) {
        $saved = Get-Content -LiteralPath $receipt -Raw | ConvertFrom-Json
        if ($saved.digest -eq $previous) { $current = $saved.version }
    }
    if (!$current) { throw 'Unrecognized Magpie executable. No files changed.' }
}
if ($env:ARCO_MAGPIE_ACTION -eq 'uninstall') {
    if ($previous) { Remove-Item -LiteralPath $exe }
    if (Test-Path -LiteralPath $receipt) { Remove-Item -LiteralPath $receipt }
    return
}
if ($env:ARCO_MAGPIE_ACTION -eq 'update' -and !$previous) { throw 'Magpie has been removed.' }
$version = '0.5.1'
$digest = '1f9a15dfd5047a270aa0882d4cf96f24fe89effc28b8159e2daf9a71efb30447'
try {
    $release = Invoke-RestMethod -Uri 'https://api.github.com/repos/PPBOND/magpie-harness/releases/latest' -UserAgent 'Arco' -TimeoutSec 15
    if (!$release.draft -and !$release.prerelease -and $release.tag_name -cmatch '^v([0-9]+\.[0-9]+\.[0-9]+)$') {
        $candidate = $Matches[1]
        if ([version]$candidate -gt [version]$version) {
            $asset = @($release.assets | Where-Object { $_.name -ceq 'arco-magpie.exe' })
            if ($asset.Count -ne 1 -or $asset[0].digest -cnotmatch '^sha256:([0-9a-f]{64})$') {throw 'No published digest.'}
            $digest = $Matches[1]
            $version = $candidate
        }
    }
} catch {
    if ($current -and [version]$current -ge [version]$version) { throw 'Cannot verify the latest Magpie release.' }
}
if ($current -and [version]$current -ge [version]$version) { return }
$url = "https://github.com/PPBOND/magpie-harness/releases/download/v$version/arco-magpie.exe"
[void][IO.Directory]::CreateDirectory($dir)
$temp = Join-Path $dir ([IO.Path]::GetRandomFileName())
$record = "$temp.json"
try {
    Invoke-WebRequest -Uri $url -OutFile $temp -TimeoutSec 120
    if ((Get-FileHash -LiteralPath $temp -Algorithm SHA256).Hash -ne $digest) {
        throw 'Magpie download failed SHA-256 verification.'
    }
    if ($previous -and (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $previous) {
        throw 'The Magpie executable changed during download.'
    }
    @{version=$version;digest=$digest} | ConvertTo-Json -Compress | Set-Content -LiteralPath $record -Encoding utf8NoBOM
    [IO.File]::Move($temp, $exe, [bool]$previous)
    [IO.File]::Move($record, $receipt, $true)
} finally {
    [IO.File]::Delete($temp)
    [IO.File]::Delete($record)
}
