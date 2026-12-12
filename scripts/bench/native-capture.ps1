#Requires -Version 7
param(
    [Parameter(Mandatory)][int]$ProcessId,
    [Parameter(Mandatory)][string]$Out,
    [int]$Width = 0,
    [int]$Height = 0
)
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath (Join-Path $PSScriptRoot '../..')
Add-Type -AssemblyName System.Drawing
if ($null -eq ('ArcoNativeCapture' -as [type])) {
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class ArcoNativeCapture {
    [DllImport("user32")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int height, uint flags);
    [DllImport("user32")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32")] public static extern IntPtr MonitorFromWindow(IntPtr h, uint flags);
    [DllImport("user32", CharSet = CharSet.Auto)] public static extern bool GetMonitorInfo(IntPtr monitor, ref MonitorInfo info);
    public struct Rect { public int left, top, right, bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct MonitorInfo { public int size; public Rect monitor, work; public uint flags; }
}
'@
}
[void][ArcoNativeCapture]::SetThreadDpiAwarenessContext([IntPtr](-4))
$taskApp = Get-Process -Id $ProcessId
$taskWindow = $taskApp.MainWindowHandle
if (!$taskWindow) { throw 'The process has no desktop window.' }
$taskRect = [ArcoNativeCapture+Rect]::new()
if (![ArcoNativeCapture]::GetWindowRect($taskWindow, [ref]$taskRect)) { throw 'Cannot read the window bounds.' }
$taskMonitor = [ArcoNativeCapture+MonitorInfo]::new()
$taskMonitor.size = [Runtime.InteropServices.Marshal]::SizeOf($taskMonitor)
if (![ArcoNativeCapture]::GetMonitorInfo([ArcoNativeCapture]::MonitorFromWindow($taskWindow, 2), [ref]$taskMonitor)) { throw 'Cannot read the monitor bounds.' }
$taskWidth = if ($Width -gt 0) { $Width } else { $taskRect.right - $taskRect.left }
$taskHeight = if ($Height -gt 0) { $Height } else { $taskRect.bottom - $taskRect.top }
$taskScreen = $taskMonitor.monitor
if ($taskWidth -gt $taskScreen.right - $taskScreen.left -or $taskHeight -gt $taskScreen.bottom - $taskScreen.top) {
    throw 'The requested capture size exceeds the monitor. Supply a supported width and height.'
}
# Keep every physical pixel on screen; PrintWindow can otherwise return blank
# portions of a GPU window that extend beyond the desktop. No image is cropped.
$taskX = $taskScreen.left + [int](($taskScreen.right - $taskScreen.left - $taskWidth) / 2)
$taskY = $taskScreen.top + [int](($taskScreen.bottom - $taskScreen.top - $taskHeight) / 2)
if (![ArcoNativeCapture]::SetWindowPos($taskWindow, 0, $taskX, $taskY, $taskWidth, $taskHeight, 0x14)) { throw 'Cannot position the window.' }
Start-Sleep -Milliseconds 400
[void][ArcoNativeCapture]::GetWindowRect($taskWindow, [ref]$taskRect)
$taskOutput = [IO.Path]::GetFullPath($Out, $PWD.Path)
[void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($taskOutput))
$taskBitmap = [Drawing.Bitmap]::new($taskRect.right - $taskRect.left, $taskRect.bottom - $taskRect.top)
$taskGraphics = [Drawing.Graphics]::FromImage($taskBitmap)
try {
    $taskDc = $taskGraphics.GetHdc()
    try { if (![ArcoNativeCapture]::PrintWindow($taskWindow, $taskDc, 2)) { throw 'PrintWindow failed.' } }
    finally { $taskGraphics.ReleaseHdc($taskDc) }
    $taskBitmap.Save($taskOutput, [Drawing.Imaging.ImageFormat]::Png)
    $taskEvidence = [ordered]@{
        capturedAtUtc = [DateTime]::UtcNow.ToString('o')
        processId = $ProcessId
        executable = $taskApp.Path
        executableSha256 = (Get-FileHash -LiteralPath $taskApp.Path -Algorithm SHA256).Hash.ToLowerInvariant()
        affinity = $taskApp.ProcessorAffinity.ToInt64()
        dpi = [ArcoNativeCapture]::GetDpiForWindow($taskWindow)
        window = $taskRect
        monitor = $taskScreen
        width = $taskBitmap.Width
        height = $taskBitmap.Height
        screenshotSha256 = (Get-FileHash -LiteralPath $taskOutput -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $taskEvidence | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath "$taskOutput.json"
    $taskEvidence | ConvertTo-Json -Depth 4 -Compress
} finally { $taskGraphics.Dispose(); $taskBitmap.Dispose() }
