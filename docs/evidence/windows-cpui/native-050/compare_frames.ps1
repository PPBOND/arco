$ErrorActionPreference = 'Stop'
$env:ARCO_PERF_SIZES='3000'
[Diagnostics.Process]::GetCurrentProcess().ProcessorAffinity=[IntPtr]15
$batch=0
foreach ($r in @('b2','c5','c5','b2','c5','b2','b2','c5')) {
    $batch++
    $dir=(Resolve-Path ".orchestra/astra048/$r").Path
    $isolation=Join-Path $dir ('lab-pair-'+[Guid]::NewGuid().ToString('N'))
    foreach ($key in 'ARCO_HOME','HOME','USERPROFILE','CODEX_HOME','APPDATA','LOCALAPPDATA','ARCO_SNAPSHOT_DIR') {
        $d=Join-Path $isolation $key
        $null=New-Item -ItemType Directory -Path $d -Force
        Set-Item "Env:$key" -Value $d
    }
    $out=Join-Path $dir "perf-release-$batch.log"
    if (Test-Path $out) { throw 'pair already exists' }
    $stamp=Get-Date
    & "$dir/native-tests.exe" --ignored --test-threads=1 --nocapture perf_wheel_scroll perf_streaming > $out 2>&1
    if($LASTEXITCODE) {throw "pair failed $batch $r"}
    Write-Output "$r $batch $($stamp.ToString('HH:mm:ss'))"
}
