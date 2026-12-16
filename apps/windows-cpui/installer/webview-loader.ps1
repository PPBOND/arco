# MSVC statically links the loader. GNU imports the small Microsoft DLL.
# Inspect the actual PE imports so a portable bundle cannot silently omit it.
function Test-ArcoWebViewLoaderImport([string] $Path) {
    $stream = [IO.File]::OpenRead($Path)
    try {
        $pe = [System.Reflection.PortableExecutable.PEReader]::new($stream)
        $imports = $pe.PEHeaders.PEHeader.ImportTableDirectory
        [byte[]]$entries = $pe.GetSectionData($imports.RelativeVirtualAddress).GetContent(0, $imports.Size)
        for ($offset = 12; $offset -lt $imports.Size; $offset += 20) {
            $rva = [BitConverter]::ToInt32([byte[]]$entries, $offset)
            if (!$rva) { break }
            $block = $pe.GetSectionData($rva)
            if ($block.Length -lt 19) { continue }
            $name = $block.GetContent(0, 19)
            if ([Text.Encoding]::ASCII.GetString([byte[]]$name).Split([char]0)[0] -eq 'WebView2Loader.dll') { return $true }
        }
        return $false
    } finally {
        if ($pe) { $pe.Dispose() }
        $stream.Dispose()
    }
}
function Resolve-ArcoWebViewLoader([string] $Executable, [string] $WebView2Loader) {
    if (!$WebView2Loader) { $WebView2Loader = Join-Path (Split-Path -Parent (Get-Item -LiteralPath $Executable).FullName) 'WebView2Loader.dll' }
    $dll = Get-Item -LiteralPath $WebView2Loader
    if ((Get-FileHash -LiteralPath $dll.FullName).Hash -ne '86545B66CDB0603BC26B626FB9AD610CB6E71F28D468F5EA66DF23B03DDA96D5') {
        throw 'Expected the x64 Microsoft loader from webview2-com-sys 0.39.1.'
    }
    return $dll
}
