# Check both eager and delay imports. The MSVC browser loads its DLL explicitly.
function Get-ArcoImportedDll([string] $Path) {
    $stream = [IO.File]::OpenRead($Path)
    try {
        $pe = [System.Reflection.PortableExecutable.PEReader]::new($stream)
        $header = $pe.PEHeaders.PEHeader
        foreach ($delayed in $false, $true) {
            $imports, $offset, $stride = if ($delayed) {
                $header.DelayImportTableDirectory, 4, 32
            } else {
                $header.ImportTableDirectory, 12, 20
            }
            if (!$imports.Size) { continue }
            [byte[]]$entries = $pe.GetSectionData($imports.RelativeVirtualAddress).GetContent(0, $imports.Size)
            for (; $offset -lt $imports.Size; $offset += $stride) {
                $rva = [BitConverter]::ToInt32($entries, $offset)
                if (!$rva) { break }
                $block = $pe.GetSectionData($rva)
                $name = $block.GetContent(0, [Math]::Min(260, $block.Length))
                [Text.Encoding]::ASCII.GetString([byte[]]$name).Split([char]0)[0]
            }
        }
    } finally {
        if ($pe) { $pe.Dispose() }
        $stream.Dispose()
    }
}
function Resolve-ArcoWebViewLoader([string] $Executable, [string] $WebView2Loader) {
    if (!$WebView2Loader) {
        $dir = (Get-Item -LiteralPath $Executable).DirectoryName
        $WebView2Loader = Join-Path $dir 'WebView2Loader.dll'
        if (!(Test-Path -LiteralPath $WebView2Loader)) {
            $WebView2Loader = Get-ChildItem -Path "$dir/build/webview2-com-sys*/out/x64/WebView2Loader.dll",
                "$dir/build/webview2-com-sys/*/out/x64/WebView2Loader.dll" -File -ErrorAction SilentlyContinue |
                Sort-Object LastWriteTime -Descending | Select-Object -First 1 -ExpandProperty FullName
        }
    }
    if (!$WebView2Loader) { throw 'Provide -WebView2Loader from the locked webview2-com-sys build.' }
    $dll = Get-Item -LiteralPath $WebView2Loader
    if ((Get-FileHash -LiteralPath $dll.FullName).Hash -ne '86545B66CDB0603BC26B626FB9AD610CB6E71F28D468F5EA66DF23B03DDA96D5') {
        throw 'Expected the x64 Microsoft loader from webview2-com-sys 0.39.1.'
    }
    return $dll
}
